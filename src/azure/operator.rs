//! Opt-in operator steps for private Azure fleets. No credentials are sent to a VM.
use super::{az, valid};
use crate::{
    Workspace,
    cloud::{run, text},
    live,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::Path, thread::sleep, time::Duration};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub(super) fn workspace(root: &Path, name: &str) -> Result<Workspace> {
    ensure!(valid(name), "invalid workspace");
    let ws: Workspace =
        serde_json::from_reader(fs::File::open(root.join(format!("{name}.json")))?)?;
    let label = format!("rbox-{name}");
    ensure!(
        ws.binding.label == label
            && ws.binding.endpoint == format!("ssh://{label}")
            && ws.binding.resource_id.starts_with("/subscriptions/"),
        "unexpected Azure binding"
    );
    Ok(ws)
}
fn owned(root: &Path, name: &str) -> Result<(Workspace, Value, String)> {
    let ws = workspace(root, name)?;
    let b = &ws.binding;
    let dir = root.join(&b.label);
    let plan: Value = serde_json::from_reader(fs::File::open(dir.join("plan"))?)?;
    let group = format!(
        "/subscriptions/{}/resourceGroups/{}",
        text(&plan, "subscription")?,
        text(&plan, "group")?
    );
    ensure!(
        dir.join("owned").is_file()
            && b.resource_id.eq_ignore_ascii_case(&format!(
                "{group}/providers/Microsoft.Compute/virtualMachines/{}",
                b.label
            )),
        "ownership mismatch"
    );
    live::check(&b.label, &b.resource_id, Some(b))?;
    Ok((ws, plan, group))
}
pub(super) fn ssh(host: &str, script: &str) -> Result<String> {
    run(
        "ssh",
        &[
            "-T",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oForwardAgent=no",
            "-oClearAllForwardings=yes",
            host,
            script,
        ],
    )
}
fn public_key(s: &str) -> bool {
    s.strip_prefix("ssh-ed25519 ").is_some_and(|v| {
        v.len() == 68
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
    })
}
pub fn link(root: &Path, coordinator: &str, worker: &str, port: u16) -> Result<()> {
    ensure!(coordinator != worker, "need two distinct machines");
    let (c, cp, _) = owned(root, coordinator)?;
    let (w, wp, group) = owned(root, worker)?;
    let coord = &c.binding.label;
    let label = &w.binding.label;
    let ns = text(&wp, "namespace")?;
    ensure!(
        cp["subscription"] == wp["subscription"]
            && crate::accounts::selector(ns)
            && c.binding.host_id != w.binding.host_id,
        "wrong subscription or target"
    );
    let scope =
        format!("{group}/providers/Microsoft.Relay/namespaces/{ns}/hybridConnections/rexssh");
    ensure!(
        az(&[
            "resource",
            "show",
            "--ids",
            &scope,
            "--api-version",
            "2026-01-01",
            "--query",
            "properties.requiresClientAuthorization"
        ])? == true,
        "Relay authentication required"
    );
    let raw = fs::read_to_string(root.join(label).join("hosts"))?;
    let pin = raw.trim();
    ensure!(
        pin.strip_prefix(&format!("{label} "))
            .is_some_and(public_key),
        "invalid host pin"
    );
    let mi = az(&[
        "vm",
        "show",
        "--ids",
        &c.binding.resource_id,
        "--query",
        "identity.principalId",
    ])?;
    let principal = mi.as_str().context("missing coordinator identity")?;
    ensure!(uuid(principal), "invalid principal");
    let public = ssh(
        coord,
        &format!(
            r#"set -eu
umask 077
mkdir -p ~/.ssh
cd ~/.ssh
test -e {label}.key || ssh-keygen -q -t ed25519 -N '' -C {coord} -f {label}.key
cut -d' ' -f1,2 {label}.key.pub"#
        ),
    )?;
    ensure!(public_key(&public), "invalid coordinator key");
    az(&[
        "role",
        "assignment",
        "create",
        "--assignee-object-id",
        principal,
        "--assignee-principal-type",
        "ServicePrincipal",
        "--role",
        "26baccc8-eea7-41f1-98f4-1762cc7f685d",
        "--scope",
        &scope,
    ])?;
    ssh(
        label,
        &format!(
            r#"set -eu
umask 077
key='restrict,pty {public} {coord}'
file=$HOME/.ssh/authorized_keys
grep -qxF "$key" "$file" || printf '\n%s\n' "$key" >> "$file""#
        ),
    )?;
    ssh(
        coord,
        &format!(
            r#"set -eu
umask 077
cd ~/.ssh
mkdir -p ~/.config/systemd/user
put() {{
 if test -e "$1"; then printf '%s' "$2" | cmp - "$1"; else printf '%s' "$2" > "$1"; fi
}}
put {label}.hosts '{pin}
'
put {label}.conf 'Host {label}
  HostName 127.0.0.1
  Port {port}
  User worker
  HostKeyAlias {label}
  UserKnownHostsFile ~/.ssh/{label}.hosts
  StrictHostKeyChecking yes
  IdentityFile ~/.ssh/{label}.key
  IdentitiesOnly yes
  ForwardAgent no
  BatchMode yes
  ConnectTimeout 12
  ServerAliveInterval 15
Host *
'
put ~/.config/systemd/user/{label}-sender.service '[Unit]
Description=Rex Relay client for {label}
StartLimitIntervalSec=0
[Service]
ExecStart=/opt/azbridge/azbridge -e sb://{ns}.servicebus.windows.net/ -L 127.0.0.1:{port}:rexssh
Restart=always
RestartSec=5
NoNewPrivileges=yes
[Install]
WantedBy=default.target
'
touch config
grep -qxF 'Include ~/.ssh/{label}.conf' config || printf '\nHost *\nInclude ~/.ssh/{label}.conf\n' >> config
systemctl --user daemon-reload
systemctl --user enable --now {label}-sender.service"#
        ),
    )?;
    let remote = |args: &str| {
        ssh(
            coord,
            &format!("export PATH=$HOME/.local/bin:$PATH; exec rex {args}"),
        )
    };
    for i in 0..18 {
        if let Ok(s) = remote(&format!("-S ssh://{label} api call server.status")) {
            let status: Value = serde_json::from_str(&s)?;
            ensure!(
                status["host_id"] == w.binding.host_id,
                "incorrect Rex server"
            );
            break;
        }
        ensure!(i < 17, "Relay not ready");
        sleep(Duration::from_secs(5));
    }
    let listing = || -> Result<Value> {
        let v: Value = serde_json::from_str(&remote("hosts --json")?)?;
        ensure!(v["home"]["this_machine"] == true, "local Rex home required");
        Ok(v)
    };
    if !listing()?["hosts"]
        .as_array()
        .context("hosts")?
        .iter()
        .any(|v| {
            v["host"]["label"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(label))
        })
    {
        let payload = json!({"host":{"label":label,"endpoints":[w.binding.endpoint],"host_id":w.binding.host_id}});
        let safe = payload.to_string().replace('\'', "'\"'\"'");
        remote(&format!("api call hosts.put '{safe}'"))?;
    }
    let (endpoint, id) = live::resolve(&listing()?, label)?;
    ensure!(
        endpoint == w.binding.endpoint && id == w.binding.host_id,
        "worker identity changed"
    );
    remote(&format!("hosts check {label} --json"))?;
    println!(
        "{}",
        json!({"worker":label,"coordinator":coord,"session":w.session_id})
    );
    Ok(())
}

