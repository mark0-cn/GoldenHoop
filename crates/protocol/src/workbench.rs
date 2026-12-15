//! High-level sandbox requests for a shared installation. A durable ID is an
//! authorization anchor. A sandbox ID identifies one running incarnation only.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxPersistence {
    #[default]
    Temporary,
    Files,
    Memory,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceNetwork {
    #[default]
    Offline,
    Allowlist,
    Public,
}

/// A requested experience, resolved against the installation's approved images.
/// Variables and startup commands are ordinary, reviewable configuration. Never
/// put credentials in them. Dimensions are optional so the server can apply
/// defaults appropriate to the selected runtime.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LaunchSandbox {
    pub environment: String,
    pub name: String,
    pub desktop: bool,
    pub persistence: SandboxPersistence,
    pub network: WorkspaceNetwork,
    pub ttl_seconds: Option<u64>,
    pub cpu_millis: Option<u32>,
    pub memory_mib: Option<u64>,
    pub workspace_mib: Option<u32>,
    pub working_directory: Option<String>,
    pub variables: BTreeMap<String, String>,
    pub template_variables: BTreeMap<String, String>,
    pub labels: BTreeMap<String, String>,
    pub startup: String,
    pub allow_hosts: BTreeSet<String>,
    pub resolution: Option<String>,
    pub idle_seconds: Option<u32>,
    pub retention_seconds: Option<u32>,
}

impl LaunchSandbox {
    /// Use a catalog name. Network access and graphical display are opt-in.
    pub fn new(environment: impl Into<String>) -> Self {
        Self {
            environment: environment.into(),
            ..Self::default()
        }
    }
}

/// A verified association. Re-resolve the stable ID after stopping or restoring.
/// An absent sandbox ID means that no live execution is available.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SandboxBinding {
    pub id: Uuid,
    pub sandbox_id: Option<Uuid>,
    pub desktop_workspace_id: Option<Uuid>,
    pub generation: u64,
    pub name: String,
    pub environment: String,
    pub desktop: bool,
    pub persistence: SandboxPersistence,
    pub state: String,
    pub startup_execution: Option<Uuid>,
}
