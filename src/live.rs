//! Read-only Azure discovery and Rex identity checks.
use crate::{Binding, valid_name};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::process::Command;

pub fn output(program: &str, args: &[&str], hint: &str) -> Result<Vec<u8>> {
    let out = Command::new(program)
        .args(args)
        .output()
        .or_else(|err| {
            if program == "rex"
                && cfg!(target_os = "macos")
                && err.kind() == std::io::ErrorKind::NotFound
            {
                Command::new(
                    "/Applications/Rex.app/Contents/Helpers/Rex Server.rex/Contents/MacOS/rex",
                )
                .args(args)
                .output()
            } else {
                Err(err)
            }
        })
        .with_context(|| format!("could not launch {program}"))?;
    // Provider errors may include credentials or raw user data.
    ensure!(
        out.status.success(),
        "{program} failed ({}). {hint}",
        out.status
    );
    Ok(out.stdout)
}

pub fn rex(endpoint: &str, args: &[&str]) -> Result<Value> {
    let mut cmd = vec!["--timeout", "40s", "-S", endpoint];
    cmd.extend(args);
    let data = output(
        "rex",
        &cmd,
        "Check Rex connectivity. Inspect existing sessions before retrying a launch.",
    )?;
    serde_json::from_slice(&data).context("unexpected Rex JSON")
}

#[derive(Deserialize)]
struct Vm {
    id: String,
    vm_id: String,
    power: Option<String>,
}

fn azure(id: &str) -> Result<Vm> {
    let parts: Vec<_> = id.split('/').collect();
    ensure!(
        parts.len() == 9
            && parts[0].is_empty()
            && [
                (1, "subscriptions"),
                (3, "resourceGroups"),
                (5, "providers"),
                (6, "Microsoft.Compute"),
                (7, "virtualMachines")
            ]
            .iter()
            .all(|(i, v)| parts[*i].eq_ignore_ascii_case(v))
            && [2, 4, 8].iter().all(|i| !parts[*i].is_empty()),
        "expected a full Azure VM resource ID"
    );
    let query = "{id:id,vm_id:vmId,power:instanceView.statuses[?starts_with(code,'PowerState/')].code | [0]}";
    let data = output(
        "az",
        &[
            "vm",
            "get-instance-view",
            "--ids",
            id,
            "--query",
            query,
            "-o",
            "json",
            "--only-show-errors",
        ],
        "Check az login, subscription and VM read permissions.",
    )?;
    let vm: Vm = serde_json::from_slice(&data).context("unexpected Azure response")?;
    ensure!(
        vm.id.eq_ignore_ascii_case(id) && !vm.vm_id.is_empty(),
        "Azure resource mismatch"
    );
    ensure!(
        vm.power.as_deref() == Some("PowerState/running"),
        "VM is not running. No automatic start."
    );
    Ok(vm)
}

pub fn resolve(list: &Value, label: &str) -> Result<(String, String)> {
    let entries = list["hosts"].as_array().context("Rex host list missing")?;
    let mut matches = entries.iter().filter(|row| {
        row["host"]["label"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(label))
    });
    let row = matches
        .next()
        .context("host not registered. Check rex hosts")?;
    ensure!(
        matches.next().is_none() && row["held"] == false,
        "ambiguous or pending Rex host"
    );
    let host = &row["host"];
    ensure!(host["label"] == label, "use exact host label");
    let endpoints = host["endpoints"].as_array().context("missing endpoint")?;
    ensure!(endpoints.len() == 1, "expected one pinned SSH endpoint");
    let endpoint = endpoints[0].as_str().context("invalid endpoint")?;
    ensure!(
        endpoint.strip_prefix("ssh://").is_some_and(valid_name),
        "use an SSH config alias"
    );
    let uuid = host["host_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("no Rex host identity")?;
    Ok((endpoint.into(), uuid.into()))
}

pub fn check(label: &str, id: &str, previous: Option<&Binding>) -> Result<(Binding, Value)> {
    let vm = azure(id)?;
    let hosts = output("rex", &["hosts", "--json"], "Check rex hosts")?;
    let (endpoint, host_id) = resolve(&serde_json::from_slice(&hosts)?, label)?;
    let b = Binding {
        label: label.into(),
        resource_id: vm.id,
        vm_id: vm.vm_id,
        endpoint,
        host_id,
    };
    if let Some(old) = previous {
        ensure!(
            old == &b,
            "binding changed. Refusing to retarget this workspace"
        );
    }
    let alias = &b.endpoint["ssh://".len()..];
    let guest = output(
        "ssh",
        &[
            "-T",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oForwardAgent=no",
            "-oClearAllForwardings=yes",
            "-oConnectTimeout=20",
            alias,
            "curl --noproxy '*' --max-time 5 -fsS -H Metadata:true 'http://169.254.169.254/metadata/instance/compute/vmId?api-version=2021-02-01&format=text'",
        ],
        "Check the pinned SSH host key, VPN, relay and Azure metadata service.",
    )?;
    ensure!(
        std::str::from_utf8(&guest)?.trim() == b.vm_id,
        "SSH guest does not match Azure VM"
    );
    let server = rex(&b.endpoint, &["api", "call", "server.status"])?;
    if server["host_id"] != b.host_id {
        bail!("Rex server identity mismatch");
    }
    let report = json!({"provider":"azure","host":label,"power":"running","identity":"verified",
        "api_revision":server["api_revision"],"sessions":server["session_count"]});
    Ok((b, report))
}

pub fn session(endpoint: &str, name: &str) -> Result<Option<String>> {
    let list = rex(endpoint, &["ls", "--json"])?;
    let mut matches = list["sessions"]
        .as_array()
        .context("missing sessions")?
        .iter()
        .filter(|v| v["label"] == name);
    let Some(item) = matches.next() else {
        return Ok(None);
    };
    ensure!(matches.next().is_none(), "duplicate Rex session label");
    let id = item["session_id"].as_str().context("missing session ID")?;
    ensure!(id.starts_with("session:"), "invalid session ID");
    Ok(Some(id.into()))
}

/// Host registration works independently of permission to control Rex.app.
pub fn connect_desktop(label: &str) -> Result<()> {
    let list: Value = serde_json::from_slice(&output(
        "rex",
        &["client", "ls", "--json"],
        "start Rex.app",
    )?)?;
    let mut apps = list["clients"]
        .as_array()
        .context("no clients")?
        .iter()
        .filter(|v| v["info"]["kind"] == "app" && v["connection_state"] == "connected");
    let id = apps
        .next()
        .and_then(|v| v["client_id"].as_str())
        .context("no app")?;
    ensure!(apps.next().is_none(), "multiple apps");
    output(
        "rex",
        &[
            "-C",
            id,
            "do",
            "client.host.connect",
            &format!("host={label}"),
            "--json",
        ],
        "select the host in Rex",
    )?;
    Ok(())
}

/// Remote observation across devices. The CLI itself also appears in this list.
pub fn desktop_status(endpoint: &str, session: Option<&str>) -> Value {
    let Ok(list) = rex(endpoint, &["client", "ls", "--json"]) else {
        return Value::Null;
    };
    let Some(clients) = list["clients"].as_array() else {
        return Value::Null;
    };
    let apps: Vec<_> = clients
        .iter()
        .filter(|c| c["info"]["kind"] == "app" && c["connection_state"] == "connected")
        .collect();
    let attached = session.map(|id| {
        apps.iter().any(|app| {
            app["session_ids"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|v| v == id))
        })
    });
    json!({"connected_apps": apps.len(), "session_attached": attached})
}
