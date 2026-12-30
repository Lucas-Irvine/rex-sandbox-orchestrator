//! A fleet lives on its coordinator. No provider credentials or cloud SDK required.
pub use crate::runner::run as run_payload;
const PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/runner"));
mod chat;
mod idle;
pub mod init;
mod layout;
mod placement;
pub mod power;
mod project;
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
pub use placement::{Allocate, CLOUDS, cloud};
use placement::{Filter, Policy};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Parser)]
pub struct Fleet {
    #[command(subcommand)]
    action: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Bind a writer and tester from registered inventory, without cloud power grants.
    Launch {
        #[arg(long)]
        project: String,
        #[arg(long)]
        provider: String,
        #[arg(long)]
        expect_coordinator: String,
        #[arg(long)]
        writer: String,
        #[arg(long)]
        tester: String,
        #[arg(long)]
        prepare_only: bool,
    },
    /// Check the dedicated Linux coordinator's idle policy. Only the timer should apply it.
    Idle {
        #[arg(long)]
        apply: bool,
        #[arg(long, conflicts_with = "apply")]
        verify: bool,
    },
    #[command(hide = true)]
    Hosted {
        #[arg(long)]
        launch: bool,
    },
    /// Run two reviewed Python files on the tester in an isolated task directory.
    #[command(alias = "check_python")]
    CheckPython {
        name: String,
        id: String,
        commit: String,
        module: String,
        tests: String,
    },
    /// Start the interactive Bedrock coordinator with scoped fleet tools.
    Chat {
        name: String,
    },
    #[command(hide = true)]
    ServeTools {
        name: String,
    },
    /// Stage coordinator-authored source for review in a new worktree.
    Propose {
        name: String,
        id: String,
        file: String,
        body: String,
    },
    /// Produce one candidate file in an isolated project Git worktree.
    Delegate {
        name: String,
        #[arg(long)]
        worker: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        file: String,
        brief: String,
    },
    /// Show a proposed commit. Fast-forward only an explicitly reviewed hash.
    Review {
        name: String,
        id: String,
        #[arg(long)]
        apply: Option<String>,
    },
    /// Read project-wide notes or append a decision.
    Memory {
        name: String,
        #[arg(long)]
        append: Option<String>,
    },
    /// Change the number of running dedicated Azure VMs through an operator lease.
    Scale {
        name: String,
        #[arg(long)]
        workers: usize,
        #[arg(long, default_value = "azure")]
        provider: String,
    },

