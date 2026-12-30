//! Install the coordinator on a pinned Azure Rex host. Never export the operator login.
use super::{az, operator, valid};
use crate::{
    cloud::{self, text},
    init::{self, Options},
};
use anyhow::{Context, Result, ensure};
use rbox_fleet::power::{Machine, Pool};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
fn send(host: &str, script: &str, input: &Path) -> Result<String> {
    cloud::invoke(
        Command::new("ssh").args([
            "-T",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oForwardAgent=no",
            "-oClearAllForwardings=yes",
            host,
            script,
        ]),
        Some(input),
        180,
    )
}
const ACTIONS: [&str; 4] = [
    "Microsoft.Compute/virtualMachines/read",
    "Microsoft.Compute/virtualMachines/instanceView/read",
    "Microsoft.Compute/virtualMachines/start/action",
    "Microsoft.Compute/virtualMachines/deallocate/action",
];
fn grant(sub: &str, principal: &str, vm: &str, controller: bool) -> Result<()> {
    let actions: Vec<_> = ACTIONS
        .iter()
        .filter(|s| !controller || !s.ends_with("/start/action"))
        .collect();
    let scope = vm.split("/providers/").next().context("resource group")?;
    let name = format!("rbox-power-{}", vm.rsplit('/').next().context("VM")?);
    let lookup = || {
        az(&[
            "role",
            "definition",
            "list",
            "--subscription",
            sub,
            "--name",
            &name,
            "--scope",
            scope,
        ])
    };
    let mut roles = lookup()?;
    if roles == json!([]) {
        let role = json!({"Name":name,"IsCustom":true,"Description":"Power one dedicated Rex worker","Actions":actions,"AssignableScopes":[scope]});
        az(&[
            "role",
            "definition",
            "create",
            "--subscription",
            sub,
            "--role-definition",
            &role.to_string(),
        ])?;
        roles = lookup()?;
    }
    let r = &roles[0];
    let p = &r["permissions"][0];
    ensure!(
        roles.as_array().is_some_and(|a| a.len() == 1)
            && r["roleType"] == "CustomRole"
            && r["assignableScopes"] == json!([scope])
            && r["permissions"].as_array().is_some_and(|a| a.len() == 1)
            && p["actions"] == json!(actions)
            && p["dataActions"] == json!([])
            && p["notActions"] == json!([]),
        "unexpected power role"
    );
    let role = text(r, "name")?;
    let bindings = az(&[
        "role",
        "assignment",
        "list",
        "--scope",
        vm,
        "--assignee-object-id",
        principal,
        "--role",
        role,
        "--subscription",
        sub,
    ])?;
    if bindings == json!([]) {
        az(&[
            "role",
            "assignment",
            "create",
            "--role",
            role,
            "--assignee-object-id",
            principal,
            "--assignee-principal-type",
            "ServicePrincipal",
            "--scope",
            vm,
            "--subscription",
            sub,
        ])?;
    }
    Ok(())
}
pub fn defaults(root: &Path) -> Value {
    fs::read(root.join("hosted-defaults"))
        .ok()
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or(Value::Null)
}
fn install(host: &str, binary: &Path) -> Result<()> {
    let script = r#"set -eu
umask 077
mkdir -p ~/.local/bin
cd ~/.local/bin
tmp=$(mktemp .rbox-fleet.XXXXXX)
trap 'rm -f "$tmp"' EXIT
cat > "$tmp"
chmod 700 "$tmp"
"./$tmp" --help >/dev/null
mv "$tmp" rbox-fleet"#;
    send(host, script, binary)?;
    Ok(())
}
fn names_for(project: &str) -> [String; 3] {
    let digest = cloud::sha(project.as_bytes());
    ["control", "a", "b"].map(|role| format!("f{}-{role}", &digest[..10]))
}

