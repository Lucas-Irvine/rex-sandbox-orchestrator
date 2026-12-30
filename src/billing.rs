//! Operator only. Never upload billing data or convert a balance into a spending grant.
use super::*;
use std::{path::Path, process::Command};
#[derive(clap::Args)]
pub struct Options {
    /// Provider names. Defaults to all eight.
    providers: Vec<String>,
    /// Open billing in the default browser. Confirm the account in each tab.
    #[arg(long)]
    open: bool,
    /// Read the saved Azure subscription's credit summary and resolve GCP billing links.
    #[arg(long)]
    check: bool,
    #[arg(long)]
    json: bool,
}
pub fn link(provider: &str) -> (&'static str, &'static str) {
    match provider {
        "azure" => (
            "https://portal.azure.com/#blade/Microsoft_Azure_Billing/ModernBillingMenuBlade/Overview",
            "Billing profile > Payment methods > Azure credits. Check VM, storage, IP, Relay and bandwidth.",
        ),
        "aws" => (
            "https://console.aws.amazon.com/billing/home#/credits",
            "Open grant details and check Bedrock model eligibility separately from EC2 and EBS.",
        ),
        "gcp" => (
            "https://console.cloud.google.com/billing",
            "Select billing account > Credits. Check Compute Engine, disk and network SKUs.",
        ),
        "blaxel" => (
            "https://app.blaxel.ai/",
            "Select workspace billing. Check sandbox compute, storage and overages.",
        ),
        "sprites" => (
            "https://fly.io/dashboard",
            "Select organization > Billing. Check Sprites eligibility.",
        ),
        "render" => (
            "https://dashboard.render.com/billing",
            "Confirm workspace and sandbox usage.",
        ),
        "vercel" => (
            "https://vercel.com/dashboard/billing",
            "Confirm team and Sandbox usage.",
        ),
        "freestyle" => (
            "https://dash.freestyle.sh/",
            "Select team billing. Check VM time and retained storage.",
        ),
        _ => unreachable!(),
    }
}
fn gcp_link(root: &Path) -> Option<String> {
    let mut files = fs::read_dir(root.join("accounts"))
        .ok()?
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().starts_with("gcp-"));
    let row: Value = serde_json::from_reader(File::open(files.next()?.path()).ok()?).ok()?;
    let project = row["account"].as_str()?;
    if files.next().is_some() || !accounts::selector(project) || project.starts_with('-') {
        return None;
    }
    project_link(project)
}
pub fn project_link(project: &str) -> Option<String> {
    let billing = cloud::run(
        "gcloud",
        &[
            "billing",
            "projects",
            "describe",
            project,
            "--quiet",
            "--format=value(billingAccountName)",
        ],
    )
    .ok()?;
    let id = billing.strip_prefix("billingAccounts/")?;
    if id.len() != 20 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return None;
    }
    Some(format!(
        "https://console.cloud.google.com/billing/{id}/credits"
    ))
}
fn balance(root: &Path) -> Result<Value> {
    let row: Value = serde_json::from_reader(File::open(root.join("azure-account"))?)?;
    let sub = cloud::text(&row, "subscription")?;
    ensure!(
        sub.len() == 36 && sub.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'),
        "subscription"
    );
    azure::balances(sub)
}
pub fn list(root: &Path, o: &Options) -> Result<()> {
    let mut rows = vec![];
    for p in &o.providers {
        rbox_fleet::cloud(p)?;
    }
    for &p in rbox_fleet::CLOUDS {
        if !o.providers.is_empty() && !o.providers.iter().any(|s| s == p) {
            continue;
        }
        let (page, note) = link(p);
        let url = if p == "gcp" && o.check {
            gcp_link(root)
        } else {
            None
        }
        .unwrap_or_else(|| page.into());
        let summary = if o.check && p == "azure" {
            balance(root).unwrap_or(json!({"status":"unavailable"}))
        } else {
            Value::Null
        };
        if !o.json {
            println!("{p}  {url}\n  {note}");
            if !summary.is_null() {
                println!("  {summary}");
            }
        }
        rows.push(json!({"provider":p,"url":url,"balance":summary,"workload_eligibility":"unverified","review":note}));
    }
    if o.json {
        println!("{}", json!(rows));
    } else {
        println!(
            "Workload eligibility needs review for each service. Confirm the signed-in account and grant expiration."
        );
    }
    if o.open {
        for row in rows {
            let bin = if cfg!(target_os = "macos") {
                "/usr/bin/open"
            } else {
                "xdg-open"
            };
            ensure!(
                Command::new(bin)
                    .arg(cloud::text(&row, "url")?)
                    .status()?
                    .success(),
                "could not open billing page"
            );
        }
    }
    Ok(())
}
#[test]
fn every_cloud_has_billing() {
    for p in rbox_fleet::CLOUDS {
        let (url, note) = link(p);
        assert!(url.starts_with("https://") && !note.is_empty());
    }
}
