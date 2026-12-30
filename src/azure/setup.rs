use super::az;
use crate::cloud::{self, executable, invoke, path, run, text, write};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs, net::TcpListener, os::unix::fs::PermissionsExt, path::Path, process::Command,
    thread::sleep, time::Duration,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn sufficient(summary: &Value, lots: &Value, now: OffsetDateTime) -> Result<bool> {
    let rows = lots["value"].as_array().context("missing Azure grants")?;
    if !lots["nextLink"].is_null() || rows.len() != 1 {
        return Ok(false);
    }
    let lot = &rows[0]["properties"];
    let date = |k: &str| -> Result<_> { Ok(OffsetDateTime::parse(text(lot, k)?, &Rfc3339)?) };
    Ok(lot["source"] == "Azure startup sponsorship credit"
        && date("startDate")? <= now
        && date("expirationDate")? > now + time::Duration::DAY
        && [
            &lot["closedBalance"],
            &summary["currentBalance"],
            &summary["estimatedBalance"],
        ]
        .iter()
        .all(|a| a["currency"] == "USD" && a["value"].as_f64().is_some_and(|x| x >= 100.0)))
}
fn query(sub: &str, args: &[&str]) -> Result<Value> {
    az(&[args, &["--subscription", sub]].concat())
}
pub(crate) fn balances(sub: &str) -> Result<Value> {
    let read = |route: &str| {
        query(
            sub,
            &[
                "rest",
                "--method",
                "get",
                "--url",
                &format!("https://management.azure.com{route}"),
            ],
        )
    };
    let billing = read(&format!(
        "/subscriptions/{sub}/providers/Microsoft.Billing/billingProperty/default?api-version=2024-04-01"
    ))?;
    let profile = text(&billing["properties"], "billingProfileId")?;
    let parts = profile.split('/').collect::<Vec<_>>();
    ensure!(
        parts.len() == 7
            && parts[0].is_empty()
            && parts[1].eq_ignore_ascii_case("providers")
            && parts[2].eq_ignore_ascii_case("Microsoft.Billing")
            && parts[3].eq_ignore_ascii_case("billingAccounts")
            && parts[5].eq_ignore_ascii_case("billingProfiles")
            && [parts[4], parts[6]]
                .iter()
                .all(|x| !x.is_empty() && !x.contains(['?', '#']) && !matches!(*x, "." | "..")),
        "unexpected billing profile"
    );
    let prefix = format!("{profile}/providers/Microsoft.Consumption");
    let balance = read(&format!(
        "{prefix}/credits/balanceSummary?api-version=2024-08-01"
    ))?;
    let lots = read(&format!("{prefix}/lots?api-version=2024-08-01"))?;
    let summary = &balance["properties"]["balanceSummary"];
    let ok = sufficient(summary, &lots, OffsetDateTime::now_utc())?;
    Ok(
        json!({"startup_margin_passed":ok,"current":summary["currentBalance"],"estimated":summary["estimatedBalance"],"expiration":if lots["value"].as_array().is_some_and(|v| v.len()==1){lots["value"][0]["properties"]["expirationDate"].clone()}else{Value::Null}}),
    )
}
pub(super) fn funding(sub: &str) -> Result<()> {
    ensure!(
        balances(sub)?["startup_margin_passed"] == true,
        "Azure startup credits not verified. No deployment"
    );
    Ok(())
}
pub(super) fn prepare(
    dir: &Path,
    sub: &str,
    label: &str,
    size: &str,
    continuous: bool,
) -> Result<()> {
    for p in ["az", "curl", "ssh-keygen", "ssh", "tar", "launchctl"] {
        executable(p)?;
    }
    funding(sub)?;
    let lifetime = if continuous { "persistent" } else { "daily" };
    let plan = dir.join("plan");
    if plan.exists() {
        let prior: Value = serde_json::from_reader(fs::File::open(&plan)?)?;
        ensure!(
            prior["subscription"] == sub
                && prior["label"] == label
                && prior["size"] == size
                && prior["lifetime"] == lifetime,
            "previous create has different settings"
        );
        if dir.join("deployed").exists() {
            return Ok(());
        }
    } else {
        ensure!(!dir.join("owned").exists(), "missing plan");
    }
    if !dir.join("owned").exists() {
        let usage = query(sub, &["vm", "list-usage", "-l", "westus2"])?;
        let needed = match size {
            "Standard_D2s_v5" => 2,
            "Standard_D4s_v5" => 4,
            "Standard_D8s_v5" => 8,
            _ => bail!("unknown size"),
        };
        for family in ["cores", "standardDSv5Family"] {
            let v = usage
                .as_array()
                .context("quota")?
                .iter()
                .find(|v| v["name"]["value"] == family)
                .context("missing quota")?;
            ensure!(
                v["limit"]
                    .as_u64()
                    .context("limit")?
                    .saturating_sub(v["currentValue"].as_u64().context("current usage")?)
                    >= needed,
                "insufficient Dsv5 quota"
            );
        }
        let image = query(
            sub,
            &[
                "vm",
                "image",
                "show",
                "-l",
                "westus2",
                "--urn",
                "Canonical:ubuntu-24_04-lts:server:24.04.202612220",
            ],
        )?;
        ensure!(
            image.is_object() && image["plan"].is_null() && image["purchasePlan"].is_null(),
            "paid image refused"
        );
        for ns in [
            "Microsoft.Compute",
            "Microsoft.Network",
            "Microsoft.DevTestLab",
            "Microsoft.Relay",
        ] {
            ensure!(
                query(
                    sub,
                    &[
                        "provider",
                        "show",
                        "--namespace",
                        ns,
                        "--query",
                        "registrationState"
                    ]
                )? == "Registered",
                "register {ns} in the selected subscription"
            );
        }
    }
    ensure!(
        !std::env::home_dir()
            .context("home")?
            .join(".ssh/config")
            .is_symlink(),
        "symlinked SSH config unsupported"
    );
    if !plan.exists() {
        ensure!(
            run("ssh", &["-G", label])?
                .lines()
                .any(|l| l == format!("hostname {label}")),
            "SSH alias exists"
        );
    }
    let local =
        |bin: &str, args: &[&str]| invoke(Command::new(bin).current_dir(dir).args(args), None, 150);
    local(
        "az",
        &["bicep", "build", "--file", "sandbox.bicep", "--stdout"],
    )?;
    let (arch, digest) = match std::env::consts::ARCH {
        "aarch64" => (
            "arm64",
            "11b6a4c25c92443dc1272a9302c2b092447761aed2942c4b0eff5b683d935212",
        ),
        "x86_64" => (
            "x64",
            "585cf9047f5ffa718d9722f5b08a0e0dd39a4264527f6af52873df4cb5e11cff",
        ),
        _ => bail!("unsupported architecture"),
    };
    let bridge = dir.join("bin/azbridge");
    if !bridge.exists() {
        let url = format!(
            "https://github.com/Azure/azure-relay-bridge/releases/download/v0.16.1/azbridge.0.16.1.osx-{arch}.tar.gz"
        );
        local(
            "curl",
            &[
                "--proto",
                "=https",
                "-fsSL",
                "--retry",
                "2",
                "--max-time",
                "100",
                &url,
                "-o",
                "mac.tgz",
            ],
        )?;
        let archive = dir.join("mac.tgz");
        ensure!(
            cloud::sha(&fs::read(&archive)?) == digest,
            "Azure Relay Bridge checksum mismatch"
        );
        fs::create_dir_all(dir.join("bin"))?;
        local("tar", &["-xzf", "mac.tgz", "-C", "bin"])?;
        fs::set_permissions(bridge, fs::Permissions::from_mode(0o700))?;
        fs::remove_file(archive)?;
    }
    for (key, kind) in [("worker", "ed25519"), ("admin", "rsa")] {
        if !dir.join(key).exists() {
            local(
                "ssh-keygen",
                &["-q", "-t", kind, "-N", "", "-C", label, "-f", key],
            )?;
        }
    }
    if !plan.exists() {
        let op = cloud::token(10)?;
        let stop = OffsetDateTime::now_utc() + time::Duration::hours(2);
        let hhmm = if continuous {
            String::new()
        } else {
            format!("{:02}{:02}", stop.hour(), stop.minute())
        };
        let data = json!({"subscription":sub,"label":label,"size":size,"lifetime":lifetime,"group":format!("rg-{label}-{}",&op[..10]),"namespace":format!("rex-{op}"),"operation":op,"stop":hhmm});
        write(&plan, data.to_string())?;
    }
    Ok(())
}

