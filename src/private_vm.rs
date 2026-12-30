//! Keep native provider CLIs on the operator, outside the coordinator binary.
use crate::{Binding, live};
use crate::{
    accounts::selector,
    cloud::{self, Release, path, run, text, write},
};
use anyhow::bail;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::Command,
    thread::sleep,
    time::Duration,
};
pub fn provider(b: &Binding) -> &str {
    match b.resource_id.split(':').next() {
        Some("aws") => "aws",
        Some("gcp") => "gcp",
        _ => "azure",
    }
}
pub fn binding(name: &str, data: &Value) -> Result<(Binding, Value)> {
    let field = |k: &str| data[k].as_str().with_context(|| format!("missing {k}"));
    let label = format!("rbox-{name}");
    let resource_id = format!(
        "{}:{}:{}:{}",
        field("provider")?,
        field("account")?,
        field("region")?,
        field("resource")?
    );
    let (endpoint, host_id) = live::resolve(
        &serde_json::from_slice(&live::output(
            "rex",
            &["hosts", "--json"],
            "check Rex hosts",
        )?)?,
        &label,
    )?;
    ensure!(
        endpoint == format!("ssh://{label}") && host_id == field("host_id")?,
        "Rex host changed"
    );
    let current = live::rex(&endpoint, &["api", "call", "server.status"])?;
    ensure!(current["host_id"] == host_id, "Rex identity mismatch");
    let report = json!({"provider":data["provider"],"host":label,"resource":data["resource"],"account":data["account"],"region":data["region"],"power":"running","identity":"verified"});
    Ok((
        Binding {
            label,
            resource_id,
            vm_id: field("vm")?.into(),
            endpoint,
            host_id,
        },
        report,
    ))
}

/// Only armed after the adapter returns an owned launch. Never touch an
/// unrelated existing binding if an open or doctor fails.
pub struct Rollback<'a> {
    pub name: &'a str,
    pub path: &'a std::path::Path,
    pub resource: Option<String>,
}
impl Drop for Rollback<'_> {
    fn drop(&mut self) {
        if let Some(resource) = self.resource.as_deref() {
            if invoke("destroy", self.name, &[resource]).is_err() {
                eprintln!(
                    "Inspect failed launch. Retry rbox destroy {} --resource {resource}",
                    self.name
                );
            } else if self.path.exists() && std::fs::remove_file(self.path).is_err() {
                eprintln!("Inspect stale local workspace {}", self.name);
            }
        }
    }
}

fn template(image: &str, script: &str) -> Result<String> {
    let mut v: Value = serde_json::from_str(include_str!("../infra/ec2.json"))?;
    let guest = &mut v["Resources"]["Guest"]["Properties"];
    guest["ImageId"] = json!(image);
    guest["UserData"] =
        json!(STANDARD.encode(script.replace("set -eu", "set -eu\nshutdown -h +60")));
    Ok(v.to_string())
}
fn array(v: &Value) -> Result<&[Value]> {
    Ok(v.as_array().context("expected list")?)
}
fn numeric_id(v: &Value) -> Result<String> {
    let id = if let Some(n) = v["id"].as_u64() {
        n.to_string()
    } else {
        text(v, "id")?.into()
    };
    ensure!(
        id.bytes().all(|x| x.is_ascii_digit()),
        "invalid resource ID"
    );
    Ok(id)
}
fn hosts(label: &str) -> Result<Vec<Value>> {
    let all: Value =
        serde_json::from_slice(&live::output("rex", &["hosts", "--json"], "start Rex")?)?;
    Ok(array(&all["hosts"])?
        .iter()
        .filter(|v| {
            v["host"]["label"]
                .as_str()
                .is_some_and(|x| x.eq_ignore_ascii_case(label))
        })
        .map(|v| v["host"].clone())
        .collect())
}

