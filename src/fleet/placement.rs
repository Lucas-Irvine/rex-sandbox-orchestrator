//! Placement is resolved before copying context or starting a command.
use super::*;
use std::collections::BTreeSet;

pub const CLOUDS: &[&str] = &[
    "azure",
    "aws",
    "gcp",
    "blaxel",
    "sprites",
    "render",
    "vercel",
    "freestyle",
];
pub fn cloud(s: &str) -> Result<()> {
    ensure!(
        CLOUDS.contains(&s),
        "unknown provider {s}. Choose one of {}",
        CLOUDS.join(", ")
    );
    Ok(())
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Filter {
    pub provider: Option<String>,
    pub account: Option<String>,
    pub region: Option<String>,
}
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    pub default_provider: Option<String>,
    pub allowed_providers: Vec<String>,
    pub automatic_fallback: bool,
    pub max_workers: Option<u16>,
    pub account: Option<String>,
    pub region: Option<String>,
}
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Agent {
    pub default: Option<String>,
    pub inference_provider: Option<String>,
}
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Scope {
    account: Option<String>,
    region: Option<String>,
}
impl Agent {
    pub fn program(&self) -> Result<&'static str> {
        match (self.default.as_deref(), self.inference_provider.as_deref()) {
            (Some("claude"), Some("bedrock")) => Ok("claude-bedrock"),
            (Some("claude"), Some("anthropic")) => Ok("claude"),
            (Some("codex"), Some("openai")) => Ok("codex"),
            _ => anyhow::bail!("choose claude/bedrock, claude/anthropic or codex/openai"),
        }
    }
}
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Policy {
    pub coordinator: Filter,
    pub workers: Settings,
    pub agent: Agent,
    pub providers: BTreeMap<String, Scope>,
}

#[derive(Debug, Default, Clone, clap::Args)]
pub(crate) struct Options {
    /// TOML policy. Explicit file only, never auto-loaded from a checkout.
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// Default worker provider, independent of the coordinator.
    #[arg(long)]
    pub provider: Option<String>,
    #[arg(long)]
    pub account: Option<String>,
    #[arg(long)]
    pub region: Option<String>,
    /// Count on the default provider or repeat PROVIDER:COUNT for mixed fleets.
    #[arg(long)]
    pub workers: Vec<String>,
    /// Print required placement and inventory shortages without contacting any host.
    #[arg(long)]
    pub plan: bool,
    #[arg(long,value_parser=clap::value_parser!(u16).range(1..=64))]
    pub max_workers: Option<u16>,
}

pub(crate) fn component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
impl Filter {
    fn validate(&self) -> Result<()> {
        if let Some(p) = &self.provider {
            cloud(p)?
        }
        for v in [&self.account, &self.region].into_iter().flatten() {
            ensure!(component(v), "invalid account or region")
        }
        Ok(())
    }
    pub fn matches(&self, w: &Worker) -> bool {
        self.provider.as_ref().is_none_or(|p| *p == w.provider)
            && self
                .region
                .as_ref()
                .is_none_or(|v| Some(v) == w.region.as_ref())
            && self
                .account
                .as_ref()
                .is_none_or(|v| Some(v) == w.account.as_ref())
    }
    pub fn permits(&self, actual: &Filter) -> bool {
        self.provider
            .as_ref()
            .is_none_or(|p| Some(p) == actual.provider.as_ref())
            && self
                .region
                .as_ref()
                .is_none_or(|v| Some(v) == actual.region.as_ref())
            && self
                .account
                .as_ref()
                .is_none_or(|v| Some(v) == actual.account.as_ref())
    }
}
pub(crate) type Counts = BTreeMap<String, u16>;

