//! Azure operator commands. No cloud credentials are copied to the guest.
use crate::live;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn az(args: &[&str]) -> Result<Value> {
    let out = Command::new("az")
        .args(args)
        .args(["--only-show-errors", "-o", "json"])
        .output()
        .context("install Azure CLI")?;
    if !out.status.success() {
        anyhow::bail!("Azure {} failed", args[0]);
    }
    if out.stdout.is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}
fn identity(sub: Option<&str>) -> Result<Value> {
    let mut args = vec![
        "account",
        "show",
        "--query",
        "{subscription:id,tenant:tenantId,state:state,cloud:environmentName,kind:user.type}",
    ];
    if let Some(id) = sub {
        args.extend(["--subscription", id]);
    }
    let mut a = az(&args)?;
    ensure!(
        a["state"] == "Enabled" && a["cloud"] == "AzureCloud" && a["kind"] == "user",
        "expected an enabled Azure public cloud user subscription"
    );
    a["operator"] = az(&[
        "rest",
        "--method",
        "get",
        "--url",
        "https://graph.microsoft.com/v1.0/me?$select=id",
        "--query",
        "id",
        "--subscription",
        a["subscription"]
            .as_str()
            .context("no active subscription")?,
    ])?;
    ensure!(
        a["operator"].as_str().is_some_and(|s| s.len() == 36),
        "no operator identity"
    );
    Ok(a)
}
pub fn login(root: &Path, sub: Option<&str>, check: bool) -> Result<()> {
    let a = match identity(sub) {
        Ok(a) => a,
        Err(e) if check => return Err(e),
        Err(_) => {
            ensure!(
                Command::new("az")
                    .args(["login", "-o", "none"])
                    .status()?
                    .success(),
                "Azure login failed"
            );
            identity(sub)?
        }
    };
    if !check {
        let tmp = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer(tmp.as_file(), &a)?;
        tmp.persist(root.join("azure-account"))?;
    }
    println!(
        "{}",
        json!({"provider":"azure","account":a["subscription"],"subscription":a["subscription"],"tenant":a["tenant"]})
    );
    Ok(())
}