fn provision(root: &Path, project: &str, sub: &str, o: &mut Options) -> Result<()> {
    let names = names_for(project);
    let [control, a, b] = &names;
    let dir = root.join("auto");
    fs::create_dir_all(&dir)?;
    let _lock = fs::File::options()
        .append(true)
        .create(true)
        .open(dir.join(format!("{project}.lock")))?;
    _lock.try_lock().context("project setup already running")?;
    let journal = dir.join(project);
    let expected = json!({"project":project,"subscription":sub,"names":names});
    if journal.try_exists()? {
        let saved: Value = serde_json::from_reader(fs::File::open(&journal)?)?;
        ensure!(
            saved == expected,
            "project already belongs to a different subscription"
        );
    } else {
        for n in &names {
            ensure!(
                !root.join(format!("{n}.json")).try_exists()?
                    && !root.join(format!("rbox-{n}")).try_exists()?,
                "workspace {n} already exists"
            );
        }
    }
    super::setup::funding(sub)?;
    eprintln!("Azure {sub} • westus2 • {}", names.join(", "));
    eprintln!(
        "Create or resume three D2s_v5 VMs with disks, outbound IPs and Relay. Grant the coordinator Relay sender access to these workers. Scheduled shutdown in about two hours leaves billable resources. Setup failures retain machines for retry."
    );
    eprintln!(
        "New hosts open a coordinator shell. Chat needs separately configured Bedrock access."
    );
    ensure!(
        init::ask("Approve provisioning and Relay links? Type yes", "no")? == "yes",
        "cancelled"
    );
    let binary = init::linux(root, true)?;
    cloud::write(&journal, serde_json::to_vec(&expected)?)?;
    for n in &names {
        let label = format!("rbox-{n}");
        let plan = root.join(&label).join("plan");
        if plan.try_exists()? {
            let saved: Value = serde_json::from_reader(fs::File::open(&plan)?)?;
            ensure!(
                saved["subscription"] == sub && saved["label"] == label,
                "unexpected workspace plan"
            );
        }
        if !root.join(format!("{n}.json")).try_exists()? {
            init::cli(&[
                "create",
                n,
                "--provider",
                "azure",
                "--headless",
                "--account",
                sub,
            ])?;
        } else {
            init::cli(&["open", n])?;
        }
        let binding = operator::workspace(root, n)?.binding;
        ensure!(
            binding.label == label
                && binding.resource_id.split('/').nth(2) == Some(sub)
                && root.join(&label).join("owned").is_file(),
            "unexpected machine"
        );
        crate::live::check(&label, &binding.resource_id, Some(&binding))?;
        if n == control {
            install(&label, &binary)?;
        }
    }
    let host = format!("rbox-{control}");
    let args = [
        "worker",
        "register",
        "--on",
        &host,
        "--provider",
        "azure",
        "--account",
        sub,
        "--region",
        "westus2",
    ];
    init::cli(&args)?;
    for (worker, port) in [(a, "25201"), (b, "25202")] {
        init::cli(&["azure-link", control, worker, "--port", port])?;
        let label = format!("rbox-{worker}");
        init::cli(&[args.as_slice(), &["--host", &label]].concat())?;
    }
    o.coordinator = Some(control.clone());
    o.workers = vec![a.clone(), b.clone()];
    Ok(())
}
pub fn setup(root: &Path, project: &str, mut o: Options) -> Result<()> {
    let fleet = format!("{project}/build");
    let saved = defaults(root);
    if saved["project"] == project
        && o.coordinator.is_none()
        && o.workers.is_empty()
        && root.join("auto").join(project).is_file()
    {
        let [c, a, b] = names_for(project);
        if saved["coordinator"] == c {
            o.coordinator = Some(c);
            o.workers = vec![a, b];
        }
    }
    let auto = o.coordinator.is_none() && o.workers.is_empty() && saved["project"] != project;
    if auto && o.plan {
        let [c, a, b] = names_for(project);
        o.coordinator = Some(c);
        o.workers = vec![a, b];
    }
    if o.plan {
        println!(
            "{}",
            json!({"fleet":fleet,"coordinator":"azure","workspace":o.coordinator,"workers":o.workers,"worker_count":2,"new_vm":auto,"vm_count":if auto {3}else{0},"requires":if auto {"macOS, Azure startup credits, Relay sender grants. Bedrock setup required separately for chat"}else{"existing Azure fleet and Bedrock identities"},"minutes":o.minutes,"grant_power":o.grant_power,"idle_shutdown":o.idle_shutdown,"chat":!auto && !o.prepare_only})
        );
        return Ok(());
    }
    ensure!(
        !auto || !o.yes,
        "fresh provisioning requires interactive confirmation. Use --plan to preview"
    );
    let mut login = vec!["login", "azure"];
    if let Some(account) = &o.account {
        login.extend(["--account", account]);
    }
    let info = init::cli(&login)?;
    let sub = text(&info, "account")?;
    ensure!(
        o.account.as_deref().is_none_or(|a| a == sub),
        "account mismatch"
    );
    if auto {
        provision(root, project, sub, &mut o)?;
    }
    let list = init::cli(&["list"])?;
    let names: Vec<_> = list
        .as_array()
        .context("workspace list")?
        .iter()
        .filter(|v| v["provider"] == "azure")
        .filter_map(|v| v["name"].as_str())
        .filter(|n| valid(n) && root.join(format!("rbox-{n}/owned")).is_file())
        .collect();
    ensure!(
        names.len() >= 3,
        "enroll a coordinator and two dedicated Azure workers first (docs/fleet-cli.md)"
    );
    eprintln!("Azure workspaces: {}", names.join(", "));
    let suggested = saved["coordinator"]
        .as_str()
        .filter(|n| names.contains(n))
        .unwrap_or("");
    let c = match &o.coordinator {
        Some(v) => v.clone(),
        None => init::ask("Coordinator workspace", suggested)?,
    };
    ensure!(names.contains(&c.as_str()), "unknown coordinator");
    let control = operator::workspace(root, &c)?.binding;
    ensure!(
        control.resource_id.split('/').nth(2) == Some(sub),
        "subscription mismatch"
    );
    let host = &control.label;
    let vm = az(&["vm", "show", "--ids", &control.resource_id])?;
    ensure!(vm["vmId"] == control.vm_id, "coordinator changed");
    let principal = text(&vm["identity"], "principalId")?;
    crate::live::check(host, &control.resource_id, Some(&control))?;
    let inventory: Value =
        serde_json::from_str(&operator::ssh(host, "~/.local/bin/rbox-fleet inventory")?)?;
    ensure!(
        inventory["coordinator"][0] == control.host_id,
        "wrong Rex coordinator"
    );
    let mut workers = o.workers.clone();
    if workers.is_empty() {
        let suggested = inventory["hosts"]
            .as_array()
            .context("inventory")?
            .iter()
            .filter_map(|v| v["worker"]["host"].as_str()?.strip_prefix("rbox-"))
            .collect::<Vec<_>>()
            .join(",");
        workers = init::ask("Dedicated worker workspaces (comma separated)", &suggested)?
            .split(',')
            .map(|s| s.trim().to_string())
            .collect();
    }
    ensure!(
        workers.len() == 2
            && workers[0] != workers[1]
            && workers
                .iter()
                .all(|w| names.contains(&w.as_str()) && w != &c),
        "select two distinct workers"
    );
    let existing: Value =
        serde_json::from_str(&operator::ssh(host, "~/.local/bin/rbox-fleet list")?)?;
    let resume = existing
        .as_array()
        .context("fleet list")?
        .iter()
        .any(|v| v == &fleet);
    let enrolled = if resume {
        let status: Value = serde_json::from_str(&operator::ssh(
            host,
            &format!("~/.local/bin/rbox-fleet status {fleet}"),
        )?)?;
        let hosts = status["workers"].as_object().context("workers")?;
        ensure!(
            hosts.len() == 2 && hosts.contains_key("writer") && hosts.contains_key("tester"),
            "need writer and tester"
        );
        Some(status)
    } else {
        None
    };
    let mut pool = Pool {
        fleet,
        coordinator: control.host_id,
        subscription: sub.into(),
        machines: Default::default(),
        until: 0,
    };
    let mut ids = vec![];
    for name in &workers {
        let b = operator::workspace(root, name)?.binding;
        let plan: Value = serde_json::from_slice(&fs::read(root.join(&b.label).join("plan"))?)?;
        let group = text(&plan, "group")?;
        ensure!(b.resource_id.eq_ignore_ascii_case(&format!("/subscriptions/{sub}/resourceGroups/{group}/providers/Microsoft.Compute/virtualMachines/{}",b.label)),"worker subscription or resource mismatch");
        let v = az(&["vm", "show", "--ids", &b.resource_id])?;
        ensure!(
            v["vmId"] == b.vm_id && v["hardwareProfile"]["vmSize"] == plan["size"],
            "worker changed"
        );
        ensure!(
            inventory["hosts"]
                .as_array()
                .context("inventory")?
                .iter()
                .any(
                    |row| row["worker"]["host_id"] == b.host_id && row["worker"]["host"] == b.label
                ),
            "worker not enrolled"
        );
        if let Some(status) = &enrolled {
            ensure!(
                status["workers"]
                    .as_object()
                    .unwrap()
                    .values()
                    .any(|w| w["host_id"] == b.host_id && w["host"] == b.label),
                "another fleet owns this worker"
            );
        } else {
            ensure!(
                inventory["hosts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["worker"]["host_id"] == b.host_id && r["assigned"] == false),
                "choose an unassigned worker or the existing project"
            );
        }
        pool.machines.insert(
            b.label,
            Machine {
                group: group.into(),
                uuid: b.vm_id,
                size: text(&plan, "size")?.into(),
                host_id: b.host_id,
            },
        );
        ids.push(b.resource_id);
    }
    super::setup::funding(sub)?;
    eprintln!(
        "{} on {host} can start {} for {} minutes. VM charges continue until shutdown. Bedrock requires separate authorization.",
        pool.fleet,
        workers.join(", "),
        o.minutes
    );
    ensure!(
        auto || o.yes || init::ask("Enable hosted fleet? Type yes", "no")? == "yes",
        "cancelled"
    );
    if !o.prepare_only
        && root.join("auto").join(project).is_file()
        && names_for(project)[0] == c
        && operator::ssh(
            host,
            "test -x ~/.local/bin/claude && test -r ~/.config/rex-bedrock/federation.json",
        )
        .is_err()
    {
        o.prepare_only = true;
        eprintln!("Bedrock is not configured. Preparing a shell without model access.");
    }
    if !o.prepare_only {
        operator::ssh(host,"test -x ~/.local/bin/claude && ~/.local/bin/rex-credentials --check >/dev/null && test -r ~/.config/rex-bedrock/federation.json && (test -x ~/.local/bin/claude-bedrock || test -x ~/.local/bin/claude-azure)").context("configure Bedrock on the coordinator before launching chat")?;
    }
    if o.grant_power
        || (!o.yes
            && init::ask(
                "Grant the coordinator identity persistent read/start/deallocate on these two VMs? Type yes if needed",
                "no",
            )? == "yes")
    {
        for vm in &ids {
            grant(sub, principal, vm, false)?;
        }
    }
    if o.idle_shutdown {
        grant(sub, principal, &control.resource_id, true)?;
    }
    if !auto {
        install(host, &init::linux(root, true)?)?;
    }
    pool.until =
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() + u64::from(o.minutes) * 60;
    let file = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(file.as_file(), &pool)?;
    let launch = if o.prepare_only { "" } else { " --launch" };
    let out = send(
        host,
        &format!("export PATH=$HOME/.local/bin:$PATH; rbox-fleet hosted{launch}"),
        file.path(),
    )
    .context(
        "check VM power role propagation, fleet ownership, idle workers, Bedrock policy and clean project on coordinator",
    )?;
    let mut result: Value = serde_json::from_str(&out)?;
    result["chat_ready"] = json!(!o.prepare_only && result["chat_block"].is_string());
    if o.idle_shutdown {
        ids.push(control.resource_id.clone());
        install_idle(root, host, &pool, &vm, &ids)?;
    }
    if !o.prepare_only {
        ensure!(result["chat_block"].is_string(), "chat block missing");
        if crate::live::connect_desktop(host).is_err() {
            eprintln!("Connect Rex to {}", control.endpoint);
        }
        eprintln!("Rex → {host} → {project} → build → Coordinator chat");
    }
    if auto && o.prepare_only {
        if crate::live::connect_desktop(host).is_err() {
            eprintln!("Connect Rex to {}", control.endpoint);
        }
        eprintln!("Rex → {host} → {project} → build → Coordinator shell");
    }
    crate::provider_fleets::Fleet {
        project: project.into(),
        host: host.clone(),
        host_id: pool.coordinator.clone(),
        account: sub.into(),
        hosted: true,
        workers,
    }
    .save(root, "azure")?;
    cloud::write(
        &root.join("hosted-defaults"),
        serde_json::to_vec(&json!({"project":project,"coordinator":c}))?,
    )?;
    println!("{result}");
    Ok(())
}

fn install_idle(root: &Path, host: &str, pool: &Pool, vm: &Value, ids: &[String]) -> Result<()> {
    let mut schedules = vec![];
    let mut minute = 0;
    for id in ids {
        let (group, label) = id.split_once("/providers/").context("expected Azure VM")?;
        let label = label.rsplit('/').next().context("missing name")?;
        let path =
            format!("{group}/providers/Microsoft.DevTestLab/schedules/shutdown-computevm-{label}");
        let row = az(&[
            "resource",
            "show",
            "--ids",
            &path,
            "--api-version",
            "2018-09-15",
        ])?;
        let props = &row["properties"];
        ensure!(
            text(props, "targetResourceId")?.eq_ignore_ascii_case(id)
                && props["taskType"] == "ComputeVmShutdownTask"
                && props["timeZoneId"] == "UTC",
            "unexpected shutdown schedule"
        );
        if label == host {
            let hhmm = text(&props["dailyRecurrence"], "time")?.parse::<u64>()?;
            ensure!(hhmm / 100 < 24 && hhmm % 100 < 60, "invalid schedule");
            minute = hhmm / 100 * 60 + hhmm % 100;
        }
        if props["status"] == "Enabled" {
            schedules.push(path);
        }
    }
    let plan: Value = serde_json::from_slice(&fs::read(root.join(host).join("plan"))?)?;
    let config = json!({"coordinator":host,"machine":{"uuid":vm["vmId"],"size":vm["hardwareProfile"]["vmSize"],"group":plan["group"],"host_id":pool.coordinator},"enabled_at":SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),"utc_minute":minute,"fleet":pool.fleet});
    let file = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(file.as_file(), &config)?;
    send(host, include_str!("idle-install.sh"), file.path()).context(
        "idle timer preflight failed. Check role propagation and linger before retrying",
    )?;
    for path in schedules {
        az(&[
            "resource",
            "update",
            "--ids",
            &path,
            "--api-version",
            "2018-09-15",
            "--set",
            "properties.status=Disabled",
        ])
        .context("timer installed, verify remaining Azure schedules")?;
    }
    Ok(())
}

