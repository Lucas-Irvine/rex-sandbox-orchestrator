//! Provider CLIs own authentication and refresh. Persist only account selectors.
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

#[derive(Args)]
pub struct Login {
    pub provider: String,
    /// Azure subscription, AWS account ID, GCP project or managed workspace/organization.
    #[arg(long)]
    pub account: Option<String>,
    #[arg(long, conflicts_with = "account")]
    pub subscription: Option<String>,
    /// AWS CLI credential profile.
    #[arg(long)]
    pub profile: Option<String>,
    /// Do not start an interactive login.
    #[arg(long)]
    pub check: bool,
}

#[derive(Debug)]
struct ExpiredAws;
impl std::fmt::Display for ExpiredAws {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "AWS session expired. Run rbox login aws with the saved --profile and --account",
        )
    }
}
impl std::error::Error for ExpiredAws {}

fn read(bin: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .with_context(|| format!("install {bin} and put it on PATH"))?;
    if bin == "aws" && !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).to_lowercase();
        if msg.contains("expired")
            || msg.contains("reauthenticate")
            || (msg.contains("error loading sso token") && msg.contains("does not exist"))
        {
            return Err(ExpiredAws.into());
        }
    }
    ensure!(
        out.status.success(),
        "{bin} could not confirm account access. Sign in with the provider CLI"
    );
    Ok(String::from_utf8(out.stdout)?.trim().to_string())
}
fn signin(bin: &str, args: &[&str]) -> Result<()> {
    ensure!(
        Command::new(bin).args(args).status()?.success(),
        "{bin} login failed"
    );
    Ok(())
}
pub fn selector(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
// Freestyle reads .env from cwd before selecting credentials. Only allow the
// operator's saved login, with an explicit team on every remote operation.
pub(crate) fn freestyle_command() -> Command {
    let mut cmd = Command::new("freestyle");
    cmd.current_dir("/").env_clear();
    for name in ["HOME", "PATH", "USER", "TMPDIR", "LANG"] {
        if let Some(v) = std::env::var_os(name) {
            cmd.env(name, v);
        }
    }
    cmd
}
fn freestyle_team(wanted: Option<&str>) -> Result<String> {
    let mut who = freestyle_command();
    who.args(["whoami", "--output", "json"]);
    if let Some(id) = wanted {
        who.args(["--team", id]);
    }
    let out = who.output().context("install the Freestyle CLI")?;
    ensure!(
        out.status.success(),
        "run freestyle login and select a team"
    );
    let value: Value = serde_json::from_slice(&out.stdout)?;
    let id = value["team"]["teamId"]
        .as_str()
        .context("Freestyle team login required")?;
    ensure!(
        value["credentialSource"] == "login" && selector(id) && wanted.is_none_or(|w| w == id),
        "Freestyle team mismatch"
    );
    let list = freestyle_command()
        .args([
            "vm", "list", "--team", id, "--limit", "1", "--output", "json",
        ])
        .output()?;
    ensure!(
        list.status.success() && serde_json::from_slice::<Value>(&list.stdout)?["vms"].is_array(),
        "Freestyle VM access unverified"
    );
    Ok(id.into())
}
pub fn verified(l: &Login) -> Result<String> {
    let wanted = l.account.as_deref();
    let profile = l.profile.as_deref().unwrap_or("default");
    let result = match l.provider.as_str() {
        "aws" => read(
            "aws",
            &[
                "sts",
                "get-caller-identity",
                "--query",
                "Account",
                "--output",
                "text",
                "--profile",
                profile,
            ],
        )?,
        "gcp" => {
            let project = match wanted {
                Some(p) => p.to_string(),
                None => read("gcloud", &["config", "get-value", "project"])?,
            };
            ensure!(selector(&project), "set --account to a GCP project");
            read(
                "gcloud",
                &[
                    "projects",
                    "describe",
                    &project,
                    "--format=value(projectId)",
                ],
            )?
        }
        "freestyle" => freestyle_team(wanted)?,
        "blaxel" => {
            let workspace = match wanted {
                Some(w) => w.into(),
                None => read("bl", &["workspaces", "--current", "--skip-version-warning"])?,
            };
            ensure!(selector(&workspace), "set --account to a Blaxel workspace");
            read(
                "bl",
                &[
                    "--skip-version-warning",
                    "-w",
                    &workspace,
                    "get",
                    "sandbox",
                    "-o",
                    "json",
                ],
            )?;
            workspace
        }
        "sprites" => {
            let org = wanted.context("pass the Sprites organization as --account")?;
            read("fly", &["sprites", "list", "-o", org])?;
            org.into()
        }
        "render" => {
            let id = wanted.context("pass the Render workspace ID as --account")?;
            let workspaces: Value =
                serde_json::from_str(&read("render", &["workspaces", "-o", "json"])?)?;
            ensure!(
                workspaces
                    .as_array()
                    .context("expected Render workspace list")?
                    .iter()
                    .any(|w| w["id"] == id || w["workspace"]["id"] == id || w["owner"]["id"] == id),
                "workspace unavailable"
            );
            id.into()
        }
        "vercel" => read("vercel", &["whoami"])?,
        _ => bail!("unsupported login"),
    };
    ensure!(selector(&result), "provider did not return an account");
    Ok(result)
}
pub fn login(root: &Path, mut l: Login) -> Result<()> {
    rbox_fleet::cloud(&l.provider)?;
    for s in [&l.account, &l.profile, &l.subscription]
        .into_iter()
        .flatten()
    {
        ensure!(selector(s), "invalid account selector")
    }
    ensure!(
        l.provider == "aws" || l.profile.is_none(),
        "--profile is for AWS"
    );
    if l.provider == "azure" {
        return crate::azure::login(
            root,
            l.subscription.as_deref().or(l.account.as_deref()),
            l.check,
        );
    }
    ensure!(l.subscription.is_none(), "--subscription is for Azure");
    ensure!(
        !matches!(l.provider.as_str(), "render" | "sprites") || l.account.is_some(),
        "this provider requires --account"
    );
    if l.provider == "aws"
        && l.profile.is_none()
        && let Some(a) = &l.account
    {
        let path = root.join(format!("accounts/aws-{a}.json"));
        if path.try_exists()? {
            let saved: Value = serde_json::from_slice(&fs::read(path)?)?;
            ensure!(
                saved["provider"] == "aws" && saved["account"] == *a,
                "AWS selector mismatch"
            );
            if let Some(profile) = saved["profile"].as_str() {
                ensure!(selector(profile), "invalid saved profile");
                l.profile = Some(profile.into());
            }
        }
    }
    let account = match verified(&l) {
        Ok(account) => account,
        Err(e) if l.check => return Err(e),
        Err(_) => {
            match l.provider.as_str() {
                "aws" => aws_signin(l.profile.as_deref().unwrap_or("default"))?,
                "gcp" => signin("gcloud", &["auth", "login"])?,
                "freestyle" => ensure!(
                    freestyle_command()
                        .arg("login")
                        .stdout(std::io::stderr())
                        .status()?
                        .success(),
                    "Freestyle login failed"
                ),
                "sprites" => signin("fly", &["auth", "login"])?,
                "blaxel" => signin(
                    "bl",
                    &[
                        "login",
                        l.account.as_deref().context("pass --account WORKSPACE")?,
                    ],
                )?,
                "render" => signin("render", &["login"])?,
                "vercel" => signin("vercel", &["login"])?,
                _ => unreachable!(),
            }
            verified(&l)?
        }
    };
    ensure!(
        l.account.as_ref().is_none_or(|a| *a == account),
        "signed in to a different account"
    );
    let info = json!({"provider":l.provider,"account":account,"profile":l.profile});
    if !l.check {
        let d = root.join("accounts");
        fs::create_dir_all(&d)?;
        let mut f = tempfile::NamedTempFile::new_in(&d)?;
        serde_json::to_writer(&mut f, &info)?;
        f.persist(d.join(format!("{}-{account}.json", l.provider)))?;
    }
    println!("{info}");
    Ok(())
}

pub fn saved(root: &Path) -> Result<Vec<Value>> {
    let mut rows = Vec::<Value>::new();
    let d = root.join("accounts");
    if d.exists() {
        for file in fs::read_dir(d)? {
            let path = file?.path();
            if path.extension().is_some_and(|e| e == "json") {
                rows.push(serde_json::from_slice(&fs::read(path)?)?);
            }
        }
    }
    let az = root.join("azure-account");
    if az.exists() {
        let data: Value = serde_json::from_slice(&fs::read(az)?)?;
        rows.push(json!({"provider":"azure","account":data["subscription"]}));
    }
    Ok(rows)
}
pub fn check_account(row: &Value) -> Result<&'static str> {
    let provider = row["provider"].as_str().context("missing provider")?;
    let account = row["account"].as_str().context("missing selector")?;
    let profile = row["profile"].as_str();
    ensure!(
        selector(account) && profile.is_none_or(selector),
        "invalid saved selector"
    );
    let result = if provider == "azure" {
        read(
            "az",
            &[
                "account",
                "get-access-token",
                "--subscription",
                account,
                "--query",
                "subscription",
                "-o",
                "tsv",
            ],
        )
    } else {
        verified(&Login {
            provider: provider.into(),
            account: Some(account.into()),
            profile: profile.map(String::from),
            subscription: None,
            check: true,
        })
    };
    Ok(match result {
        Ok(id) if id == account => "verified",
        Ok(_) => "account_mismatch",
        Err(e) if e.is::<ExpiredAws>() => "reauthenticate",
        Err(_) => "unverified",
    })
}
pub fn list(root: &Path, check: bool) -> Result<()> {
    let mut rows = saved(root)?;
    if check {
        for row in &mut rows {
            row["auth"] = json!(check_account(row)?);
        }
    }
    println!(
        "{}",
        json!({"supported":rbox_fleet::CLOUDS,"accounts":rows,"capabilities":crate::managed::capabilities(),"credits":"unchecked"})
    );
    Ok(())
}