pub(super) fn connect(dir: &Path, label: &str, ns: &str, vm: &str) -> Result<()> {
    ensure!(crate::accounts::selector(ns), "invalid namespace");
    let home = std::env::home_dir().context("home")?;
    let job = format!("local.rbox.{ns}");
    let agents = home.join("Library/LaunchAgents");
    fs::create_dir_all(&agents)?;
    let file = agents.join(format!("{job}.plist"));
    let domain = format!("gui/{}", run("id", &["-u"])?);
    let pp = dir.join("port");
    if !pp.exists() {
        write(
            &pp,
            TcpListener::bind("127.0.0.1:0")?
                .local_addr()?
                .port()
                .to_string(),
        )?;
    }
    let port = fs::read_to_string(pp)?.parse::<u16>()?;
    let az = executable("az")?;
    let spec = json!({"Label":job,"ProgramArguments":[dir.join("bin/azbridge"),"-e",format!("sb://{ns}.servicebus.windows.net/"),"-L",format!("127.0.0.1:{port}:rexssh")],
 "RunAtLoad":true,"WorkingDirectory":dir,"KeepAlive":true,"ThrottleInterval":15,
 "EnvironmentVariables":{"HOME":home,"PATH":format!("{}:/usr/bin:/bin",path(az.parent().context("az location")?)?)},
 "StandardErrorPath":dir.join("relay.err"),"StandardOutPath":dir.join("relay.out")});
    let mut xml = vec![];
    plist::to_writer_xml(&mut xml, &spec)?;
    if file.try_exists()? {
        ensure!(
            !file.is_symlink()
                && plist::Value::from_file(&file)? == plist::from_bytes::<plist::Value>(&xml)?,
            "LaunchAgent conflict"
        );
    } else {
        let mut temp = tempfile::NamedTempFile::new_in(&agents)?;
        std::io::Write::write_all(&mut temp, &xml)?;
        temp.persist_noclobber(&file)?;
    }
    if run("launchctl", &["print", &format!("{domain}/{job}")]).is_err() {
        run("launchctl", &["bootstrap", &domain, path(&file)?])?;
    }
    let rel = path(dir.strip_prefix(&home)?)?;
    write(
        &dir.join("ssh.conf"),
        format!(
            "Host {label}
  HostName 127.0.0.1
  Port {port}
  User worker
  HostKeyAlias {label}
  StrictHostKeyChecking yes
  UserKnownHostsFile ~/{rel}/hosts
  IdentityFile ~/{rel}/worker
  IdentitiesOnly yes
  ForwardAgent no
  BatchMode yes
  PasswordAuthentication no
  ServerAliveInterval 15
  ServerAliveCountMax 3
  ConnectTimeout 12
  UpdateHostKeys no
Host *
"
        ),
    )?;
    cloud::ssh_include(label, false, true)?;
    for _ in 0..30 {
        if let Ok(id)=invoke(Command::new("ssh").args(["-T",label,"curl --noproxy '*' -fsS --max-time 5 -H Metadata:true 'http://169.254.169.254/metadata/instance/compute/vmId?api-version=2021-02-01&format=text'"]),None,25){
 ensure!(id==vm,"unexpected VM identity");return Ok(())
 }
        sleep(Duration::from_secs(3));
    }
    bail!("Relay not ready. Check sign-in and retry create")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grant_margin() {
        let now = OffsetDateTime::parse("2026-01-01T00:00:00Z", &Rfc3339).unwrap();
        let amount = json!({"currency":"USD","value":100});
        let summary = json!({"currentBalance":amount,"estimatedBalance":amount});
        let mut lots = json!({"value":[{"properties":{"source":"Azure startup sponsorship credit","closedBalance":amount,"startDate":"2025-12-01T00:00:00Z","expirationDate":"2026-01-03T00:00:00Z"}}]});
        assert!(sufficient(&summary, &lots, now).unwrap());
        assert!(!sufficient(&summary, &lots, now + time::Duration::DAY).unwrap());
        lots["value"][0]["properties"]["closedBalance"]["value"] = json!(99);
        assert!(!sufficient(&summary, &lots, now).unwrap());
    }
}
