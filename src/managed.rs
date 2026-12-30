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
            "freestyle" => ("freestyle", "exec", "compute-only"),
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
        proof: None,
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
    proof: Option<String>,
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
    fn vm(&self) -> bool {
        matches!(self.provider(), "aws" | "gcp")
    }

    fn vm_create(&self, proof: Option<&str>) -> Result<Value> {
        let region = self.t.region.as_deref().context("missing trial region")?;
        let zone = format!("{region}-a");
        let mut args = vec![
            "create",
            &self.name,
            "--headless",
            "--provider",
            self.provider(),
            "--account",
            &self.t.account,
            "--region",
            region,
        ];
        if self.provider() == "gcp" {
            args.extend(["--zone", &zone]);
        }
        match proof {
            Some(p) => args.extend(["--credit-receipt", p]),
            None => args.push("--plan"),
        };
        crate::init::cli(&args)
    }

    fn vm_identity(&self) -> Result<(String, String)> {
        let report = crate::init::cli(&["doctor", &self.name])?;
        let id = self.id.as_deref().context("missing resource")?;
        ensure!(
            report["resource"] == id
                && report["account"] == self.t.account
                && report["provider"] == self.provider(),
            "VM changed"
        );
        let session = crate::init::cli(&["open", &self.name])?;
        ensure!(
            session["created"] == false && session["resource"] == id,
            "trial session changed"
        );
        let ep = format!("ssh://rbox-{}", self.name);
        let status = crate::live::rex(&ep, &["api", "call", "server.status"])?;
        Ok((
            text(&status, "host_id")?.into(),
            text(&session, "session_id")?.into(),
        ))
    }

    fn vm_step(&self, phase: &str, input: &str, data: &str) -> Result<String> {
        let (_, session) = self.vm_identity()?;
        let ep = format!("ssh://rbox-{}", self.name);
        let task = format!("set -eu\ntest \"$(id -u)\" != 0\ncd \"$HOME\"\numask 077\n{TASK}");
        let rex = |args: &[&str]| {
            cloud::invoke(
                Command::new("rex")
                    .args(["--timeout", "90s", "-S", &ep])
                    .args(args),
                None,
                100,
            )
        };
        rex(&[
            "run",
            "-s",
            &session,
            "--focus=false",
            "--wait",
            "--shell=none",
            "--",
            "/bin/sh",
            "-c",
            &task,
            "task",
            ".",
            phase,
            input,
            data,
        ])?;
        let dir = tempfile::tempdir()?;
        let output = dir.path().join("result");
        rex(&["cp", "-s", &session, ":output", path(&output)?])?;
        ensure!(
            fs::symlink_metadata(&output)?.is_file() && fs::metadata(&output)?.len() <= 256,
            "invalid result"
        );
        Ok(fs::read_to_string(output)?.trim().into())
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
        if self.vm() {
            let state =
                self.vm_create(Some(self.proof.as_deref().context("missing VM receipt")?))?;
            self.id = Some(text(&state, "resource")?.into());
            ensure!(state["created"] == true, "expected new VM");
            return Ok(());
        }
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
                let spec = json!({"apiVersion":"blaxel.ai/v1alpha1","kind":"Sandbox","metadata":{"name":n},"spec":{"runtime":{"image":"blaxel/py-app:latest","memory":1024},"lifecycle":{"expirationPolicies":ttl}}});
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
        let n = &self.name;
        if self.vm() {
            return self.vm_identity();
        }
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
        identity(&self.command(r, start, cmd)?, n)
    }
    fn command(&self, r: &Release, start: bool, cmd: &[&str]) -> Result<String> {
        let id = self.id.as_deref().context("unowned VM")?;
        let n = &self.name;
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
                ensure!(
                    v["statusCode"] == 0,
                    "Freestyle guest exit {:?}",
                    v["statusCode"].as_i64()
                );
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
                if v["exitCode"] != 0 {
                    let msg = v["stderr"].as_str().unwrap_or_default();
                    if let Some(tool) = [
                        "useradd",
                        "adduser",
                        "runuser",
                        "unzip",
                        "python3",
                        "sha256sum",
                        "curl",
                        "wget",
                        "su",
                        "./rex",
                        "nohup",
                        "sh",
                    ]
                    .into_iter()
                    .find(|t| {
                        msg.contains(&format!("{t}: not found"))
                            || msg.contains(&format!("{t}: command not found"))
                    }) {
                        bail!("Blaxel guest requires {tool}");
                    }
                }
                ensure!(
                    v["exitCode"] == 0,
                    "Blaxel guest exit {:?}",
                    v["exitCode"].as_i64()
                );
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
        Ok(raw)
    }
    fn cleanup(&self) -> Result<()> {
        if self.vm() {
            let id = self.id.as_deref().context("unowned VM")?;
            let state = crate::init::cli(&["destroy", &self.name, "--resource", id])?;
            ensure!(
                state["deleted"] == true && state["resource"] == id,
                "VM deletion unconfirmed"
            );
            return Ok(());
        }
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

// Operator-mediated test. Only constant programs run on guests, and only
// validated data crosses providers. No operator credentials leave the CLI.
fn selection(p: &str, account: Option<&str>) -> Result<Trial> {
    use crate::init::{ask, cli};
    let field = |name: &str| -> Result<String> {
        let v = ask(name, "")?;
        ensure!(selector(&v), "invalid selector");
        Ok(v)
    };
    let mut args = vec!["login", p];
    let requested = match (p, account) {
        (_, Some(a)) => Some(a.to_owned()),
        ("blaxel", None)
            if run("bl", &["workspaces", "--current", "--skip-version-warning"]).is_err() =>
        {
            Some(field("Blaxel workspace")?)
        }
        ("sprites", None) => Some(field("Fly organization")?),
        ("render", None) => Some(field("Render workspace ID")?),
        _ => None,
    };
    if let Some(a) = &requested {
        args.extend(["--account", a]);
    }
    let row = cli(&args)?;
    let a = text(&row, "account")?;
    ensure!(selector(a) && row["provider"] == p, "unexpected account");
    Ok(Trial {
        provider: p.into(),
        account: a.into(),
        plan: false,
        credit_receipt: None,
        group: (p == "render").then(|| field("Render group")).transpose()?,
        team: (p == "vercel").then(|| field("Vercel team")).transpose()?,
        project: (p == "vercel")
            .then(|| field("Vercel project"))
            .transpose()?,
        region: match p {
            "aws" => Some(ask("AWS region", "us-east-1")?),
            "gcp" => Some(ask("GCP region (zone a)", "us-central1")?),
            "vercel" => Some(field("Vercel region")?),
            _ => None,
        },
    })
}

const TASK: &str = r#"set -eu
cd "$1"
case "$2" in
    plan) printf "%s" "$3" > input; printf "%s" "$3" > output ;;
    write) printf "double() { echo \$((\$1 * 2)); }" > output ;;
    test) printf "%s\n" "$4" > code.sh; . ./code.sh; test "$(double 0)" = 0; test "$(double 7)" = 14; double "$3" > output ;;
    review) test "$(cat input)" = "$3"; test "$4" = "$(($3 * 2))"; printf "passed" > output ;;
    *) exit 2 ;;