#[derive(Args)]
pub struct Enroll {
    /// Coordinator Rex label on the operator machine.
    #[arg(long)]
    on: String,
    /// Worker label on both machines. Omit to register the coordinator itself.
    #[arg(long)]
    host: Option<String>,
    #[arg(long)]
    provider: String,
    #[arg(long)]
    account: String,
    #[arg(long)]
    region: String,
    #[arg(long, requires = "host")]
    session: Option<String>,
}

pub fn enroll(root: &Path, r: Enroll) -> Result<()> {
    use crate::live;
    rbox_fleet::cloud(&r.provider)?;
    ensure!(
        selector(&r.account)
            && selector(&r.region)
            && selector(&r.on)
            && r.host.as_deref().is_none_or(selector),
        "invalid placement selector"
    );
    let hosts: Value = serde_json::from_slice(&live::output(
        "rex",
        &["hosts", "--json"],
        "Check Rex hosts",
    )?)?;
    let (ep, id) = live::resolve(&hosts, &r.on)?;
    let label = r.host.as_deref().unwrap_or(&r.on);
    let (target, target_id) = live::resolve(&hosts, label)?;
    if r.provider == "azure" {
        let saved: Value = serde_json::from_slice(
            &fs::read(root.join("azure-account")).context("run rbox login azure")?,
        )?;
        ensure!(
            saved["subscription"] == r.account,
            "wrong Azure subscription"
        );
        let name = label
            .strip_prefix("rbox-")
            .context("expected a managed rbox Azure host")?;
        ensure!(crate::valid_name(name), "invalid Azure name");
        let ws: crate::Workspace =
            serde_json::from_reader(fs::File::open(root.join(format!("{name}.json")))?)?;
        let b = &ws.binding;
        ensure!(
            b.host_id == target_id && b.resource_id.split('/').nth(2) == Some(r.account.as_str()),
            "wrong Azure binding"
        );
        live::check(label, &b.resource_id, Some(b))?;
        ensure!(
            read(
                "az",
                &[
                    "vm",
                    "show",
                    "--ids",
                    &b.resource_id,
                    "--query",
                    "location",
                    "-o",
                    "tsv"
                ]
            )? == r.region,
            "wrong Azure region"
        );
    } else {
        if let Some(name) = label.strip_prefix("rbox-")
            && crate::azure::valid(name)
            && root.join(label).join("cloud").is_file()
        {
            let state = crate::private_vm::invoke("check", name, &[])?;
            ensure!(
                state["provider"] == r.provider
                    && state["account"] == r.account
                    && state["region"] == r.region
                    && state["host_id"] == target_id,
                "managed cloud placement conflict"
            );
        }
        let path = root
            .join("accounts")
            .join(format!("{}-{}.json", r.provider, r.account));
        let data: Value = serde_json::from_slice(
            &fs::read(path).context("run rbox login for this account first")?,
        )?;
        let l = Login {
            provider: r.provider.clone(),
            account: Some(r.account.clone()),
            profile: data["profile"].as_str().map(String::from),
            subscription: None,
            check: true,
        };
        ensure!(verified(&l)? == r.account, "account changed");
        ensure!(
            live::rex(&target, &["api", "call", "server.status"])?["host_id"] == target_id,
            "host changed"
        );
    }
    let mut args = vec![
        "register",
        "--expect-coordinator",
        &id,
        "--provider",
        &r.provider,
        "--account",
        &r.account,
        "--region",
        &r.region,
    ];
    if let Some(host) = &r.host {
        args.extend(["--host", host, "--expect-host", &target_id]);
        if let Some(s) = &r.session {
            args.extend(["--session", s]);
        }
    } else {
        args.push("--coordinator");
    }
    // OpenSSH passes its remote command to a shell. Only send restricted identifiers.
    ensure!(
        args.iter().all(|s| !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.:".contains(&c))),
        "unsafe registration argument"
    );
    let cmd = format!(
        "export PATH=$HOME/.local/bin:$PATH; exec rbox-fleet {}",
        args.join(" ")
    );
    let alias = ep.strip_prefix("ssh://").context("expected SSH")?;
    ensure!(selector(alias), "invalid SSH alias");
    let response = live::output(
        "ssh",
        &[
            "-T",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oForwardAgent=no",
            "-oClearAllForwardings=yes",
            "-oConnectTimeout=20",
            alias,
            &cmd,
        ],
        "Check the coordinator's fleet CLI and worker link",
    )?;
    println!("{}", serde_json::from_slice::<Value>(&response)?);
    Ok(())
}

pub fn refresh_aws(root: &Path, account: &str) -> Result<()> {
    ensure!(
        account.len() == 12 && account.bytes().all(|c| c.is_ascii_digit()),
        "invalid AWS account"
    );
    let saved: Value = serde_json::from_slice(
        &fs::read(root.join(format!("accounts/aws-{account}.json")))
            .context("run rbox login aws first")?,
    )?;
    let profile = saved["profile"].as_str().unwrap_or("default");
    ensure!(
        selector(profile) && saved["account"] == account && saved["provider"] == "aws",
        "invalid AWS selector"
    );
    let l = Login {
        provider: "aws".into(),
        profile: Some(profile.into()),
        account: Some(account.into()),
        subscription: None,
        check: true,
    };
    let id = match verified(&l) {
        Err(e) if e.is::<ExpiredAws>() => {
            if !aws_sso(profile) && !configured(profile, "login_session") {
                return Err(e);
            }
            aws_signin(profile)?;
            verified(&l)?
        }
        result => result?,
    };
    ensure!(id == account, "AWS account changed");
    Ok(())
}
fn configured(profile: &str, key: &str) -> bool {
    read("aws", &["configure", "get", key, "--profile", profile]).is_ok_and(|s| !s.is_empty())
}
fn aws_sso(profile: &str) -> bool {
    configured(profile, "sso_session") || configured(profile, "sso_start_url")
}
fn aws_signin(profile: &str) -> Result<()> {
    let mut cmd = Command::new("aws");
    if aws_sso(profile) {
        cmd.arg("sso");
    }
    ensure!(
        cmd.args(["login", "--profile", profile])
            .stdout(std::io::stderr())
            .status()?
            .success(),
        "AWS login failed"
    );
    Ok(())
}