    /// Create a project/fleet window with its coordinator in the first block.
    Create {
        name: String,
        #[command(flatten)]
        options: placement::Options,
        /// Git checkout on the coordinator.
        #[arg(long)]
        repo: Option<PathBuf>,
        #[arg(last = true)]
        command: Vec<String>,
    },
    List,
    /// Pin operator-declared placement to an existing, verified Rex server.
    Register(placement::Register),
    /// List registered capacity on this coordinator.
    Inventory,
    /// Apply an explicit TOML policy to an idle fleet.
    Configure {
        name: String,
        #[arg(long)]
        config: PathBuf,
    },
    /// Allocate a registered worker in one cloud.
    Allocate(Allocate),
    /// Show a monitor or an interactive worker shell next to the coordinator.
    Pane {
        name: String,
        #[arg(long)]
        worker: Option<String>,
    },
    /// Follow the local task ledger in this terminal.
    Watch {
        name: String,
    },
    Status {
        name: String,
    },
    /// Attach a registered SSH Rex host. Use local only for trusted testing.
    Worker {
        name: String,
        worker: String,
        #[arg(long)]
        host: String,
        /// Existing worker-side Rex session ID when the remote has several.
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        provider: String,
    },
    /// Detach an idle worker without deleting the host.
    Detach {
        name: String,
        worker: String,
    },
    /// Publish a UTF-8 file to the next task snapshot.
    Put {
        name: String,
        key: String,
        file: PathBuf,
    },
    /// Export the latest context or one task's returned files to a new directory.
    Files {
        name: String,
        directory: PathBuf,
        #[arg(long)]
        task: Option<String>,
    },
    /// Run once on an idle worker. Repeat the same ID to read its stored state.
    Run {
        name: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        worker: Option<String>,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        region: Option<String>,
        /// Use the configured agent for one prompt in place of a raw command.
        #[arg(long, conflicts_with = "command")]
        prompt: Option<String>,
        #[arg(long,default_value="900",value_parser=clap::value_parser!(u32).range(1..=86400))]
        timeout: u32,
        #[arg(last=true,required_unless_present="prompt",num_args=1..)]
        command: Vec<String>,
    },
    /// Fetch the result, including after an interrupted connection.
    Result {
        name: String,
        id: String,
    },
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct Worker {
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    region: Option<String>,
    host: String,
    provider: String,
    endpoint: String,
    host_id: String,
    session: String,
}
#[derive(Serialize, Deserialize)]
struct State {
    #[serde(default)]
    registered_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chat_launcher: Option<PathBuf>,
    #[serde(default)]
    policy: Policy,
    #[serde(default)]
    requested: placement::Counts,
    name: String,
    max_workers: u16,
    coordinator: String,
    #[serde(default)]
    layout: Option<layout::Layout>,
    host_id: String,
    workers: BTreeMap<String, Worker>,
    context: BTreeMap<String, String>,
    tasks: BTreeMap<String, Task>,
}
#[derive(Serialize, Deserialize)]
struct Task {
    worker: String,
    request: Value,
    remote: String,
    result: Option<Value>,
}
fn filename(s: &str) -> bool {
    valid(&s.replace('.', "_")) && !s.starts_with('.') && !s.ends_with('.')
}
fn valid(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
}
fn dir(p: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(p)?;
    let m = p.symlink_metadata()?;
    ensure!(
        m.is_dir() && m.permissions().mode() & 0o077 == 0,
        "private directory required"
    );
    Ok(())
}
fn save(p: &Path, s: &impl Serialize) -> Result<()> {
    let mut f = tempfile::NamedTempFile::new_in(p.parent().unwrap())?;
    serde_json::to_writer(&mut f, s)?;
    f.as_file().sync_all()?;
    f.persist(p)?;
    Ok(())
}
fn rex(endpoint: &str, args: &[&str]) -> Result<Vec<u8>> {
    let bundled =
        Path::new("/Applications/Rex.app/Contents/Helpers/Rex Server.rex/Contents/MacOS/rex");
    let invoke = |bin: &Path| {
        let mut c = Command::new(bin);
        c.env_remove("REX_SERVER")
            .env_remove("REX_BLOCK")
            .args(["--timeout", "40s"]);
        if !endpoint.is_empty() {
            c.args(["-S", endpoint]);
        } else if let Ok(socket) = std::env::var("RBOX_REX_SOCKET") {
            if !socket.starts_with("unix:///") {
                return Err(std::io::Error::other("expected a local Unix socket"));
            }
            c.args(["-S", &socket]);
        }
        c.args(args).output()
    };
    let out = invoke(Path::new("rex"))
        .or_else(|e| {
            if cfg!(target_os = "macos") && e.kind() == std::io::ErrorKind::NotFound {
                invoke(bundled)
            } else {
                Err(e)
            }
        })
        .context("put rex on PATH")?;
    ensure!(
        out.status.success(),
        "rex {} failed ({})",
        args[0],
        out.status
    );
    Ok(out.stdout)
}
fn api(ep: &str, args: &[&str]) -> Result<Value> {
    Ok(serde_json::from_slice(&rex(ep, args)?)?)
}
fn identity(ep: &str) -> Result<String> {
    Ok(api(ep, &["api", "call", "server.status"])?["host_id"]
        .as_str()
        .filter(|x| !x.is_empty())
        .context("missing Rex identity")?
        .into())
}
fn resolve(host: &str) -> Result<(String, String)> {
    if host == "local" {
        return Ok((String::new(), identity("")?));
    }
    let list = api("", &["hosts", "--json"])?;
    let rows: Vec<_> = list["hosts"]
        .as_array()
        .context("missing hosts")?
        .iter()
        .filter(|r| {
            r["host"]["label"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(host))
        })
        .collect();
    ensure!(
        rows.len() == 1 && rows[0]["held"] == false,
        "need one registered host"
    );
    let h = &rows[0]["host"];
    let endpoints = h["endpoints"].as_array().context("missing endpoints")?;
    ensure!(endpoints.len() == 1, "need one endpoint");
    let ep = endpoints[0].as_str().context("missing SSH alias")?;
    ensure!(
        ep.strip_prefix("ssh://").is_some_and(valid),
        "require SSH alias"
    );
    let id = identity(ep)?;
    ensure!(h["host_id"] == id, "Rex identity changed");
    Ok((ep.into(), id))
}
fn embedded() -> bool {
    std::env::args_os().nth(1).is_some_and(|a| a == "fleet")
        && !std::env::current_exe().is_ok_and(|exe| exe.ends_with("rbox-fleet"))
}
fn backend_session(ep: &str, requested: Option<&str>) -> Result<String> {
    let response = api(ep, &["ls", "--json"])?;
    let mut ids = response["sessions"]
        .as_array()
        .context("missing sessions")?
        .iter()
        .filter_map(|s| s["session_id"].as_str())
        .filter(|id| id.starts_with("session:") && requested.is_none_or(|wanted| wanted == *id));
    let id = ids.next().context("no matching worker-side Rex session")?;
    ensure!(
        ids.next().is_none(),
        "choose a dedicated existing worker session with --session ID"
    );
    Ok(id.into())
}
fn lock(root: &Path) -> Result<File> {
    let f = File::options()
        .create(true)
        .append(true)
        .open(root.join(".lock"))?;
    f.lock()?;
    Ok(f)
}
fn load(p: &Path) -> Result<State> {
    Ok(serde_json::from_reader(
        File::open(p).context("unknown fleet")?,
    )?)
}
fn show(v: Value) -> Result<()> {
    println!("{v}");
    Ok(())
}
fn states(root: &Path) -> Result<Vec<State>> {
    let mut rows = vec![];
    for e in fs::read_dir(root)? {
        let p = e?.path();
        if p.extension().is_some_and(|s| s == "json") {
            rows.push(load(&p)?)
        }
    }
    Ok(rows)
}
fn busy(s: &State, w: &str) -> bool {
    s.tasks
        .values()
        .any(|t| t.worker == w && t.result.is_none())
}
pub fn create_worker(request: Allocate) -> Result<()> {
    execute(Fleet {
        action: Action::Allocate(request),
    })
}
pub fn execute(cli: Fleet) -> Result<()> {
    use Action::*;
    let root = PathBuf::from(std::env::var_os("HOME").context("HOME required")?)
        .join(".local/share/rbox/fleets");
    dir(&root)?;
    let guard = lock(&root)?;
    let _activity = if matches!(
        cli.action,
        Chat { .. }
            | Run { .. }
            | Delegate { .. }
            | Scale { .. }
            | CheckPython { .. }
            | Launch { .. }
            | Hosted { .. }
    ) {
        Some(idle::hold(&root)?)
    } else {
        None
    };
    if let Register(r) = cli.action {
        return placement::register(&root, r);
    }
    let name = match &cli.action {
        Launch {
            project,
            provider,
            expect_coordinator,
            writer,
            tester,
            prepare_only,
        } => {
            return power::registered(
                &root,
                project,
                provider,
                expect_coordinator,
                [writer, tester],
                !*prepare_only,
            );
        }
        Idle { apply, verify } => return idle::check(&root, *apply, *verify),
        Hosted { launch } => {
            return power::host(
                &root,
                serde_json::from_reader(std::io::stdin().lock())?,
                *launch,
            );
        }
        Register(_) => unreachable!(),
        Inventory => {
            let inv = placement::Inventory::load(&root)?;
            let used = placement::occupied(&root)?;
            return show(
                json!({"coordinator":inv.coordinator,"hosts":inv.hosts.values().map(|w|json!({"worker":w,"assigned":used.contains(&w.host_id)})).collect::<Vec<_>>()}),
            );
        }
        Allocate(r) => r
            .fleet
            .clone()
            .or_else(|| std::env::var("RBOX_FLEET").ok())
            .context("pass --fleet or run from a coordinator block")?,
        Configure { name, .. } => name.clone(),
        List => {
            return show(json!(
                states(&root)?.iter().map(|s| &s.name).collect::<Vec<_>>()
            ));
        }
        Propose { name, .. }
        | CheckPython { name, .. }
        | Chat { name }
        | ServeTools { name }
        | Delegate { name, .. }
        | Review { name, .. }
        | Memory { name, .. }
        | Scale { name, .. }
        | Pane { name, .. }
        | Watch { name }
        | Create { name, .. }
        | Status { name }
        | Worker { name, .. }
        | Detach { name, .. }
        | Files { name, .. }
        | Put { name, .. }
        | Run { name, .. }
        | Result { name, .. } => name.clone(),
    };
    let (project, fleet) = layout::split_name(&name)?;
    let path = root.join(if project == "default" {
        format!("{fleet}.json")
    } else {
        format!("{project}.{fleet}.json")
    });
    let name = if project == "default" {
        fleet.to_owned()
    } else {
        name
    };
    if let Create {
        options,
        repo,
        command,
        ..
    } = cli.action
    {
        let (policy, requested, max_workers) = options.parse()?;
        if path.try_exists()? {
            let s = load(&path)?;
            ensure!(
                s.policy == policy && s.requested == requested,
                "existing fleet has another placement. Inspect status or use configure"
            );
            ensure!(
                max_workers == s.max_workers,
                "existing worker limit differs"
            );
            for (provider, n) in &requested {
                let f = policy.requested(provider, None, None)?;
                ensure!(
                    s.workers.values().filter(|w| f.matches(w)).count() >= usize::from(*n),
                    "fleet is below requested capacity. Allocate replacement workers"
                );
            }
            placement::Inventory::load(&root)?.check_coordinator(&policy, &s.host_id)?;
            if options.plan {
                return show(
                    json!({"existing":true,"ready":true,"name":name,"workers":s.workers,"policy":policy}),
                );
            }
            ensure!(
                max_workers == s.max_workers && command.is_empty(),
                "existing fleet. Inspect status"
            );
            if s.layout.is_some() {
                for w in s.workers.values().filter(|w| w.host != "local") {
                    placement::verify(w)?;
                }
                let l = layout::check(&s)?;
                if let Some(path) = repo {
                    ensure!(path.canonicalize()? == l.directory, "checkout mismatch");
                }
                rex("", &["block", "rename", &l.block, "Coordinator"])?;
            } else {
                ensure!(repo.is_none(), "legacy fleet");
            }
            return show(json!({"coordinator":s.coordinator,"layout":s.layout,"created":false}));
        }
        let planned = placement::prepare(&root, &options, &policy, &requested);
        if options.plan {
            return show(
                json!({"name":name,"requested":requested,"policy":policy,"max_workers":max_workers,"ready":planned.is_ok(),"workers":planned.as_ref().ok(),"error":planned.as_ref().err().map(ToString::to_string)}),
            );
        }
        let workers = planned?;
        let host_id = identity("")?;
        let layout = layout::create(&root, &name, &host_id, repo.as_deref(), &command)?;
        let s = State {
            registered_only: false,
            chat_launcher: None,
            name,
            max_workers,
            coordinator: layout.block.clone(),
            layout: Some(layout),
            host_id,
            workers,
            policy,
            requested,
            context: BTreeMap::new(),
            tasks: BTreeMap::new(),
        };
        save(&path, &s)?;
        rex("", &["block", "rename", &s.coordinator, "Coordinator"])?;
        return show(
            json!({"coordinator":s.coordinator,"created":true,"layout":s.layout,"workers":s.workers}),
        );
    }
    let mut s = load(&path)?;
    match cli.action {
        Propose { id, file, body, .. } => {
            ensure!(
                s.chat_launcher.is_some(),
                "only available in initialized chat projects"
            );
            return project::propose(&root, &s, &id, &file, &body);
        }
        CheckPython {
            id,
            commit,
            module,
            tests,
            ..
        } => {
            drop(guard);
            return project::check_python(&root, &s, &id, &commit, &module, &tests);
        }
        Chat { name } => {
            drop(guard);
            return chat::start(&s, &name);
        }
        ServeTools { name } => {
            drop(guard);
            return chat::serve(&name, s.chat_launcher.is_some(), s.registered_only);
        }
        Delegate {
            worker,
            id,
            file,
            brief,
            ..
        } => {
            drop(guard);
            return project::delegate(&root, &s, &worker, &id, &file, &brief);
        }
        Review { id, apply, .. } => return project::review(&root, &s, &id, apply.as_deref()),
        Memory { append, .. } => return project::memory(&root, &s, append.as_deref()),
        Scale {
            workers, provider, ..
        } => return project::scale(&root, &s, workers, &provider),
        Configure { config, .. } => return placement::configure(&root, &path, &mut s, &config),
        Allocate(r) => return placement::allocate(&root, &path, &mut s, r),
        Pane { worker, .. } => return show(layout::pane(&s, worker.as_deref())?),
        Watch { .. } => {
            drop(guard);
            return layout::watch(&path);
        }
        Status { .. } => {
            return show(
                json!({"name":name,"policy":s.policy,"requested":s.requested,"layout":s.layout,"coordinator":s.coordinator,"max_workers":s.max_workers,"workers":s.workers,"context":s.context.keys().collect::<Vec<_>>(),"tasks":s.tasks.iter().map(|(k,t)|json!({"id":k,"worker":t.worker,"finished":t.result.is_some()})).collect::<Vec<_>>()}),
            );
        }
        Worker {
            worker,
            host,
            session,
            provider,
            ..
        } => {
            ensure!(
                valid(&worker) && valid(&host) && valid(&provider) && provider != "auto",
                "invalid worker, provider or host"
            );
            let inv = placement::Inventory::load(&root)?;
            let item = inv.hosts.get(&host);
            ensure!(
                host != "local" || provider == "test",
                "local hosts are for test only"
            );
            if host != "local" {
                s.policy.check_provider(&provider)?;
            }
            if host != "local" || s.policy != Policy::default() {
                let w = item.context("register worker placement before policy-based enrollment")?;
                ensure!(
                    s.policy.requested(&provider, None, None)?.matches(w),
                    "host does not match policy"
                );
            }
            if let Some(w) = item {
                ensure!(
                    provider == w.provider && session.as_ref().is_none_or(|v| v == &w.session),
                    "registered placement conflict"
                );
            }
            if let Some(w) = s.workers.get(&worker) {
                ensure!(
                    w.host == host
                        && w.provider == provider
                        && session.as_ref().is_none_or(|id| id == &w.session),
                    "worker already bound"
                );
                return show(json!(w));
            }
            ensure!(
                s.workers.len() < usize::from(s.max_workers),
                "worker limit reached"
            );
            let (endpoint, host_id) = resolve(&host)?;
            ensure!(
                host == "local" || host_id != s.host_id,
                "use explicit local for shared testing"
            );
            for other in states(&root)? {
                ensure!(
                    !other.workers.values().any(|w| w.host_id == host_id),
                    "worker machine already assigned"
                );
            }
            if let Some(w) = item {
                ensure!(
                    w.host_id == host_id && w.endpoint == endpoint,
                    "registered identity changed"
                );
            }
            let session = session.or_else(|| item.map(|w| w.session.clone()));
            let session = if host == "local" {
                ensure!(session.is_none(), "local uses project session");
                layout::check(&s)?.session.clone()
            } else {
                backend_session(&endpoint, session.as_deref())?
            };
            s.workers.insert(
                worker.clone(),
                crate::fleet::Worker {
                    account: item.and_then(|v| v.account.clone()),
                    region: item.and_then(|v| v.region.clone()),
                    host,
                    provider,
                    endpoint,
                    host_id,
                    session,
                },
            );
            save(&path, &s)?;
            return show(json!(s.workers[&worker]));
        }
        Detach { worker, .. } => {
            ensure!(!busy(&s, &worker), "pending task");
            let w = s.workers.remove(&worker).context("unknown worker")?;
            let mut inv = placement::Inventory::load(&root)?;
            if inv.hosts.remove(&w.host).is_some() {
                inv.save(&root)?;
            }
            save(&path, &s)?;
            show(json!({"detached":worker}))
        }
        Files {
            directory, task, ..
        } => {
            let files: BTreeMap<String, String> = match task {
                None => s.context,
                Some(id) => serde_json::from_value(
                    s.tasks
                        .get(&id)
                        .and_then(|t| t.result.as_ref())
                        .context("no completed task")?["artifacts"]
                        .clone(),
                )?,
            };
            ensure!(files.keys().all(|k| filename(k)), "unsafe output name");
            fs::DirBuilder::new().mode(0o700).create(&directory)?;
            for (key, text) in &files {
                use std::io::Write;
                File::create_new(directory.join(key))?.write_all(text.as_bytes())?;
            }
            show(json!({"files":files.keys().collect::<Vec<_>>() }))
        }
        Put { key, file, .. } => {
            ensure!(filename(&key), "invalid context key");
            ensure!(
                file.metadata()?.is_file() && file.metadata()?.len() <= 1048576,
                "expected small regular file"
            );
            s.context.insert(key, fs::read_to_string(file)?);
            ensure!(
                serde_json::to_vec(&s.context)?.len() <= 1048576,
                "context exceeds 1 MiB"
            );
            save(&path, &s)?;
            show(json!({"published":true}))
        }
        Run {
            id,
            worker,
            provider,
            account,
            region,
            prompt,
            timeout,
            mut command,
            ..
        } => {
            ensure!(valid(&id), "invalid task id");
            let inference = prompt
                .as_ref()
                .and(s.policy.agent.inference_provider.as_deref());
            if let Some(prompt) = prompt {
                ensure!(
                    !prompt.trim().is_empty() && prompt.len() <= 16384,
                    "invalid prompt length"
                );
                let program = s.policy.agent.program()?;
                command = match program {
                    "codex" => vec![
                        "codex".into(),
                        "exec".into(),
                        "--skip-git-repo-check".into(),
                        "-c".into(),
                        "model_provider=\"openai\"".into(),
                        "--sandbox".into(),
                        "workspace-write".into(),
                        "--".into(),
                        prompt,
                    ],
                    _ => vec![
                        program.into(),
                        "-p".into(),
                        "--bare".into(),
                        "--tools".into(),
                        String::new(),
                        "--no-session-persistence".into(),
                        "--max-budget-usd".into(),
                        "1".into(),
                        "--".into(),
                        prompt,
                    ],
                };
            }
            let mut request = json!({"command":command,"worker":worker,"provider":provider.as_deref().unwrap_or("auto"),"timeout":timeout});
            if provider.as_deref() == Some("auto") {
                request["explicit_auto"] = json!(true);
            }
            if let Some(v) = inference {
                request["inference"] = json!(v);
            }
            if account.is_some() {
                request["account"] = json!(account);
            }
            if region.is_some() {
                request["region"] = json!(region);
            }
            if let Some(t) = s.tasks.get(&id) {
                ensure!(
                    t.request == request,
                    "task ID already used with different arguments"
                );
                return show(
                    t.result
                        .clone()
                        .unwrap_or_else(|| json!({"id":id,"pending":true,"worker":t.worker})),
                );
            }
            let (key, w) = placement::select(
                &s,
                worker.as_deref(),
                Filter {
                    provider,
                    account,
                    region,
                },
            )?;
            ensure!(identity("")? == s.host_id, "wrong coordinator");
            placement::Inventory::load(&root)?.check_coordinator(&s.policy, &s.host_id)?;
            let w = w.clone();
            placement::verify(&w)?;
            let tmp = tempfile::Builder::new()
                .prefix("rbox-")
                .rand_bytes(24)
                .tempdir_in(&root)?;
            let remote = tmp
                .path()
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .to_string();
            fs::write(
                tmp.path().join("input.json"),
                serde_json::to_vec(
                    &json!({"context":s.context,"placement":{"worker":key,"account":w.account,"provider":w.provider,"region":w.region,"inference_provider":inference},"command":command,"timeout":timeout,"fleet":name,"id":id}),
                )?,
            )?;
            let executable;
            let dispatch = if w.endpoint.is_empty() {
                executable = std::env::current_exe()?;
                vec![
                    executable.to_str().context("executable path")?,
                    "--rbox-task",
                    &remote,
                ]
            } else if !PAYLOAD.is_empty() || s.chat_launcher.is_some() {
                if PAYLOAD.is_empty() {
                    fs::copy(
                        init::runner_path(root.parent().unwrap()),
                        tmp.path().join("runner"),
                    )?;
                } else {
                    fs::write(tmp.path().join("runner"), PAYLOAD)?;
                }
                vec![
                    "/bin/sh",
                    "-c",
                    r#"set -eu; file="$HOME/$1/runner"; chmod 700 "$file"; exec "$file" "$1""#,
                    "rbox",
                    &remote,
                ]
            } else {
                vec![
                    "/bin/sh",
                    "-c",
                    r#"exec "$HOME/.local/bin/rbox-runner" "$1""#,
                    "rbox",
                    &remote,
                ]
            };
            rex(
                &w.endpoint,
                &[
                    "cp",
                    "-s",
                    &w.session,
                    "-r",
                    tmp.path().to_str().unwrap(),
                    ":./",
                ],
            )?;
            s.tasks.insert(
                id.clone(),
                Task {
                    worker: key.clone(),
                    remote: remote.clone(),
                    request,
                    result: None,
                },
            );
            save(&path, &s)?;
            drop(guard);
            let mut args = vec!["run", "-s", &w.session, "--focus=false", "--wait"];
            let label = format!("Task {id}");
            if let Some(l) = &s.layout {
                if w.endpoint.is_empty() {
                    args.extend(["-b", &l.block]);
                }
                args.extend(["--split=below", "--label", &label]);
            }
            args.extend(["--shell=none", "--"]);
            args.extend(dispatch);
            rex(&w.endpoint, &args)
                .context("dispatch uncertain. Use fleet result. Do not rerun")?;
            collect(&root, &path, &id)
        }
        Result { id, .. } => {
            drop(guard);
            collect(&root, &path, &id)
        }
        _ => unreachable!(),
    }?;
    Ok(())
}
fn collect(root: &Path, path: &Path, id: &str) -> Result<()> {
    let guard = lock(root)?;
    let s = load(path)?;
    let t = s.tasks.get(id).context("unknown task")?;
    if let Some(value) = &t.result {
        return show(value.clone());
    }
    let w = &s.workers[&t.worker];
    drop(guard);
    ensure!(
        identity(&w.endpoint)? == w.host_id,
        "worker identity changed"
    );
    let tmp = tempfile::tempdir_in(root)?;
    let file = tmp.path().join("result.json");
    rex(
        &w.endpoint,
        &[
            "cp",
            "-s",
            &w.session,
            &format!(":{}/result.json", t.remote),
            file.to_str().unwrap(),
        ],
    )
    .context("result unavailable. Check worker and retry fleet result")?;
    ensure!(
        file.symlink_metadata()?.is_file() && file.metadata()?.len() <= 4194304,
        "invalid result file"
    );
    let result: Value = serde_json::from_reader(File::open(file)?)?;
    ensure!(
        result["id"] == id && result["fleet"] == s.name && result["exit"].is_i64(),
        "invalid worker response"
    );
    let _guard = lock(root)?;
    let mut current = load(path)?;
    let stored = current
        .tasks
        .get_mut(id)
        .context("missing task")?
        .result
        .get_or_insert(result)
        .clone();
    save(path, &current)?;
    show(stored)
}

pub fn remote_coordinator(host: &str) -> Result<(String, String)> {
    ensure!(
        valid(host) && host != "local",
        "choose a registered remote Rex host"
    );
    let (ep, id) = resolve(host)?;
    ensure!(
        id != identity("")? && placement::component(&id),
        "expected a distinct remote Rex server"
    );
    Ok((
        ep.strip_prefix("ssh://").context("SSH alias")?.to_owned(),
        id,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_are_path_components() {
        for bad in [
            "", ".", "..", "/tmp", "../x", "-o", "a:b", "a b", "x\ny", "a/b",
        ] {
            assert!(!valid(bad));
            assert!(!filename(bad));
        }
        assert!(filename("AGENTS.md"));
        assert!(valid("team-01"));
    }
    #[test]
    fn invalid_limits_fail_before_dispatch() {
        for args in [
            vec!["fleet", "create", "lab", "--max-workers", "0"],
            vec![
                "fleet",
                "run",
                "lab",
                "--id",
                "a",
                "--timeout",
                "0",
                "--",
                "id",
            ],
            vec!["fleet", "run", "lab", "--id", "a"],
        ] {
            assert!(Fleet::try_parse_from(args).is_err())
        }
    }
    fn runner(command: Value) -> Value {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("input.json"),json!({"id":"demo","fleet":"lab","timeout":1,"context":{"brief":"shared"},"command":command}).to_string()).unwrap();
        crate::runner::execute(dir.path(), dir.path()).unwrap();
        serde_json::from_slice(&fs::read(dir.path().join("result.json")).unwrap()).unwrap()
    }
    #[test]
    fn inference_is_independent_of_host() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join(".local/bin");
        fs::create_dir_all(&bin).unwrap();
        let launcher = bin.join("claude-bedrock");
        fs::write(
            &launcher,
            r#"#!/bin/sh
printf "%s %s" "$RBOX_PROVIDER" "$RBOX_INFERENCE_PROVIDER"
"#,
        )
        .unwrap();
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(dir.path().join("input.json"),json!({"id":"demo","fleet":"lab","timeout":5,"context":{},"command":["claude-bedrock"],"placement":{"provider":"gcp","inference_provider":"bedrock"}}).to_string()).unwrap();
        crate::runner::execute(dir.path(), dir.path()).unwrap();
        let result: Value =
            serde_json::from_slice(&fs::read(dir.path().join("result.json")).unwrap()).unwrap();
        assert_eq!(result["log"], "gcp bedrock");
    }
    #[test]
    fn context_and_artifacts() {
        let v = runner(json!([
            "sh",
            "-c",
            r#"cat "$RBOX_CONTEXT/brief" > "$RBOX_OUT/result.txt" && ln -s "$RBOX_CONTEXT/brief" "$RBOX_OUT/link" && echo "$1""#,
            "sh",
            "$(echo literal)"
        ]));
        assert_eq!(v["log"], "$(echo literal)\n");
        assert_eq!(v["artifacts"], json!({"result.txt":"shared"}));
        assert_eq!(v["omitted"], true);
    }
    #[test]
    fn unsupported_artifacts_do_not_block_export() {
        let v = runner(json!([
            "sh",
            "-c",
            r#"cd "$RBOX_OUT" && touch ok.py "bad name" a. _leading .hidden"#
        ]));
        assert_eq!(v["artifacts"], json!({"ok.py":""}));
        assert_eq!(v["omitted"], true);
    }
    #[test]
    fn bounded_failure() {
        assert_eq!(runner(json!(["sleep", "10"]))["exit"], 124);
        assert_eq!(runner(json!(["missing-rbox-binary"]))["exit"], 127);
        assert_eq!(runner(json!(["sh", "-c", "exit 17"]))["exit"], 17);
    }
}
