mod accounts;
mod azure;
mod billing;
mod cloud;
mod init;
mod live;
mod managed;
mod palette;
mod private_vm;
mod provider_fleets;
mod status;
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
};

#[derive(Parser)]
#[command(name = "rbox", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Install the Rex palette or open the fleet manager.
    #[command(subcommand)]
    Rex(palette::Action),
    /// Show connected accounts, credit balances and expiry dates.
    Status(status::Options),
    /// Show the fleet for each saved cloud provider without contacting it.
    Fleets {
        #[arg(long)]
        json: bool,
    },
    /// Open or deploy the fleet for one provider.
    Init(init::Options),
    /// Show provider billing links and credit checks. Opens no browser unless requested.
    Billing(billing::Options),
    /// Coordinate a team of pre-enrolled Rex machines.
    Fleet(rbox_fleet::Fleet),
    /// Verify or connect one cloud through its native CLI.
    Login(accounts::Login),
    /// Show capabilities and saved accounts. Add --check for live identity checks.
    Providers {
        #[arg(long)]
        check: bool,
    },
    /// Plan or run a disposable managed Rex probe.
    Trial(managed::Trial),
    /// Connect two owned Azure Rex hosts through the worker's authenticated Relay.
    AzureLink {
        coordinator: String,
        worker: String,
        #[arg(long,value_parser=clap::value_parser!(u16).range(1024..))]
        port: u16,
    },
    /// Inspect or explicitly change the Bedrock inference window on Azure.
    BedrockWindow(azure::Window),
    /// Serve time-limited start and deallocate requests for a dedicated Azure pool.
    AzurePool(azure::pool::Pool),
    /// Allocate workers from provider-specific capacity.
    Worker {
        #[command(subcommand)]
        action: WorkerAction,
    },
    /// Provision a VM and register it with Rex. AWS and GCP require a credit receipt.
    Create {
        name: String,
        #[arg(long,default_value="azure",value_parser=["azure","aws","gcp"])]
        provider: String,
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        region: Option<String>,
        #[arg(long)]
        zone: Option<String>,
        /// Check AWS or GCP prerequisites without deploying.
        #[arg(long, conflicts_with = "credit_receipt")]
        plan: bool,
        /// Single-use, private evidence of verified coverage for this launch.
        #[arg(long)]
        credit_receipt: Option<String>,
        #[arg(long,default_value="small",value_parser=["small","medium","large"])]
        size: String,
        /// Leave running. Otherwise auto-shutdown daily around two hours after setup.
        #[arg(long)]
        persistent: bool,
        /// Skip Rex desktop control. Still requires local Azure and Relay setup on macOS.
        #[arg(long)]
        headless: bool,
    },
    /// Delete one managed AWS or GCP trial and its private network.
    Destroy {
        name: String,
        #[arg(long)]
        resource: String,
    },
    /// Bind an existing Azure VM and registered Rex host. Never provisions.
    Adopt {
        name: String,
        #[arg(long)]
        host: String,
        #[arg(long)]
        resource_id: String,
    },
    /// Show local bindings without contacting any provider.
    List,
    /// Verify provider and Rex host identity.
    Doctor { name: String },
    /// Create a named Rex session once, or return its existing ID.
    Open { name: String },
    /// Start a program in a new background Rex window in the opened session.
    Run {
        name: String,
        #[arg(last=true,required=true,num_args=1..)]
        command: Vec<String>,
    },
}
#[derive(Subcommand)]
enum WorkerAction {
    /// Enroll a linked Rex host on a remote coordinator using a saved provider login.
    Register(accounts::Enroll),
    /// Assign an idle registered Rex machine. Never changes provider.
    Create(rbox_fleet::Allocate),
}
#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct Binding {
    label: String,
    resource_id: String,
    vm_id: String,
    endpoint: String,
    host_id: String,
}

#[derive(Serialize, Deserialize)]
struct Workspace {
    binding: Binding,
    session_id: Option<String>,
}

fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn root() -> Result<PathBuf> {
    let dir =
        PathBuf::from(std::env::var_os("HOME").context("HOME required")?).join(".local/share/rbox");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let info = dir.symlink_metadata()?;
    ensure!(
        info.is_dir() && info.permissions().mode() & 0o077 == 0,
        "rbox needs a private state directory (0700)"
    );
    Ok(dir)
}
fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--rbox-task") {
        return rbox_fleet::run_payload(
            &std::env::args()
                .nth(2)
                .ok_or_else(|| anyhow::anyhow!("missing task"))?,
        );
    }

    let cli = Cli::parse();
    let dir = root()?;
    if let Action::Init(o) = cli.command {
        return init::run(&dir, o);
    }
    if let Action::Fleet(fleet) = cli.command {
        return rbox_fleet::execute(fleet);
    }
    if let Action::Login(l) = cli.command {
        return accounts::login(&dir, l);
    }
    if let Action::Worker {
        action: WorkerAction::Create(r),
    } = cli.command
    {
        return rbox_fleet::create_worker(r);
    }
    if let Action::Worker {
        action: WorkerAction::Register(r),
    } = cli.command
    {
        return accounts::enroll(&dir, r);
    }
    let name = match &cli.command {
        Action::Fleet(_) => unreachable!(),
        Action::Init(_) => unreachable!(),
        Action::Login(_) | Action::Worker { .. } => unreachable!(),
        Action::Rex(a) => return palette::run(a),
        Action::Fleets { json } => return provider_fleets::list(&dir, *json),
        Action::Status(o) => return status::run(&dir, o),
        Action::Providers { check } => return accounts::list(&dir, *check),
        Action::AzureLink {
            coordinator,
            worker,
            port,
        } => return azure::link(&dir, coordinator, worker, *port),
        Action::BedrockWindow(w) => return azure::window(&dir, w),
        Action::Billing(o) => return billing::list(&dir, o),
        Action::AzurePool(p) => return azure::pool::serve(&dir, p),
        Action::Trial(t) => return managed::trial(&dir, t),
        Action::Create { name, .. } | Action::Destroy { name, .. } => name.clone(),
        Action::List => {
            let mut rows = vec![];
            for entry in fs::read_dir(dir)? {
                let p = entry?.path();
                if p.extension().is_some_and(|e| e == "json") {
                    let ws: Workspace = serde_json::from_reader(File::open(&p)?)?;
                    rows.push(json!({"name":p.file_stem().and_then(|s|s.to_str()),"provider":private_vm::provider(&ws.binding),"host":ws.binding.label,"session_id":ws.session_id}));
                }
            }
            println!("{}", Value::Array(rows));
            return Ok(());
        }
        Action::Adopt { name, .. }
        | Action::Doctor { name }
        | Action::Open { name }
        | Action::Run { name, .. } => name.clone(),
    };
    ensure!(valid_name(&name), "invalid workspace name");
    let path = dir.join(format!("{name}.json"));
    let lock = File::options()
        .create(true)
        .append(true)
        .open(dir.join(format!("{name}.lock")))?;
    lock.try_lock().context("workspace busy")?;
    let save = |ws: &Workspace| -> Result<()> {
        let tmp = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer(tmp.as_file(), ws)?;
        tmp.as_file().sync_all()?;
        tmp.persist(&path)?;
        Ok(())
    };
    let mut old: Option<Workspace> = if path.try_exists()? {
        Some(serde_json::from_reader(File::open(&path)?)?)
    } else {
        None
    };
    if let Action::Destroy { resource, .. } = &cli.command {
        ensure!(
            old.as_ref()
                .is_none_or(|ws| private_vm::provider(&ws.binding) != "azure"
                    && ws.binding.resource_id.split(':').next_back() == Some(resource)),
            "wrong resource"
        );
        let result = private_vm::invoke("destroy", &name, &[resource])?;
        if old.is_some() {
            fs::remove_file(&path)?;
        }
        println!("{result}");
        return Ok(());
    }
    let mut rollback = private_vm::Rollback {
        name: &name,
        path: &path,
        resource: None,
    };
    if let Action::Create {
        size,
        persistent,
        provider,
        region,
        zone,
        account,
        plan,
        credit_receipt,
        headless,
        ..
    } = &cli.command
    {
        ensure!(old.is_none(), "already bound. Use rbox open instead");
        let binding = if provider == "azure" {
            ensure!(
                !plan && region.is_none() && zone.is_none() && credit_receipt.is_none(),
                "use the Azure login and preflight workflow"
            );
            let (label, id) = azure::create(&dir, &name, size, *persistent, account.as_deref())?;
            live::check(&label, &id, None)?.0
        } else {
            ensure!(
                size == "small" && !persistent,
                "AWS and GCP trials support small and temporary only"
            );
            if provider == "aws"
                && !plan
                && !headless
                && std::io::IsTerminal::is_terminal(&std::io::stdin())
            {
                accounts::refresh_aws(&dir, account.as_deref().context("--account required")?)?;
            }
            let result = private_vm::invoke(
                "create",
                &name,
                &[
                    provider,
                    account.as_deref().context("--account required")?,
                    region.as_deref().context("--region required")?,
                    zone.as_deref().unwrap_or(""),
                    if *plan { "yes" } else { "no" },
                    credit_receipt.as_deref().unwrap_or(""),
                ],
            )?;
            if *plan {
                println!("{result}");
                return Ok(());
            }
            let resource = result["resource"].as_str().context("missing resource")?;
            rollback.resource = Some(resource.into());
            eprintln!("Cleanup: rbox destroy {name} --resource {resource}");
            private_vm::binding(&name, &result)?.0
        };
        let ws = Workspace {
            binding,
            session_id: None,
        };
        save(&ws)?;
        old = Some(ws);
    }
    if let Action::Adopt {
        host, resource_id, ..
    } = cli.command
    {
        ensure!(valid_name(&host), "invalid Rex label");
        if let Some(ws) = &old {
            ensure!(
                ws.binding.label == host
                    && ws.binding.resource_id.eq_ignore_ascii_case(&resource_id),
                "workspace already bound to a different target"
            );
        }
        let (binding, mut report) =
            live::check(&host, &resource_id, old.as_ref().map(|ws| &ws.binding))?;
        report["created_binding"] = json!(old.is_none());
        if old.is_none() {
            save(&Workspace {
                binding,
                session_id: None,
            })?;
        }
        println!("{report}");
        return Ok(());
    }
    let mut ws = old.context("unknown workspace. Run rbox adopt first")?;
    let b = &ws.binding;
    let mut report = if matches!(cli.command, Action::Create { .. }) {
        Value::Null
    } else {
        if private_vm::provider(b) == "azure" {
            live::check(&b.label, &b.resource_id, Some(b))?.1
        } else {
            let (current, report) =
                private_vm::binding(&name, &private_vm::invoke("check", &name, &[])?)?;
            ensure!(&current == b, "workspace changed");
            report
        }
    };
    if matches!(cli.command, Action::Doctor { .. }) {
        report["desktop"] = live::desktop_status(&b.endpoint, ws.session_id.as_deref());
        println!("{report}");
        return Ok(());
    }
    let label = format!("rbox-{name}");
    let current = live::session(&b.endpoint, &label)?;
    ensure!(
        current == ws.session_id,
        "session missing, renamed or owned elsewhere. Inspect Rex before continuing"
    );
    if let Action::Run { command, .. } = cli.command {
        let id = current.context("run rbox open first")?;
        let mut args = vec![
            "run",
            "-s",
            &id,
            "--json",
            "--focus=false",
            "--shell=none",
            "--keep-open",
            "--",
        ];
        args.extend(command.iter().map(String::as_str));
        let created = live::rex(&b.endpoint, &args)?;
        println!("{created}");
    } else {
        let created = current.is_none();
        if created {
            let new = live::rex(&b.endpoint, &["new", &label, "--window", "Shell", "--json"])?;
            let id = new["session_id"]
                .as_str()
                .context("missing Rex session ID")?;
            ensure!(id.starts_with("session:"), "bad session ID");
            ws.session_id = Some(id.into());
            save(&ws)?;
        }
        rollback.resource = None;
        if matches!(
            cli.command,
            Action::Create {
                headless: false,
                ..
            }
        ) && live::connect_desktop(&b.label).is_err()
        {
            eprintln!(
                "CLI ready. Optional desktop setup in Rex → Settings → Remote Hosts. Add or edit {} and set URL to {}.",
                b.label, b.endpoint
            );
        }
        println!(
            "{}",
            json!({"provider":private_vm::provider(b),"resource":b.resource_id.split(':').next_back(),"host":b.label,"session":label,"session_id":ws.session_id,"created":created})
        );
    }
    Ok(())
}
