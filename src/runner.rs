//! Standalone worker payload. No operator state, network clients or cloud dependencies.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::Read,
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        process::{CommandExt, ExitStatusExt},
    },
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;
fn filename(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && !s.ends_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
pub fn run(task: &str) -> Result<()> {
    ensure!(
        task.starts_with("rbox-") && filename(task),
        "invalid task path"
    );
    let home = std::env::home_dir().context("missing home")?;
    execute(&home.join(task), &home)
}
fn create(p: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(p)
}
pub fn execute(base: &Path, home: &Path) -> Result<()> {
    let spec: Value = serde_json::from_reader(File::open(base.join("input.json"))?)?;
    let work = base.join("workspace");
    let ctx = base.join("context");
    let out = base.join("out");
    for p in [&work, &ctx, &out] {
        fs::create_dir(p)?;
        fs::set_permissions(p, Permissions::from_mode(0o700))?;
    }
    for (key, v) in spec["context"].as_object().context("context")? {
        ensure!(filename(key), "invalid context key");
        let p = ctx.join(key);
        fs::write(&p, v.as_str().context("context value")?)?;
        fs::set_permissions(p, Permissions::from_mode(0o400))?;
    }
    fs::set_permissions(&ctx, Permissions::from_mode(0o500))?;
    let placement = spec.get("placement").cloned().unwrap_or(json!({}));
    let mut result =
        json!({"id":spec["id"],"fleet":spec["fleet"],"artifacts":{},"placement":placement});
    let mut argv: Vec<String> = serde_json::from_value(spec["command"].clone())?;
    ensure!(!argv.is_empty(), "empty command");
    let inference = placement["inference_provider"].as_str().unwrap_or("");
    let bin = home.join(".local/bin");
    if inference == "bedrock" {
        let mut launcher = bin.join("claude-bedrock");
        if placement["provider"] == "azure" && !launcher.exists() {
            launcher = bin.join("claude-azure");
        }
        argv[0] = launcher.to_str().context("launcher path")?.into();
    }
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(work)
        .env("RBOX_CONTEXT", ctx)
        .env("RBOX_OUT", &out)
        .env("RBOX_FLEET", spec["fleet"].as_str().context("fleet")?)
        .env("RBOX_TASK", spec["id"].as_str().context("task")?);
    for (k, v) in placement.as_object().context("placement")? {
        cmd.env(
            format!("RBOX_{}", k.to_ascii_uppercase()),
            v.as_str().unwrap_or(""),
        );
    }
    if !inference.is_empty() {
        cmd.env(
            "PATH",
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or("/usr/bin:/bin".into())
            ),
        );
    }
    let timeout = Duration::from_secs(spec["timeout"].as_u64().context("timeout")?);
    let mut log = OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(base.join("log"))?;
    let conflict = std::env::vars_os().any(|(k, v)| {
        let k = k.to_string_lossy();
        !v.is_empty()
            && match inference {
                "anthropic" => {
                    k.starts_with("CLAUDE_CODE_USE_")
                        || matches!(
                            k.as_ref(),
                            "ANTHROPIC_BASE_URL" | "ANTHROPIC_CUSTOM_HEADERS"
                        )
                }
                "openai" => k == "OPENAI_BASE_URL",
                _ => false,
            }
    });
    let child = if conflict {
        Err(std::io::Error::other("conflicting inference settings"))
    } else {
        cmd.stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log.try_clone()?)
            .process_group(0)
            .spawn()
    };
    match child {
        Ok(mut child) => {
            if let Some(s) = child.wait_timeout(timeout)? {
                result["exit"] = json!(s.code().unwrap_or_else(|| -s.signal().unwrap_or(1)));
            } else {
                // The child leads its own process group and has not been reaped.
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                child.wait()?;
                result["exit"] = json!(124);
                result["timed_out"] = json!(true);
            }
        }
        Err(e) => {
            result["exit"] = json!(127);
            result["error"] = json!(e.to_string());
        }
    }
    use std::io::Seek;
    log.rewind()?;
    let mut bytes = vec![];
    log.take(65537).read_to_end(&mut bytes)?;
    result["truncated"] = json!(bytes.len() > 65536);
    bytes.truncate(65536);
    result["log"] = json!(String::from_utf8_lossy(&bytes));
    let mut left = 512 * 1024;
    ensure!(out.symlink_metadata()?.is_dir(), "invalid output directory");
    for entry in fs::read_dir(out)? {
        let entry = entry?;
        let name = entry.file_name();
        let key = name.to_str().unwrap_or("");
        let read = || -> Result<String> {
            ensure!(
                filename(key)
                    && entry.file_type()?.is_file()
                    && result["artifacts"].as_object().unwrap().len() < 64,
                "unsupported"
            );
            let f = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(entry.path())?;
            ensure!(f.metadata()?.is_file(), "not regular");
            let mut text = String::new();
            f.take(left as u64 + 1).read_to_string(&mut text)?;
            ensure!(text.len() <= left, "too large");
            Ok(text)
        };
        match read() {
            Ok(text) => {
                left -= text.len();
                result["artifacts"][key] = json!(text)
            }
            Err(_) => result["omitted"] = json!(true),
        }
    }
    let tmp = base.join("result.tmp");
    serde_json::to_writer(create(&tmp)?, &result)?;
    fs::rename(tmp, base.join("result.json"))?;
    println!("Finished {} exit {}", result["id"], result["exit"]);
    Ok(())
}
