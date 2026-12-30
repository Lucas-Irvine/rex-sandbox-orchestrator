//! Azure VM power operations from the coordinator's managed identity.
use super::*;
use std::{
    io::Write,
    process::Stdio,
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    pub group: String,
    pub uuid: String,
    pub size: String,
    pub host_id: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pool {
    pub coordinator: String,
    pub subscription: String,
    pub fleet: String,
    pub until: u64,
    pub machines: BTreeMap<String, Machine>,
}
fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
impl Pool {
    pub(super) fn validate(&self, s: &State, n: usize) -> Result<()> {
        ensure!(
            s.host_id == self.coordinator
                && self.fleet == s.name
                && self.machines.len() == s.workers.len()
                && !s.workers.is_empty()
                && n <= s.workers.len(),
            "wrong Azure pool"
        );
        ensure!(
            n == 0 || now()? < self.until,
            "Azure start approval expired. Renew with rbox init"
        );
        ensure!(
            placement::component(&self.subscription),
            "invalid subscription"
        );
        for w in s.workers.values() {
            let m = self.machines.get(&w.host).context("unapproved worker")?;
            ensure!(
                w.provider == "azure"
                    && w.account.as_ref() == Some(&self.subscription)
                    && w.host_id == m.host_id
                    && valid(&w.host)
                    && placement::component(&m.group)
                    && placement::component(&m.uuid)
                    && placement::component(&m.size),
                "worker changed"
            );
        }
        Ok(())
    }
}
fn curl(url: &str, token: Option<&str>, post: bool) -> Result<Vec<u8>> {
    let mut c = Command::new("curl");
    c.args([
        "-q",
        "--silent",
        "--fail",
        "--max-time",
        "25",
        "--noproxy",
        "*",
        "--proto",
        "=http,https",
    ]);
    if post {
        c.args(["-X", "POST", "-d", ""]);
    }
    if token.is_some() {
        c.args(["--header", "@-"]);
    } else {
        c.args(["-H", "Metadata:true"]);
    }
    let mut child = c
        .arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    if let Some(t) = token {
        ensure!(
            !t.is_empty() && !t.contains(['\r', '\n']),
            "invalid metadata response"
        );
        writeln!(child.stdin.take().unwrap(), "Authorization: Bearer {t}")?;
    }
    let out = child.wait_with_output()?;
    ensure!(
        out.status.success(),
        "Azure request failed. Check VM identity, scoped permissions and network"
    );
    Ok(out.stdout)
}
pub(super) fn scale(pool: &Pool, s: &State, n: usize) -> Result<()> {
    pool.validate(s, n)?;
    operate(pool, s, Some(n))
}
fn operate(pool: &Pool, s: &State, target: Option<usize>) -> Result<()> {
    let auth = identity_token()?;
    let token = Some(auth.as_str());
    let mut jobs = vec![];
    for (i, w) in s.workers.values().enumerate() {
        let m = &pool.machines[&w.host];
        let base = format!(
            "https://management.azure.com/subscriptions/{}/resourceGroups/{}/providers/Microsoft.Compute/virtualMachines/{}",
            pool.subscription, m.group, w.host
        );
        let state = state(&base, m, token)?;
        let Some(n) = target else { continue };
        let on = i < n;
        let goal = if on {
            "PowerState/running"
        } else {
            "PowerState/deallocated"
        };
        if state == goal {
            continue;
        }
        ensure!(
            matches!(
                state.as_str(),
                "PowerState/running" | "PowerState/stopped" | "PowerState/deallocated"
            ),
            "VM changing state"
        );
        jobs.push((base, m, on, goal));
    }
    for (base, _, on, _) in &jobs {
        if *on {
            ensure!(now()? < pool.until, "start approval expired");
        }
        let op = if *on { "start" } else { "deallocate" };
        curl(&format!("{base}/{op}?api-version=2024-11-01"), token, true)?;
    }
    let start = Instant::now();
    for (base, m, _, goal) in jobs {
        while state(&base, m, token)? != goal {
            ensure!(
                start.elapsed() < Duration::from_secs(240),
                "power change pending, inspect Azure"
            );
            sleep(Duration::from_secs(4));
        }
    }
    Ok(())
}
fn state(base: &str, m: &Machine, token: Option<&str>) -> Result<String> {
    let vm: Value = serde_json::from_slice(&curl(
        &format!("{base}?api-version=2024-11-01&$expand=instanceView"),
        token,
        false,
    )?)?;
    let p = &vm["properties"];
    ensure!(
        p["vmId"] == m.uuid && p["hardwareProfile"]["vmSize"] == m.size,
        "VM replaced or resized"
    );
    Ok(p["instanceView"]["statuses"]
        .as_array()
        .context("missing VM status")?
        .iter()
        .filter_map(|v| v["code"].as_str())
        .find(|c| c.starts_with("PowerState/"))
        .context("missing power state")?
        .to_string())
}

/// Bind one project to two dedicated, already registered cloud machines.
pub(super) fn host(root: &Path, pool: Pool, launch: bool) -> Result<()> {
    let (project, fleet) = layout::split_name(&pool.fleet)?;
    ensure!(
        project != "default" && fleet == "build" && pool.machines.len() == 2,
        "expected PROJECT/build with two workers"
    );
    let id = identity("")?;
    ensure!(id == pool.coordinator, "coordinator changed");
    let inventory = placement::Inventory::load(root)?;
    let (_, scope) = inventory
        .coordinator
        .as_ref()
        .context("enroll the Azure coordinator first")?;
    ensure!(
        scope.provider.as_deref() == Some("azure")
            && scope.account.as_ref() == Some(&pool.subscription),
        "wrong Azure account"
    );
    let path = root.join(format!("{project}.{fleet}.json"));
    let config = root.join(format!(".power-{project}-{fleet}.pool"));
    let existing = path.try_exists()?;
    let s = if existing {
        load(&path)?
    } else {
        let occupied = placement::occupied(root)?;
        let mut workers = BTreeMap::new();
        for (key, host) in ["writer", "tester"].into_iter().zip(pool.machines.keys()) {
            let w = inventory
                .hosts
                .get(host)
                .context("register both Azure workers first")?;
            ensure!(
                !occupied.contains(&w.host_id),
                "worker belongs to another fleet"
            );
            workers.insert(key.to_string(), w.clone());
        }
        let mut policy: Policy = toml::from_str(include_str!("../../examples/azure.toml"))?;
        policy.coordinator = scope.clone();
        policy.workers.account = Some(pool.subscription.clone());
        policy.workers.region = scope.region.clone();
        policy.workers.max_workers = Some(2);
        State {
            registered_only: false,
            name: pool.fleet.clone(),
            host_id: id.clone(),
            chat_launcher: None,
            policy,
            workers,
            max_workers: 2,
            coordinator: String::new(),
            layout: None,
            context: Default::default(),
            tasks: Default::default(),
            requested: Default::default(),
        }
    };
    pool.validate(&s, 2)?;
    inventory.check_coordinator(&s.policy, &id)?;
    ensure!(
        s.host_id == id
            && s.chat_launcher.is_none()
            && s.policy.agent.program()? == "claude-bedrock"
            && ["writer", "tester"]
                .iter()
                .all(|k| s.workers.contains_key(*k) && !busy(&s, k)),
        "requires idle Bedrock writer and tester"
    );
    if launch {
        operate(&pool, &s, None).context("check the VM power role before starting chat")?;
    }
    finish(root, &path, s, launch, Some((&config, &pool)))
}

pub(super) fn registered(
    root: &Path,
    project: &str,
    provider: &str,
    expected: &str,
    roles: [&String; 2],
    launch: bool,
) -> Result<()> {
    cloud(provider)?;
    let name = format!("{project}/build");
    layout::split_name(&name)?;
    ensure!(project != "default", "choose a project");
    let id = identity("")?;
    ensure!(id == expected, "unexpected Rex coordinator");
    let inv = placement::Inventory::load(root)?;
    let mut policy = Policy::default();
    policy.coordinator.provider = Some(provider.into());
    inv.check_coordinator(&policy, &id)?;
    policy.coordinator = inv
        .coordinator
        .as_ref()
        .context("register coordinator first")?
        .1
        .clone();
    policy.agent.default = Some("claude".into());
    policy.agent.inference_provider = Some("bedrock".into());
    let path = root.join(format!("{project}.build.json"));
    let existing = path.try_exists()?;
    let mut used = placement::occupied(root)?;
    let mut s = if existing {
        let s = load(&path)?;
        ensure!(
            s.registered_only
                && s.name == name
                && s.host_id == id
                && s.policy.coordinator == policy.coordinator
                && s.workers.len() == 2,
            "existing fleet differs"
        );
        s
    } else {
        State {
            name,
            host_id: id.clone(),
            registered_only: true,
            policy,
            workers: Default::default(),
            chat_launcher: None,
            max_workers: 2,
            coordinator: String::new(),
            layout: None,
            context: Default::default(),
            tasks: Default::default(),
            requested: Default::default(),
        }
    };
    used.insert(id);
    for (key, p) in ["writer", "tester"].into_iter().zip(roles) {
        cloud(p)?;
        let filter = Filter {
            provider: Some(p.clone()),
            ..Default::default()
        };
        let w = if existing {
            let w = s.workers.get(key).context("missing role")?;
            ensure!(
                filter.matches(w) && inv.hosts.get(&w.host) == Some(w) && !busy(&s, key),
                "worker changed or busy"
            );
            w.clone()
        } else {
            let w = inv.allocate(&used, &filter, 1)?.remove(0);
            used.insert(w.host_id.clone());
            if !s.policy.workers.allowed_providers.contains(p) {
                s.policy.workers.allowed_providers.push(p.clone());
            }
            w
        };
        placement::verify(&w)?;
        s.workers.insert(key.into(), w);
    }
    finish(root, &path, s, launch, None)
}

fn finish(
    root: &Path,
    path: &Path,
    mut s: State,
    launch: bool,
    power: Option<(&Path, &Pool)>,
) -> Result<()> {
    let (project, _) = layout::split_name(&s.name)?;
    let id = s.host_id.clone();
    let existing = path.try_exists()?;
    let base = root.join("projects").join(project);
    let repo = base.join("repo");
    if existing {
        layout::check(&s)?;
        ensure!(
            repo.join(".git").is_dir()
                && project::git(&repo, &["status", "--porcelain"])?.is_empty(),
            "need clean project"
        );
    } else {
        ensure!(!base.try_exists()?, "project already exists");
        dir(&repo)?;
        project::git(&repo, &["init", "-b", "main"])?;
        project::git(
            &repo,
            &["commit", "--allow-empty", "-m", "Initialize project"],
        )?;
        let layout = layout::create(root, &s.name, &id, None, &[])?;
        s.coordinator = layout.block.clone();
        rex("", &["block", "rename", &layout.block, "Coordinator"])?;
        s.layout = Some(layout);
        save(path, &s)?;
    }
    if let Some((config, pool)) = power {
        save(config, pool)?;
    }
    let l = layout::check(&s)?;
    let mut block = Value::Null;
    if launch {
        let label = "Coordinator chat";
        if let Some(b) = layout::blocks(l)?.iter().find(|b| b["label"] == label) {
            block = b["block_id"].clone();
        } else {
            let exe = std::env::current_exe()?;
            let mut args = vec![
                "run",
                "-b",
                &l.block,
                "--split=below",
                "--ratio",
                "75",
                "--label",
                label,
                "--json",
                "--shell=none",
                "--",
                exe.to_str().context("path")?,
            ];
            if embedded() {
                args.push("fleet");
            }
            args.extend(["chat", &s.name]);
            let response = api("", &args)?;
            block = response["block_ids"][0].clone();
        }
    }
    show(
        json!({"fleet":s.name,"coordinator":s.policy.coordinator.provider,"layout":l,"chat_block":block,"start_before":power.map(|(_,pool)|pool.until)}),
    )
}

fn identity_token() -> Result<String> {
    let auth: Value = serde_json::from_slice(&curl(
        "http://169.254.169.254/metadata/identity/oauth2/token?api-version=2018-02-01&resource=https%3A%2F%2Fmanagement.azure.com%2F",
        None,
        false,
    )?)?;
    let token = String::from(
        auth["access_token"]
            .as_str()
            .context("managed identity unavailable")?,
    );

    Ok(token)
}
pub(super) fn verify_idle(pool: &Pool, s: &State, label: &str, m: &Machine) -> Result<()> {
    operate(pool, s, None)?;
    let auth = identity_token()?;
    let base = format!(
        "https://management.azure.com/subscriptions/{}/resourceGroups/{}/providers/Microsoft.Compute/virtualMachines/{}",
        pool.subscription, m.group, label
    );
    ensure!(
        state(&base, m, Some(&auth))? == "PowerState/running",
        "unexpected controller state"
    );
    Ok(())
}
pub(super) fn stop_controller(pool: &Pool, label: &str, m: &Machine) -> Result<()> {
    let auth = identity_token()?;
    let base = format!(
        "https://management.azure.com/subscriptions/{}/resourceGroups/{}/providers/Microsoft.Compute/virtualMachines/{}",
        pool.subscription, m.group, label
    );
    ensure!(
        state(&base, m, Some(&auth))? == "PowerState/running",
        "unexpected controller state"
    );
    curl(
        &format!("{base}/deallocate?api-version=2024-11-01"),
        Some(&auth),
        true,
    )?;
    Ok(())
}
