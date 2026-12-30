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
pub fn setup(root: &Path, project: &str, o: &Options) -> Result<()> {
    let fleet = format!("{project}/build");
    if o.plan {
        println!(
            "{}",
            json!({"fleet":fleet,"coordinator":"azure","workspace":o.coordinator,"workers":o.workers,"worker_count":2,"new_vm":false,"requires":"enrolled Azure coordinator, two dedicated workers, Bedrock identities","minutes":o.minutes,"grant_power":o.grant_power,"idle_shutdown":o.idle_shutdown,"chat":!o.prepare_only})
        );
        return Ok(());
    }
    eprintln!("Hosted Azure fleet. Choose an enrolled coordinator and two dedicated workers.");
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
    let saved = defaults(root);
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
        o.yes || init::ask("Enable hosted fleet? Type yes", "no")? == "yes",
        "cancelled"
    );
    let binary = init::linux(root, true)?;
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
    let script = r#"set -eu
umask 077
cd ~/.local/bin
tmp=$(mktemp .rbox-fleet.XXXXXX)
trap 'rm -f "$tmp"' EXIT
cat > "$tmp"
chmod 700 "$tmp"
"./$tmp" --help >/dev/null
mv "$tmp" rbox-fleet"#;
    send(host, script, &binary)?;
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
    let result: Value = serde_json::from_str(&out)?;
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
