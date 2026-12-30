use super::*;

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Layout {
    pub project: String,
    pub session: String,
    pub window: String,
    pub block: String,
    pub directory: PathBuf,
}

pub(super) fn split_name(name: &str) -> Result<(&str, &str)> {
    let (project, fleet) = name.split_once('/').unwrap_or(("default", name));
    ensure!(
        valid(project) && valid(fleet) && name == name.to_ascii_lowercase(),
        "use lowercase project/fleet names"
    );
    Ok((project, fleet))
}

fn id(v: &Value, prefix: &str) -> Result<String> {
    Ok(v.as_str()
        .filter(|s| s.starts_with(prefix))
        .context("missing Rex layout ID")?
        .into())
}

fn windows(session: &str) -> Result<Vec<Value>> {
    let response = api("", &["window", "ls", "-s", session, "--json"])?;
    ensure!(response["session_id"] == session, "wrong Rex session");
    Ok(response["windows"]
        .as_array()
        .context("missing windows")?
        .clone())
}

pub(super) fn blocks(l: &Layout) -> Result<Vec<Value>> {
    let response = api(
        "",
        &["block", "ls", "-s", &l.session, "-w", &l.window, "--json"],
    )?;
    let rows = response["blocks"].as_array().context("missing blocks")?;
    ensure!(
        rows.iter()
            .any(|b| b["block_id"] == l.block && b["window_id"] == l.window),
        "coordinator moved or closed"
    );
    Ok(rows.clone())
}

pub(super) fn check(s: &State) -> Result<&Layout> {
    let l = s
        .layout
        .as_ref()
        .context("legacy session. Create a project/fleet to use panes")?;
    ensure!(identity("")? == s.host_id, "coordinator server changed");
    ensure!(
        windows(&l.session)?
            .iter()
            .any(|v| v["window_id"] == l.window),
        "fleet window missing"
    );
    blocks(l)?;
    Ok(l)
}

pub(super) fn create(
    root: &Path,
    name: &str,
    host: &str,
    repo: Option<&Path>,
    command: &[String],
) -> Result<Layout> {
    let (project, fleet) = split_name(name)?;
    let mut existing = None;
    let mut checkout = None;
    for s in states(root)? {
        if let Some(l) = s.layout.filter(|l| l.project == project) {
            ensure!(host == s.host_id, "project belongs to another Rex server");
            ensure!(
                existing.as_ref().is_none_or(|v| v == &l.session),
                "conflicting project sessions"
            );
            existing = Some(l.session);
            if l.directory.join(".git").exists() {
                checkout = Some(l.directory);
            }
        }
    }
    let directory = if let Some(path) = repo {
        let path = path.canonicalize()?;
        ensure!(path.join(".git").exists(), "expected a Git checkout root");
        ensure!(
            checkout.as_ref().is_none_or(|old| old == &path),
            "project already uses another checkout"
        );
        path
    } else if let Some(path) = checkout {
        path
    } else {
        let home = root.join("projects").join(project).join(fleet);
        dir(&home)?;
        home
    };
    let env = format!("RBOX_FLEET={name}");
    let project_env = format!("RBOX_PROJECT={project}");
    let mut args = vec![
        "--json",
        "--cwd",
        directory.to_str().context("invalid path")?,
        "--env",
        &env,
        "--env",
        &project_env,
    ];
    let socket;
    if let Ok(path) = std::env::var("RBOX_REX_SOCKET") {
        socket = format!("RBOX_REX_SOCKET={path}");
        args.extend(["--env", &socket]);
    }
    if !command.is_empty() {
        args.extend(["--shell=none", "--keep-open", "--"]);
        args.extend(command.iter().map(String::as_str));
    }
    let (session, row) = if let Some(sid) = existing {
        ensure!(
            !windows(&sid)?.iter().any(|w| w["label"] == fleet),
            "unmanaged window with same name"
        );
        let mut cmd = vec!["window", "new", "-s", &sid, fleet, "--focus=false"];
        cmd.extend(args);
        let row = api("", &cmd)?;
        (sid, row)
    } else {
        ensure!(
            !api("", &["ls", "--json"])?["sessions"]
                .as_array()
                .context("missing sessions")?
                .iter()
                .any(|s| s["label"] == project),
            "unmanaged session with same project name"
        );
        let mut cmd = vec!["new", project, "--window", fleet];
        cmd.extend(args);
        let response = api("", &cmd)?;
        (
            id(&response["session_id"], "session:")?,
            response["initial_windows"][0].clone(),
        )
    };
    let window = id(&row["window_id"], "window:")?;
    let block = id(&row["block_ids"][0], "block:")?;
    Ok(Layout {
        project: project.into(),
        session,
        window,
        block,
        directory,
    })
}