impl Options {
    pub fn parse(&self) -> Result<(Policy, Counts, u16)> {
        let mut p: Policy = match &self.config {
            Some(path) => toml::from_str(&fs::read_to_string(path)?)?,
            None => Policy::default(),
        };
        p.coordinator.validate()?;
        if p.agent != Agent::default() {
            p.agent.program()?;
        }
        let w = &mut p.workers;
        for (setting, flag) in [
            (&mut w.default_provider, &self.provider),
            (&mut w.account, &self.account),
            (&mut w.region, &self.region),
        ] {
            if let Some(x) = flag {
                ensure!(
                    setting.as_ref().is_none_or(|prev| prev == x),
                    "flag conflicts with fleet policy"
                );
                *setting = Some(x.clone());
            }
        }
        for value in &w.allowed_providers {
            cloud(value)?
        }
        ensure!(
            !w.automatic_fallback || !w.allowed_providers.is_empty(),
            "automatic fallback requires an explicit provider allowlist"
        );
        let mut counts = Counts::new();
        for spec in &self.workers {
            let (provider, amount) = match spec.split_once(':') {
                Some(pair) => pair,
                None => (
                    w.default_provider
                        .as_deref()
                        .context("--workers COUNT requires --provider or a configured default")?,
                    spec.as_str(),
                ),
            };
            cloud(provider)?;
            let n: u16 = amount.parse().context("invalid worker count")?;
            ensure!((1..=64).contains(&n), "worker count must be 1..64");
            ensure!(
                counts.insert(provider.into(), n).is_none(),
                "duplicate worker group"
            );
        }
        if w.default_provider.is_none() && counts.len() == 1 {
            w.default_provider = counts.keys().next().cloned()
        }
        let total: usize = counts.values().map(|n| usize::from(*n)).sum();
        ensure!(total <= 64, "at most 64 workers");
        if let (Some(flag), Some(limit)) = (self.max_workers, w.max_workers) {
            ensure!(flag == limit, "conflicting worker limits")
        }
        let max = self
            .max_workers
            .or(w.max_workers)
            .unwrap_or(4.max(total as u16));
        ensure!(
            (1..=64).contains(&max) && total <= usize::from(max),
            "worker limit must be 1..64 and cover all requested workers"
        );
        for (provider, scope) in &p.providers {
            p.requested(provider, scope.account.clone(), scope.region.clone())?;
        }
        for provider in counts.keys() {
            p.check_provider(provider)?
        }
        p.default_filter().validate()?;
        if let Some(v) = &p.workers.default_provider {
            p.check_provider(v)?;
        }
        Ok((p, counts, max))
    }
}

impl Policy {
    fn default_filter(&self) -> Filter {
        Filter {
            provider: self.workers.default_provider.clone(),
            account: self.workers.account.clone(),
            region: self.workers.region.clone(),
        }
    }
    pub fn check_provider(&self, provider: &str) -> Result<()> {
        cloud(provider)?;
        ensure!(
            self.workers.allowed_providers.is_empty()
                || self.workers.allowed_providers.iter().any(|p| p == provider),
            "provider {provider} excluded by fleet policy"
        );
        Ok(())
    }
    pub fn requested(
        &self,
        provider: &str,
        account: Option<String>,
        region: Option<String>,
    ) -> Result<Filter> {
        self.check_provider(provider)?;
        let limits = &self.workers;
        let scope = self.providers.get(provider).cloned().unwrap_or_default();
        let filter = Filter {
            provider: Some(provider.into()),
            account: account
                .or_else(|| scope.account.clone())
                .or_else(|| limits.account.clone()),
            region: region
                .or_else(|| scope.region.clone())
                .or_else(|| limits.region.clone()),
        };
        filter.validate()?;
        ensure!(
            scope
                .account
                .as_ref()
                .is_none_or(|a| Some(a) == filter.account.as_ref())
                && scope
                    .region
                    .as_ref()
                    .is_none_or(|a| Some(a) == filter.region.as_ref())
                && limits
                    .account
                    .as_ref()
                    .is_none_or(|a| Some(a) == filter.account.as_ref())
                && limits
                    .region
                    .as_ref()
                    .is_none_or(|r| Some(r) == filter.region.as_ref()),
            "account or region excluded by fleet policy"
        );
        Ok(filter)
    }
}

