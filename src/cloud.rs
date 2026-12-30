//! Operator-side primitives shared by providers. Never expose provider stderr or arguments.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use wait_timeout::ChildExt;

pub fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("missing {key}"))
}
pub fn path(p: &Path) -> Result<&str> {
    p.to_str().context("non-UTF8 path")
}
pub fn token(n: usize) -> Result<String> {
    let mut bytes = vec![0; n];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
pub fn executable(name: &str) -> Result<PathBuf> {
    let paths = std::env::var_os("PATH").context("PATH required")?;
    std::env::split_paths(&paths)
        .filter(|p| p.is_absolute())
        .map(|p| p.join(name))
        .find(|p| p.is_file())
        .with_context(|| format!("install {name}"))
}
pub fn invoke(cmd: &mut Command, input: Option<&Path>, seconds: u64) -> Result<String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut file = tempfile::tempfile()?;
    let stdin = match input {
        Some(p) => Stdio::from(File::open(p)?),
        None => Stdio::null(),
    };
    let mut child = cmd
        .env_remove("REX_BLOCK")
        .env_remove("REX_SERVER")
        .stdin(stdin)
        .stdout(file.try_clone()?)
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("cannot start {name}"))?;
    let Some(status) = child.wait_timeout(Duration::from_secs(seconds))? else {
        let _ = child.kill();
        child.wait()?;
        bail!("{name} timed out. Check resource state before retrying")
    };
    ensure!(status.success(), "{name} failed ({status})");
    file.rewind()?;
    let mut out = String::new();
    file.take(32 * 1024 * 1024).read_to_string(&mut out)?;
    Ok(out.trim().into())
}
pub fn run(name: &str, args: &[&str]) -> Result<String> {
    invoke(Command::new(name).args(args), None, 180)
        .with_context(|| format!("{name} {} failed", args.first().unwrap_or(&"")))
}
pub fn write(p: &Path, data: impl AsRef<[u8]>) -> Result<()> {
    let mut f = tempfile::NamedTempFile::new_in(p.parent().context("parent")?)?;
    f.write_all(data.as_ref())?;
    f.as_file().sync_all()?;
    f.persist(p)?;
    Ok(())
}
pub fn ssh_include(label: &str, remove: bool, existing: bool) -> Result<()> {
    let dir = std::env::home_dir().context("home")?.join(".ssh");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let p = dir.join("config");
    ensure!(!p.is_symlink(), "symlinked SSH config unsupported");
    let read = || -> Result<Vec<u8>> {
        Ok(if p.try_exists()? {
            fs::read(&p)?
        } else {
            vec![]
        })
    };
    let old = read()?;
    let line = format!("Include ~/.local/share/rbox/{label}/ssh.conf\n");
    let mut new = vec![];
    if !remove {
        if existing
            && old
                .split_inclusive(|&x| x == 10)
                .any(|l| l == line.as_bytes())
        {
            return Ok(());
        }
        ensure!(
            !String::from_utf8_lossy(&old)
                .lines()
                .any(|l| l == line.trim_end() || {
                    let mut parts = l.split_whitespace();
                    parts.next().is_some_and(|s| s.eq_ignore_ascii_case("Host"))
                        && parts.any(|s| s.eq_ignore_ascii_case(label))
                }),
            "SSH alias already present"
        );
        new.extend_from_slice(line.as_bytes());
    }
    for l in old.split_inclusive(|&x| x == 10) {
        if l != line.as_bytes() {
            new.extend_from_slice(l)
        }
    }
    if new != old {
        ensure!(read()? == old, "SSH config changed");
        write(&p, new)?;
    }
    Ok(())
}
pub fn receipt(p: &Path, target: &Value, consume: Option<&str>) -> Result<()> {
    let name = path(p.file_name().context("receipt name")?.as_ref())?;
    ensure!(!name.contains(".consumed-"), "receipt already consumed");
    let f = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(p)
        .context("provide a private credit receipt")?;
    let m = f.metadata()?;
    // SAFETY: getuid takes no arguments and cannot fail.
    ensure!(
        m.is_file()
            && m.uid() == unsafe { libc::getuid() }
            && m.mode() & 0o077 == 0
            && m.len() < 65536
            && m.nlink() == 1,
        "private receipt required"
    );
    let v: Value = serde_json::from_reader(&f)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64();
    let num = |k: &str| v[k].as_f64().context("invalid receipt amount or time");
    let cost = num("estimated_upper_usd")?;
    ensure!(
        v["target"] == *target
            && v["covered"] == true
            && !text(&v, "grant")?.trim().is_empty()
            && (now - 900.0..=now).contains(&num("verified_at")?)
            && num("expires_at")? > now + 7200.0
            && cost > 0.0
            && num("remaining_usd")? >= cost,
        "credit evidence expired or mismatched"
    );
    if let Some(id) = consume {
        let dest = p.with_file_name(format!("{name}.consumed-{id}"));
        fs::rename(p, &dest)?;
        let moved = dest.symlink_metadata()?;
        ensure!(
            m.ino() == moved.ino() && m.dev() == moved.dev(),
            "receipt changed"
        );
    }
    Ok(())
}
pub fn sha(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
pub struct Release {
    pub binary: PathBuf,
    pub digest: String,
    pub url: String,
    pub archive_digest: String,
    _dir: tempfile::TempDir,
}
impl Release {
    pub fn fetch() -> Result<Self> {
        let base = "https://blob.superlogical.com";
        let opts = [
            "--proto",
            "=https",
            "--tlsv1.2",
            "--max-time",
            "90",
            "-fsSL",
        ];
        let v: Value = serde_json::from_str(&run(
            "curl",
            &[&opts[..], &[&format!("{base}/api/releases/rex/stable")]].concat(),
        )?)?;
        let commit = text(&v, "commit")?;
        ensure!(
            v["product"] == "rex"
                && v["channel"] == "stable"
                && commit.len() == 40
                && commit.bytes().all(|b| b.is_ascii_hexdigit()),
            "unexpected Rex manifest"
        );
        let items: Vec<_> = v["artifacts"]
            .as_array()
            .context("artifacts")?
            .iter()
            .filter(|a| {
                a["filename"] == "rex-linux-amd64.zip" && a["os"] == "linux" && a["arch"] == "amd64"
            })
            .collect();
        let [item] = items.as_slice() else {
            bail!("unexpected Rex artifacts")
        };
        let url = format!("{base}/download/rex/stable/{commit}/rex-linux-amd64.zip");
        ensure!(item["downloadUrl"] == url, "unexpected Rex URL");
        let dir = tempfile::tempdir()?;
        let archive = dir.path().join("rex.zip");
        run(
            "curl",
            &[
                &opts[..],
                &["--max-filesize", "100000000", "-o", path(&archive)?, &url],
            ]
            .concat(),
        )?;
        let data = fs::read(archive)?;
        let archive_digest = sha(&data);
        ensure!(
            item["size"] == data.len() && item["sha256"] == archive_digest,
            "Rex verification failed"
        );
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(data))?;
        ensure!(z.len() == 1, "unexpected archive entries");
        let entry = z.by_index(0)?;
        ensure!(
            entry.name() == "rex" && entry.size() < 200000000 && entry.is_file(),
            "unexpected Rex package"
        );
        let mut raw = Vec::new();
        entry.take(200000000).read_to_end(&mut raw)?;
        ensure!(!raw.is_empty() && raw.len() < 200000000, "invalid Rex size");
        let binary = dir.path().join("rex");
        write(&binary, &raw)?;
        Ok(Self {
            binary,
            digest: sha(&raw),
            archive_digest,
            url,
            _dir: dir,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn receipt_scope_freshness_and_single_use() {
        let d = tempfile::tempdir().unwrap();
        let proof = d.path().join("receipt");
        let target = json!({"provider":"freestyle","account":"example"});
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let mut v = json!({"target":target,"grant":"synthetic","verified_at":now,"expires_at":now+86400,"covered":true,"remaining_usd":10,"estimated_upper_usd":1});
        let save = |data: &Value| write(&proof, data.to_string()).unwrap();
        save(&v);
        fs::set_permissions(&proof, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(receipt(&proof, &target, None).is_err());
        for (key, value) in [
            ("verified_at", json!(now - 901)),
            ("remaining_usd", json!(0)),
            ("covered", json!(false)),
            ("expires_at", json!(now + 100)),
            ("estimated_upper_usd", json!(-1)),
        ] {
            let old = v[key].take();
            v[key] = value;
            save(&v);
            assert!(receipt(&proof, &target, None).is_err());
            v[key] = old;
        }
        save(&v);
        assert!(receipt(&proof, &json!({}), None).is_err());
        receipt(&proof, &target, Some("demo")).unwrap();
        assert!(receipt(&proof, &target, None).is_err());
        assert!(receipt(&d.path().join("receipt.consumed-demo"), &target, None).is_err());
    }
}
