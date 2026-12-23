//! Per-project domain policy. Exact DNS names only. Never persist request URLs,
//! credentials, bodies or paths in the blocked-host suggestions.
use super::*;
use std::collections::{BTreeSet, VecDeque};
use std::net::IpAddr;
use std::sync::{LazyLock, Mutex};
use tokio::sync::watch;
pub(super) static GROUPS: LazyLock<BTreeMap<String, Vec<String>>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("sources.json")).expect("built-in development registries")
});
pub(super) static DEFAULTS: LazyLock<BTreeSet<String>> =
    LazyLock::new(|| GROUPS.values().flatten().cloned().collect());

pub(super) struct Policy {
    defaults: watch::Sender<Arc<Sources>>,
    extras: watch::Sender<BTreeSet<String>>,
    mode: watch::Sender<Network>,
    denied: Mutex<VecDeque<String>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    expected_revision: u64,
    #[serde(default)]
    add: Vec<String>,
    #[serde(default)]
    remove: Vec<String>,
}
pub(super) fn domain(text: &str) -> Result<String, Fault> {
    let name = text.trim().trim_end_matches('.').to_ascii_lowercase();
    if !network::valid_name(&name)
        || name.parse::<IpAddr>().is_ok()
        || !name
            .rsplit('.')
            .next()
            .is_some_and(|s| s.len() >= 2 && s.as_bytes()[0].is_ascii_alphabetic())
        || [
            ".localhost",
            ".internal",
            ".local",
            ".home",
            ".lan",
            ".cluster",
            ".arpa",
            ".invalid",
            ".test",
            ".svc",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
    {
        return Err(Fault(
            StatusCode::BAD_REQUEST,
            "Use an exact public domain name without a URL, IP address or wildcard",
        ));
    }
    Ok(name)
}
impl Policy {
    fn new(w: &Workspace, defaults: watch::Sender<Arc<Sources>>) -> Self {
        Self {
            defaults,
            extras: watch::channel(w.extra_hosts.clone()).0,
            mode: watch::channel(w.settings.network).0,
            denied: Default::default(),
        }
    }
    pub(super) fn allowed(&self, mode: Network, host: &str) -> bool {
        if !network::valid_name(host) {
            return false;
        }
        let name = host.to_ascii_lowercase();
        if mode == Network::Public {
            return true;
        }
        if mode == Network::Offline {
            return false;
        }
        if self.defaults.borrow().domains.contains(&name) || self.extras.borrow().contains(&name) {
            return true;
        }
        if domain(&name).is_ok()
            && let Ok(mut log) = self.denied.lock()
        {
            log.retain(|item| item != &name);
            log.push_front(name);
            log.truncate(12);
        }
        false
    }
    pub(super) async fn revoked(&self, mode: Network, name: &str) {
        if mode == Network::Public {
            return std::future::pending().await;
        }
        let mut defaults = self.defaults.subscribe();
        let mut rx = self.extras.subscribe();
        loop {
            let included = defaults.borrow_and_update().domains.contains(name);
            let extra = rx.borrow_and_update().contains(name);
            if !included && !extra {
                return;
            }
            tokio::select! {
                event=rx.changed()=>if event.is_err(){return;},
                event=defaults.changed()=>if event.is_err(){return;},
            }
        }
    }
    pub(super) async fn mode_changed(&self, previous: Network) {
        let mut mode = self.mode.subscribe();
        if *mode.borrow_and_update() == previous {
            let _ = mode.changed().await;
        }
    }
    pub(super) fn set_mode(&self, mode: Network) {
        self.mode.send_replace(mode);
    }
    fn report(&self, w: &Workspace) -> Result<Value, Fault> {
        let log = self.denied.lock().map_err(|_| internal())?;
        let blocked = log
            .iter()
            .filter(|n| !w.extra_hosts.contains(*n) && !self.defaults.borrow().domains.contains(*n))
            .collect::<Vec<_>>();
        Ok(
            json!({"workspace_id":w.id,"network":w.settings.network,"revision":w.network_revision,
                "sandbox_id":w.sandbox,"generation":w.generation,"added":w.extra_hosts,"blocked":blocked}),
        )
    }
}
impl Hub {
    pub(super) fn policy(&self, w: &Workspace) -> Result<Arc<Policy>, Fault> {
        let mut all = self.policies.lock().map_err(|_| internal())?;
        Ok(all
            .entry(w.id)
            .or_insert_with(|| Arc::new(Policy::new(w, self.defaults.clone())))
            .clone())
    }
    pub(super) async fn hosts(
        &self,
        w: &mut Workspace,
        method: Method,
        body: Value,
    ) -> Result<Response, Fault> {
        let policy = self.policy(w)?;
        if method == Method::GET {
            let mut report = policy.report(w)?;
            if w.settings.vm() && self.guest_web.get().is_some() {
                let attached = match (w.sandbox, &self.registry) {
                    (Some(id), Some(store)) if w.ready => {
                        let row = store.sandbox(id).await.map_err(vm::fault)?;
                        row.request
                            .metadata
                            .get(goldenhoop_protocol::qemu::WEB_WORKSPACE)
                            == Some(&w.id.to_string())
                    }
                    _ => false,
                };
                report["web_attached"] = json!(attached);
                report["can_switch"] = json!(
                    attached
                        || (w.sandbox.is_none()
                            && (w.settings.machine || w.settings.project_mib.is_some())
                            && w.pending_disk.is_none())
                );
            }
            return Ok(Json(report).into_response());
        }
        if method != Method::PUT || w.settings.network != Network::Allowlist {
            return Err(Fault::conflict("Select the allowlist network mode first"));
        }
        let change: Change = serde_json::from_value(body).map_err(|_| invalid())?;
        if change.expected_revision != w.network_revision {
            return Err(Fault::conflict(
                "Network settings changed. Refresh before editing",
            ));
        }
        if change.add.len() + change.remove.len() > 64 {
            return Err(invalid());
        }
        let mut next = w.extra_hosts.clone();
        for item in change.remove {
            next.remove(&domain(&item)?);
        }
        for item in change.add {
            let value = domain(&item)?;
            if !self.defaults.borrow().domains.contains(&value) {
                next.insert(value);
            }
        }
        if next.len() > 128 {
            return Err(Fault::conflict(
                "Maximum 128 additional domains per project",
            ));
        }
        if next != w.extra_hosts {
            w.extra_hosts = next;
            w.network_revision = w.network_revision.checked_add(1).ok_or_else(invalid)?;
            self.update(w).await?;
            policy.extras.send_replace(w.extra_hosts.clone());
        }
        Ok(Json(policy.report(w)?).into_response())
    }
}
/// One process-wide snapshot shared by all connected projects. Store only
/// deltas so release updates can still supply new built-in package registries.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Overrides {
    revision: u64,
    added: BTreeSet<String>,
    removed: BTreeSet<String>,
}
pub(super) struct Sources {
    rules: Overrides,
    pub(super) domains: BTreeSet<String>,
}
impl Default for Sources {
    fn default() -> Self {
        Self {
            rules: Overrides::default(),
            domains: DEFAULTS.clone(),
        }
    }
}
impl Sources {
    fn checked(rules: Overrides) -> Result<Self, Fault> {
        if rules.added.len() + rules.removed.len() > 512 || !rules.added.is_disjoint(&rules.removed)
        {
            return Err(invalid());
        }
        for host in rules.added.iter().chain(&rules.removed) {
            if domain(host)? != *host {
                return Err(invalid());
            }
        }
        let mut domains = DEFAULTS.clone();
        domains.extend(rules.added.iter().cloned());
        domains.retain(|host| !rules.removed.contains(host));
        Ok(Self { rules, domains })
    }
    pub(super) fn groups(&self) -> BTreeMap<String, Vec<String>> {
        let mut groups = GROUPS.clone();
        for hosts in groups.values_mut() {
            hosts.retain(|host| self.domains.contains(host));
        }
        let custom: Vec<_> = self.domains.difference(&DEFAULTS).cloned().collect();
        if !custom.is_empty() {
            groups.insert("自定义".to_string(), custom);
        }
        groups
    }
    fn response(&self) -> Response {
        Json(json!({"revision":self.rules.revision,"added":self.rules.added,"removed":self.rules.removed,
         "domains":self.domains,"groups":self.groups()})).into_response()
    }
}
impl Hub {
    pub(in crate::plane) async fn load_sources(&self) -> Result<(), Fault> {
        let raw: Option<String> =
            sqlx::query_scalar("SELECT value FROM meta WHERE key='workbench.software-sources'")
                .fetch_optional(&self.db)
                .await?;
        if let Some(raw) = raw {
            let state = Sources::checked(serde_json::from_str(&raw).map_err(|_| internal())?)?;
            self.defaults.send_replace(Arc::new(state));
        }
        Ok(())
    }
}
impl Unified {
    pub(super) async fn software_sources(
        &self,
        hub: &Hub,
        req: Request<Body>,
    ) -> Result<Response, Fault> {
        if self.caller.is_some() {
            return Err(Fault(
                FORBIDDEN,
                "Only the administrator may manage default software sources",
            ));
        }
        if req.method() == Method::GET {
            return Ok(hub.defaults.borrow().response());
        }
        if req.method() != Method::PUT {
            return Err(invalid());
        }
        let input: Change = presets::json_body(req, 32 * 1024).await?;
        if input.add.len() + input.remove.len() > 64 {
            return Err(invalid());
        }
        let _guard = hub.defaults_lock.lock().await;
        let mut next = hub.defaults.borrow().rules.clone();
        if input.expected_revision != next.revision {
            return Err(Fault::conflict(
                "Network settings changed. Refresh before editing",
            ));
        }
        let remove = input
            .remove
            .iter()
            .map(|s| domain(s))
            .collect::<Result<BTreeSet<_>, _>>()?;
        let add = input
            .add
            .iter()
            .map(|s| domain(s))
            .collect::<Result<BTreeSet<_>, _>>()?;
        if !remove.is_disjoint(&add) {
            return Err(invalid());
        }
        for h in remove {
            next.added.remove(&h);
            if DEFAULTS.contains(&h) {
                next.removed.insert(h);
            }
        }
        for h in add {
            next.removed.remove(&h);
            if !DEFAULTS.contains(&h) {
                next.added.insert(h);
            }
        }
        next.revision = next.revision.checked_add(1).ok_or_else(invalid)?;
        let snapshot = Arc::new(Sources::checked(next)?);
        let record = serde_json::to_string(&snapshot.rules).map_err(|_| internal())?;
        self.store()?
            .update_software_sources(input.expected_revision, &record)
            .await
            .map_err(presets::store_fault)?;
        hub.defaults.send_replace(snapshot.clone());
        Ok(snapshot.response())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_exact_domain_names_are_valid() {
        assert_eq!(domain("Example.Org.").unwrap(), "example.org");
        for bad in [
            "",
            "127.0.0.1",
            "::1",
            "host:80",
            "*.example.org",
            ".com",
            "example.org/path",
            "https://example.org",
            "a.internal",
            "metadata.google.internal",
            "x.localhost",
            "example..net",
            "user@example.org",
            "svc.cluster.local",
            "one\ntwo.com",
        ] {
            assert!(domain(bad).is_err(), "{bad}");
        }
        let mut unique = BTreeSet::new();
        for name in GROUPS.values().flatten() {
            assert!(unique.insert(name));
            assert_eq!(&domain(name).unwrap(), name)
        }
        assert!(DEFAULTS.len() >= 150);
    }
    #[tokio::test]
    async fn existing_connection_observes_policy_and_revocation() {
        let policy = Policy {
            extras: watch::channel(BTreeSet::new()).0,
            mode: watch::channel(Network::Allowlist).0,
            defaults: watch::channel(Arc::new(Sources::default())).0,
            denied: Default::default(),
        };
        assert!(policy.allowed(Network::Allowlist, "PYPI.ORG"));
        let mut cut = std::pin::pin!(policy.mode_changed(Network::Allowlist));
        assert!(timeout(Duration::from_millis(10), &mut cut).await.is_err());
        policy.set_mode(Network::Offline);
        timeout(Duration::from_millis(100), &mut cut).await.unwrap();
        policy.set_mode(Network::Allowlist);
        let mut watch = std::pin::pin!(policy.revoked(Network::Allowlist, "pypi.org"));
        assert!(
            timeout(Duration::from_millis(10), &mut watch)
                .await
                .is_err()
        );
        let mut updated = Sources::default();
        updated.domains.remove("pypi.org");
        policy.defaults.send_replace(Arc::new(updated));
        timeout(Duration::from_millis(500), watch).await.unwrap();
        assert!(!policy.allowed(Network::Allowlist, "pypi.org"));
        assert!(!policy.allowed(Network::Offline, "pypi.org"));
        assert!(!policy.allowed(Network::Allowlist, "pypi.org.example.org"));
        assert!(!policy.allowed(Network::Allowlist, "example.org"));
        policy
            .extras
            .send_replace(BTreeSet::from(["example.org".into()]));
        assert!(policy.allowed(Network::Allowlist, "example.org"));
        assert!(!policy.allowed(Network::Allowlist, "other.example.org"));
        let mut wait = std::pin::pin!(policy.revoked(Network::Allowlist, "example.org"));
        assert!(timeout(Duration::from_millis(10), &mut wait).await.is_err());
        policy.extras.send_replace(BTreeSet::new());
        timeout(Duration::from_secs(1), wait).await.unwrap();
        assert!(!policy.allowed(Network::Allowlist, "example.org"));
    }
}
