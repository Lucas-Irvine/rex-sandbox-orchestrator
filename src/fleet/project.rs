use super::*;
use std::{
    io::{Read, Write},
    thread::sleep,
    time::Duration,
};
pub(super) fn scale(root: &Path, s: &State, n: usize, provider: &str) -> Result<()> {
    ensure!(
        provider == "azure"
            && !s.workers.is_empty()
            && n <= s.workers.len()
            && n <= usize::from(s.max_workers),
        "outside dedicated Azure capacity"
    );
    layout::check(s)?;
    let (project, fleet) = layout::split_name(&s.name)?;
    let prefix = format!(".power-{project}-{fleet}");
    let mut bytes = [0; 12];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let nonce: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let mut request = nonce.clone();
    let mut ready = vec![];
    for (i, (key, w)) in s.workers.iter().enumerate() {
        ensure!(
            w.provider == provider && !busy(s, key),
            "worker busy or wrong provider"
        );
        let host = w
            .host
            .strip_prefix("rbox-")
            .filter(|v| valid(v))
            .context("unsupported host")?;
        request.push_str(if i < n { " +" } else { " -" });
        request.push_str(host);
        if i < n {
            ready.push(key);
        }
    }
    let path = root.join(format!("{prefix}.pool"));
    if path.try_exists()? {
        let pool: power::Pool = serde_json::from_reader(File::open(path)?)?;
        power::scale(&pool, s, n)?;
    } else {
        operator(root, &prefix, &request, &nonce)?;
    }
    for key in &ready {
        let w = &s.workers[*key];
        let start = std::time::Instant::now();
        while let Err(e) = placement::verify(w) {
            if start.elapsed() > Duration::from_secs(120) {
                return Err(e.context("Azure started, Rex unavailable"));
            }
            sleep(Duration::from_secs(3));
        }
    }
    show(json!({"running":ready,"fleet":s.name,"provider":provider}))
}
fn operator(root: &Path, prefix: &str, request: &str, nonce: &str) -> Result<()> {
    let req = root.join(format!("{prefix}.req"));
    let ack = root.join(format!("{prefix}.ack"));
    let mut tmp = tempfile::NamedTempFile::new_in(root)?;
    writeln!(tmp, "{request}")?;
    tmp.persist_noclobber(&req)
        .context("pending request, inspect operator first")?;
    for _ in 0..240 {
        if let Ok(line) = fs::read_to_string(&ack)
            && let Some(status) = line.strip_prefix(nonce)
        {
            ensure!(
                status.trim() == "ok",
                "operator rejected scale or partial change, inspect Azure"
            );
            return Ok(());
        }
        sleep(Duration::from_secs(1));
    }
    anyhow::bail!("power request uncertain, inspect operator before retrying")
}

