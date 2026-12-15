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
    extras: watch::Sender<BTreeSet<String>>,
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
    fn new(w: &Workspace) -> Self {
        Self {
            extras: watch::channel(w.extra_hosts.clone()).0,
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
        if DEFAULTS.contains(&name) || self.extras.borrow().contains(&name) {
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
        if mode == Network::Public || DEFAULTS.contains(name) {
            return std::future::pending().await;
        }
        let mut rx = self.extras.subscribe();
        while rx.borrow_and_update().contains(name) {
            if rx.changed().await.is_err() {
                break;
            }
        }
    }
    fn report(&self, w: &Workspace) -> Result<Value, Fault> {
        let log = self.denied.lock().map_err(|_| internal())?;
        let blocked = log
            .iter()
            .filter(|n| !w.extra_hosts.contains(*n))
            .collect::<Vec<_>>();
        Ok(
            json!({"workspace_id":w.id,"network":w.settings.network,"revision":w.network_revision,"added":w.extra_hosts,"blocked":blocked}),
        )
    }
}
impl Hub {
    pub(super) fn policy(&self, w: &Workspace) -> Result<Arc<Policy>, Fault> {
        let mut all = self.policies.lock().map_err(|_| internal())?;
        Ok(all
            .entry(w.id)
            .or_insert_with(|| Arc::new(Policy::new(w)))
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
            return Ok(Json(policy.report(w)?).into_response());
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
            if !DEFAULTS.contains(&value) {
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
            denied: Default::default(),
        };
        assert!(policy.allowed(Network::Allowlist, "PYPI.ORG"));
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
