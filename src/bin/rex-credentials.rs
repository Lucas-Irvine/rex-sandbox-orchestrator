//! Opt-in AWS credential_process on a dedicated Azure worker. Never log response bodies.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{IsTerminal, Write},
    process::{Command, Stdio},
};

#[derive(Deserialize)]
struct Config {
    audience: String,
    role: String,
}
impl Config {
    fn session(&self) -> Result<&str> {
        let app = self.audience.strip_prefix("api://").context("audience")?;
        ensure!(
            app.len() == 36
                && app
                    .bytes()
                    .enumerate()
                    .all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit()
                    }),
            "app id"
        );
        let (account, role) = self
            .role
            .strip_prefix("arn:aws:iam::")
            .and_then(|x| x.split_once(":role/"))
            .context("role")?;
        ensure!(
            account.len() == 12 && account.bytes().all(|b| b.is_ascii_digit()),
            "account"
        );
        let name = role.strip_suffix("-bedrock").context("invalid role")?;
        ensure!(
            name.strip_prefix("rbox-").is_some_and(|s| s.len() <= 24
                && s.starts_with(|c: char| c.is_ascii_lowercase())
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')),
            "invalid name"
        );
        Ok(name)
    }
}
#[derive(Deserialize)]
struct Response {
    #[serde(rename = "AssumeRoleWithWebIdentityResult")]
    result: Exchange,
}
#[derive(Deserialize)]
struct Exchange {
    #[serde(rename = "Credentials")]
    credentials: Credentials,
}
#[derive(Deserialize, serde::Serialize)]
#[serde(rename_all = "PascalCase")]
struct Credentials {
    access_key_id: String,
    secret_access_key: String,
    session_token: String,
    expiration: String,
}
fn parse(xml: &[u8]) -> Result<Value> {
    let parsed: Response = quick_xml::de::from_reader(xml)?;
    let mut v = serde_json::to_value(parsed.result.credentials)?;
    ensure!(
        v.as_object()
            .unwrap()
            .values()
            .all(|x| x.as_str().is_some_and(|s| !s.is_empty())),
        "missing fields"
    );
    v["Version"] = json!(1);
    Ok(v)
}
fn request(args: &[&str], token: Option<&str>) -> Result<Vec<u8>> {
    let mut c = Command::new("/usr/bin/curl");
    c.env_clear()
        .args([
            "-q",
            "--fail",
            "--silent",
            "--noproxy",
            "*",
            "--max-time",
            "15",
            "--max-filesize",
            "131072",
            "--write-out",
            "%{http_code}",
        ])
        .args(args);
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(t) = token {
        child
            .stdin
            .take()
            .context("stdin")?
            .write_all(t.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    ensure!(out.status.success(), "exchange failed");
    Ok(out
        .stdout
        .strip_suffix(b"200")
        .context("unexpected status")?
        .to_vec())
}
fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let check = args == ["--check"];
    ensure!(
        check || (args.is_empty() && !std::io::stdout().is_terminal()),
        "use --check"
    );
    let cfg: Config = serde_json::from_reader(File::open(
        std::env::home_dir()
            .context("home")?
            .join(".config/rex-bedrock/federation.json"),
    )?)?;
    let session = cfg.session()?;
    let data = request(
        &[
            "--get",
            "-H",
            "Metadata:true",
            "--data-urlencode",
            "api-version=2018-02-01",
            "--data-urlencode",
            &format!("resource={}", cfg.audience),
            "http://169.254.169.254/metadata/identity/oauth2/token",
        ],
        None,
    )?;
    let metadata: Value = serde_json::from_slice(&data)?;
    let token = metadata["access_token"]
        .as_str()
        .filter(|t| !t.is_empty())
        .context("token")?;
    let response = request(
        &[
            "--data",
            "Action=AssumeRoleWithWebIdentity&Version=2011-06-15&DurationSeconds=3600",
            "--data-urlencode",
            &format!("RoleArn={}", cfg.role),
            "--data-urlencode",
            &format!("RoleSessionName={session}"),
            "--data-urlencode",
            "WebIdentityToken@-",
            "https://sts.us-east-1.amazonaws.com/",
        ],
        Some(token),
    )?;
    let v = parse(&response)?;
    if check {
        println!("Federated session acquired. Expires {}", v["Expiration"]);
    } else {
        println!("{v}");
    }
    Ok(())
}
fn main() {
    if run().is_err() {
        eprintln!("Federation unavailable. Verify the worker configuration and use --check.");
        std::process::exit(1)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scope() {
        let mut c = Config {
            audience: "api://11111111-1111-1111-1111-111111111111".into(),
            role: "arn:aws:iam::123456789012:role/rbox-test-bedrock".into(),
        };
        assert_eq!(c.session().unwrap(), "rbox-test");
        c.role.push_str("-admin");
        assert!(c.session().is_err());
        c.role = "arn:aws:iam::123456789012:role/rbox-../x-bedrock".into();
        assert!(c.session().is_err());
    }
    #[test]
    fn credentials() {
        let xml = r#"<AssumeRoleWithWebIdentityResponse xmlns="urn:sts"><AssumeRoleWithWebIdentityResult><Credentials><AccessKeyId>a</AccessKeyId><SecretAccessKey>b</SecretAccessKey><SessionToken>c</SessionToken><Expiration>d</Expiration></Credentials></AssumeRoleWithWebIdentityResult></AssumeRoleWithWebIdentityResponse>"#;
        let value = parse(xml.as_bytes()).unwrap();
        assert_eq!(
            value,
            json!({"Version":1,"AccessKeyId":"a","SecretAccessKey":"b","SessionToken":"c","Expiration":"d"})
        );
        assert!(parse(xml.replace("<SessionToken>c</SessionToken>", "").as_bytes()).is_err());
    }
}