pub fn select<'a>(
    s: &'a State,
    key: Option<&str>,
    requested: Filter,
) -> Result<(&'a String, &'a Worker)> {
    let auto = requested.provider.as_deref() == Some("auto");
    let cfg = &s.policy.workers;
    ensure!(
        !auto || (cfg.automatic_fallback && key.is_none()),
        "auto scheduling is disabled or conflicts with a named worker"
    );
    let pinned = requested.provider.as_deref().filter(|_| !auto);
    let scoped = requested.account.is_some() || requested.region.is_some();
    ensure!(
        !auto || !scoped,
        "choose a specific cloud with --account or --region"
    );
    let automatic = cfg.automatic_fallback && pinned.is_none() && key.is_none() && !scoped;
    let provider = pinned.or_else(|| {
        if automatic || key.is_some() {
            None
        } else {
            cfg.default_provider.as_deref()
        }
    });
    if let Some(p) = provider
        && (p != "test" || s.policy != Policy::default())
    {
        s.policy.check_provider(p)?
    }
    let filter = Filter {
        provider: provider.map(str::to_string),
        account: requested.account,
        region: requested.region,
    };
    let mut candidates: Vec<_> = s
        .workers
        .iter()
        .filter(|(k, w)| {
            key.is_none_or(|v| v == *k)
                && filter.matches(w)
                && ((w.provider == "test" && w.host == "local" && s.policy == Policy::default())
                    || s.policy
                        .requested(&w.provider, None, None)
                        .is_ok_and(|limits| limits.matches(w)))
        })
        .collect();
    let clouds: BTreeSet<_> = candidates.iter().map(|(_, w)| &w.provider).collect();
    ensure!(
        automatic || clouds.len() <= 1,
        "ambiguous fleet. Choose --provider or --worker"
    );
    for (_, w) in &candidates {
        ensure!(
            !candidates
                .iter()
                .any(|(_, other)| w.provider == other.provider && w.account != other.account),
            "ambiguous account. Choose --account or --worker"
        )
    }
    candidates.sort_by_key(|(_, w)| {
        (
            cfg.default_provider.as_ref() != Some(&w.provider),
            cfg.allowed_providers.iter().position(|p| p == &w.provider),
        )
    });
    candidates
        .into_iter()
        .find(|(k, _)| !busy(s, k))
        .context("no eligible idle worker for this placement")
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Inventory {
    pub coordinator: Option<(String, Filter)>,
    pub hosts: BTreeMap<String, Worker>,
}
impl Inventory {
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join("inventory");
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        Ok(serde_json::from_reader(File::open(path)?)?)
    }
    pub fn save(&self, root: &Path) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer(&mut tmp, self)?;
        tmp.as_file().sync_all()?;
        tmp.persist(root.join("inventory"))?;
        Ok(())
    }
    pub fn allocate(&self, used: &BTreeSet<String>, spec: &Filter, n: u16) -> Result<Vec<Worker>> {
        let available: Vec<_> = self.hosts.values().filter(|w| spec.matches(w)).collect();
        let accounts: BTreeSet<_> = available.iter().map(|w| &w.account).collect();
        ensure!(accounts.len() <= 1, "choose --account for this provider");
        let selected: Vec<_> = available
            .into_iter()
            .filter(|w| !used.contains(&w.host_id))
            .take(usize::from(n))
            .cloned()
            .collect();
        ensure!(
            selected.len() == usize::from(n),
            "insufficient registered capacity for {:?}. Need {n}, found {}. No fallback or provisioning attempted",
            spec,
            selected.len()
        );
        Ok(selected)
    }
    pub fn check_coordinator(&self, policy: &Policy, id: &str) -> Result<()> {
        if let Some((pinned, placement)) = &self.coordinator {
            ensure!(
                id == pinned && policy.coordinator.permits(placement),
                "wrong coordinator server, cloud, account or region"
            );
        } else {
            ensure!(
                policy.coordinator == Filter::default(),
                "register this coordinator before targeting its provider"
            )
        }
        Ok(())
    }
}

pub fn occupied(root: &Path) -> Result<BTreeSet<String>> {
    Ok(states(root)?
        .into_iter()
        .flat_map(|s| s.workers.into_values().map(|w| w.host_id))
        .collect())
}
pub fn verify(w: &Worker) -> Result<()> {
    let (endpoint, id) = resolve(&w.host)?;
    ensure!(
        endpoint == w.endpoint && id == w.host_id,
        "registered host changed. Reconcile before use"
    );
    backend_session(&endpoint, Some(&w.session))?;
    Ok(())
}

