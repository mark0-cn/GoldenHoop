//! Installation-wide resource accounting, shared by every admission path.
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Aggregate ceilings in whole cores and GiB. A sandbox continues to consume
/// its reservation until cleanup is confirmed, even after its TTL expires.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InstallationQuota {
    #[schema(minimum = 1)]
    pub max_sandboxes: u32,
    #[schema(minimum = 1)]
    pub cpu_cores: u32,
    #[schema(minimum = 1)]
    pub memory_gib: u32,
    #[schema(minimum = 1)]
    pub max_pids: u32,
}

impl Default for InstallationQuota {
    fn default() -> Self {
        Self {
            max_sandboxes: 16,
            cpu_cores: 16,
            memory_gib: 32,
            max_pids: 4096,
        }
    }
}

/// Exact admission charges. Includes idle pool slots and outstanding cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct QuotaResources {
    pub sandboxes: u64,
    pub cpu_millis: u64,
    pub memory_bytes: u64,
    pub pids: u64,
}

/// One consistent read of policy, outstanding charges and reservable capacity.
/// Runtime-specific limits can further restrict individual requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InstallationQuotaStatus {
    pub installation_id: Uuid,
    pub revision: u64,
    pub limits: InstallationQuota,
    pub used: QuotaResources,
    pub available: QuotaResources,
}

/// Replace the limits observed at a specific installation and revision.
/// A stale edit is rejected. An exact retry of the latest edit is safe.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateInstallationQuota {
    pub installation_id: Uuid,
    pub expected_revision: u64,
    pub limits: InstallationQuota,
}
