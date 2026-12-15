//! Caller-specific task discovery shared by the API, gateway, clients and MCP.
//! Discovery is a hint. Every operation still passes through normal authorization
//! and runtime admission, including retries made after this report was read.
use crate::{
    ApiKey, Availability, Capability, KeyPermission, KeyResources, QuotaResources, RuntimeProfile,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AgentCapabilities {
    /// Major version of the discovery and Skill contract.
    pub schema_version: u32,
    pub server_version: String,
    pub installation_id: Uuid,
    pub global_access: bool,
    pub administrator: bool,
    pub permissions: BTreeSet<KeyPermission>,
    pub environments: Vec<AgentEnvironment>,
    pub runtimes: Vec<AgentRuntime>,
    pub actions: Vec<AgentAction>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AgentRuntime {
    pub profile: String,
    pub ready: bool,
    pub capabilities: BTreeSet<Capability>,
    /// Estimated number of default-size requests within the remaining quota.
    /// Omitted for restricted callers and unknown budgets. Never a reservation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_slots: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AgentEnvironment {
    pub name: String,
    pub profile: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AgentAction {
    pub id: String,
    pub authorized: bool,
    pub ready: bool,
    pub profiles: Vec<String>,
    pub reason: Option<String>,
}

impl AgentCapabilities {
    /// Start a report for the authenticated key. Only the bootstrap principal
    /// may omit the key. Never include tokens, secret names or host paths.
    pub fn new(id: Uuid, key: Option<&ApiKey>, version: &str) -> Self {
        use KeyPermission::*;
        Self {
            schema_version: 1,
            server_version: version.into(),
            installation_id: id,
            global_access: key.is_none_or(|k| k.resources == KeyResources::All),
            administrator: key.is_none(),
            permissions: key.map(|k| k.permissions.clone()).unwrap_or_else(|| {
                BTreeSet::from([Read, Write, Execute, Templates, TemplateUse, Network])
            }),
            environments: vec![],
            runtimes: vec![],
            actions: vec![],
        }
    }

    /// Add a live runtime and names from its operator-approved catalog.
    pub fn add(&mut self, p: &RuntimeProfile, budget: Option<&QuotaResources>, names: &[String]) {
        let desktop = p.id == "local-firecracker";
        let slots = budget.filter(|_| self.global_access).map(|q| {
            let memory = if desktop { 512 << 20 } else { 1 << 30 };
            let pids = if p.id == "kubernetes-gvisor" {
                u64::from(p.max_resources.pids)
            } else {
                256
            };
            q.sandboxes
                .min(q.cpu_millis / 1000)
                .min(q.memory_bytes / memory)
                .min(q.pids / pids.max(1))
        });
        if self.global_access {
            self.environments
                .extend(names.iter().map(|name| AgentEnvironment {
                    name: name.clone(),
                    profile: p.id.clone(),
                }));
        }
        self.runtimes.push(AgentRuntime {
            profile: p.id.clone(),
            ready: p.availability == Availability::Available,
            capabilities: p.capabilities.clone(),
            available_slots: slots,
        });
    }

    /// Derive availability from one runtime at a time. Combining permissions or
    /// capabilities from different runtimes could promise an impossible action.
    pub fn finish(mut self, desktop_enabled: bool) -> Self {
        use Capability::*;
        use KeyPermission::*;
        let mut action = |id: &str,
                          needs: &[Capability],
                          rights: &[KeyPermission],
                          global_access: bool,
                          new_slot: bool| {
            let authorized = (id != "memory_fork" || self.administrator)
                && (!global_access || self.global_access)
                && rights.iter().all(|p| self.permissions.contains(p));
            let eligible: Vec<_> = self
                .runtimes
                .iter()
                .filter(|r| {
                    let supported = match id {
                        "memory_fork" => r.profile == "local-firecracker",
                        "interactive_preview" | "preview_link" => matches!(
                            r.profile.as_str(),
                            "local-gvisor"
                                | "local-runc-dev"
                                | "kubernetes-gvisor"
                                | "kubernetes-kata"
                        ),
                        "environment_create" => {
                            self.environments.iter().any(|e| e.profile == r.profile)
                        }
                        "desktop_create" | "desktop_control" | "desktop_hibernate"
                        | "desktop_resume" => desktop_enabled && r.profile == "local-firecracker",
                        _ => true,
                    };
                    supported && needs.iter().all(|f| r.capabilities.contains(f))
                })
                .collect();
            let profiles: Vec<_> = eligible
                .iter()
                .filter(|r| r.ready)
                .map(|r| r.profile.clone())
                .collect();
            let reason = if !authorized {
                Some("permission_denied")
            } else if self.runtimes.is_empty() {
                Some("service_unavailable")
            } else if eligible.is_empty() {
                Some("unsupported")
            } else if profiles.is_empty() {
                Some("runtime_unavailable")
            } else if new_slot
                && eligible
                    .iter()
                    .filter(|r| r.ready)
                    .all(|r| r.available_slots == Some(0))
            {
                Some("quota_full")
            } else {
                None
            };
            self.actions.push(AgentAction {
                id: id.into(),
                authorized,
                ready: reason.is_none(),
                profiles,
                reason: reason.map(str::to_owned),
            });
        };
        action("sandbox_list", &[], &[Read], true, false);
        action("sandbox_create", &[Commands], &[Read, Write], true, true);
        action(
            "environment_create",
            &[Commands],
            &[Read, Write],
            true,
            true,
        );
        action("sandbox_exec", &[Commands], &[Read, Execute], false, false);
        action("job_list", &[Commands], &[Read], false, false);
        action("job_submit", &[Commands], &[Read, Execute], false, false);
        action("job_control", &[Commands], &[Read, Execute], false, false);
        action("preview_link", &[Commands], &[Read, Execute], false, false);
        action(
            "interactive_preview",
            &[Commands],
            &[Read, Execute],
            false,
            false,
        );
        action("memory_fork", &[MemorySnapshot], &[Read, Write], true, true);
        action("sandbox_terminate", &[], &[Read, Write], false, false);
        action("file_read", &[Files], &[Read], false, false);
        action("file_write", &[Files], &[Read, Write], false, false);
        action("session", &[ShellSessions], &[Read, Execute], false, false);
        action("pty", &[ShellSessions, Pty], &[Read, Execute], false, false);
        action(
            "code_context",
            &[CodeContexts],
            &[Read, Execute],
            false,
            false,
        );
        action("artifacts", &[Artifacts], &[Read, Write], false, false);
        action("pool_list", &[WarmPool], &[Read], true, false);
        action("pool_claim", &[WarmPool], &[Read, Write], true, false);
        action("batch", &[Commands], &[Read, Write], true, true);
        action("snapshot", &[RootfsSnapshot], &[Read, Write], false, false);
        action(
            "template_use",
            &[RootfsSnapshot],
            &[Read, Write, TemplateUse],
            true,
            true,
        );
        action(
            "template_publish",
            &[RootfsSnapshot],
            &[Read, Write, Templates],
            true,
            false,
        );
        action("volume", &[ManagedVolumes], &[Read, Write], true, false);
        action("project_list", &[ManagedVolumes], &[Read], true, false);
        action(
            "project_open",
            &[ManagedVolumes, Commands],
            &[Read, Write],
            true,
            true,
        );
        action(
            "desktop_create",
            &[Commands, Files, MemorySnapshot],
            &[Read, Write, Execute],
            true,
            true,
        );
        action(
            "desktop_control",
            &[Commands, MemorySnapshot],
            &[Read, Execute],
            false,
            false,
        );
        action(
            "desktop_hibernate",
            &[MemorySnapshot],
            &[Read, Write],
            false,
            false,
        );
        action(
            "desktop_resume",
            &[MemorySnapshot],
            &[Read, Write],
            true,
            true,
        );
        action(
            "network_policy",
            &[NetworkPolicy],
            &[Read, Network],
            false,
            false,
        );
        self.environments.sort_by(|a, b| a.name.cmp(&b.name));
        self
    }

    /// Return an exact action match. Unknown actions are not implicitly enabled.
    pub fn action(&self, id: &str) -> Option<&AgentAction> {
        self.actions.iter().find(|action| action.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Isolation, Placement, ResourceLimits};
    use chrono::{Duration, Utc};
    fn profile(id: &str, caps: &[Capability]) -> RuntimeProfile {
        RuntimeProfile {
            id: id.into(),
            placement: Placement::Kubernetes,
            isolation: Isolation::Gvisor,
            availability: Availability::Available,
            capabilities: caps.iter().copied().collect(),
            code_languages: BTreeSet::new(),
            max_resources: ResourceLimits {
                cpu_millis: 4000,
                memory_bytes: 4 << 30,
                pids: 256,
            },
            max_ttl_seconds: 1200,
            reason: None,
        }
    }
    #[test]
    fn scoped_report_omits_catalog_and_budget_and_does_not_promote_readers() {
        let key = ApiKey {
            id: Uuid::new_v4(),
            permissions: BTreeSet::from([KeyPermission::Read]),
            created_at: Utc::now(),
            expires_at: Utc::now() + Duration::minutes(5),
            revoked_at: None,
            resources: KeyResources::Sandboxes(BTreeSet::from([Uuid::new_v4()])),
        };
        let mut r = AgentCapabilities::new(Uuid::new_v4(), Some(&key), "test");
        let quota = QuotaResources {
            cpu_millis: 1000,
            memory_bytes: 1 << 30,
            pids: 256,
            sandboxes: 1,
        };
        r.add(
            &profile(
                "kubernetes-gvisor",
                &[Capability::Files, Capability::Commands],
            ),
            Some(&quota),
            &["python".to_string()],
        );
        let r = r.finish(false);
        assert!(r.environments.is_empty() && r.runtimes[0].available_slots.is_none());
        assert!(r.action("file_read").unwrap().ready);
        assert!(!r.action("file_write").unwrap().authorized);
        assert!(!r.action("sandbox_list").unwrap().authorized);
        assert!(!r.action("environment_create").unwrap().authorized);
        assert!(
            !serde_json::to_string(&r)
                .unwrap()
                .contains(&key.id.to_string())
        );
    }

    #[test]
    fn zero_quota_never_hides_existing_work_or_combines_runtimes() {
        let mut r = AgentCapabilities::new(Uuid::new_v4(), None, "test");
        let empty = QuotaResources {
            cpu_millis: 0,
            memory_bytes: 1 << 30,
            pids: 256,
            sandboxes: 1,
        };
        r.add(
            &profile(
                "kubernetes-gvisor",
                &[Capability::Commands, Capability::Pty],
            ),
            Some(&empty),
            &["python".into()],
        );
        r.add(
            &profile(
                "local-firecracker",
                &[Capability::ShellSessions, Capability::MemorySnapshot],
            ),
            None,
            &[],
        );
        let r = r.finish(true);
        assert_eq!(
            r.action("environment_create").unwrap().reason.as_deref(),
            Some("quota_full")
        );
        assert!(r.action("sandbox_exec").unwrap().ready);
        assert!(!r.action("pty").unwrap().ready);
        assert!(!r.action("desktop_create").unwrap().ready);
        assert!(r.action("not-yet-supported").is_none());
    }
}