pub fn valid(name: &str) -> bool {
    (1..=24).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
mod operator;
mod setup;
pub use operator::{Window, link, window};
pub fn create(
    root: &Path,
    name: &str,
    size: &str,
    continuous: bool,
    expected: Option<&str>,
) -> Result<(String, String)> {
    ensure!(
        cfg!(target_os = "macos"),
        "Azure creation currently needs macOS launchd"
    );
    ensure!(
        valid(name),
        "use a lowercase name starting with a letter, up to 24 characters"
    );
    let account: Value = serde_json::from_reader(
        fs::File::open(root.join("azure-account")).context("run rbox login azure")?,
    )?;
    let sub = account["subscription"]
        .as_str()
        .context("subscription missing")?;
    ensure!(
        expected.is_none_or(|a| a == sub),
        "Azure subscription changed"
    );
    ensure!(
        identity(Some(sub))? == account,
        "Azure account changed. Run rbox login azure"
    );
    let label = format!("rbox-{name}");
    let endpoint = format!("ssh://{label}");
    let dir = root.join(&label);
    let sku = match size {
        "small" => "Standard_D2s_v5",
        "medium" => "Standard_D4s_v5",
        "large" => "Standard_D8s_v5",
        _ => anyhow::bail!("unknown size"),
    };
    let _lock = fs::File::options()
        .create(true)
        .append(true)
        .open(root.join("azure-create.lock"))?;
    _lock.try_lock().context("another Azure setup is running")?;
    let existing = dir.join("hosts").exists();
    let hosts = live::output("rex", &["hosts", "--json"], "start Rex first")?;
    let listing: Value = serde_json::from_slice(&hosts)?;
    let used = listing["hosts"]
        .as_array()
        .context("missing Rex hosts")?
        .iter()
        .any(|r| {
            r["host"]["label"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(&label))
        });
    ensure!(!used || existing, "Rex host name already taken");
    fs::create_dir_all(&dir)?;
    fs::write(
        dir.join("sandbox.bicep"),
        include_str!("../infra/sandbox.bicep"),
    )?;
    fs::write(
        dir.join("worker.bicep"),
        include_str!("../infra/worker.bicep"),
    )?;
    fs::write(
        dir.join("cloud-init.yaml"),
        include_str!("../infra/cloud-init.yaml"),
    )?;
    fs::write(dir.join("install.sh"), include_str!("../infra/relay.sh"))?;
    eprintln!("Checking Azure startup credits, quota and local prerequisites for {sku} in westus2");
    setup::prepare(&dir, sub, &label, sku, continuous)?;
    let plan: Value = serde_json::from_reader(fs::File::open(dir.join("plan"))?)?;
    let group = plan["group"].as_str().context("missing group")?;
    let ns = plan["namespace"].as_str().context("missing namespace")?;
    let op = plan["operation"].as_str().context("missing operation")?;
    let owner = account["operator"].as_str().context("missing operator")?;
    let run = |args: &[&str]| {
        let mut cmd = args.to_vec();
        cmd.extend(["--subscription", sub]);
        az(&cmd)
    };
    eprintln!("Dedicated resource group {group}. If interrupted, retry with the same arguments.");
    let exists = run(&["group", "exists", "-n", group])? == true;
    if !exists {
        ensure!(
            !dir.join("owned").exists(),
            "previous resource group missing. Refusing to recreate"
        );
        run(&[
            "group",
            "create",
            "-n",
            group,
            "-l",
            "westus2",
            "--tags",
            &format!("rbox={op}"),
            &format!("operator={owner}"),
        ])?;
    }
    let tags = run(&["group", "show", "-n", group, "--query", "tags"])?;
    ensure!(
        tags["rbox"] == op && tags["operator"] == owner,
        "resource group ownership conflict"
    );
    fs::write(dir.join("owned"), "")?;
    let id = format!(
        "/subscriptions/{sub}/resourceGroups/{group}/providers/Microsoft.Compute/virtualMachines/{label}"
    );
    if !dir.join("deployed").exists() {
        let read = |key: &str| fs::read_to_string(dir.join(key)).map(|s| s.trim().to_owned());
        let deploy = |action: &str| {
            run(&[
                "deployment",
                "group",
                action,
                "-g",
                group,
                "-n",
                "sandbox",
                "--template-file",
                dir.join("sandbox.bicep").to_str().unwrap(),
                "--parameters",
                &format!("namespaceName={ns}"),
                &format!("name={label}"),
                &format!("size={sku}"),
                &format!("publicKey={}", read("admin.pub")?),
                &format!("workerPublicKey={}", read("worker.pub")?),
                &format!("stopUtc={}", plan["stop"].as_str().unwrap()),
                "--query",
                "properties.provisioningState",
            ])
        };
        eprintln!("Validating VM, network and authenticated Relay");
        deploy("validate")?;
        eprintln!("Deploying sandbox infrastructure");
        ensure!(deploy("create")? == "Succeeded", "deployment incomplete");
        fs::write(dir.join("deployed"), "")?;
    }
    let vmid = run(&["vm", "show", "--ids", &id, "--query", "vmId"])?;
    let pin = dir.join("vm-id");
    let uuid = vmid.as_str().context("VM ID missing")?;
    if pin.exists() {
        ensure!(fs::read_to_string(&pin)? == uuid, "VM was replaced")
    } else {
        fs::write(pin, uuid)?;
    }
    let scope = format!(
        "/subscriptions/{sub}/resourceGroups/{group}/providers/Microsoft.Relay/namespaces/{ns}/hybridConnections/rexssh"
    );
    ensure!(
        run(&[
            "resource",
            "show",
            "--ids",
            &scope,
            "--api-version",
            "2026-01-01",
            "--query",
            "properties.requiresClientAuthorization"
        ])? == true,
        "unauthenticated Relay refused"
    );
    if !dir.join("authorized").exists() {
        eprintln!("Granting sender and listener on this hybrid connection only");
        let mi = run(&[
            "vm",
            "identity",
            "assign",
            "--ids",
            &id,
            "--query",
            "systemAssignedIdentity",
        ])?;
        let principal = mi.as_str().context("missing system identity")?;
        for (who, kind, role) in [
            (owner, "User", "26baccc8-eea7-41f1-98f4-1762cc7f685d"),
            (
                principal,
                "ServicePrincipal",
                "26e0b698-aa6d-4085-9386-aadae190014d",
            ),
        ] {
            run(&[
                "role",
                "assignment",
                "create",
                "--assignee-object-id",
                who,
                "--assignee-principal-type",
                kind,
                "--scope",
                &scope,
                "--role",
                role,
                "--query",
                "id",
            ])?;
        }
        fs::write(dir.join("authorized"), "")?;
    }
    if !dir.join("hosts").exists() {
        eprintln!("Installing worker relay and pinning the SSH host key through Azure");
        let script_path = format!("@{}", dir.join("install.sh").display());
        let result = run(&[
            "vm",
            "run-command",
            "invoke",
            "--ids",
            &id,
            "--command-id",
            "RunShellScript",
            "--scripts",
            &script_path,
            "--parameters",
            ns,
            "--query",
            "value[0].message",
        ])?;
        let msg = result.as_str().context("no bootstrap output")?;
        ensure!(
            msg.lines().any(|l| l == "RELAY_INSTALLED"),
            "relay setup incomplete. Inspect Azure Run Command status"
        );
        let key = msg
            .lines()
            .find_map(|l| l.strip_prefix("HOSTKEY ssh-ed25519 "))
            .and_then(|s| s.split_whitespace().next())
            .context("missing SSH host key")?;
        ensure!(
            key.len() == 68
                && key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"+/=".contains(&c)),
            "invalid host key"
        );
        fs::write(dir.join("hosts"), format!("{label} ssh-ed25519 {key}\n"))?;
    }
    setup::connect(&dir, &label, ns, uuid)?;
    if !used {
        eprintln!("Installing Rex Server and registering {label}");
        live::output(
            "rex",
            &[
                "--timeout",
                "180s",
                "server",
                "install",
                "--yes",
                "--label",
                &label,
                &endpoint,
            ],
            "verify the SSH endpoint and retry",
        )?;
    } else {
        ensure!(
            live::resolve(&listing, &label)?.0 == endpoint,
            "Rex endpoint conflict"
        );
    }
    Ok((label, id))
}

#[cfg(test)]
mod tests {
    use super::valid;
    #[test]
    fn sandbox_names_are_safe_for_all_targets() {
        for name in ["dev", "dev-2", "a"] {
            assert!(valid(name));
        }
        for name in [
            "",
            "Dev",
            "cloud-",
            "--flag",
            "a/b",
            "a\nHost *",
            "desk.top",
            "this-name-is-far-too-long-for-this",
        ] {
            assert!(!valid(name));
        }
    }
}
pub mod pool;
pub(crate) use setup::balances;
pub(crate) mod hosted;
