//! Informational only. Neither the cache nor dashboard notes are used by provisioning.
use crate::{accounts, azure, billing, cloud};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, io::IsTerminal, path::Path, thread};
use time::{Date, OffsetDateTime};

#[derive(clap::Args, Clone)]
pub struct Options {
    /// Show only this provider.
    provider: Option<String>,
    /// Select one account.
    #[arg(long)]
    account: Option<String>,
    /// Ignore the five-minute provider cache.
    #[arg(long, conflicts_with = "offline")]
    refresh: bool,
    /// Read saved information without contacting providers.
    #[arg(long)]
    offline: bool,
    #[arg(long)]
    json: bool,
    /// Save a dated dashboard balance for a single provider account.
    #[arg(
        long,
        requires = "provider",
        conflicts_with = "offline",
        group = "record"
    )]
    record_usd: Option<f64>,
    /// Save a Blaxel dashboard balance in native credits.
    #[arg(
        long,
        requires = "provider",
        conflicts_with = "offline",
        group = "record"
    )]
    record_credits: Option<f64>,
    /// Optional expiry date of the dashboard balance.
    #[arg(long, requires = "record")]
    expires: Option<String>,
    /// Optional short label for this dashboard balance.
    #[arg(long, requires = "record")]
    label: Option<String>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Credit {
    usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    credits: Option<f64>,
    source: String,
    observed: i64,
    expires: Option<String>,
    label: String,
}
#[derive(Serialize, Deserialize)]
struct Row {
    provider: String,
    account: String,
    profile: Option<String>,
    auth: String,
    checked: Option<i64>,
    billing_url: String,
    credit: Option<Credit>,
    cached: bool,
    #[serde(default)]
    vms: Option<Vms>,
    #[serde(default)]
    discovered: bool,
}
fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}
fn day(ts: i64) -> String {
    OffsetDateTime::from_unix_timestamp(ts)
        .map(|t| t.date().to_string())
        .unwrap_or_default()
}
fn valid_amount(n: f64) -> bool {
    n.is_finite() && (0.0..1e15).contains(&n)
}
fn live_credit(p: &str, a: &str, profile: Option<&str>) -> Option<Credit> {
    let (amount, unit, expiry, label) = match p {
        "azure" => {
            let v = azure::balances(a).ok()?;
            let b = &v["estimated"];
            (
                b["value"].as_f64()?,
                b["currency"].clone(),
                v["expiration"].clone(),
                "estimated",
            )
        }
        "aws" => {
            let raw = cloud::run(
                "aws",
                &[
                    "freetier",
                    "get-account-plan-state",
                    "--profile",
                    profile.unwrap_or("default"),
                    "--region",
                    "us-east-1",
                    "--output",
                    "json",
                    "--no-cli-pager",
                ],
            )
            .ok()?;
            let v: Value = serde_json::from_str(&raw).ok()?;
            if v["accountId"] != a {
                return None;
            }
            let b = &v["accountPlanRemainingCredits"];
            (
                b["amount"].as_f64()?,
                b["unit"].clone(),
                v["accountPlanExpirationDate"].clone(),
                "Free Tier only",
            )
        }
        _ => return None,
    };
    if unit != "USD" || !valid_amount(amount) {
        return None;
    }
    Some(Credit {
        usd: Some(amount),
        credits: None,
        source: "provider".into(),
        observed: now(),
        expires: expiry
            .as_str()
            .and_then(|s| s.get(..10))
            .and_then(|s| parse_date(s).ok()),
        label: label.into(),
    })
}
fn parse_date(s: &str) -> Result<String> {
    Ok(Date::parse(s, &time::format_description::well_known::Iso8601::DEFAULT)?.to_string())
}
#[derive(Serialize, Deserialize)]
struct Vms {
    running: usize,
    total: usize,
}
fn power(root: &Path, account: &str) -> Option<Vms> {
    let bindings: Vec<_> = fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()?.to_str()? != "json" {
                return None;
            }
            let ws: crate::Workspace = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
            ws.binding
                .resource_id
                .starts_with(&format!("/subscriptions/{account}/resourceGroups/"))
                .then_some(ws.binding)
        })
        .collect();
    if bindings.is_empty() {
        return None;
    }
    let raw = cloud::invoke(
        std::process::Command::new("az")
            .args(["vm", "show", "-d", "-o", "json", "--ids"])
            .args(bindings.iter().map(|b| &b.resource_id)),
        None,
        12,
    )
    .ok()?;
    let response: Value = serde_json::from_str(&raw).ok()?;
    let vms = response
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(&response));
    if bindings.iter().any(|b| {
        !vms.iter()
            .any(|v| v["vmId"] == b.vm_id && v["powerState"].is_string())
    }) || vms.len() != bindings.len()
    {
        return None;
    }
    Some(Vms {
        running: vms
            .iter()
            .filter(|v| v["powerState"] == "VM running")
            .count(),
        total: bindings.len(),
    })
}
fn fetch(root: &Path, row: &Value, mut r: Row) -> Row {
    r.auth = accounts::check_account(row).unwrap_or("unverified").into();
    r.checked = Some(now());
    if r.auth == "verified" {
        if r.provider == "gcp"
            && let Some(link) = billing::project_link(&r.account)
        {
            r.billing_url = link
        }
        thread::scope(|s| {
            let vms = s.spawn(|| {
                if r.provider == "azure" {
                    power(root, &r.account)
                } else {
                    None
                }
            });
            r.credit = live_credit(&r.provider, &r.account, r.profile.as_deref());
            r.vms = vms.join().ok().flatten();
        });
    }
    r
}
fn load(dir: &Path, o: &Options, row: &Value) -> Result<Row> {
    let p = cloud::text(row, "provider")?;
    let a = cloud::text(row, "account")?;
    let profile = row["profile"].as_str();
    rbox_fleet::cloud(p)?;
    ensure!(
        accounts::selector(a) && profile.is_none_or(accounts::selector),
        "invalid saved account"
    );
    let folder = dir.join(p).join(a);
    fs::create_dir_all(&folder)?;
    let cache = folder.join(format!("{}.cache", profile.unwrap_or("default")));
    let note = folder.join("dashboard");
    let saved = fs::read(&cache)
        .ok()
        .and_then(|s| serde_json::from_slice::<Row>(&s).ok())
        .filter(|r| r.provider == p && r.account == a && r.profile.as_deref() == profile);
    let mut r = Row {
        provider: p.into(),
        account: a.into(),
        profile: profile.map(str::to_owned),
        auth: "unchecked".into(),
        checked: None,
        billing_url: billing::link(p).0.into(),
        credit: None,
        cached: false,
        vms: None,
        discovered: false,
    };
    if let Some(mut old) = saved.filter(|r| {
        o.offline
            || (!o.refresh
                && o.record_usd.or(o.record_credits).is_none()
                && r.checked.is_some_and(|t| (0..300).contains(&(now() - t))))
    }) {
        old.cached = true;
        r = old;
    } else if !o.offline {
        r = fetch(dir.parent().unwrap(), row, r);
        cloud::write(&cache, serde_json::to_vec(&r)?)?;
    }
    r.discovered = row["discovered"] == true;
    if let Some(amount) = o.record_usd.or(o.record_credits) {
        ensure!(
            o.record_credits.is_none() || p == "blaxel",
            "native credits require Blaxel"
        );
        ensure!(p != "azure", "Azure uses the provider billing balance");
        ensure!(
            r.auth == "verified" && valid_amount(amount),
            "need a verified account and a nonnegative amount"
        );
        let label = o.label.as_deref().unwrap_or("dashboard");
        ensure!(
            label.len() <= 48 && label.bytes().all(|c| c.is_ascii_graphic() || c == b' '),
            "use a short plain label"
        );
        let credit = Credit {
            usd: o.record_usd,
            credits: o.record_credits,
            source: "dashboard".into(),
            observed: now(),
            expires: o.expires.as_deref().map(parse_date).transpose()?,
            label: label.into(),
        };
        ensure!(
            p != "gcp" || r.billing_url.ends_with("/credits"),
            "verify the linked billing account first"
        );
        cloud::write(&note, serde_json::to_vec(&(&r.billing_url, credit))?)?;
    }
    if let Ok(data) = fs::read(&note) {
        let (url, c): (String, Credit) = serde_json::from_slice(&data)?;
        if url == r.billing_url && (r.credit.is_none() || p == "aws") {
            r.credit = Some(c)
        }
    }
    Ok(r)
}
fn money(n: f64) -> String {
    let value = format!("{n:.2}");
    let (whole, decimal) = value.split_once('.').unwrap();
    let mut s = String::from("$");
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            s.push(',')
        }
        s.push(c);
    }
    format!("{s}.{decimal}")
}
fn short(s: &str) -> String {
    if s.len() > 21 {
        format!("{}…{}", &s[..10], &s[s.len() - 7..])
    } else {
        s.into()
    }
}
fn render(rows: &[Row], missing: &[&str]) {
    if rows.is_empty() && missing.is_empty() {
        println!("No matching accounts. Run rbox login <provider>.");
        return;
    }
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let paint = |code: &str, s: &str| {
        if color {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    };
    let cached = rows
        .iter()
        .filter(|r| r.cached)
        .filter_map(|r| r.checked)
        .min();
    let age = cached
        .map(|t| {
            format!(
                "   ·   oldest cached check {}m ago",
                (now() - t).max(0) / 60
            )
        })
        .unwrap_or_default();
    println!(
        "\n  {}   {} of {} verified{age}\n",
        paint("1", "rbox"),
        rows.iter().filter(|r| r.auth == "verified").count(),
        rows.len()
    );
    let width = if rows.len() == 1 {
        rows[0].account.len().max(21)
    } else {
        21
    };
    println!(
        "  {:11} {:width$} {:12} {:>15}   Expires",
        "Provider", "Account", "Access", "Balance"
    );
    for r in rows {
        let state = match r.auth.as_str() {
            "verified" => "verified",
            "account_mismatch" => "mismatch",
            "reauthenticate" => "expired",
            "unchecked" => "unchecked",
            _ => "unverified",
        };
        let a = if rows.len() == 1 {
            r.account.clone()
        } else {
            short(&r.account)
        };
        let mut details = vec![];
        if r.discovered {
            details.push("CLI login".into());
        }
        if r.provider == "vercel" {
            details.push("user only".into());
        }
        if let Some(p) = &r.profile {
            details.push(format!("profile {p}"))
        }
        if let Some(v) = &r.vms {
            details.push(format!("{} of {} VMs running", v.running, v.total));
        }
        if state == "expired" {
            details.push(format!("rbox login {} --account {}", r.provider, r.account));
        }
        let mut amount = "unavailable".into();
        let mut expiry = "—".to_owned();
        if let Some(c) = &r.credit {
            if let Some(d) = &c.expires {
                expiry = d.clone()
            }
            amount = if c.expires.as_ref().is_some_and(|d| *d < day(now())) {
                "expired".into()
            } else {
                match (c.usd, c.credits) {
                    (Some(n), None) => money(n),
                    (None, Some(n)) => format!("{} cr", money(n).trim_start_matches('$')),
                    _ => "unavailable".into(),
                }
            };
            if c.source == "dashboard" {
                details.push(format!("snapshot {}", day(c.observed)))
            }
            if c.label != "dashboard" {
                details.push(c.label.clone())
            }
        }
        if r.credit.is_none() && state == "verified" {
            details.push(format!("rbox billing {} --open", r.provider));
        }
        let text = paint(
            if state == "verified" { "32" } else { "33" },
            &format!("{state:12}"),
        );
        println!(
            "  {:11} {a:width$} {text} {amount:>15}   {expiry}",
            r.provider
        );
        if !details.is_empty() {
            println!("  {:11} {}", "", paint("2", &details.join(" · ")))
        }
    }
    for p in missing {
        let suffix = match *p {
            "sprites" => " --account <fly-org>",
            "render" => " --account <workspace-id>",
            _ => "",
        };
        println!(
            "  {p:11} {:width$} {}",
            "not configured",
            paint("2", &format!("rbox login {p}{suffix}"))
        );
    }
    println!("\n  rbox status --refresh    rbox billing <provider> --open\n");
}
// Discovery is display-only. Never enroll a CLI default for provisioning.
fn discover(dir: &Path, p: &str, o: &Options) -> Option<Value> {
    let path = dir.join(format!("{p}.active"));
    let cached = fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<(i64, String)>(&b).ok());
    let account = if let Some((_, id)) = cached.filter(|(t, _)| {
        o.offline
            || (!o.refresh
                && o.record_usd.or(o.record_credits).is_none()
                && (0..300).contains(&(now() - t)))
    }) {
        id
    } else {
        if o.offline {
            return None;
        }
        let (bin, args): (&str, &[&str]) = match p {
            "blaxel" => ("bl", &["workspaces", "--current", "--skip-version-warning"]),
            "vercel" => ("vercel", &["whoami"]),
            _ => return None,
        };
        let id = cloud::invoke(
            std::process::Command::new(bin).args(args).current_dir("/"),
            None,
            8,
        )
        .ok()
        .filter(|v| accounts::selector(v))
        .unwrap_or_default();
        let _ = cloud::write(&path, serde_json::to_vec(&(now(), &id)).ok()?);
        id
    };
    accounts::selector(&account).then(|| json!({"provider":p,"account":account,"discovered":true}))
}
pub fn run(root: &Path, o: &Options) -> Result<()> {
    if let Some(p) = &o.provider {
        rbox_fleet::cloud(p)?;
    }
    let mut saved = accounts::saved(root)?;
    let dir = root.join("status");
    fs::create_dir_all(&dir)?;
    let mut missing = vec![];
    for &p in rbox_fleet::CLOUDS {
        if o.provider.as_deref().is_some_and(|filter| filter != p)
            || saved.iter().any(|v| v["provider"] == p)
        {
            continue;
        }
        if matches!(p, "blaxel" | "vercel")
            && let Some(row) = discover(&dir, p, o)
        {
            saved.push(row);
        } else if o.account.is_none() {
            missing.push(p);
        }
    }
    saved.retain(|r| {
        o.provider.as_ref().is_none_or(|p| r["provider"] == *p)
            && o.account.as_ref().is_none_or(|a| r["account"] == *a)
    });
    ensure!(
        o.record_usd.or(o.record_credits).is_none() || saved.len() == 1,
        "select one account using --account"
    );
    let tty = std::io::stdout().is_terminal()
        && !o.json
        && !o.offline
        && o.record_usd.or(o.record_credits).is_none();
    let mut preview = false;
    if tty {
        let cached = collect(
            &dir,
            &saved,
            &Options {
                offline: true,
                ..o.clone()
            },
        )?;
        let needs_check = o.refresh
            || cached
                .iter()
                .any(|r| r.checked.is_none_or(|t| !(0..300).contains(&(now() - t))));
        if needs_check && !cached.is_empty() {
            if cached.iter().any(|r| r.cached) {
                print!("\x1b7");
                render(&cached, &missing);
                preview = true;
            }
            eprint!("  Checking provider accounts…");
        }
    }
    let rows = collect(&dir, &saved, o)?;
    if o.json {
        println!(
            "{}",
            json!({"accounts":rows,"unconfigured":missing,"workload_eligibility":"unverified"})
        )
    } else {
        if tty {
            if preview {
                print!("\x1b8\x1b[J")
            } else {
                eprint!("\r\x1b[K")
            }
        }
        render(&rows, &missing)
    }
    Ok(())
}
fn collect(dir: &Path, saved: &[Value], o: &Options) -> Result<Vec<Row>> {
    let mut rows = vec![];
    for chunk in saved.chunks(8) {
        thread::scope(|s| -> Result<()> {
            let jobs: Vec<_> = chunk
                .iter()
                .map(|row| s.spawn(|| load(dir, o, row)))
                .collect();
            for j in jobs {
                rows.push(
                    j.join()
                        .map_err(|_| anyhow::anyhow!("status worker failed"))??,
                );
            }
            Ok(())
        })?;
    }
    rows.sort_by_key(|r| {
        (
            rbox_fleet::CLOUDS.iter().position(|p| *p == r.provider),
            r.account.clone(),
        )
    });
    Ok(rows)
}