esac"#;
const HANDOFF: &str = r#"set -eu
name=$1
if [ "$(id -u)" = 0 ]; then
    if command -v runuser >/dev/null; then
        exec runuser -u rexprobe -- sh -c "$5" handoff "$@"
    fi
    exec su -s /bin/sh -c 'exec sh -c "$5" handoff "$@"' rexprobe handoff "$@"
fi
task=$6
set -- "$1" "$2" "${3#v}" "${4#v}"
cd "/tmp/$name" || { echo missing-directory; exit 0; }
./rex -S "unix://$PWD/socket" --autostart=false api call server.status >/dev/null 2>&1 || { echo server-stopped; exit 0; }
./rex -S "unix://$PWD/socket" --autostart=false run -s "$name" --wait --shell=none -- /bin/sh -c "$task" task "$PWD" "$2" "$3" "$4" >/dev/null || { echo task-failed; exit 0; }
cat output"#;
impl Probe<'_> {
    fn step(&self, r: &Release, phase: &str, input: &str, data: &str) -> Result<String> {
        eprintln!("{} {phase}", self.provider());
        if self.vm() {
            return self.vm_step(phase, input, data);
        }
        let result = self.command(
            r,
            false,
            &[
                "/bin/sh",
                "-c",
                HANDOFF,
                "handoff",
                &self.name,
                phase,
                &format!("v{input}"),
                &format!("v{data}"),
                HANDOFF,
                TASK,
            ],
        )?;
        match result.trim() {
            "server-stopped" => bail!("Rex server did not survive exec"),
            "task-failed" => bail!("guest program failed"),
            "missing-directory" => bail!("guest lost working directory"),
            _ => Ok(result.trim().into()),
        }
    }
}
pub fn supports(p: &str) -> bool {
    matches!(
        p,
        "aws" | "gcp" | "freestyle" | "blaxel" | "sprites" | "render" | "vercel"
    )
}

