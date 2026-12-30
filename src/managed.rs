//! Operator-only managed sandbox probes. Never link cloud adapters into rbox-fleet.
use crate::accounts::{Login, selector, verified};
use anyhow::{Context, Result, ensure};
use clap::Args;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command, thread::sleep, time::Duration};

#[derive(Args)]
pub struct Trial {
    #[arg(long,value_parser=["render","sprites","blaxel","vercel","freestyle"])]
    provider: String,
    /// Workspace, Freestyle team ID, Fly organization or Vercel username.
    #[arg(long)]
    account: String,
    /// Render sandbox group ID.
    #[arg(long)]
    group: Option<String>,
    #[arg(long)]
    team: Option<String>,
    #[arg(long)]
    project: Option<String>,
    #[arg(long)]
    region: Option<String>,
    /// Print a receipt target without making any requests.
    #[arg(
        long,
        required_unless_present = "credit_receipt",
        conflicts_with = "credit_receipt"
    )]
    plan: bool,
    #[arg(long)]
    credit_receipt: Option<String>,
}
pub fn capabilities() -> Value {
    let mut map = serde_json::Map::new();
    for &p in rbox_fleet::CLOUDS {
        let (cli, transport, evidence) = match p {
            "azure" => ("az", "ssh", "fleet"),
            "aws" => ("aws", "ec2-instance-connect-endpoint", "offline"),
            "gcp" => ("gcloud", "iap", "fleet"),
            "blaxel" => ("bl", "process", "compute-only"),
            "freestyle" => ("freestyle", "exec", "offline"),
            "sprites" => ("fly", "exec", "offline"),
            "render" => ("render", "exec", "offline"),
            "vercel" => ("vercel + sandbox", "exec", "offline"),
            _ => unreachable!(),
        };
        let vm = matches!(p, "azure" | "aws" | "gcp");
        map.insert(p.into(),json!({"cli":cli,"transport":transport,"provision":if vm{"create"}else{"trial"},"native_host":vm,"repository_test_level":evidence}));
    }
    Value::Object(map)
}
pub fn trial(root: &Path, t: &Trial) -> Result<()> {
    let p = t.provider.as_str();
    let a = &t.account;
    ensure!(
        selector(a)
            && [&t.group, &t.team, &t.project, &t.region]
                .iter()
                .all(|x| x.as_deref().is_none_or(selector)),
        "invalid selector"
    );
    ensure!(
        t.group.is_some() == (p == "render"),
        "only Render requires --group"
    );
    ensure!(
        [&t.team, &t.project, &t.region]
            .iter()
            .all(|x| x.is_some() == (p == "vercel")),
        "only Vercel requires --team, --project and --region"
    );
    let (size, timeout, network) = match p {
        "render" => ("1c-2g", Some(600), "deny-all"),
        "vercel" => ("1vcpu", Some(600), "deny-all"),
        "blaxel" => ("1024MiB", Some(600), "provider-default"),
        "freestyle" => ("provider-default", None, "deny-all"),
        "sprites" => ("provider-default", None, "provider-default"),
        _ => unreachable!(),
    };
    let mut target = json!({"provider":p,"account":a,"group":t.group,"team":t.team,"project":t.project,"region":t.region,"size":size,"max_age_seconds":timeout,"network":network,"workload":"rex-reconnect-v1","services":["compute","storage","transfer"]});
    if p == "freestyle" {
        target["idle_timeout_seconds"] = json!(300);
        target["delete_on_stop"] = json!(true);
    }
    if t.plan {
        println!(
            "{}",
            json!({"target":target,"created":false,"credits":"unchecked","native_host":false})
        );
        return Ok(());
    }
    let saved: Value = serde_json::from_slice(
        &fs::read(root.join(format!("accounts/{p}-{a}.json"))).context("run rbox login first")?,
    )?;
    ensure!(
        saved["provider"] == p && saved["account"] == *a,
        "selector mismatch"
    );
    let login = Login {
        provider: p.into(),
        account: Some(a.clone()),
        profile: None,
        subscription: None,
        check: true,
    };
    ensure!(verified(&login)? == *a, "account changed");
    let proof = Path::new(t.credit_receipt.as_deref().context("receipt required")?);
    cloud::receipt(proof, &target, None)?;
    let mut probe = Probe {
        t,
        name: format!("rbox-{}", cloud::token(10)?),
        id: None,
    };
    probe.preflight()?;
    let release = Release::fetch()?;
    cloud::receipt(proof, &target, Some(&probe.name))?;
    eprintln!("Check {p} inventory if interrupted: {}", probe.name);
    let result = probe.create().and_then(|_| {
        let first = probe.execute(&release, "start")?;
        ensure!(
            first == probe.execute(&release, "reconnect")?,
            "Rex identity changed"
        );
        Ok(())
    });
    if probe.id.is_some() {
        probe
            .cleanup()
            .with_context(|| format!("check cleanup for {p} {}", probe.name))?;
    }
    result?;
    println!(
        "{}",
        json!({"provider":p,"reconnected":true,"cleanup_confirmed":true,"native_host":false})
    );
    Ok(())
}
use crate::cloud::{self, Release, path, run, text};
use anyhow::bail;
const GUEST: &str = include_str!("../infra/probe.sh");
struct Probe<'a> {
    t: &'a Trial,
    name: String,
    id: Option<String>,
}
fn parse(raw: &str) -> Result<Value> {
    Ok(serde_json::from_str(raw)?)
}
fn identity(raw: &str, n: &str) -> Result<(String, String)> {
    let mut stream = serde_json::Deserializer::from_str(raw).into_iter::<Value>();
    let status = stream.next().context("missing status")??;
    let sessions = stream.next().context("missing sessions")??;
    ensure!(
        stream.next().context("missing nonce")?? == n && stream.next().is_none(),
        "invalid probe result"
    );
    let mut rows = sessions["sessions"]
        .as_array()
        .context("expected sessions")?
        .iter()
        .filter(|s| s["label"] == n);
    let session = rows.next().context("session lost")?;
    ensure!(rows.next().is_none(), "duplicate session");
    Ok((
        text(&status, "host_id")?.into(),
        text(session, "session_id")?.into(),
    ))
}
impl Probe<'_> {
    fn provider(&self) -> &str {
        &self.t.provider
    }
    fn group(&self) -> &str {
        self.t.group.as_deref().unwrap_or_default()
    }
    fn fs(&self, action: &str, args: &[&str]) -> Result<String> {
        cloud::invoke(
            crate::accounts::freestyle_command()
                .args(["vm", action, "--team", &self.t.account, "--output", "json"])
                .args(args),
            None,
            180,
        )
    }
    fn bl(&self, args: &[&str]) -> Result<String> {
        cloud::invoke(
            Command::new("bl")
                .args(["--skip-version-warning", "-w", &self.t.account])
                .args(args),
            None,
            180,
        )
    }
    fn vercel(&self, action: &str, args: &[&str], file: Option<&Path>) -> Result<String> {
        cloud::invoke(
            Command::new("sandbox")
                .args([
                    action,
                    "--scope",
                    self.t.team.as_deref().context("team")?,
                    "--project",
                    self.t.project.as_deref().context("project")?,
                ])
                .args(args),
            file,
            180,
        )
    }
    fn absent(&self) -> Result<bool> {
        let n = &self.name;
        Ok(match self.provider() {
            "freestyle" => parse(&self.fs("list", &["--slug", n])?)?["vms"]
                .as_array()
                .context("invalid Freestyle inventory")?
                .is_empty(),
            "render" => !run(
                "render",
                &["sandboxes", "list", "--group", self.group(), "-o", "json"],
            )?
            .contains(n),
            "vercel" => !self.vercel("ls", &["--name-prefix", n], None)?.contains(n),
            "blaxel" => !self.bl(&["get", "sandbox", "-o", "json"])?.contains(n),
            "sprites" => true,
            _ => bail!("unknown provider"),
        })
    }
    fn preflight(&self) -> Result<()> {
        if self.provider() == "render" {
            let w = parse(&run("render", &["workspace", "current", "-o", "json"])?)?;
            ensure!(
                w.get("workspace").unwrap_or(&w)["id"] == self.t.account,
                "wrong active Render workspace"
            );
            let g = parse(&run("render", &["sandbox-groups", "list", "-o", "json"])?)?;
            ensure!(
                g.as_array()
                    .context("expected groups")?
                    .iter()
                    .any(|x| x.get("sandboxGroup").unwrap_or(x)["id"] == self.group()),
                "group unavailable"
            );
        }
        ensure!(self.absent()?, "sandbox name conflict");
        Ok(())
    }
    fn create(&mut self) -> Result<()> {
        let n = self.name.as_str();
        match self.provider() {
            "freestyle" => {
                let row = parse(&self.fs(
                    "create",
                    &[
                        "--slug",
                        n,
                        "--no-internet",
                        "--ephemeral",
                        "--no-automatic-restart",
                        "--idle-timeout-seconds",
                        "300",
                    ],
                )?)?;
                let id = text(&row, "id")?;
                ensure!(
                    row["slug"] == n && selector(id) && id != n,
                    "unexpected Freestyle identity"
                );
                self.id = Some(id.into());
                ensure!(
                    row["autoDeleteSeconds"] == 0 && row["idleTimeoutSeconds"] == 300,
                    "Freestyle lifecycle mismatch"
                );
            }
            "render" => {
                let out = parse(&run(
                    "render",
                    &[
                        "sandboxes",
                        "create",
                        "--group",
                        self.group(),
                        "--plan",
                        "1c-2g",
                        "--name",
                        n,
                        "--timeout",
                        "600",
                        "--idle-timeout",
                        "300",
                        "--network-policy",
                        "deny-all",
                        "--wait",
                        "-o",
                        "json",
                        "--confirm",
                    ],
                )?)?;
                let row = out.get("sandbox").unwrap_or(&out);
                let id = text(row, "id")?;
                ensure!(
                    row["name"] == n && id.starts_with("sbx-") && selector(id),
                    "unexpected Render identity"
                );
                self.id = Some(id.into());
            }
            "sprites" => {
                run(
                    "fly",
                    &[
                        "sprites",
                        "create",
                        "-o",
                        &self.t.account,
                        "--json",
                        "--skip-console",
                        n,
                    ],
                )?;
                self.id = Some(n.into());
            }
            "vercel" => {
                self.vercel(
                    "create",
                    &[
                        "--name",
                        n,
                        "--region",
                        self.t.region.as_deref().context("region")?,
                        "--failover-regions",
                        "none",
                        "--architecture",
                        "amd64",
                        "--vcpus",
                        "1",
                        "--timeout",
                        "10m",
                        "--non-persistent",
                        "--network-policy",
                        "deny-all",
                    ],
                    None,
                )?;
                self.id = Some(n.into());
            }
            "blaxel" => {
                let ttl = json!([{"type":"ttl-max-age","value":"10m","action":"delete"}]);
                let spec = json!({"apiVersion":"blaxel.ai/v1alpha1","kind":"Sandbox","metadata":{"name":n},"spec":{"runtime":{"image":"blaxel/base-image:latest","memory":1024},"lifecycle":{"expirationPolicies":ttl}}});
                let f = tempfile::Builder::new().suffix(".yaml").tempfile()?;
                serde_json::to_writer(&f, &spec)?;
                self.bl(&["apply", "-f", path(f.path())?])?;
                self.id = Some(n.into());
                for _ in 0..35 {
                    let rows = parse(&self.bl(&["get", "sandbox", n, "-o", "json"])?)?;
                    if rows[0]["status"] == "DEPLOYED" {
                        ensure!(
                            rows[0]["spec"]["lifecycle"]["expirationPolicies"] == ttl,
                            "TTL mismatch"
                        );
                        return Ok(());
                    }
                    sleep(Duration::from_secs(2));
                }
                bail!("Blaxel not ready")
            }
            _ => bail!("unknown provider"),
        }
        Ok(())
    }
    fn execute(&self, r: &Release, phase: &str) -> Result<(String, String)> {
        let id = self.id.as_deref().context("unowned VM")?;
        let n = &self.name;
        let start = phase == "start";
        let source = match self.provider() {
            "render" | "freestyle" => "copy",
            "blaxel" => &r.url,
            _ => "pipe",
        };
        let cmd = &[
            "/bin/sh",
            "-c",
            GUEST,
            "rbox",
            phase,
            n,
            &r.digest,
            source,
            &r.archive_digest,
            GUEST,
        ][..];
        let file = start.then_some(r.binary.as_path());
        let dest = format!("/tmp/{n}.bin");
        let raw = match self.provider() {
            "freestyle" => {
                if start {
                    self.fs("fs", &["write", id, &dest, path(&r.binary)?])?;
                }
                let v = parse(&self.fs(
                    "exec",
                    &[&["--timeout-ms", "120000", id, "--"], cmd].concat(),
                )?)?;
                ensure!(v["statusCode"] == 0, "Freestyle guest failed");
                text(&v, "stdout")?.into()
            }
            "render" => {
                if start {
                    run(
                        "render",
                        &[
                            "sandboxes",
                            "copy",
                            path(&r.binary)?,
                            &format!("{id}:{dest}"),
                            "--confirm",
                        ],
                    )?;
                }
                run("render", &[&["sandboxes", "exec", id, "--"], cmd].concat())?
            }
            "blaxel" => {
                let quoted = cmd
                    .iter()
                    .map(|a| format!("'{}'", a.replace('\'', "'\"'\"'")))
                    .collect::<Vec<_>>()
                    .join(" ");
                let file = tempfile::Builder::new().suffix(".json").tempfile()?;
                serde_json::to_writer(&file, &json!({"command":quoted,"waitForCompletion":true}))?;
                let out = self.bl(&[
                    "run",
                    "sandbox",
                    id,
                    "--path",
                    "/process",
                    "--file",
                    path(file.path())?,
                ])?;
                let v = parse(&out[out.find('{').context("invalid process response")?..])?;
                ensure!(v["exitCode"] == 0, "Blaxel guest failed");
                text(&v, "stdout")?.into()
            }
            "sprites" => cloud::invoke(
                Command::new("fly")
                    .args([
                        "sprites",
                        "exec",
                        "-o",
                        &self.t.account,
                        "-s",
                        id,
                        "--no-port-forward",
                        "--stdin",
                        "--",
                    ])
                    .args(cmd),
                file,
                150,
            )?,
            "vercel" => self.vercel(
                "exec",
                &[&["--quiet", "--stdin", id, "--"], cmd].concat(),
                file,
            )?,
            _ => bail!("unknown provider"),
        };
        identity(&raw, n)
    }
    fn cleanup(&self) -> Result<()> {
        let id = self.id.as_deref().context("unowned VM")?;
        match self.provider() {
            "freestyle" => {
                self.fs("delete", &[id])?;
            }
            "render" => {
                run("render", &["sandboxes", "stop", id, "--confirm"])?;
            }
            "sprites" => {
                run(
                    "fly",
                    &[
                        "sprites",
                        "destroy",
                        "-o",
                        &self.t.account,
                        id,
                        "--yes",
                        "--wait",
                    ],
                )?;
                return Ok(());
            }
            "vercel" => {
                self.vercel("stop", &[id], None)?;
                self.vercel("rm", &[id], None)?;
            }
            "blaxel" => {
                self.bl(&["delete", "sandbox", id])?;
            }
            _ => bail!("unknown provider"),
        }
        for _ in 0..15 {
            if self.absent()? {
                return Ok(());
            }
            sleep(Duration::from_secs(2));
        }
        bail!("cleanup unconfirmed")
    }
}