#[derive(clap::Args)]
pub struct Window {
    #[arg(required = true)]
    names: Vec<String>,
    /// AWS CLI profile which already manages these roles.
    #[arg(long, default_value = "default")]
    profile: String,
    /// Allow billable inference on these VMs for 15 minutes. No dollar cap.
    #[arg(long = "approve-15-minutes", conflicts_with = "close")]
    approve: bool,
    #[arg(long)]
    close: bool,
}
fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
fn trust(account: &str, identity: &Value, current: &Value) -> Result<()> {
    let tenant = text(identity, "tenantId")?;
    let worker = text(identity, "principalId")?;
    let issuer = format!("sts.windows.net/{tenant}/");
    let key = format!("{issuer}:aud");
    let sub = format!("{issuer}:sub");
    let aud = text(&current["Statement"][0]["Condition"]["StringEquals"], &key)?;
    ensure!(
        uuid(tenant) && uuid(worker) && aud.strip_prefix("api://").is_some_and(uuid),
        "invalid identity"
    );
    let expected = json!({"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Federated":format!("arn:aws:iam::{account}:oidc-provider/{issuer}")},"Action":"sts:AssumeRoleWithWebIdentity","Condition":{"StringEquals":{(key):aud,(sub):worker}}}]});
    ensure!(*current == expected, "unexpected role trust");
    Ok(())
}
fn inference(account: &str, cutoff: &str) -> Value {
    let model = "anthropic.claude-opus-5-6";
    let profile = format!("arn:aws:bedrock:us-east-1:{account}:inference-profile/us.{model}");
    let resources = ["us-east-1", "us-east-2", "us-west-2"]
        .map(|r| format!("arn:aws:bedrock:{r}::foundation-model/{model}"));
    let actions = [
        "bedrock:InvokeModel",
        "bedrock:InvokeModelWithResponseStream",
    ];
    let until = json!({"aws:CurrentTime":cutoff});
    json!({"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":actions,"Resource":profile,"Condition":{"DateLessThan":until}},{"Effect":"Allow","Action":actions,"Resource":resources,"Condition":{"DateLessThan":until,"ArnEquals":{"bedrock:InferenceProfileArn":profile}}}]})
}
pub fn window(root: &Path, w: &Window) -> Result<()> {
    ensure!(crate::accounts::selector(&w.profile), "profile");
    let aws = |args: &[&str]| -> Result<Value> {
        let raw = run(
            "aws",
            &[
                args,
                &[
                    "--profile",
                    &w.profile,
                    "--region",
                    "us-east-1",
                    "--output",
                    "json",
                    "--no-cli-pager",
                ],
            ]
            .concat(),
        )?;
        if raw.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_str(&raw)?)
    };
    let caller = aws(&["sts", "get-caller-identity"])?;
    let account = text(&caller, "Account")?;
    ensure!(
        account.len() == 12 && account.bytes().all(|b| b.is_ascii_digit()),
        "invalid account"
    );
    let mut roles = std::collections::BTreeMap::new();
    for name in &w.names {
        let b = workspace(root, name)?.binding;
        let vm = az(&["vm", "show", "--ids", &b.resource_id])?;
        ensure!(
            vm["vmId"] == b.vm_id && vm["name"] == b.label,
            "VM replaced"
        );
        let role = format!("{}-bedrock", b.label);
        let get = |op: &str| aws(&["iam", op, "--role-name", &role]);
        let current = get("get-role")?;
        let r = &current["Role"];
        ensure!(
            r["Tags"]
                .as_array()
                .context("role tags")?
                .iter()
                .any(|tag| tag["Key"] == "Project" && tag["Value"] == "rex-sandbox-orchestrator"),
            "unmanaged role"
        );
        trust(account, &vm["identity"], &r["AssumeRolePolicyDocument"])?;
        ensure!(
            get("list-attached-role-policies")?["AttachedPolicies"] == json!([]),
            "unexpected attached policies"
        );
        let inline = get("list-role-policies")?;
        let names = inline["PolicyNames"]
            .as_array()
            .context("missing policy list")?;
        ensure!(
            names.iter().all(|v| v == "FleetTrial"),
            "unexpected inline policy"
        );
        ensure!(
            !w.approve || names.is_empty(),
            "close previous window first"
        );
        roles.insert(role, !names.is_empty());
    }
    let cutoff = (OffsetDateTime::now_utc() + time::Duration::minutes(15))
        .replace_nanosecond(0)?
        .format(&Rfc3339)?;
    let policy = inference(account, &cutoff).to_string();
    let mut results = Vec::new();
    for (role, exists) in roles {
        if w.approve {
            aws(&[
                "iam",
                "put-role-policy",
                "--role-name",
                &role,
                "--policy-name",
                "FleetTrial",
                "--policy-document",
                &policy,
            ])
            .context("grant incomplete. Inspect all roles and close the trial")?;
        }
        if w.close && exists {
            aws(&[
                "iam",
                "delete-role-policy",
                "--role-name",
                &role,
                "--policy-name",
                "FleetTrial",
            ])?;
        }
        results.push(json!({"role":role,"present":w.approve||(!w.close&&exists),"requested_expiry":w.approve.then_some(&cutoff)}));
    }
    println!("{}", Value::Array(results));
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_profile() {
        let v = inference("123456789012", "deadline");
        assert!(!v.to_string().contains('*'));
        let s = &v["Statement"];
        for row in s.as_array().unwrap() {
            assert_eq!(
                row["Condition"]["DateLessThan"]["aws:CurrentTime"],
                "deadline"
            );
        }
        assert_eq!(
            s[1]["Condition"]["ArnEquals"]["bedrock:InferenceProfileArn"],
            s[0]["Resource"]
        );
        assert_eq!(s[1]["Resource"].as_array().unwrap().len(), 3);
    }
}

#[cfg(test)]
mod trust_tests {
    use super::*;
    #[test]
    fn exact_subject_and_audience() {
        let account = "123456789012";
        let tenant = "11111111-1111-1111-1111-111111111111";
        let worker = "22222222-2222-2222-2222-222222222222";
        let app = "33333333-3333-3333-3333-333333333333";
        let identity = json!({"tenantId":tenant,"principalId":worker});
        let issuer = format!("sts.windows.net/{tenant}/");
        let mut policy = json!({"Version":"2012-10-17","Statement":[{
            "Effect":"Allow","Principal":{"Federated":format!("arn:aws:iam::{account}:oidc-provider/{issuer}")},
            "Action":"sts:AssumeRoleWithWebIdentity",
            "Condition":{"StringEquals":{(format!("{issuer}:aud")):format!("api://{app}"),(format!("{issuer}:sub")):worker}}
        }]});
        trust(account, &identity, &policy).unwrap();
        assert!(trust("111111111111", &identity, &policy).is_err());
        policy["Statement"][0]["Condition"]["StringEquals"][format!("{issuer}:sub")] = json!("*");
        assert!(trust(account, &identity, &policy).is_err());
    }
}