struct Machine {
    label: String,
    dir: PathBuf,
    aws: bool,
    region: String,
    account: String,
    zone: String,
    name: String,
    cli: Vec<String>,
    state: Value,
}
impl Machine {
    fn new(label: String, dir: PathBuf, state: Value) -> Result<Self> {
        let get = |k: &str| -> Result<String> {
            let s = text(&state, k)?;
            ensure!(selector(s), "invalid {k}");
            Ok(s.into())
        };
        let region = get("region")?;
        let account = get("account")?;
        let zone = get("zone")?;
        let name = get("resource")?;
        let profile = get("profile")?;
        ensure!(
            name.starts_with(&format!("{label}-")),
            "resource name mismatch"
        );
        let aws = state["provider"] == "aws";
        ensure!(aws || state["provider"] == "gcp", "invalid VM provider");
        let cli = if aws {
            vec![
                "aws",
                "--region",
                &region,
                "--profile",
                &profile,
                "--no-cli-pager",
            ]
        } else {
            vec!["gcloud", "--quiet", "--project", &account]
        }
        .into_iter()
        .map(String::from)
        .collect();
        Ok(Self {
            label,
            dir,
            aws,
            region,
            account,
            zone,
            name,
            cli,
            state,
        })
    }
    fn record(&mut self, fields: Value) -> Result<()> {
        self.state
            .as_object_mut()
            .context("state")?
            .extend(fields.as_object().context("fields")?.clone());
        write(&self.dir.join("cloud"), self.state.to_string())
    }
    fn call(&self, args: &[&str], secs: u64) -> Result<String> {
        cloud::invoke(
            Command::new(&self.cli[0]).args(&self.cli[1..]).args(args),
            None,
            secs,
        )
        .with_context(|| {
            format!(
                "{} {} failed. Check rbox providers --check",
                self.cli[0],
                args.first().unwrap_or(&"")
            )
        })
    }
    fn api(&self, args: &[&str]) -> Result<Value> {
        let mut a = args.to_vec();
        if self.aws {
            a.extend(["--output", "json"])
        } else {
            a.push("--format=json")
        }
        let data = self.call(&a, 420)?;
        if data.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_str(&data)?)
    }
    fn identity(&self) -> Result<()> {
        if self.aws {
            ensure!(
                self.api(&["sts", "get-caller-identity"])?["Account"] == self.account,
                "AWS account changed"
            );
        } else {
            let v = self.api(&["billing", "projects", "describe", &self.account])?;
            ensure!(
                v["billingEnabled"] == true
                    && v["projectId"] == self.account
                    && text(&v, "billingAccountName")? == text(&self.state, "billing")?,
                "GCP billing changed"
            );
        }
        Ok(())
    }
    fn preflight(&mut self) -> Result<()> {
        if !self.aws {
            self.state["billing"] = self.api(&[
                "billing",
                "projects",
                "describe",
                &self.account,
            ])?["billingAccountName"]
                .clone();
        }
        self.identity()?;
        if self.aws {
            let v = self.api(&[
                "ec2",
                "describe-images",
                "--owners",
                "amazon",
                "--filters",
                "Name=name,Values=al2023-ami-2023.*-kernel-6.1-x86_64",
                "Name=state,Values=available",
            ])?;
            let image = array(&v["Images"])?
                .iter()
                .max_by_key(|a| a["CreationDate"].as_str())
                .context("no AMI")?;
            self.state["image"] = json!(text(image, "ImageId")?);
            self.api(&[
                "cloudformation",
                "validate-template",
                "--template-body",
                &template(text(image, "ImageId")?, "#!/bin/bash\ntrue")?,
            ])?;
            ensure!(array(&self.api(&["ec2","describe-instance-connect-endpoints"])?["InstanceConnectEndpoints"])?.is_empty(),"review existing endpoints first");
        } else {
            let info = self.api(&["compute", "project-info", "describe"])?;
            let keys = &info["commonInstanceMetadata"]["items"];
            if !keys.is_null() {
                for item in array(keys)? {
                    ensure!(
                        !matches!(
                            text(item, "key")?.to_lowercase().as_str(),
                            "enable-oslogin"
                                | "startup-script"
                                | "startup-script-url"
                                | "shutdown-script"
                                | "shutdown-script-url"
                        ),
                        "review inherited startup scripts or login policy"
                    );
                }
            }
            let z = self.api(&["compute", "zones", "describe", &self.zone])?;
            ensure!(
                z["status"] == "UP" && text(&z, "region")?.ends_with(&format!("/{}", self.region)),
                "wrong GCP zone"
            );
            let list = self.api(&[
                "services",
                "list",
                "--enabled",
                "--filter=config.name:(compute.googleapis.com OR iap.googleapis.com)",
            ])?;
            let enabled = array(&list)?;
            self.state["missing"] = json!(
                ["compute.googleapis.com", "iap.googleapis.com"]
                    .into_iter()
                    .filter(|k| !enabled.iter().any(|x| x["config"]["name"] == *k))
                    .collect::<Vec<_>>()
            );
            self.api(&[
                "compute",
                "machine-types",
                "describe",
                "e2-small",
                "--zone",
                &self.zone,
            ])?;
            let image: Value = serde_json::from_str(&run(
                "gcloud",
                &[
                    "compute",
                    "images",
                    "describe-from-family",
                    "ubuntu-2404-lts-amd64",
                    "--project=ubuntu-os-cloud",
                    "--format=json",
                    "--quiet",
                ],
            )?)?;
            self.state["image"] = json!(text(&image, "selfLink")?);
        }
        Ok(())
    }
    fn launch(&mut self, script: &str) -> Result<()> {
        let name = self.name.clone();
        let n = name.as_str();
        let image = text(&self.state, "image")?.to_owned();
        if self.aws {
            self.record(json!({"pending":"stack"}))?;
            let created = self.api(&[
                "cloudformation",
                "create-stack",
                "--stack-name",
                n,
                "--timeout-in-minutes",
                "12",
                "--on-failure",
                "DELETE",
                "--template-body",
                &template(&image, script)?,
            ])?;
            let stack = text(&created, "StackId")?;
            self.record(json!({"stack":stack,"pending":null}))?;
            self.call(
                &[
                    "cloudformation",
                    "wait",
                    "stack-create-complete",
                    "--stack-name",
                    stack,
                ],
                820,
            )?;
            let info = self.api(&["cloudformation", "describe-stacks", "--stack-name", stack])?;
            let outputs = array(&info["Stacks"][0]["Outputs"])?;
            let output = |k: &str| {
                text(
                    outputs
                        .iter()
                        .find(|v| v["OutputKey"] == k)
                        .context("stack output missing")?,
                    "OutputValue",
                )
            };
            self.record(json!({"vm":output("Instance")?,"endpoint":output("Endpoint")?}))?;
        } else {
            let file = self.dir.join("startup");
            write(&file, script)?;
            let meta = format!("--metadata-from-file=startup-script={}", path(&file)?);
            let region = self.region.clone();
            let zone = self.zone.clone();
            for (kind, args) in [
                ("networks", vec!["--subnet-mode=custom"]),
                (
                    "networks subnets",
                    vec!["--network", n, "--region", &region, "--range=10.94.0.0/24"],
                ),
                (
                    "firewall-rules",
                    vec![
                        "--network",
                        n,
                        "--allow=tcp:22",
                        "--source-ranges=35.235.240.0/20",
                        "--target-tags",
                        n,
                    ],
                ),
                (
                    "instances",
                    vec![
                        "--zone",
                        &zone,
                        "--machine-type=e2-small",
                        "--subnet",
                        n,
                        "--tags",
                        n,
                        "--no-address",
                        "--no-service-account",
                        "--no-scopes",
                        "--image",
                        &image,
                        "--boot-disk-size=12GB",
                        "--boot-disk-type=pd-balanced",
                        "--boot-disk-auto-delete",
                        "--max-run-duration=60m",
                        "--instance-termination-action=DELETE",
                        "--metadata=block-project-ssh-keys=TRUE,serial-port-enable=FALSE",
                        &meta,
                    ],
                ),
            ] {
                self.record(json!({"pending":kind}))?;
                let mut cmd = vec!["compute"];
                cmd.extend(kind.split_whitespace());
                cmd.extend(["create", n]);
                cmd.extend(args);
                let v = self.api(&cmd)?;
                self.state["owned"][kind] = json!(numeric_id(v.get(0).unwrap_or(&v))?);
                self.record(json!({"pending":null}))?;
            }
            self.record(json!({"vm":self.state["owned"]["instances"]}))?;
        }
        Ok(())
    }
    fn confirm(&self) -> Result<()> {
        let vm = text(&self.state, "vm")?;
        if self.aws {
            let data = self.api(&["ec2", "describe-instances", "--instance-ids", vm])?;
            let v = &data["Reservations"][0]["Instances"][0];
            ensure!(
                v["InstanceId"] == vm
                    && v["State"]["Name"] == "running"
                    && v["PublicIpAddress"].is_null()
                    && v["IamInstanceProfile"].is_null(),
                "EC2 binding changed"
            );
        } else {
            let v = self.api(&[
                "compute",
                "instances",
                "describe",
                &self.name,
                "--zone",
                &self.zone,
            ])?;
            let empty = |v: &Value| v.is_null() || v.as_array().is_some_and(Vec::is_empty);
            ensure!(
                numeric_id(&v)? == vm
                    && v["status"] == "RUNNING"
                    && empty(&v["serviceAccounts"])
                    && array(&v["networkInterfaces"])?
                        .iter()
                        .all(|x| empty(&x["accessConfigs"])),
                "GCE binding changed"
            );
        }
        Ok(())
    }
    fn key(&self) -> Result<String> {
        for _ in 0..36 {
            let serial = if self.aws {
                self.api(&[
                    "ec2",
                    "get-console-output",
                    "--latest",
                    "--instance-id",
                    text(&self.state, "vm")?,
                ])?["Output"]
                    .as_str()
                    .unwrap_or("")
                    .into()
            } else {
                self.call(
                    &[
                        "compute",
                        "instances",
                        "get-serial-port-output",
                        &self.name,
                        "--zone",
                        &self.zone,
                    ],
                    180,
                )?
            };
            let mut keys = serial
                .split("RBOXHOST ssh-ed25519 ")
                .skip(1)
                .filter_map(|s| s.split_whitespace().next())
                .filter(|s| {
                    s.len() == 68
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
                });
            if let Some(first) = keys.next() {
                ensure!(keys.all(|k| k == first), "conflicting host keys");
                return Ok(format!("ssh-ed25519 {first}"));
            }
            sleep(Duration::from_secs(5));
        }
        bail!("missing serial host key")
    }
    fn connect(&mut self, release: &Release) -> Result<()> {
        self.confirm()?;
        let mut proxy = self.cli.iter().map(String::as_str).collect::<Vec<_>>();
        let program = cloud::executable(proxy[0])?;
        proxy[0] = path(&program)?;
        if self.aws {
            proxy.extend([
                "ec2-instance-connect",
                "open-tunnel",
                "--instance-id",
                text(&self.state, "vm")?,
                "--instance-connect-endpoint-id",
                text(&self.state, "endpoint")?,
                "--remote-port",
                "22",
            ]);
        } else {
            proxy.extend([
                "compute",
                "start-iap-tunnel",
                &self.name,
                "22",
                "--zone",
                &self.zone,
                "--listen-on-stdin",
                "--verbosity=error",
            ]);
        }
        ensure!(
            proxy.iter().all(|s| s
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./=-".contains(&b))),
            "unsafe proxy argument"
        );
        let label = self.label.clone();
        write(
            &self.dir.join("hosts"),
            format!("{label} {}\n", self.key()?),
        )?;
        write(
            &self.dir.join("ssh.conf"),
            format!(
                "Host {label}
  HostName {label}
  HostKeyAlias {label}
  User worker
  ProxyCommand {}
  UserKnownHostsFile ~/.local/share/rbox/{label}/hosts
  GlobalKnownHostsFile /dev/null
  IdentityFile ~/.local/share/rbox/{label}/worker
  HostKeyAlgorithms ssh-ed25519
  StrictHostKeyChecking yes
  IdentitiesOnly yes
  UpdateHostKeys no
  BatchMode yes
  PasswordAuthentication no
  ForwardAgent no
  ControlPath none
  ConnectTimeout 25
  ServerAliveInterval 15
Host *
",
                proxy.join(" ")
            ),
        )?;
        cloud::ssh_include(&label, false, false)?;
        self.record(json!({"included":true}))?;
        for i in 0..6 {
            if let Ok(user) = run("ssh", &["-T", &label, "id -un"]) {
                ensure!(user == "worker", "wrong SSH user");
                break;
            }
            ensure!(i < 5, "SSH not ready");
            sleep(Duration::from_secs(5));
        }
        let cmd = format!(
            r#"sh -c 'set -eu
umask 077
mkdir -p "$HOME/.local/bin"
cd "$HOME/.local/bin"
tmp=$(mktemp ./rex.XXXXXXXX)
trap "rm -f $tmp" EXIT
cat > "$tmp"
echo "$1  $tmp" | sha256sum -c -
chmod 700 "$tmp"
ln "$tmp" rex
rc="$HOME/.bashrc"
{{ echo "export PATH=\"\$HOME/.local/bin:\$PATH\""; if test -f "$rc"; then cat "$rc"; fi; }} > "$tmp.rc"
mv "$tmp.rc" "$rc"' rbox {}"#,
            release.digest
        );
        cloud::invoke(
            Command::new("ssh").args(["-T", &label, &cmd]),
            Some(&release.binary),
            180,
        )?;
        run(
            "ssh",
            &["-T", &label, r#""$HOME/.local/bin/rex" server install"#],
        )?;
        let endpoint = format!("ssh://{label}");
        let status = live::rex(&endpoint, &["api", "call", "server.status"])?;
        let id = text(&status, "host_id")?;
        self.record(json!({"host_id":id}))?;
        live::output(
            "rex",
            &[
                "api",
                "call",
                "hosts.put",
                &json!({"host":{"label":label,"endpoints":[endpoint],"host_id":id}}).to_string(),
            ],
            "register host",
        )?;
        Ok(())
    }
    fn destroy(&mut self) -> Result<()> {
        if self.aws {
            self.identity()?;
            if let Some(stack) = self.state["stack"].as_str() {
                ensure!(
                    stack.starts_with(&format!(
                        "arn:aws:cloudformation:{}:{}:stack/{}/",
                        self.region, self.account, self.name
                    )),
                    "wrong stack"
                );
                self.api(&["cloudformation", "delete-stack", "--stack-name", stack])?;
                self.call(
                    &[
                        "cloudformation",
                        "wait",
                        "stack-delete-complete",
                        "--stack-name",
                        stack,
                    ],
                    850,
                )?;
                self.record(json!({"stack":null}))?;
            }
        } else {
            for kind in [
                "instances",
                "firewall-rules",
                "networks subnets",
                "networks",
            ] {
                let Some(id) = self.state["owned"].get(kind) else {
                    continue;
                };
                let mut base = vec!["compute"];
                base.extend(kind.split_whitespace());
                let result = self.api(
                    &[
                        &base[..],
                        &["list", &format!("--filter=name={}", self.name)],
                    ]
                    .concat(),
                )?;
                let found = array(&result)?;
                if !found.is_empty() {
                    ensure!(
                        found.len() == 1 && numeric_id(&found[0])? == *id,
                        "resource ID conflict"
                    );
                    base.extend(["delete", &self.name]);
                    match kind {
                        "instances" => base.extend(["--zone", &self.zone]),
                        "networks subnets" => base.extend(["--region", &self.region]),
                        _ => {}
                    }
                    self.api(&base)?;
                }
                self.state["owned"]
                    .as_object_mut()
                    .context("missing ownership")?
                    .remove(kind);
                self.record(json!({}))?;
            }
        }
        if self.state["included"] == true {
            let rows = hosts(&self.label)?;
            if !rows.is_empty() {
                ensure!(
                    rows.len() == 1 && text(&rows[0], "host_id")? == text(&self.state, "host_id")?,
                    "host changed"
                );
                live::output(
                    "rex",
                    &["hosts", "remove", &self.label],
                    "remove matching host",
                )?;
            }
            cloud::ssh_include(&self.label, true, false)?;
            self.record(json!({"included":false}))?;
        }
        ensure!(
            self.state["pending"].is_null(),
            "uncertain create. Inspect {}",
            self.name
        );
        for file in ["worker", "worker.pub", "hosts", "ssh.conf", "startup"] {
            let p = self.dir.join(file);
            if p.try_exists()? {
                fs::remove_file(p)?;
            }
        }
        self.record(json!({"deleted":true}))
    }
    fn provision(&mut self, release: &Release) -> Result<()> {
        let key = self.dir.join("worker");
        run(
            "ssh-keygen",
            &[
                "-q",
                "-t",
                "ed25519",
                "-N",
                "",
                "-C",
                "rbox",
                "-f",
                path(&key)?,
            ],
        )?;
        let public = fs::read_to_string(key.with_extension("pub"))?;
        let mut parts = public.split_whitespace();
        ensure!(parts.next() == Some("ssh-ed25519"), "wrong key type");
        let data = parts.next().context("missing key")?;
        STANDARD.decode(data)?;
        let script = include_str!("../infra/private-init.sh")
            .replace("__PUBLIC_KEY__", &format!("ssh-ed25519 {data}"));
        self.launch(&script)?;
        self.connect(release)
    }
}
pub fn invoke(action: &str, name: &str, args: &[&str]) -> Result<Value> {
    ensure!(crate::azure::valid(name), "invalid name");
    let root = crate::root()?;
    let label = format!("rbox-{name}");
    let dir = root.join(&label);
    if action != "create" {
        let state = serde_json::from_reader(fs::File::open(dir.join("cloud"))?)?;
        let mut m = Machine::new(label, dir, state)?;
        if action == "destroy" {
            ensure!(
                args == [m.name.as_str()],
                "specify exact resource {}",
                m.name
            );
            if m.state["deleted"] != true {
                m.destroy()?;
            }
            return Ok(json!({"resource":m.name,"deleted":true}));
        }
        ensure!(
            action == "check" && m.state["deleted"] != true,
            "invalid or deleted machine"
        );
        m.identity()?;
        m.confirm()?;
        return Ok(m.state);
    }
    let &[p, a, r, z, plan, proof] = args else {
        bail!("invalid create request")
    };
    ensure!(
        selector(a)
            && a.len() <= 101
            && !a.contains('_')
            && selector(r)
            && ((p == "aws"
                && a.len() == 12
                && a.bytes().all(|b| b.is_ascii_digit())
                && z.is_empty())
                || (p == "gcp"
                    && z.strip_prefix(&format!("{r}-"))
                        .is_some_and(|x| x.len() == 1 && x.as_bytes()[0].is_ascii_lowercase()))),
        "invalid placement"
    );
    let saved: Value = serde_json::from_reader(
        fs::File::open(root.join(format!("accounts/{p}-{a}.json")))
            .context("run rbox login first")?,
    )?;
    ensure!(
        saved["account"] == a && saved["provider"] == p,
        "account mismatch"
    );
    ensure!(
        !dir.try_exists()? && hosts(&label)?.is_empty(),
        "workspace already exists"
    );
    let state = json!({"provider":p,"account":a,"region":r,"zone":if z.is_empty(){"unused"}else{z},"profile":saved["profile"].as_str().unwrap_or("default"),"resource":format!("{label}-{}",cloud::token(5)?),"owned":{},"missing":[]});
    let mut m = Machine::new(label, dir, state)?;
    m.preflight()?;
    let target = json!({"provider":p,"account":a,"region":r,"zone":z,"name":name,"billing":m.state["billing"].as_str().unwrap_or(a),"machine":if m.aws{"t3.small"}else{"e2-small"},"disk_gib":12,"minutes":60,
 "services":if m.aws{["ec2","ebs","eice","transfer"]}else{["compute","disk","iap","transfer"]}});
    if plan == "yes" {
        return Ok(
            json!({"target":target,"missing":m.state["missing"],"image":m.state["image"],"credits":"operator verification required","created":false}),
        );
    }
    ensure!(
        plan == "no" && array(&m.state["missing"])?.is_empty(),
        "required APIs disabled"
    );
    cloud::receipt(Path::new(proof), &target, None)?;
    let release = Release::fetch()?;
    fs::DirBuilder::new().mode(0o700).create(&m.dir)?;
    m.record(json!({}))?;
    cloud::receipt(Path::new(proof), &target, Some(&m.name))?;
    if let Err(e) = m.provision(&release) {
        eprintln!("Provisioning incomplete. Checking cleanup for {}", m.name);
        m.destroy()
            .with_context(|| format!("inspect {} after {e}", m.name))?;
        return Err(e);
    }
    Ok(m.state)
}