pub fn compute(roles: [&str; 3], account: Option<&str>, plan: bool, accept: bool) -> Result<()> {
    use std::collections::{BTreeMap, BTreeSet};
    let labels = ["coordinator", "writer", "tester"];
    let scope = labels.into_iter().zip(roles).collect::<BTreeMap<_, _>>();
    for p in roles {
        ensure!(
            supports(p),
            "disposable tests support AWS, GCP and managed sandboxes"
        );
    }
    if plan {
        println!(
            "{}",
            json!({"roles":scope,"machines":3,"vm_receipts":roles.iter().filter(|p|matches!(**p,"aws"|"gcp")).count(),"chat":false,"disposable":true,"created":false,"model_calls":0,"transport":"operator"})
        );
        return Ok(());
    }
    use std::io::IsTerminal;
    eprintln!(
        "Temporary compute test only. Three billable sandboxes, operator relay, no chat. Automatic cleanup requires this process to finish."
    );
    ensure!(
        accept || std::io::stdin().is_terminal(),
        "use --compute-test --accept-compute-charges after checking pricing and credits"
    );
    let mut configs = BTreeMap::new();
    for p in roles.into_iter().collect::<BTreeSet<_>>() {
        configs.insert(p, selection(p, account.filter(|_| p == roles[0]))?);
    }
    for (role, p) in labels.into_iter().zip(roles) {
        eprintln!("{role}    {p}    {}", configs[p].account);
    }
    ensure!(
        accept
            || crate::init::ask(
                "Have you verified coverage and approved the temporary test? Type yes",
                "no"
            )? == "yes",
        "cancelled"
    );
    let mut machines = vec![];
    for p in roles {
        let mut m = Probe {
            t: &configs[p],
            name: format!("rbox-{}", cloud::token(8)?),
            id: None,
            proof: None,
        };
        if m.vm() {
            let planned = m.vm_create(None)?;
            ensure!(planned["missing"] == json!([]), "missing VM prerequisites");
            eprintln!("{} • {}", labels[machines.len()], planned["target"]);
            let proof = crate::init::ask("Private credit receipt file for this target", "")?;
            cloud::receipt(Path::new(&proof), &planned["target"], None)?;
            m.proof = Some(proof);
        } else {
            m.preflight()?;
        }
        machines.push(m);
    }
    let release = Release::fetch()?;
    let work = (|| -> Result<_> {
        let mut peers = BTreeSet::new();
        let mut identities = vec![];
        for (role, m) in labels.into_iter().zip(&mut machines) {
            eprintln!("Creating {role} on {}   {}", m.provider(), m.name);
            m.create().with_context(|| format!("creating {role}"))?;
            let id = m
                .execute(&release, "start")
                .with_context(|| format!("installing Rex on {role}"))?;
            ensure!(peers.insert(id.0.clone()), "duplicate Rex host");
            identities.push(id);
        }
        let n = (u16::from_str_radix(&cloud::token(2)?, 16)? % 9000 + 100).to_string();
        let [c, w, t] = machines.as_slice() else {
            unreachable!()
        };
        let task = c.step(&release, "plan", &n, "none")?;
        ensure!(task == n, "coordinator input changed");
        let code = w.step(&release, "write", &task, "none")?;
        ensure!(
            code == "double() { echo $(($1 * 2)); }",
            "unexpected source artifact"
        );
        let answer = t.step(&release, "test", &task, &code)?;
        ensure!(
            answer == (n.parse::<u32>()? * 2).to_string(),
            "unexpected test result"
        );
        ensure!(
            c.step(&release, "review", &n, &answer)? == "passed",
            "review failed"
        );
        for (m, id) in machines.iter().zip(identities) {
            ensure!(
                m.execute(&release, "reconnect")
                    .with_context(|| format!("reconnecting {}", m.provider()))?
                    == id,
                "Rex identity changed"
            );
        }
        Ok(
            json!({"roles":scope,"rex_hosts":peers.len(),"input":n,"result":answer,"review":"passed","model_calls":0,"transport":"operator","cleanup_confirmed":true}),
        )
    })();
    let mut failed = vec![];
    for m in machines.iter().rev().filter(|m| m.id.is_some()) {
        eprintln!("Cleaning up {}   {}", m.provider(), m.name);
        if let Err(err) = m.cleanup() {
            failed.push(format!("{} {} {err}", m.provider(), m.name));
        }
    }
    ensure!(failed.is_empty(), "unconfirmed cleanup {failed:?}");
    println!("{}", work?);
    Ok(())
}

#[cfg(test)]
mod handoff_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn synthetic_handoff_across_isolated_directories() {
        let parent = tempfile::tempdir().unwrap();
        let run = |name: &str, phase: &str, data: &str| {
            let dir = parent.path().join(name);
            fs::create_dir_all(&dir).unwrap();
            for (file, body) in [
                ("id", "echo 1000"),
                (
                    "rex",
                    r#"
case "$*" in *server.status*) exit 0;; esac
while [ "$1" != "--" ]; do shift; done
shift
exec "$@"
"#,
                ),
            ] {
                let f = dir.join(file);
                fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
                fs::set_permissions(f, fs::Permissions::from_mode(0o700)).unwrap();
            }
            let script = HANDOFF.replace("/tmp/$name", "$HOME/$name");
            let out = Command::new("/bin/sh")
                .env_clear()
                .env("HOME", parent.path())
                .env("PATH", format!("{}:/bin:/usr/bin", dir.display()))
                .args([
                    "-c",
                    &script,
                    "handoff",
                    name,
                    phase,
                    "v250",
                    &format!("v{data}"),
                    &script,
                    TASK,
                ])
                .output()
                .unwrap();
            assert!(out.status.success(), "{:?}", out.stderr);
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        assert_eq!(run("control", "plan", "none"), "250");
        let src = run("writer", "write", "none");
        assert_eq!(src, "double() { echo $(($1 * 2)); }");
        let result = run("tester", "test", &src);
        assert_eq!(result, "500");
        assert_eq!(run("control", "review", &result), "passed");
        assert_eq!(run("control", "review", "499"), "task-failed");
    }
}
