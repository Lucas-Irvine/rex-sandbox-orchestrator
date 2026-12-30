//! Guided setup for hosted fleets and local coordinators.
use crate::{azure, cloud, private_vm};
use anyhow::{Context, Result, ensure};
use rbox_fleet::init::{self, Target};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, IsTerminal, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(clap::Args)]
pub struct Options {
    /// Reconfigure the saved fleet instead of opening it.
    #[arg(long, conflicts_with_all=["compute_test","local_coordinator"])]
    configure: bool,
    /// Run a disposable three-sandbox code handoff, then clean up. No model calls.
    #[arg(long,conflicts_with_all=["local_coordinator","coordinator","workers","grant_power","prepare_only","agent","yes","credit_receipt"])]
    compute_test: bool,
    /// Explicitly accept compute charges for the disposable test without credit evidence.
    #[arg(long, requires = "compute_test", conflicts_with = "plan")]
    accept_compute_charges: bool,
    /// Explicitly use a laptop coordinator and a single test worker.
    #[arg(long)]
    local_coordinator: bool,
    /// Registered cloud for the remote coordinator. Defaults to Azure.
    #[arg(long, conflicts_with_all=["local_coordinator","provider"])]
    coordinator_provider: Option<String>,
    /// Writer override for disposable compute tests.
    #[arg(long, conflicts_with = "local_coordinator")]
    writer_provider: Option<String>,
    /// Tester override for disposable compute tests.
    #[arg(long, conflicts_with = "local_coordinator")]
    tester_provider: Option<String>,
    /// Coordinator Rex host label, or Azure workspace for managed power setup.
    #[arg(long)]
    pub(crate) coordinator: Option<String>,
    /// Two dedicated, enrolled Azure worker workspaces.
    #[arg(long,value_delimiter=',',num_args=1..=2)]
    pub(crate) workers: Vec<String>,
    /// Allow this VM identity to read, start and deallocate only the listed worker VMs.
    #[arg(long, requires = "account")]
    pub(crate) grant_power: bool,
    /// Replace daily Azure cutoffs with a coordinator timer after checking VM permissions.
    #[arg(long, requires = "grant_power")]
    pub(crate) idle_shutdown: bool,
    /// Configure the hosted fleet without starting Claude.
    #[arg(long)]
    pub(crate) prepare_only: bool,
    /// Minutes during which the coordinator may start the dedicated VMs.
    #[arg(long,default_value_t=60,value_parser=clap::value_parser!(u32).range(1..=1440))]
    pub(crate) minutes: u32,
    /// Lowercase Rex session name.
    #[arg(long)]
    project: Option<String>,
    /// Cloud for the coordinator, or the tester with --local-coordinator.
    #[arg(long)]
    provider: Option<String>,
    /// Dedicated rbox workspace. Defaults to PROJECT-test.
    #[arg(long)]
    workspace: Option<String>,
    #[arg(long)]
    pub(crate) account: Option<String>,
    #[arg(long)]
    profile: Option<String>,
    #[arg(long)]
    region: Option<String>,
    #[arg(long)]
    zone: Option<String>,
    #[arg(long)]
    credit_receipt: Option<String>,
    /// Preview setup without logging in, creating a session or spending.
    #[arg(long)]
    pub(crate) plan: bool,
    /// Approve the displayed setup in the specified account. Power grants require --grant-power.
    #[arg(long, requires = "account", conflicts_with = "plan")]
    pub(crate) yes: bool,
    /// Use Claude Code's configured sign-in or the local Bedrock launcher.
    #[arg(long,value_parser=["bedrock","claude"])]
    agent: Option<String>,
}
pub(crate) fn ask(label: &str, default: &str) -> Result<String> {
    ensure!(
        io::stdin().is_terminal(),
        "interactive terminal required for {label}"
    );
    eprint!("{label} [{default}] ");
    io::stderr().flush()?;
    let mut line = String::new();
    ensure!(io::stdin().read_line(&mut line)? > 0, "setup cancelled");
    Ok(if line.trim().is_empty() {
        default
    } else {
        line.trim()
    }
    .to_string())
}
pub(crate) fn cli(args: &[&str]) -> Result<Value> {
    let o = Command::new(std::env::current_exe()?)
        .args(args)
        .stderr(std::process::Stdio::inherit())
        .stdin(std::process::Stdio::inherit())
        .output()?;
    ensure!(o.status.success(), "rbox {} stopped", args[0]);
    serde_json::from_str(
        std::str::from_utf8(&o.stdout)?
            .lines()
            .last()
            .context("empty rbox response")?,
    )
    .context("unexpected rbox response")
}
fn launcher(agent: Option<&str>) -> Result<PathBuf> {
    let bin = std::env::home_dir().context("HOME")?.join(".local/bin");
    let bedrock = ["claude-bedrock", "claude-rex-bedrock"]
        .into_iter()
        .map(|s| bin.join(s))
        .find(|p| p.is_file());
    let path = match agent {
        Some("bedrock") => bedrock.context("no configured Claude Bedrock launcher")?,
        Some("claude") => cloud::executable("claude")?,
        _ => match bedrock {
            Some(path) => path,
            None => cloud::executable("claude")
                .context("install Claude Code and sign in before starting chat")?,
        },
    };
    ensure!(
        path.metadata()?.permissions().mode() & 0o111 != 0,
        "Claude launcher is not executable"
    );
    Ok(path)
}
const TARGET: &str = "x86_64-unknown-linux-musl";
fn runner(root: &Path) -> Result<()> {
    if init::embedded_runner() {
        return Ok(());
    }
    linux(root, false).map(|_| ())
}
pub(crate) fn linux(root: &Path, fleet: bool) -> Result<PathBuf> {
    let dest = if fleet {
        root.join(format!(
            "coordinator-{}-linux-amd64",
            env!("CARGO_PKG_VERSION")
        ))
    } else {
        init::runner_path(root)
    };
    let override_path = std::env::var_os(if fleet {
        "RBOX_LINUX_COORDINATOR"
    } else {
        "RBOX_LINUX_RUNNER"
    });
    if override_path.is_none() && dest.is_file() {
        return Ok(dest);
    }
    let tmp = tempfile::tempdir_in(root)?;
    let path = tmp.path();
    let input = if let Some(path) = override_path {
        PathBuf::from(path)
    } else {
        eprintln!("Preparing the Linux worker once. This can take a minute.");
        let rustc = Command::new("rustc")
            .args(["--print", "target-libdir", "--target", TARGET])
            .output()?;
        if !rustc.status.success()
            || !Path::new(std::str::from_utf8(&rustc.stdout)?.trim()).is_dir()
        {
            ensure!(
                Command::new("rustup")
                    .args(["target", "add", TARGET])
                    .status()
                    .context("install rustup with the Linux musl target or use ./install.sh")?
                    .success(),
                "Linux Rust target unavailable"
            );
        }
        fs::create_dir_all(path.join("src/bin"))?;
        for (file, body) in [
            ("Cargo.toml", include_str!("../Cargo.toml")),
            ("Cargo.lock", include_str!("../Cargo.lock")),
            ("src/runner.rs", include_str!("runner.rs")),
            ("src/lib.rs", include_str!("lib.rs")),
            ("src/bin/rbox-runner.rs", include_str!("bin/rbox-runner.rs")),
            ("src/main.rs", ""),
            ("src/bin/rbox-fleet.rs", include_str!("bin/rbox-fleet.rs")),
            (
                "examples/azure.toml",
                include_str!("../examples/azure.toml"),
            ),
            ("src/fleet/chat.rs", include_str!("fleet/chat.rs")),
            (
                "src/fleet/coordinator.md",
                include_str!("fleet/coordinator.md"),
            ),
            ("src/fleet/idle.rs", include_str!("fleet/idle.rs")),
            ("src/fleet/init.rs", include_str!("fleet/init.rs")),
            ("src/fleet/layout.rs", include_str!("fleet/layout.rs")),
            ("src/fleet/mod.rs", include_str!("fleet/mod.rs")),
            ("src/fleet/placement.rs", include_str!("fleet/placement.rs")),
            ("src/fleet/power.rs", include_str!("fleet/power.rs")),
            ("src/fleet/project.rs", include_str!("fleet/project.rs")),
            ("src/bin/rex-credentials.rs", ""),
            ("build.rs", include_str!("../build.rs")),
        ] {
            fs::create_dir_all(path.join(file).parent().unwrap())?;
            fs::write(path.join(file), body)?;
        }
        let mut cargo = Command::new("cargo");
        if fleet {
            cargo.env("RBOX_LINUX_RUNNER", linux(root, false)?);
        } else {
            cargo.env_remove("RBOX_LINUX_RUNNER");
        }
        let bin = if fleet { "rbox-fleet" } else { "rbox-runner" };
        ensure!(
            cargo
                .current_dir(path)
                .env("CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER", "rust-lld")
                .args([
                    "build",
                    "--locked",
                    "--quiet",
                    "--release",
                    "--no-default-features",
                    "--features",
                    if fleet { "fleet" } else { "runner" },
                    "--bin",
                    bin,
                    "--target",
                    TARGET,
                    "--target-dir",
                    "out"
                ])
                .status()?
                .success(),
            "could not prepare Linux worker"
        );
        path.join("out").join(TARGET).join("release").join(bin)
    };
    let data = fs::read(input)?;
    ensure!(
        data.starts_with(b"\x7fELF\x02\x01") && data.get(18..20) == Some(&[62, 0][..]),
        "expected Linux x86-64 worker"
    );
    fs::write(path.join("ready"), data)?;
    fs::rename(path.join("ready"), &dest)?;
    Ok(dest)
}
fn choose_host(o: &mut Options, prompt: impl Fn(&str, &str) -> Result<String>) -> Result<()> {
    if o.provider.is_some()
        || o.plan
        || o.yes
        || o.coordinator.is_some()
        || !o.workers.is_empty()
        || o.grant_power
        || o.prepare_only
    {
        return Ok(());
    }
    if !o.local_coordinator {
        let host = match &o.coordinator_provider {
            Some(v) => v.clone(),
            None => prompt("Fleet provider (or local)", "azure")?,
        };
        if host != "local" {
            rbox_fleet::cloud(&host)?;
            o.provider = if o.coordinator_provider.is_none() {
                Some(host)
            } else {
                None
            };
            return Ok(());
        }
        o.local_coordinator = true;
    }
    let worker = prompt("Tester host (local, azure, aws, gcp)", "local")?;
    ensure!(
        matches!(worker.as_str(), "local" | "azure" | "aws" | "gcp"),
        "choose local, azure, aws or gcp for the tester"
    );
    o.provider = Some(worker);
    Ok(())
}

