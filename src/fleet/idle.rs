//! One daily shutdown opportunity, deferred until the entire dedicated fleet is idle.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Schedule {
    fleet: String,
    coordinator: String,
    machine: power::Machine,
    utc_minute: u64,
    enabled_at: u64,
}
fn due(now: u64, since: u64, minute: u64) -> bool {
    let Some(offset) = now.checked_sub(minute * 60) else {
        return false;
    };
    since < now - offset % 86400
}
fn can_shutdown(due: bool, active: bool, idle: u64) -> bool {
    due && !active && idle >= 1800
}
fn agent_running() -> Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let uid = fs::metadata("/proc/self")?.uid().to_string();
    let out = Command::new("/usr/bin/pgrep")
        .args(["-u", &uid, "-x", "claude|codex|rbox-runner"])
        .output()?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => anyhow::bail!("cannot confirm agent state"),
    }
}
pub(super) fn hold(root: &Path) -> Result<File> {
    let file = File::options()
        .create(true)
        .append(true)
        .open(root.join(".activity"))?;
    file.lock_shared()?;
    file.set_modified(SystemTime::now())?;
    Ok(file)
}
pub(super) fn check(root: &Path, apply: bool, verify: bool) -> Result<()> {
    let cfg: Schedule = serde_json::from_reader(File::open(root.join(".idle-policy"))?)?;
    let (project, fleet) = layout::split_name(&cfg.fleet)?;
    ensure!(
        cfg.utc_minute < 1440
            && valid(&cfg.coordinator)
            && placement::component(&cfg.machine.group),
        "invalid schedule"
    );
    let pool: power::Pool = serde_json::from_reader(File::open(
        root.join(format!(".power-{project}-{fleet}.pool")),
    )?)?;
    let all = states(root)?;
    let s = all
        .iter()
        .find(|s| s.name == cfg.fleet)
        .context("unknown fleet")?;
    pool.validate(s, 0)?;
    ensure!(
        s.host_id == cfg.machine.host_id
            && identity("")? == s.host_id
            && !pool.machines.contains_key(&cfg.coordinator),
        "wrong coordinator"
    );
    if verify {
        power::verify_idle(&pool, s, &cfg.coordinator, &cfg.machine)?;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let up = fs::read_to_string("/proc/uptime")?
        .split('.')
        .next()
        .context("uptime")?
        .parse::<u64>()?;
    let since = cfg.enabled_at.max(now.saturating_sub(up));
    let activity = File::options()
        .create(true)
        .append(true)
        .open(root.join(".activity"))?;
    let active = match activity.try_lock() {
        Ok(()) => {
            agent_running()?
                || all
                    .iter()
                    .any(|f| f.tasks.values().any(|t| t.result.is_none()))
        }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(e) => return Err(e.into()),
    };
    if active && apply {
        activity.set_modified(SystemTime::now())?;
    }
    let idle = activity
        .metadata()?
        .modified()?
        .elapsed()
        .unwrap_or_default()
        .as_secs();
    let shutdown = can_shutdown(due(now, since, cfg.utc_minute), active, idle);
    if apply && shutdown {
        // The caller holds the fleet lock throughout. Never stop the controller first.
        power::scale(&pool, s, 0)?;
        ensure!(!agent_running()?, "agent started during worker drain");
        power::stop_controller(&pool, &cfg.coordinator, &cfg.machine)?;
    }
    show(
        json!({"active":active,"idle_seconds":idle,"due":due(now,since,cfg.utc_minute),"shutdown":shutdown,"apply":apply}),
    )
}
#[test]
fn live_lock_releases_on_exit() {
    let tmp = tempfile::tempdir().unwrap();
    let chat = hold(tmp.path()).unwrap();
    let probe = File::options()
        .append(true)
        .open(tmp.path().join(".activity"))
        .unwrap();
    assert!(matches!(
        probe.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(chat);
    probe.try_lock().unwrap();
}
#[test]
fn daily_boundary() {
    let day = 86400 * 10;
    assert!(!due(day + 599, day, 10));
    assert!(due(day + 600, day, 10));
    assert!(due(day + 86410, day, 10));
    assert!(!due(day + 86410, day + 601, 10));
    assert!(due(day + 86400 + 600, day + 601, 10));
}

#[test]
fn waits_for_idle_after_cutoff() {
    assert!(!can_shutdown(false, false, 3600));
    assert!(!can_shutdown(true, true, 86400));
    assert!(!can_shutdown(true, false, 1799));
    assert!(can_shutdown(true, false, 1800));
}