pub(super) fn pane(s: &State, worker: Option<&str>) -> Result<Value> {
    let l = check(s)?;
    let label = worker
        .map(|k| format!("Worker {k}"))
        .unwrap_or_else(|| "Fleet Monitor".into());
    if let Some(b) = blocks(l)?.iter().find(|b| b["label"] == label) {
        return Ok(json!({"block_id":b["block_id"],"created":false}));
    }
    let mut args = vec![
        "run",
        "-b",
        &l.block,
        "--split=right",
        "--ratio",
        "35",
        "--focus=false",
        "--json",
        "--label",
        &label,
    ];
    let exe = std::env::current_exe()?;
    if let Some(key) = worker {
        let w = s.workers.get(key).context("unknown worker")?;
        ensure!(
            identity(&w.endpoint)? == w.host_id,
            "worker identity changed"
        );
        if let Some(alias) = w.endpoint.strip_prefix("ssh://") {
            ensure!(valid(alias), "invalid alias");
            args.extend([
                "--shell=none",
                "--",
                "ssh",
                "-oBatchMode=yes",
                "-oStrictHostKeyChecking=yes",
                "-oForwardAgent=no",
                "-oClearAllForwardings=yes",
                "-t",
                alias,
            ]);
        } else {
            ensure!(w.endpoint.is_empty(), "unsupported endpoint");
            args.extend(["--shell=none", "--", "/bin/sh", "-i"]);
        }
    } else {
        args.extend([
            "--shell=none",
            "--",
            exe.to_str().context("invalid executable path")?,
        ]);
        if super::embedded() && !exe.ends_with("rbox-fleet") {
            args.push("fleet");
        }
        args.extend(["watch", &s.name]);
    }
    api("", &args)
}

pub(super) fn watch(path: &Path) -> Result<()> {
    loop {
        let s = load(path)?;
        println!(
            "\x1b[2J\x1b[H{}   {}/{} workers",
            s.name,
            s.workers.len(),
            s.max_workers
        );
        for (key, w) in &s.workers {
            let active = s
                .tasks
                .iter()
                .find(|(_, t)| t.worker == *key && t.result.is_none())
                .map_or("idle", |(id, _)| id.as_str());
            println!("{key}   {}   {active}", w.provider);
        }
        println!("\nTasks");
        for (id, t) in &s.tasks {
            let status = t
                .result
                .as_ref()
                .map_or("pending".into(), |v| format!("exit {}", v["exit"]));
            println!("{id}   {}   {status}", t.worker);
        }
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qualified_names_are_unambiguous() {
        assert_eq!(split_name("demo/build").unwrap(), ("demo", "build"));
        assert_eq!(split_name("build").unwrap(), ("default", "build"));
        for invalid in ["a/b/c", "a/", "/b", "a.b/c", "../bad", "a/..", "A/b"] {
            assert!(split_name(invalid).is_err());
        }
    }

    #[test]
    fn legacy_fleet_remains_readable() {
        let state:State=serde_json::from_value(json!({"name":"demo","max_workers":2,"coordinator":"session:old","host_id":"abc","workers":{},"context":{},"tasks":{}})).unwrap();
        assert!(state.layout.is_none());
        assert!(check(&state).is_err());
    }
}