pub(crate) fn coordinator_cmd(alias: &str, args: &[&str]) -> Result<Value> {
    ensure!(
        !args.is_empty()
            && args.iter().all(|a| !a.is_empty()
                && a.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-./".contains(&c))),
        "invalid coordinator argument"
    );
    let command = format!(
        "export PATH=$HOME/.local/bin:$PATH; rbox-fleet {}",
        args.join(" ")
    );
    let data = cloud::invoke(
        Command::new("ssh").args([
            "-T",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oForwardAgent=no",
            "-oClearAllForwardings=yes",
            alias,
            &command,
        ]),
        None,
        180,
    )?;
    Ok(serde_json::from_str(&data)?)
}

fn remote(root: &Path, o: &Options, project: &str, p: &str) -> Result<()> {
    rbox_fleet::cloud(p)?;
    let writer = o.writer_provider.as_deref().unwrap_or(p);
    let tester = o.tester_provider.as_deref().unwrap_or(p);
    rbox_fleet::cloud(writer)?;
    rbox_fleet::cloud(tester)?;
    ensure!(
        !o.local_coordinator
            && !o.grant_power
            && !o.idle_shutdown
            && o.workers.is_empty()
            && o.profile.is_none()
            && o.region.is_none()
            && o.zone.is_none()
            && o.workspace.is_none()
            && o.credit_receipt.is_none()
            && o.agent.as_deref() != Some("claude")
            && o.minutes == 60,
        "registered fleets use existing provider capacity and Bedrock, without Azure power flags"
    );
    if o.plan {
        println!(
            "{}",
            json!({"coordinator":p,"host":o.coordinator,"fleet":format!("{project}/build"),"writer":writer,"tester":tester,"new_vm":false,"grant_power":false,"requires":"registered Rex coordinator and two online workers"})
        );
        return Ok(());
    }
    let host = match &o.coordinator {
        Some(h) => h.clone(),
        None => ask("Registered coordinator Rex host label", "")?,
    };
    let (alias, id) = rbox_fleet::remote_coordinator(&host)?;
    let inventory = coordinator_cmd(&alias, &["inventory"])
        .context("install rbox-fleet and register the coordinator and workers first")?;
    let scope = &inventory["coordinator"][1];
    ensure!(
        inventory["coordinator"][0] == id
            && scope["provider"] == p
            && o.account.as_ref().is_none_or(|a| scope["account"] == *a),
        "wrong coordinator host, cloud or account"
    );
    eprintln!("Project {project} on {host} ({p})   writer {writer}   tester {tester}");
    eprintln!(
        "Uses existing registered capacity. Check cloud and Bedrock charges before continuing."
    );
    ensure!(
        o.yes || ask("Set up remote fleet? Type yes", "no")? == "yes",
        "cancelled"
    );
    let mut args = vec![
        "launch",
        "--project",
        project,
        "--expect-coordinator",
        &id,
        "--provider",
        p,
        "--writer",
        writer,
        "--tester",
        tester,
    ];
    if o.prepare_only {
        args.push("--prepare-only");
    }
    let result=coordinator_cmd(&alias,&args).context("check rbox-fleet version, registered capacity, worker identities and project on coordinator")?;
    ensure!(
        result["coordinator"] == p
            && result["fleet"] == format!("{project}/build")
            && (o.prepare_only || result["chat_block"].is_string()),
        "unexpected remote fleet result"
    );
    crate::provider_fleets::Fleet {
        project: project.into(),
        host: host.clone(),
        host_id: id,
        account: cloud::text(scope, "account")?.into(),
        hosted: false,
        workers: vec![],
    }
    .save(root, p)?;
    if crate::live::connect_desktop(&host).is_err() {
        eprintln!("Select {host} in Rex");
    }
    eprintln!("Rex → {host} → {project} → build");
    println!("{result}");
    Ok(())
}

pub fn run(root: &Path, mut o: Options) -> Result<()> {
    if io::stdin().is_terminal() {
        let mut preferred = String::from("azure");
        if o.provider.is_none()
            && o.coordinator_provider.is_none()
            && !o.plan
            && !o.local_coordinator
            && o.coordinator.is_none()
        {
            let rows = crate::provider_fleets::rows(root)?;
            if let Some(row) = rows
                .iter()
                .find(|v| v["action"] == "open")
                .or_else(|| rows.first())
            {
                preferred = cloud::text(row, "provider")?.to_string();
            }
            crate::provider_fleets::list(root, false)?;
            eprintln!("Azure can deploy new VMs. Other clouds require linked Rex hosts.");
        }
        choose_host(&mut o, |label, default| {
            ask(
                label,
                if default == "azure" {
                    &preferred
                } else {
                    default
                },
            )
        })?;
    }
    let provider = o
        .coordinator_provider
        .clone()
        .or_else(|| o.provider.clone())
        .unwrap_or_else(|| "azure".into());
    let p = provider.as_str();
    if p != "local" {
        rbox_fleet::cloud(p)?;
    }
    let persistent = !o.local_coordinator && p != "local" && !o.compute_test;
    let mut _guard = None;
    if persistent {
        ensure!(
            o.agent.as_deref() != Some("claude")
                && o.profile.is_none()
                && o.region.is_none()
                && o.zone.is_none()
                && o.workspace.is_none()
                && o.credit_receipt.is_none(),
            "these options require a local coordinator"
        );
        ensure!(
            o.writer_provider.as_deref().is_none_or(|v| v == p)
                && o.tester_provider.as_deref().is_none_or(|v| v == p),
            "a fleet uses one provider. Cross-cloud diagnostics require --compute-test"
        );
        o.writer_provider = None;
        o.tester_provider = None;
        if !o.plan {
            let dir = root.join("provider-fleets");
            fs::create_dir_all(&dir)?;
            let lock = fs::File::options()
                .append(true)
                .create(true)
                .open(dir.join(format!("{p}.lock")))?;
            lock.try_lock()
                .context("another fleet operation is running for this provider")?;
            _guard = Some(lock);
        }
        if let Some(f) = crate::provider_fleets::load(root, p)? {
            let label = if f.hosted {
                f.host.strip_prefix("rbox-").context("invalid workspace")?
            } else {
                &f.host
            };
            ensure!(
                o.project.as_ref().is_none_or(|n| n == &f.project)
                    && o.account.as_ref().is_none_or(|a| a == &f.account)
                    && o.coordinator.as_deref().is_none_or(|v| v == label)
                    && (o.workers.is_empty() || f.workers.is_empty() || o.workers == f.workers),
                "{p} already has {}/build on {}. Run rbox init --provider {p} to open it",
                f.project,
                f.host
            );
            if f.hosted && !o.plan {
                azure::hosted::ensure_awake(root, &f)?;
            }
            if !o.configure
                && !o.grant_power
                && !o.prepare_only
                && o.minutes == 60
                && o.coordinator.is_none()
                && o.workers.is_empty()
            {
                return f.open(p, o.plan);
            }
            if !o.plan {
                let (_, id) = rbox_fleet::remote_coordinator(&f.host)?;
                ensure!(id == f.host_id, "saved coordinator changed");
            }
            o.coordinator = Some(label.into());
            o.coordinator_provider = (!f.hosted).then(|| p.to_string());
            o.account = Some(f.account);
            if o.workers.is_empty() {
                o.workers = f.workers;
            }
            o.project = Some(f.project);
        }
        if o.project.is_none() {
            o.project = Some(format!("fleet-{p}"));
        }
    }
    let registered = o.coordinator_provider.is_some()
        || (!o.local_coordinator && !matches!(p, "azure" | "local"));
    let project = match o.project.clone() {
        Some(n) => n,
        None if o.plan || o.compute_test => "demo".into(),
        None => ask("Project name", "demo")?,
    };
    ensure!(
        azure::valid(&project) && project != "default",
        "use a short lowercase project name, letters, digits and hyphens only"
    );
    let roles = [
        p,
        o.writer_provider.as_deref().unwrap_or(p),
        o.tester_provider.as_deref().unwrap_or(p),
    ];
    let fresh = !o.local_coordinator
        && o.coordinator_provider.is_none()
        && o.coordinator.is_none()
        && o.workers.is_empty();
    if o.compute_test {
        ensure!(
            !o.yes
                && !o.prepare_only
                && !o.grant_power
                && o.agent.is_none()
                && o.workspace.is_none()
                && o.credit_receipt.is_none()
                && o.profile.is_none()
                && o.region.is_none()
                && o.zone.is_none(),
            "managed trials require separate compute approval and do not launch chat"
        );
        return crate::managed::compute(
            roles,
            o.account.as_deref(),
            o.plan,
            o.accept_compute_charges,
        );
    }
    if registered {
        if fresh && !o.plan {
            eprintln!(
                "No saved fleet on {p}. Link a coordinator and two workers on {p} to continue. A cloud login alone cannot deploy a persistent fleet here yet."
            );
        }
        return remote(root, &o, &project, p);
    }
    ensure!(
        matches!(p, "local" | "azure" | "aws" | "gcp"),
        "use a remote coordinator for managed capacity"
    );
    if p == "azure" && !o.local_coordinator {
        ensure!(
            o.workspace.is_none()
                && o.credit_receipt.is_none()
                && o.region.is_none()
                && o.zone.is_none()
                && o.profile.is_none()
                && o.agent.as_deref() != Some("claude"),
            "hosted Azure uses --coordinator, --workers and Bedrock"
        );
        return azure::hosted::setup(root, &project, o);
    }
    ensure!(
        o.coordinator.is_none() && o.workers.is_empty() && !o.grant_power && !o.prepare_only,
        "hosted options require Azure"
    );
    ensure!(
        p == "local" || o.local_coordinator,
        "hosted coordination currently requires Azure. Pass --local-coordinator for a local chat with a cloud tester"
    );
    let local = p == "local";
    let workspace = o.workspace.unwrap_or_else(|| format!("{project}-test"));
    ensure!(
        local || azure::valid(&workspace),
        "choose a shorter --workspace name"
    );
    ensure!(o.profile.is_none() || p == "aws", "--profile requires AWS");
    ensure!(o.zone.is_none() || p == "gcp", "--zone requires GCP");
    ensure!(
        !local || (o.account.is_none() && !o.yes),
        "local mode does not use a cloud account"
    );
    ensure!(
        matches!(p, "aws" | "gcp") || (o.credit_receipt.is_none() && o.region.is_none()),
        "receipt and region apply only to AWS and GCP"
    );
    let binding = root.join(format!("{workspace}.json"));
    let exists = !local && binding.try_exists()?;
    if o.plan {
        println!(
            "{}",
            json!({"fleet":format!("{project}/build"),"coordinator":"local","tester":p,"workspace":(!local).then_some(&workspace),"new_vm":!local&&!exists,"needs_receipt":!exists&&matches!(p,"aws"|"gcp")})
        );
        return Ok(());
    }
    let chat = launcher(o.agent.as_deref())?;
    cloud::executable("git")?;
    if local {
        cloud::executable("python3")?;
    }
    let existing = init::preflight(root, &project)?;
    eprintln!("Coordinator on this computer using {}", chat.display());
    let target = if local {
        None
    } else {
        ensure!(!existing || exists, "existing project cannot be retargeted");
        let mut login = vec!["login", p];
        if let Some(account) = &o.account {
            login.extend(["--account", account]);
        }
        if let Some(profile) = &o.profile {
            login.extend(["--profile", profile]);
        }
        let info = cli(&login)?;
        let account = cloud::text(&info, "account")?;
        ensure!(
            o.account.as_deref().is_none_or(|s| s == account),
            "account mismatch"
        );
        let region = o.region.as_deref().unwrap_or(match p {
            "azure" => "westus2",
            "aws" => "us-east-1",
            _ => "us-central1",
        });
        let default_zone = format!("{region}-a");
        let zone = o.zone.as_deref().unwrap_or(&default_zone);
        if !exists {
            let mut create = vec!["create", &workspace, "--provider", p, "--headless"];
            let receipt;
            if p != "azure" {
                create.extend(["--account", account, "--region", region]);
                if p == "gcp" {
                    create.extend(["--zone", zone]);
                }
                let mut plan = create.clone();
                plan.push("--plan");
                let check = cli(&plan)?;
                eprintln!("{}", serde_json::to_string_pretty(&check)?);
                ensure!(
                    check["missing"].as_array().is_some_and(Vec::is_empty),
                    "resolve missing cloud prerequisites"
                );
                receipt = match o.credit_receipt {
                    Some(file) => file,
                    None => ask("Verified credit receipt file", "")?,
                };
                ensure!(
                    Path::new(&receipt).is_file(),
                    "a verified credit receipt is required"
                );
                create.extend(["--credit-receipt", &receipt]);
            } else {
                ensure!(cfg!(target_os = "macos"), "new Azure hosts require macOS");
                ensure!(
                    azure::balances(account)?["startup_margin_passed"] == true,
                    "Azure credit check failed"
                );
            }
            eprintln!(
                "Create one billable {p} VM named {workspace} in {account} ({region}). Storage and networking can incur additional charges."
            );
            ensure!(
                o.yes || ask("Create VM? Type yes", "no")? == "yes",
                "cancelled before provisioning"
            );
            runner(root)?;
            cli(&create)?;
        }
        let ws: crate::Workspace = serde_json::from_reader(fs::File::open(&binding)?)?;
        let b = ws.binding;
        ensure!(
            private_vm::provider(&b) == p && b.label == format!("rbox-{workspace}"),
            "workspace belongs to another provider"
        );
        if p == "azure" {
            ensure!(
                b.resource_id.split('/').nth(2) == Some(account),
                "subscription mismatch"
            );
        } else {
            ensure!(
                b.resource_id.split(':').nth(1) == Some(account),
                "account mismatch"
            );
        }
        let opened = cli(&["open", &workspace])?;
        runner(root)?;
        let actual = if p == "azure" {
            cloud::run(
                "az",
                &[
                    "vm",
                    "show",
                    "--ids",
                    &b.resource_id,
                    "--query",
                    "location",
                    "-o",
                    "tsv",
                ],
            )?
        } else {
            b.resource_id.split(':').nth(2).context("region")?.into()
        };
        ensure!(
            o.region.as_ref().is_none_or(|r| *r == actual),
            "region mismatch"
        );
        Some(Target {
            host: b.label,
            provider: p.into(),
            account: account.into(),
            region: actual,
            host_id: b.host_id,
            endpoint: b.endpoint,
            session: cloud::text(&opened, "session_id")?.into(),
        })
    };
    let result = init::initialize(root, &project, chat, target)?;
    eprintln!(
        "Rex → {project} → build → Coordinator. Test execution uses {p}. Model charges depend on your Claude sign-in."
    );
    if result["created"] == false {
        eprintln!(
            "Reused existing window. To restart a stopped chat, run rbox fleet chat {project}/build."
        );
    }
    if !io::stdout().is_terminal() {
        println!("{result}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[derive(clap::Parser)]
    struct Wizard {
        #[command(flatten)]
        options: super::Options,
    }

    #[test]
    fn guided_hosts_respect_explicit_choices() {
        use clap::Parser;
        for provider in ["local", "azure", "aws", "gcp"] {
            let mut o = Wizard::parse_from(["init"]).options;
            super::choose_host(&mut o, |_, default| {
                Ok(if default == "azure" {
                    "local"
                } else {
                    provider
                }
                .into())
            })
            .unwrap();
            assert!(o.local_coordinator);
            assert_eq!(o.provider.as_deref(), Some(provider));
        }
        for cloud in rbox_fleet::CLOUDS {
            let mut o = Wizard::parse_from(["init"]).options;
            let calls = std::cell::Cell::new(0);
            super::choose_host(&mut o, |_, _| {
                calls.set(calls.get() + 1);
                Ok(cloud.to_string())
            })
            .unwrap();
            assert_eq!(calls.get(), 1);
            assert_eq!(o.provider.as_deref(), Some(*cloud));
            assert!(o.writer_provider.is_none() && o.tester_provider.is_none());
        }
        let mut hosted = Wizard::parse_from(["init"]).options;
        super::choose_host(&mut hosted, |_, default| Ok(default.into())).unwrap();
        assert!(!hosted.local_coordinator);
        for flag in ["--plan", "--provider=local", "--coordinator=control"] {
            let mut o = Wizard::parse_from(["init", flag]).options;
            super::choose_host(&mut o, |_, _| panic!("unexpected prompt")).unwrap();
        }
    }

    #[test]
    #[ignore = "requires Rust with the Linux musl target"]
    fn build_worker() {
        let tmp = tempfile::tempdir().unwrap();
        super::runner(tmp.path()).unwrap();
        assert!(super::linux(tmp.path(), true).unwrap().is_file());
        assert!(super::init::embedded_runner() || super::init::runner_path(tmp.path()).is_file());
    }
}