#[derive(clap::Args)]
pub struct Register {
    #[arg(long)]
    pub expect_coordinator: Option<String>,
    #[arg(long, requires = "host")]
    pub expect_host: Option<String>,
    /// Omit for this coordinator.
    #[arg(
        long,
        required_unless_present = "coordinator",
        conflicts_with = "coordinator"
    )]
    pub host: Option<String>,
    #[arg(long)]
    pub coordinator: bool,
    #[arg(long)]
    pub provider: String,
    #[arg(long)]
    pub account: String,
    #[arg(long)]
    pub region: String,
    #[arg(long, requires = "host")]
    pub session: Option<String>,
}
#[derive(clap::Args)]
pub struct Allocate {
    /// Defaults to the current Rex fleet.
    #[arg(long)]
    pub fleet: Option<String>,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub provider: String,
    #[arg(long)]
    pub region: Option<String>,
    #[arg(long)]
    pub account: Option<String>,
    #[arg(long)]
    pub host: Option<String>,
}

pub fn register(root: &Path, r: Register) -> Result<()> {
    let mut inv = Inventory::load(root)?;
    let f = Filter {
        provider: Some(r.provider.clone()),
        account: Some(r.account.clone()),
        region: Some(r.region.clone()),
    };
    f.validate()?;
    let local = identity("")?;
    ensure!(
        r.expect_coordinator.as_ref().is_none_or(|id| id == &local),
        "unexpected coordinator"
    );
    inv.check_coordinator(&Policy::default(), &local)?;
    if let Some(host) = r.host {
        ensure!(
            host != "local" && valid(&host),
            "choose a dedicated Rex host"
        );
        let (endpoint, host_id) = resolve(&host)?;
        ensure!(
            r.expect_host.as_ref().is_none_or(|id| id == &host_id),
            "unexpected worker"
        );
        ensure!(local != host_id, "coordinator cannot join worker inventory");
        let session = backend_session(&endpoint, r.session.as_deref())?;
        let w = Worker {
            provider: r.provider,
            account: f.account,
            region: f.region,
            session,
            host_id,
            host: host.clone(),
            endpoint,
        };
        for old in inv.hosts.values() {
            ensure!(
                (old.host != host && old.host_id != w.host_id) || *old == w,
                "conflicting host registration"
            );
        }
        for s in states(root)? {
            for old in s
                .workers
                .values()
                .filter(|v| v.host_id == w.host_id || v.host == host)
            {
                ensure!(
                    old.host_id == w.host_id
                        && old.host == host
                        && old.provider == w.provider
                        && old.session == w.session
                        && old.endpoint == w.endpoint
                        && old
                            .account
                            .as_ref()
                            .is_none_or(|a| Some(a) == w.account.as_ref())
                        && old
                            .region
                            .as_ref()
                            .is_none_or(|a| Some(a) == w.region.as_ref()),
                    "conflicting fleet binding"
                );
            }
        }
        inv.hosts.insert(host.clone(), w);
        inv.save(root)?;
        show(json!(inv.hosts[&host]))
    } else {
        let record = (local, f);
        ensure!(
            inv.coordinator.as_ref().is_none_or(|v| v == &record),
            "different coordinator already registered"
        );
        inv.coordinator = Some(record);
        inv.save(root)?;
        show(json!(inv.coordinator))
    }
}

pub fn allocate(root: &Path, path: &Path, s: &mut State, r: Allocate) -> Result<()> {
    let inv = Inventory::load(root)?;
    inv.check_coordinator(&s.policy, &identity("")?)?;
    layout::check(s)?;
    let spec = s.policy.requested(&r.provider, r.account, r.region)?;
    if let Some(key) = &r.name {
        ensure!(valid(key), "invalid worker name");
        if let Some(w) = s.workers.get(key) {
            ensure!(
                spec.matches(w) && r.host.as_ref().is_none_or(|h| h == &w.host),
                "worker already bound"
            );
            verify(w)?;
            return show(json!({"worker":key,"binding":w,"created":false}));
        }
    }
    ensure!(
        s.workers.len() < s.max_workers as usize,
        "worker limit reached"
    );
    let used = occupied(root)?;
    let w = if let Some(host) = r.host {
        let item = inv.hosts.get(&host).context("host not registered")?;
        ensure!(
            spec.matches(item) && !used.contains(&item.host_id),
            "host unavailable for requested placement"
        );
        item.clone()
    } else {
        inv.allocate(&used, &spec, 1)?.remove(0)
    };
    verify(&w)?;
    let key = r.name.unwrap_or_else(|| {
        (1..=64)
            .map(|i| format!("{}-{i:02}", w.provider))
            .find(|k| !s.workers.contains_key(k))
            .unwrap()
    });
    s.workers.insert(key.clone(), w);
    save(path, s)?;
    show(json!({"worker":key,"binding":s.workers[&key],"created":true}))
}

