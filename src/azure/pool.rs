//! Operator-side lease for dedicated, already enrolled VMs. No guest-provided ARM paths.
use super::{az, setup, valid};
use crate::{Workspace, cloud::run};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

#[derive(clap::Args)]
pub struct Pool {
    coordinator: String,
    /// Fleet in project/window form.
    fleet: String,
    /// Dedicated workspaces whose power state this lease may change.
    #[arg(required=true,num_args=1..=16)]
    workers: Vec<String>,
    #[arg(long,value_parser=clap::value_parser!(u32).range(1..=120))]
    minutes: u32,
}
fn parse<'a>(line: &'a str, allowed: &[String]) -> Result<(&'a str, Vec<&'a str>)> {
    let mut parts = line.split_whitespace();
    let nonce = parts.next().context("no id")?;
    ensure!(
        nonce.len() == 24 && nonce.bytes().all(|b| b.is_ascii_hexdigit()),
        "bad id"
    );
    let hosts: Vec<_> = parts.collect();
    ensure!(
        hosts.len() == allowed.len()
            && hosts.iter().enumerate().all(|(i, h)| {
                let label = h.trim_start_matches(['+', '-']);
                h.len() == label.len() + 1
                    && allowed.iter().any(|a| a == label)
                    && !hosts[..i].iter().any(|prev| &prev[1..] == label)
            }),
        "pool mismatch"
    );
    Ok((nonce, hosts))
}
fn power(root: &Path, name: &str, on: bool) -> Result<()> {
    let w: Workspace = serde_json::from_reader(fs::File::open(root.join(format!("{name}.json")))?)?;
    let b = w.binding;
    let dir = root.join(&b.label);
    ensure!(
        b.label == format!("rbox-{name}") && dir.join("owned").is_file(),
        "unknown VM"
    );
    let plan: Value = serde_json::from_reader(fs::File::open(dir.join("plan"))?)?;
    let sub = crate::cloud::text(&plan, "subscription")?;
    let group = crate::cloud::text(&plan, "group")?;
    let id = &b.resource_id;
    ensure!(id.eq_ignore_ascii_case(&format!("/subscriptions/{sub}/resourceGroups/{group}/providers/Microsoft.Compute/virtualMachines/{}",b.label)),"resource mismatch");
    let v = az(&[
        "vm",
        "show",
        "-d",
        "--ids",
        id,
        "--query",
        "[vmId,powerState,hardwareProfile.vmSize]",
    ])?;
    ensure!(v[0] == b.vm_id && v[2] == plan["size"], "VM changed");
    let state = v[1].as_str().context("unknown power")?;
    if state == if on { "VM running" } else { "VM deallocated" } {
        return Ok(());
    }
    ensure!(
        matches!(state, "VM stopped" | "VM running" | "VM deallocated"),
        "VM changing state"
    );
    if on {
        setup::funding(sub)?;
    }
    let op = if on { "start" } else { "deallocate" };
    eprintln!("{op} {name}");
    run(
        "az",
        &["vm", op, "--ids", id, "--only-show-errors", "-o", "none"],
    )?;
    Ok(())
}
pub fn serve(root: &Path, p: &Pool) -> Result<()> {
    let mut names = p.workers.clone();
    names.sort();
    names.dedup();
    ensure!(
        valid(&p.coordinator)
            && names.len() == p.workers.len()
            && names.iter().all(|n| valid(n) && n != &p.coordinator),
        "invalid dedicated pool"
    );
    let (project, fleet) = p.fleet.split_once('/').context("project/fleet required")?;
    ensure!(valid(project) && valid(fleet), "bad fleet");
    let c = super::operator::workspace(root, &p.coordinator)?;
    crate::live::check(&c.binding.label, &c.binding.resource_id, Some(&c.binding))?;
    let lock = fs::File::options()
        .create(true)
        .append(true)
        .open(root.join("azure-pool.lock"))?;
    lock.try_lock().context("another lease is active")?;
    let prefix = format!("cd ~/.local/share/rbox/fleets && f=.power-{project}-{fleet}");
    let ssh =
        |script: &str| super::operator::ssh(&c.binding.label, &format!("{prefix} && {script}"));
    let until = Instant::now() + Duration::from_secs(p.minutes as u64 * 60);
    let mut starts = names.len() * 3;
    eprintln!(
        "Power lease active for {} minutes. Dedicated hosts: {:?}",
        p.minutes, names
    );
    while Instant::now() < until {
        let line = ssh(
            r#"for i in $(seq 1 15); do if test -f "$f.req" && test "$(( $(date +%s) - $(stat -c %Y "$f.req") ))" -lt 60; then head -c 1024 "$f.req"; break; fi; sleep 1; done"#,
        )?;
        if line.is_empty() {
            continue;
        }
        let (nonce, hosts) = parse(&line, &names)?;
        let count = hosts.iter().filter(|h| h.starts_with('+')).count();
        let result = (|| -> Result<()> {
            ensure!(
                count <= starts && (count == 0 || Instant::now() < until),
                "start request budget exhausted"
            );
            starts -= count;
            std::thread::scope(|scope| -> Result<()> {
                let jobs: Vec<_> = hosts
                    .iter()
                    .map(|h| scope.spawn(move || power(root, &h[1..], h.starts_with('+'))))
                    .collect();
                for j in jobs {
                    j.join().map_err(|_| anyhow::anyhow!("worker failure"))??;
                }
                Ok(())
            })
        })();
        let status = if let Err(e) = result {
            eprintln!("{e}");
            "failed"
        } else {
            "ok"
        };
        eprintln!("{nonce} {status}");
        ssh(&format!(
            r#"test "$(cut -c1-24 "$f.req")" = {nonce} && rm "$f.req" && echo '{nonce} {status}' > "$f.ack""#
        ))?;
    }
    Ok(())
}
#[test]
fn only_pinned_workers() {
    let a = ["one".into(), "two".into()];
    for x in [
        "+one -one",
        "-one +other",
        "+one",
        "++one -two",
        "one -two",
        "-one +two;id",
    ] {
        assert!(parse(&format!("0123456789abcdef01234567 {x}"), &a).is_err());
    }
    assert!(parse("0123456789abcdef01234567 +two -one", &a).is_ok());
}