/// Only the pinned, operator-owned coordinator can be started here.
pub(crate) fn ensure_awake(root: &Path, fleet: &crate::provider_fleets::Fleet) -> Result<()> {
    let name = fleet
        .host
        .strip_prefix("rbox-")
        .context("invalid coordinator")?;
    let b = operator::workspace(root, name)?.binding;
    ensure!(
        b.host_id == fleet.host_id && b.resource_id.split('/').nth(2) == Some(&fleet.account),
        "saved Azure identity changed"
    );
    let vm = az(&["vm", "get-instance-view", "--ids", &b.resource_id])?;
    ensure!(
        vm["vmId"] == b.vm_id && text(&vm, "id")?.eq_ignore_ascii_case(&b.resource_id),
        "Azure VM replaced"
    );
    let power = vm["instanceView"]["statuses"]
        .as_array()
        .context("missing power status")?
        .iter()
        .filter_map(|v| v["code"].as_str())
        .find_map(|s| s.strip_prefix("PowerState/"))
        .context("missing power state")?;
    if power == "running" {
        return Ok(());
    }
    ensure!(
        matches!(power, "deallocated" | "stopped"),
        "coordinator is {power}. Retry after the transition"
    );
    ensure!(
        root.join(&b.label).join("owned").is_file(),
        "wake externally managed coordinator in Azure"
    );
    eprintln!(
        "{} is {power}. Starting it incurs Azure charges until shutdown. Workers remain unchanged.",
        b.label
    );
    ensure!(
        init::ask("Wake this coordinator? Type yes", "no")? == "yes",
        "left coordinator stopped"
    );
    super::setup::funding(&fleet.account)?;
    az(&["vm", "start", "--ids", &b.resource_id])?;
    for _ in 0..30 {
        if crate::live::check(&b.label, &b.resource_id, Some(&b)).is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
    anyhow::bail!(
        "{} started but Relay is unavailable. Check running costs in Azure",
        b.label
    )
}
