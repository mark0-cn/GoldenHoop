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
    /// Retain the independent VM system disk across stopped generations.
    Machine,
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
    /// Accept an exact-match prewarmed instance with a shorter remaining
    /// lifetime. The original expiry and pool minimum both remain in force.
    pub prefer_warm: bool,
    pub cpu_millis: Option<u32>,
    pub memory_mib: Option<u64>,
    pub workspace_mib: Option<u32>,
    pub working_directory: Option<String>,
    pub variables: BTreeMap<String, String>,
    /// Variable name to an owner-scoped HTTPS service connection. Only the
    /// address of a sandbox-local credential proxy is put into the process.
    pub connections: BTreeMap<String, Uuid>,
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
    /// Optional independent KVM, display and guest observations for QEMU only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vm_status: Option<crate::qemu::VmStatus>,
}

/// Version-fenced transition of one sandbox. Send the last observed physical
/// identity or null for a stopped sandbox. Destructive transitions require an
/// explicit acknowledgement even if there is no current process.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxAction {
    pub action: String,
    pub generation: u64,
    pub sandbox_id: Option<Uuid>,
    #[serde(default)]
    pub discard_unsaved: bool,
}
impl SandboxBinding {
    pub fn action(&self, action: impl Into<String>) -> SandboxAction {
        SandboxAction {
            action: action.into(),
            generation: self.generation,
            sandbox_id: self.sandbox_id,
            discard_unsaved: false,
        }
    }
}

/// An immutable, reviewable configuration. Team templates never include
/// member identifiers, secret references, or live workspace contents.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxPreset {
    pub id: Uuid,
    pub version: i64,
    pub name: String,
    pub team: bool,
    pub definition: LaunchSandbox,
}

/// Create a preset with expected_version = 0, or publish a revision against
/// its latest visible version. Other writers cannot overwrite that revision.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishSandboxPreset {
    pub expected_version: i64,
    pub name: String,
    #[serde(default)]
    pub team: bool,
    pub definition: LaunchSandbox,
}

/// Public information for an outbound connection. Credentials never appear here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxConnection {
    pub id: Uuid,
    pub name: String,
    pub host: String,
    pub prefix: String,
    pub methods: BTreeSet<String>,
}

/// Apply ordinary variables and optional service references to subsequent
/// processes. Both the settings revision and observed run are preconditions.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxVariables {
    pub generation: u64,
    pub sandbox_id: Option<Uuid>,
    pub expected_revision: u64,
    pub variables: BTreeMap<String, String>,
    /// Omit to retain the current references. An empty map removes them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connections: Option<BTreeMap<String, Uuid>>,
}

/// Copy one immutable file revision into a new, stopped sandbox. The source
/// keeps its processes. No network or connection grants are inherited.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloneSandbox {
    pub name: String,
    pub version: i64,
    pub sha256: String,
}