// Project notes and worktrees are separate from a fleet's context snapshots.
fn project(root: &Path, s: &State) -> Result<PathBuf> {
    let (project, _) = layout::split_name(&s.name)?;
    ensure!(project != "default", "use a project/fleet");
    let base = root.join("projects").join(project);
    dir(&base)?;
    Ok(base)
}
pub(super) fn memory(root: &Path, s: &State, append: Option<&str>) -> Result<()> {
    let path = project(root, s)?.join("memory.md");
    if let Some(note) = append {
        ensure!(
            !note.trim().is_empty() && note.len() <= 2048,
            "empty or oversized note"
        );
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = File::options()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&path)?;
        ensure!(
            file.metadata()?.len() + note.len() as u64 + 128 < 16384,
            "compact project memory first"
        );
        writeln!(file, "- [{}] {}", s.name, note)?;
    }
    show(json!({"memory":if path.exists(){fs::read_to_string(path)?}else{String::new()}}))
}
pub(super) fn git(p: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .current_dir(p)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.name=Rbox Fleet",
            "-c",
            "user.email=fleet@localhost",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .output()?;
    ensure!(
        out.status.success(),
        "git {} failed, inspect worktree",
        args[0]
    );
    Ok(String::from_utf8(out.stdout)?.trim_end().to_owned())
}
fn repo(base: &Path) -> Result<PathBuf> {
    let repo = base.join("repo");
    ensure!(
        repo.join(".git").is_dir() && git(&repo, &["status", "--porcelain"])?.is_empty(),
        "need clean dedicated projects/PROJECT/repo Git checkout"
    );
    Ok(repo)
}
fn branch(s: &State, id: &str) -> Result<String> {
    ensure!(valid(id), "bad task id");
    Ok(format!("rbox/{}/{id}", layout::split_name(&s.name)?.1))
}
fn source(text: &str) -> Result<String> {
    let text = text.trim();
    let body = if text.starts_with("```") {
        text.split_once('\n')
            .and_then(|(_, b)| b.strip_suffix("```"))
            .context("partial code fence")?
            .trim_end()
    } else {
        text
    };
    ensure!(
        !body.is_empty() && !body.contains("```") && !body.contains('\0') && !body.contains('\x1b'),
        "expected a single text file"
    );
    Ok(format!("{body}\n"))
}
fn ask(s: &State, worker: &str, id: &str, prompt: &str) -> Result<String> {
    let mut cmd = Command::new(std::env::current_exe()?);
    if embedded() {
        cmd.arg("fleet");
    }
    let provider = &s.workers.get(worker).context("unknown worker")?.provider;
    let output = cmd
        .args([
            "run",
            &s.name,
            "--id",
            id,
            "--provider",
            provider,
            "--worker",
            worker,
            "--timeout",
            "240",
            "--prompt",
            prompt,
        ])
        .output()?;
    ensure!(
        output.status.success(),
        "dispatch failed for {id}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let v: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(
        v["exit"] == 0 && v["truncated"] == false && v["placement"]["worker"] == worker,
        "inspect fleet result {} {id}",
        s.name
    );
    source(v["log"].as_str().context("empty response")?)
}
pub(super) fn delegate(
    root: &Path,
    s: &State,
    worker: &str,
    id: &str,
    file: &str,
    brief: &str,
) -> Result<()> {
    ensure!(
        filename(file) && valid(id) && !s.tasks.contains_key(id) && !brief.trim().is_empty(),
        "use fresh task ID and simple file name"
    );
    ensure!(
        s.policy.agent.program()? == "claude-bedrock",
        "requires configured Bedrock worker"
    );
    let base = project(root, s)?;
    let repo = repo(&base)?;
    let head = git(&repo, &["rev-parse", "HEAD"])?;

    let target = repo.join(file);
    let old = if target.try_exists()? {
        ensure!(
            target.symlink_metadata()?.is_file(),
            "regular file required"
        );
        git(&repo, &["show", &format!("{head}:{file}")])?
    } else {
        String::new()
    };
    let prompt = format!(
        "Return ONLY the complete UTF-8 source of {file}, no prose, no tools, no markdown. Base {head}. Task: {brief}\nCurrent file:\n{old}"
    );
    ensure!(prompt.len() <= 16384, "narrow the change");
    let body = ask(s, worker, id, &prompt)?;
    stage(root, s, id, file, worker, &body, &head)
}
pub(super) fn propose(root: &Path, s: &State, id: &str, file: &str, body: &str) -> Result<()> {
    ensure!(
        valid(id)
            && filename(file)
            && body.len() <= 32768
            && !body.contains('\0')
            && !body.contains('\x1b'),
        "invalid proposal"
    );
    let head = git(&repo(&project(root, s)?)?, &["rev-parse", "HEAD"])?;
    stage(root, s, id, file, "coordinator", body, &head)
}
fn stage(
    root: &Path,
    s: &State,
    id: &str,
    file: &str,
    worker: &str,
    body: &str,
    head: &str,
) -> Result<()> {
    let base = project(root, s)?;
    let repo = repo(&base)?;
    let branch = branch(s, id)?;
    let tree = base.join("worktrees").join(&branch);
    let path = tree.to_str().context("path")?;
    git(&repo, &["worktree", "add", "-b", &branch, path, head])?;
    let dest = tree.join(file);
    if dest.symlink_metadata().is_ok() {
        ensure!(dest.symlink_metadata()?.is_file(), "not regular");
    }
    fs::write(dest, body)?;
    git(&tree, &["add", "--", file])?;
    git(
        &tree,
        &[
            "commit",
            "-m",
            &format!("Fleet {id} by {worker}"),
            "--",
            file,
        ],
    )?;
    review(root, s, id, None)
}
pub(super) fn review(root: &Path, s: &State, id: &str, apply: Option<&str>) -> Result<()> {
    let base = project(root, s)?;
    let repo = repo(&base)?;
    let branch = branch(s, id)?;
    let commit = git(
        &repo,
        &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    )?;
    let diff = git(
        &repo,
        &[
            "show",
            "--format=",
            "--no-ext-diff",
            "--no-textconv",
            &commit,
        ],
    )?;
    if let Some(hash) = apply {
        ensure!(commit == hash, "reviewed commit changed");
        git(&repo, &["merge", "--ff-only", &commit])?;
    }
    show(json!({"id":id,"commit":commit,"diff":diff,"applied":apply.is_some()}))
}
pub(super) fn check_python(
    root: &Path,
    s: &State,
    id: &str,
    commit: &str,
    module: &str,
    tests: &str,
) -> Result<()> {
    let repo = repo(&project(root, s)?)?;
    ensure!(
        valid(id) && module != tests && git(&repo, &["rev-parse", "HEAD"])? == commit,
        "review the current revision"
    );
    let get = |file: &str| -> Result<String> {
        ensure!(filename(file) && file.ends_with(".py"), "expected .py file");
        let text = git(&repo, &["show", &format!("{commit}:{file}")])?;
        ensure!(text.len() <= 32768, "file too large");
        Ok(text)
    };
    let mut c = Command::new(std::env::current_exe()?);
    if embedded() {
        c.arg("fleet");
    }
    let out = c
        .args([
            "run",
            &s.name,
            "--id",
            id,
            "--worker",
            "tester",
            "--provider",
            s.workers
                .get("tester")
                .context("no tester")?
                .provider
                .as_str(),
            "--timeout",
            "45",
            "--",
            "python3",
            "-ISB",
            "-c",
            r#"import sys, pathlib, unittest
m, code, t, suite = sys.argv[1:]
pathlib.Path(m).write_text(code)
pathlib.Path(t).write_text(suite)
sys.path.insert(0, str(pathlib.Path.cwd()))
tests = unittest.defaultTestLoader.loadTestsFromName(t[:-3])
result = unittest.TextTestRunner(verbosity=2).run(tests)
sys.exit(0 if result.testsRun and result.wasSuccessful() else 1)"#,
            module,
            &get(module)?,
            tests,
            &get(tests)?,
        ])
        .output()?;
    ensure!(
        out.status.success(),
        "check failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result: Value = serde_json::from_slice(&out.stdout)?;
    show(json!({"commit":commit,"result":result}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_review_and_memory() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let mut state: State = serde_json::from_value(
            json!({"name":"demo/build","host_id":"abc","max_workers":2,"coordinator":"x","workers":{},"context":{},"tasks":{}}),
        )?;
        let base = project(root, &state)?;
        memory(root, &state, Some("test note"))?;
        state.name = "demo/qa".into();
        assert!(
            fs::read_to_string(project(root, &state)?.join("memory.md"))?.contains("test note")
        );
        assert!(review(root, &state, "id", None).is_err());
        let path = base.join("repo");
        fs::create_dir(&path)?;
        git(&path, &["init", "-b", "main"])?;
        git(&path, &["commit", "--allow-empty", "-m", "base"])?;
        let tree = base.join("candidate");
        git(
            &path,
            &[
                "worktree",
                "add",
                "-b",
                "rbox/qa/job",
                tree.to_str().unwrap(),
            ],
        )?;
        fs::write(tree.join("sample.rs"), "fn main() {}")?;
        git(&tree, &["add", "sample.rs"])?;
        git(&tree, &["commit", "-m", "first"])?;
        let sha = git(&tree, &["rev-parse", "HEAD"])?;
        assert!(review(root, &state, "job", Some("wrong")).is_err());
        assert!(!path.join("sample.rs").exists());
        review(root, &state, "job", Some(&sha))?;
        assert_eq!(git(&path, &["rev-parse", "HEAD"])?, sha);
        Ok(())
    }
    #[test]
    fn single_file() {
        assert_eq!(
            source("```rust\nfn main() {}\n```").unwrap(),
            "fn main() {}\n"
        );
        for bad in [
            "\n",
            "\x1b[0m",
            "\0",
            "```py\npartial",
            "intro\n```py\nx\n```",
        ] {
            assert!(source(bad).is_err());
        }
    }
}
