//! Create a private project and launch chat directly in its first Rex block.
use super::*;

#[derive(Clone, Debug)]
pub struct Target {
    pub host: String,
    pub provider: String,
    pub account: String,
    pub region: String,
    pub host_id: String,
    pub endpoint: String,
    pub session: String,
}
pub fn embedded_runner() -> bool {
    !PAYLOAD.is_empty()
}
pub fn runner_path(root: &Path) -> PathBuf {
    root.join(format!("runner-{}-linux-amd64", env!("CARGO_PKG_VERSION")))
}
pub fn preflight(root: &Path, project: &str) -> Result<bool> {
    ensure!(
        valid(project) && project != "default" && project == project.to_ascii_lowercase(),
        "invalid project"
    );
    let me = identity("")?;
    let root = root.join("fleets");
    dir(&root)?;
    let _guard = lock(&root)?;
    let path = root.join(format!("{project}.build.json"));
    if path.exists() {
        let state = load(&path)?;
        ensure!(
            state.chat_launcher.is_some(),
            "existing fleet was not created by init"
        );
        layout::check(&state)?;
        return Ok(true);
    }
    ensure!(
        !root.join("projects").join(project).exists()
            && !states(&root)?
                .iter()
                .any(|s| s.name.starts_with(&format!("{project}/"))),
        "project exists, choose another name"
    );
    ensure!(
        !api("", &["ls", "--json"])?["sessions"]
            .as_array()
            .context("missing sessions")?
            .iter()
            .any(|v| v["label"] == project),
        "Rex session already exists, choose another project"
    );
    placement::Inventory::load(&root)?.check_coordinator(&Policy::default(), &me)?;
    Ok(false)
}
pub fn initialize(
    root: &Path,
    project: &str,
    launcher: PathBuf,
    target: Option<Target>,
) -> Result<Value> {
    let root = root.join("fleets");
    dir(&root)?;
    let _guard = lock(&root)?;
    let name = format!("{project}/build");
    layout::split_name(&name)?;
    let path = root.join(format!("{project}.build.json"));
    let provider = target.as_ref().map_or("test", |t| t.provider.as_str());
    if path.exists() {
        let s = load(&path)?;
        ensure!(
            s.chat_launcher.as_ref() == Some(&launcher)
                && s.workers
                    .get("tester")
                    .is_some_and(|w| w.provider == provider
                        && target
                            .as_ref()
                            .is_none_or(|t| w.host_id == t.host_id && w.session == t.session)),
            "existing fleet differs, choose another name"
        );
        let l = layout::check(&s)?;
        return Ok(json!({"fleet":name,"created":false,"layout":l}));
    }
    let host_id = identity("")?;
    let mut s = State {
        registered_only: false,
        name: name.clone(),
        chat_launcher: Some(launcher),
        policy: Policy::default(),
        requested: Default::default(),
        max_workers: 1,
        coordinator: String::new(),
        layout: None,
        host_id: host_id.clone(),
        workers: Default::default(),
        context: Default::default(),
        tasks: Default::default(),
    };
    placement::Inventory::load(&root)?.check_coordinator(&s.policy, &host_id)?;
    if let Some(t) = target {
        cloud(&t.provider)?;
        ensure!(
            t.host_id != host_id && !placement::occupied(&root)?.contains(&t.host_id),
            "machine already in use"
        );
        let w = Worker {
            host: t.host,
            provider: t.provider,
            account: Some(t.account),
            region: Some(t.region),
            host_id: t.host_id,
            endpoint: t.endpoint,
            session: t.session,
        };
        placement::verify(&w)?;
        s.workers.insert("tester".into(), w);
    }
    let base = root.join("projects").join(project);
    ensure!(
        !base.try_exists()?,
        "project directory exists, choose a new project"
    );
    let projects = root.join("projects");
    dir(&projects)?;
    let staged = tempfile::tempdir_in(&projects)?;
    let repo = staged.path().join("repo");
    dir(&repo)?;
    project::git(&repo, &["init", "-b", "main"])?;
    project::git(
        &repo,
        &["commit", "--allow-empty", "-m", "Initialize project"],
    )?;
    let bin = std::env::current_exe()?
        .to_str()
        .context("invalid CLI path")?
        .to_string();
    let l = layout::create(
        &root,
        &name,
        &host_id,
        None,
        &[bin, "fleet".into(), "chat".into(), name.clone()],
    )?;
    fs::rename(&repo, base.join("repo"))?;
    if s.workers.is_empty() {
        s.workers.insert(
            "tester".into(),
            Worker {
                host: "local".into(),
                provider: "test".into(),
                account: None,
                region: None,
                endpoint: String::new(),
                host_id,
                session: l.session.clone(),
            },
        );
    }
    s.coordinator = l.block.clone();
    s.layout = Some(l.clone());
    save(&path, &s)?;
    rex("", &["block", "rename", &l.block, "Coordinator"])?;
    Ok(json!({"fleet":name,"created":true,"layout":l}))
}