pub fn configure(root: &Path, path: &Path, s: &mut State, config: &Path) -> Result<()> {
    let opts = Options {
        config: Some(config.into()),
        ..Default::default()
    };
    let (policy, _, _) = opts.parse()?;
    let inv = Inventory::load(root)?;
    layout::check(s)?;
    inv.check_coordinator(&policy, &s.host_id)?;
    let limit = policy.workers.max_workers.unwrap_or(s.max_workers);
    ensure!(
        s.workers.len() <= limit as usize,
        "detach excess workers first"
    );
    ensure!(
        !s.tasks.values().any(|t| t.result.is_none()),
        "wait for pending work"
    );
    for w in s.workers.values_mut() {
        if let Some(item) = inv.hosts.get(&w.host) {
            ensure!(
                item.host_id == w.host_id
                    && item.provider == w.provider
                    && item.session == w.session,
                "binding mismatch"
            );
            verify(item)?;
            *w = item.clone();
        } else {
            anyhow::bail!("register {} before applying policy", w.host)
        }
        ensure!(
            policy.requested(&w.provider, None, None)?.matches(w),
            "existing worker conflicts with new policy"
        );
    }
    s.policy = policy;
    s.max_workers = limit;
    save(path, s)?;
    show(json!({"policy":s.policy,"max_workers":limit}))
}

pub fn prepare(
    root: &Path,
    options: &Options,
    p: &Policy,
    counts: &Counts,
) -> Result<BTreeMap<String, Worker>> {
    let inv = Inventory::load(root)?;
    inv.check_coordinator(p, inv.coordinator.as_ref().map_or("", |v| &v.0))?;
    let mut used = occupied(root)?;
    let mut workers = BTreeMap::new();
    let mut shortages = Vec::new();
    for (provider, count) in counts {
        let filter = p.requested(provider, None, None)?;
        let selected = match inv.allocate(&used, &filter, *count) {
            Ok(v) => v,
            Err(e) => {
                shortages.push(e.to_string());
                continue;
            }
        };
        for (i, w) in selected.into_iter().enumerate() {
            ensure!(used.insert(w.host_id.clone()), "duplicate host ID");
            workers.insert(format!("{provider}-{:02}", i + 1), w);
        }
    }
    ensure!(shortages.is_empty(), "{}", shortages.join("\n"));
    if !options.plan {
        inv.check_coordinator(p, &identity("")?)?;
        for w in workers.values() {
            verify(w)?;
        }
    }
    Ok(workers)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn worker(p: &str, account: &str, id: &str) -> Worker {
        Worker {
            provider: p.into(),
            account: Some(account.into()),
            region: Some("west".into()),
            host: id.into(),
            endpoint: format!("ssh://{id}"),
            host_id: id.into(),
            session: format!("session:{id}"),
        }
    }
    fn mixed() -> State {
        let mut s:State=serde_json::from_value(json!({"name":"demo","max_workers":4,"coordinator":"c","host_id":"c","workers":{},"context":{},"tasks":{}})).unwrap();
        s.workers
            .insert("writer".into(), worker("azure", "sub", "a"));
        s.workers.insert("tester".into(), worker("aws", "org", "b"));
        s
    }
    fn filter(provider: &str) -> Filter {
        Filter {
            provider: Some(provider.into()),
            ..Default::default()
        }
    }
    #[test]
    fn explicit_and_implicit_routes() {
        let mut s = mixed();
        assert!(select(&s, None, Filter::default()).is_err());
        assert!(select(&s, None, filter("auto")).is_err());
        assert!(select(&s, Some("writer"), filter("aws")).is_err());
        s.policy.workers.default_provider = Some("azure".into());
        assert_eq!(select(&s, None, Filter::default()).unwrap().0, "writer");
        assert_eq!(
            select(&s, Some("tester"), Filter::default()).unwrap().0,
            "tester"
        );
        s.tasks.insert(
            "t".into(),
            Task {
                worker: "writer".into(),
                request: Value::Null,
                remote: String::new(),
                result: None,
            },
        );
        assert!(select(&s, None, Filter::default()).is_err());
        s.policy.workers.allowed_providers = vec!["azure".into(), "aws".into()];
        s.policy.workers.automatic_fallback = true;
        assert_eq!(select(&s, None, filter("auto")).unwrap().0, "tester");
        assert!(select(&s, None, filter("azure")).is_err());
        assert!(select(&s, Some("writer"), Filter::default()).is_err());
        s.policy.workers.allowed_providers.pop();
        assert!(select(&s, None, filter("auto")).is_err());
        assert!(select(&s, Some("tester"), Filter::default()).is_err());
    }
    #[test]
    fn account_pins_apply_to_named_workers_and_allocation() {
        let mut s = mixed();
        s.workers.insert("d".into(), worker("aws", "other", "d"));
        assert!(select(&s, None, filter("aws")).is_err());
        s.policy = toml::from_str("[providers.aws]\naccount='org'\nregion='west'").unwrap();
        assert_eq!(select(&s, None, filter("aws")).unwrap().0, "tester");
        assert!(select(&s, Some("d"), Filter::default()).is_err());
        assert!(
            s.policy
                .requested("aws", Some("other".into()), None)
                .is_err()
        );
        assert!(
            s.policy
                .requested("aws", None, Some("east".into()))
                .is_err()
        );
        let inv = Inventory {
            hosts: s.workers,
            ..Default::default()
        };
        let used = BTreeSet::new();
        assert!(inv.allocate(&used, &filter("aws"), 1).is_err());
        let f = s.policy.requested("aws", None, None).unwrap();
        assert!(inv.allocate(&used, &f, 2).is_err());
        assert!(inv.allocate(&BTreeSet::from(["b".into()]), &f, 1).is_err());
        assert_eq!(inv.allocate(&used, &f, 1).unwrap()[0].host, "b");
    }
    #[test]
    fn mixed_plan_never_borrows_or_mutates() {
        let root = tempfile::tempdir().unwrap();
        let mut inv = Inventory {
            hosts: mixed().workers,
            ..Default::default()
        };
        let opts = Options {
            plan: true,
            workers: vec!["azure:1".into(), "aws:1".into()],
            ..Default::default()
        };
        let (mut policy, counts, _) = opts.parse().unwrap();
        policy.coordinator = filter("azure");
        inv.save(root.path()).unwrap();
        assert!(prepare(root.path(), &opts, &policy, &counts).is_err());
        inv.coordinator = Some(("c".into(), filter("azure")));
        inv.save(root.path()).unwrap();
        let workers = prepare(root.path(), &opts, &policy, &counts).unwrap();
        assert_eq!(workers["aws-01"].host, "b");
        assert_eq!(workers["azure-01"].host, "a");
        assert!(occupied(root.path()).unwrap().is_empty());
        assert!(!root.path().join("projects").exists());
    }
    #[test]
    fn reject_bad_policies_and_counts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.toml");
        for text in [
            "[workers]\nautomatic_fallback=true",
            "[workers]\nunknown=1",
            "[providers.unknown]\naccount='x'",
            "[workers]\nallowed_providers=['aws']\ndefault_provider='azure'",
            "[agent]\ndefault='codex'\ninference_provider='bedrock'",
        ] {
            fs::write(&path, text).unwrap();
            assert!(
                Options {
                    config: Some(path.clone()),
                    ..Default::default()
                }
                .parse()
                .is_err()
            );
        }
        for groups in [
            vec!["10"],
            vec!["azure:0"],
            vec!["aws:64", "gcp:1"],
            vec!["aws:1", "aws:2"],
            vec!["fake:1"],
        ] {
            assert!(
                Options {
                    workers: groups.into_iter().map(String::from).collect(),
                    ..Default::default()
                }
                .parse()
                .is_err()
            );
        }
        for p in CLOUDS {
            let opts = Options {
                provider: Some(p.to_string()),
                workers: vec!["10".into()],
                ..Default::default()
            };
            let (_, counts, max) = opts.parse().unwrap();
            assert_eq!((counts[*p], max), (10, 10));
        }
    }
}
