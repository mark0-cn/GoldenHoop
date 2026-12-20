use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Feature a client may require when selecting a runtime profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Commands,
    Files,
    /// Keep an interactive process alive across multiple input writes.
    ShellSessions,
    /// Attach a pseudoterminal to an interactive session.
    Pty,
    /// Reuse a language kernel across code submissions.
    CodeContexts,
    /// Allocate child sandboxes inside a parent's reserved budget.
    IsolatedSessions,
    Pause,
    /// Capture a sandbox's root filesystem for a fresh boot.
    RootfsSnapshot,
    /// Mount independently provisioned persistent storage.
    ManagedVolumes,
    /// Capture and restore data on managed volumes.
    VolumeSnapshot,
    /// Capture guest memory and disk for continuation on a compatible runtime.
    MemorySnapshot,
    NetworkIsolation,
    NetworkPolicy,
    /// Use a configured credential binding on permitted outbound traffic.
    SecretInjection,
    Gpu,
    Artifacts,
    Diagnostics,
    /// Start the command pinned in an allocated template version.
    TemplateStartup,
    /// Claim an already running sandbox from a pool.
    WarmPool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    /// The worker manages the workload on its own host.
    Local,
    Kubernetes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Isolation {
    /// An OCI container sharing the host kernel.
    Oci,
    /// A container using the gVisor application kernel.
    Gvisor,
    /// A container isolated by a Kata Containers virtual machine.
    Kata,
    /// A microVM managed with Firecracker.
    Firecracker,
    /// Hardware-accelerated QEMU virtual machine scheduled through KubeVirt.
    Qemu,
}

/// Readiness of the selected profile on this installation. Only `Available` confirms it can
/// currently be selected; `Unverified` records the absence of verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Available,
    Unavailable,
    Unverified,
}

/// Limits apply to the workload itself. For a root sandbox, [`CreateSandbox::child_budget`]
/// reserves additional capacity for descendants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ResourceLimits {
    /// CPU allowance in thousandths of a core (1,000 is one core by default).
    pub cpu_millis: u32,
    /// Memory allowance in bytes (defaults to 1 GiB).
    pub memory_bytes: u64,
    /// Maximum number of tasks (defaults to 256).
    pub pids: u32,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            cpu_millis: 1_000,
            memory_bytes: 1_073_741_824,
            pids: 256,
        }
    }
}

/// A configured combination of placement, isolation, capabilities and resource ceilings.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RuntimeProfile {
    /// Exact profile name to pass to [`CreateSandbox::new`].
    pub id: String,
    pub placement: Placement,
    pub isolation: Isolation,
    pub availability: Availability,
    /// Features the installation advertises. Request a subset through
    /// [`CreateSandbox::required_capabilities`].
    pub capabilities: BTreeSet<Capability>,
    /// Languages established by an actual optional kernel probe, not image metadata.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub code_languages: BTreeSet<crate::CodeLanguage>,
    pub max_resources: ResourceLimits,
    pub max_ttl_seconds: u64,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NetworkAction {
    Deny,
    /// Permit matching traffic within the effective administrator and ancestor constraints.
    Allow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NetworkRule {
    /// IP address, CIDR, DNS name, wildcard domain or the all-targets wildcard `*`.
    pub destination: String,
    /// TCP destination ports for an IP, CIDR or `*` target. An empty list adds no port
    /// restriction.
    pub ports: Vec<u16>,
    pub action: NetworkAction,
}

/// Requested outbound access. The default has no rules and denies unmatched traffic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NetworkPolicy {
    pub default_action: NetworkAction,
    /// Destination rules; a matching deny takes precedence over an allow in this policy.
    #[serde(default)]
    pub rules: Vec<NetworkRule>,
}

impl Default for NetworkPolicy {
    fn default() -> Self {
        Self {
            default_action: NetworkAction::Deny,
            rules: Vec::new(),
        }
    }
}

/// Desired user policy only; this response carries no runtime lease or host
/// controller identity. Ancestor and administrator constraints still apply.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NetworkPolicyState {
    pub sandbox_id: Uuid,
    /// Version to quote when replacing this policy.
    pub revision: u64,
    pub policy: NetworkPolicy,
}

/// Replace a sandbox's desired policy only if its revision still matches.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetNetworkPolicy {
    /// Revision returned by the last policy read. Refresh it after a conflict.
    pub expected_revision: u64,
    /// The entire desired policy, including rules to retain from the previous revision.
    pub policy: NetworkPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NetworkPolicyChanged {
    pub policy: NetworkPolicyState,
    /// Track this operation to determine whether the change was applied.
    pub operation: Operation,
}

fn default_ttl() -> u64 {
    1_800
}

/// Provision a sandbox using an explicit runtime profile and image.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateSandbox {
    /// Exact configured runtime profile. An unavailable selection does not fall back to another
    /// runtime.
    pub profile: String,
    /// Image reference accepted by the selected profile (some require a pinned digest).
    pub image: String,
    /// Workload limits. Omitting this field uses [`ResourceLimits::default`].
    #[serde(default)]
    pub resources: ResourceLimits,
    /// Lifetime from creation in seconds, including paused time. Defaults to 1,800.
    #[serde(default = "default_ttl")]
    pub ttl_seconds: u64,
    /// Reject creation if any requested feature is unavailable. Defaults to the empty set.
    #[serde(default)]
    pub required_capabilities: BTreeSet<Capability>,
    /// Requested outbound network policy. Defaults to deny with no exceptions.
    #[serde(default)]
    pub network: NetworkPolicy,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
    /// Additional resources reserved for direct children and their envelopes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_budget: Option<ResourceLimits>,
    /// An immutable ceiling for callable features; runtime restrictions still apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_limit: Option<BTreeSet<Capability>>,
    /// Original explicit volume set for a fresh sandbox.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volumes: Vec<crate::VolumeMount>,
    /// Request this many devices from the selected profile's verified GPU pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(minimum = 1, maximum = 16)]
    pub gpu_count: Option<u32>,
}

/// Largest GPU count accepted in a single sandbox request.
pub const MAX_SANDBOX_GPUS: u32 = 16;

impl CreateSandbox {
    /// Build a request with default resource limits, a 30-minute lifetime and denied outbound
    /// access. Construction does not check whether the installation accepts the profile or
    /// image.
    pub fn new(profile: impl Into<String>, image: impl Into<String>) -> Self {
        Self {
            profile: profile.into(),
            image: image.into(),
            resources: ResourceLimits::default(),
            ttl_seconds: default_ttl(),
            required_capabilities: BTreeSet::new(),
            network: NetworkPolicy::default(),
            metadata: BTreeMap::new(),
            child_budget: None,
            feature_limit: None,
            volumes: Vec::new(),
            gpu_count: None,
        }
    }
}

/// Observed sandbox lifecycle, recorded separately from its desired state and cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SandboxState {
    Pending,
    Starting,
    Running,
    Pausing,
    Paused,
    Resuming,
    Stopping,
    /// The sandbox has ended. Check the separate cleanup field for reclamation.
    Terminated,
    Failed,
    /// The worker cannot currently establish the runtime's state.
    Unknown,
}

/// What GoldenHoop knows about collection of the resources owned by an operation or workload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CleanupState {
    /// No collection is required yet. This is distinct from confirmed removal.
    NotRequired,
    /// Owned resources still require collection. This state can also occur while the sandbox is
    /// running.
    Pending,
    Complete,
    Unknown,
}

/// A sandbox record with separate requested, observed and cleanup states.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Sandbox {
    pub id: Uuid,
    pub profile: String,
    pub image: String,
    pub state: SandboxState,
    /// Lifecycle the worker is asked to reconcile towards.
    #[serde(default)]
    pub desired_state: DesiredState,
    /// Status of resource collection; check for [`CleanupState::Complete`] after termination.
    pub cleanup: CleanupState,
    pub created_at: DateTime<Utc>,
    /// Absolute UTC expiry; collection may finish later.
    pub expires_at: DateTime<Utc>,
    pub observed_at: Option<DateTime<Utc>>,
    pub resources: ResourceLimits,
    /// The requested device count; the runtime still has to confirm allocation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(minimum = 1, maximum = 16)]
    pub gpu_count: Option<u32>,
    pub metadata: BTreeMap<String, String>,
    pub reason: Option<String>,
}

/// Target lifecycle used by the worker when reconciling the sandbox.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DesiredState {
    #[default]
    Running,
    Paused,
    Terminated,
}

/// Allocation creates a record before provisioning finishes. Wait for the operation and
/// inspect the sandbox's observed state before submitting a command.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SandboxCreated {
    pub sandbox: Sandbox,
    pub operation: Operation,
}

/// Request envelopes for clients using the original low-level endpoints.
pub const MAX_SANDBOX_BATCH_REPLICAS: u32 = 16;
/// Maximum atomic workbench submission. Node and administrator ceilings
/// are usually smaller and apply before any allocation is persisted.
pub const MAX_WORKBENCH_BATCH: u32 = 256;

/// A single immutable request repeated for each independent member.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateSandboxBatch {
    pub template: CreateSandbox,
    /// Number of members, from 1 through [`MAX_SANDBOX_BATCH_REPLICAS`].
    #[schema(minimum = 1, maximum = 16)]
    pub replicas: u32,
}

/// Inspect the member's own create and termination operations to determine its outcome.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SandboxBatchMember {
    pub sandbox: Sandbox,
    pub create_operation: Operation,
    pub termination_operation: Option<Operation>,
}

/// Member requests are recorded together. Provisioning and collection can still succeed or fail
/// separately for each member.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SandboxBatch {
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub termination_requested_at: Option<DateTime<Utc>>,
    /// Members keep their original ordinal across all retries and observations.
    pub members: Vec<SandboxBatchMember>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SandboxBatchPage {
    pub items: Vec<SandboxBatch>,
    pub next_cursor: Option<Uuid>,
}

/// Original low-level standby submission envelope.
pub const MAX_SANDBOX_POOL_IDLE: u32 = 8;
/// Extended workbench envelope. Not an available resource count.
pub const MAX_WORKBENCH_IDLE: u32 = 128;

/// Run an immutable template before assignment, with a fixed native expiry.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateSandboxPool {
    pub template: CreateSandbox,
    /// Target idle inventory, from 1 through [`MAX_SANDBOX_POOL_IDLE`].
    #[schema(minimum = 1, maximum = 8)]
    pub idle_replicas: u32,
    /// Minimum usable lifetime left on the original instance at claim time.
    pub min_remaining_seconds: u32,
}

/// A claim transfers a running sandbox to the caller. It never returns to idle inventory; the
/// pool replenishes it with a fresh allocation.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SandboxPool {
    pub id: Uuid,
    pub spec: CreateSandboxPool,
    pub created_at: DateTime<Utc>,
    pub retired_at: Option<DateTime<Utc>>,
    /// Claimable inventory with a recent readiness observation and enough lifetime left.
    pub ready: u32,
    pub starting: u32,
    /// Unclaimed inventory being removed or past its usable lifetime.
    pub collecting: u32,
    /// Total number of instances assigned from this pool.
    pub claimed: u64,
    pub refill_error: Option<crate::ApiError>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SandboxPoolPage {
    pub items: Vec<SandboxPool>,
    pub next_cursor: Option<Uuid>,
}

/// An existing pool member assigned to a caller without restarting its expiry clock.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SandboxPoolClaim {
    pub pool_id: Uuid,
    pub claimed_at: DateTime<Utc>,
    pub allocation: SandboxCreated,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SandboxPage {
    pub items: Vec<Sandbox>,
    pub next_cursor: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WriteFile {
    /// Path inside the sandbox workspace, either relative or prefixed with `/workspace/`.
    pub path: String,
    /// File contents encoded with standard Base64.
    pub data_base64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FileData {
    pub data_base64: String,
}

/// Host cgroup accounting, including runtime/supervisor overhead.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ResourceUsage {
    pub sampled_at: DateTime<Utc>,
    /// Cumulative CPU time in nanoseconds, when available.
    pub cpu_time_ns: Option<u64>,
    pub memory_bytes: Option<u64>,
    /// Number of host tasks charged to this workload, when available.
    pub host_tasks: Option<u64>,
}

/// Host-side observation of the runtime itself. An absent optional counter means it was not
/// reported; it does not count as a zero sample.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RuntimeDiagnostics {
    pub sandbox_id: Uuid,
    pub observed_at: DateTime<Utc>,
    pub running: Option<bool>,
    pub paused: Option<bool>,
    /// Exit code for the runtime itself. See [`Execution::exit_code`] for an individual
    /// command.
    pub exit_code: Option<i64>,
    pub oom_killed: Option<bool>,
    pub usage: Option<ResourceUsage>,
    pub usage_error: Option<crate::ApiError>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SandboxDiagnostics {
    pub sandbox: Sandbox,
    /// None means the worker confirmed no owned runtime exists, not a zero sample.
    pub runtime: Option<RuntimeDiagnostics>,
}

fn default_cwd() -> String {
    "/workspace".into()
}
fn default_command_timeout() -> u64 {
    300
}
fn default_output_limit() -> u64 {
    4 * 1024 * 1024
}

/// Run a process from literal arguments. To interpret shell syntax, invoke a shell explicitly.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CommandSpec {
    /// Executable followed by its arguments; at least the executable must be supplied.
    pub argv: Vec<String>,
    /// Working directory inside the sandbox, defaulting to `/workspace`.
    #[serde(default = "default_cwd")]
    pub cwd: String,
    /// Additional environment variables for the process; defaults to an empty map.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Execution time budget in seconds. Defaults to 300.
    #[serde(default = "default_command_timeout")]
    pub timeout_seconds: u64,
    /// Combined output retention limit, in bytes. Defaults to 4 MiB.
    #[serde(default = "default_output_limit")]
    pub max_output_bytes: u64,
}

impl CommandSpec {
    /// Collect literal arguments and use the default directory, timeout and output budget.
    pub fn new(argv: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            argv: argv.into_iter().map(Into::into).collect(),
            cwd: default_cwd(),
            env: BTreeMap::new(),
            timeout_seconds: default_command_timeout(),
            max_output_bytes: default_output_limit(),
        }
    }
}

/// The process outcome is independent of request acceptance. Event-stream EOF alone does not
/// establish a terminal state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionState {
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
    /// No definitive outcome is known; this is not a terminal state.
    Unknown,
}

impl ExecutionState {
    /// Return whether an outcome is confirmed. Check for [`Self::Succeeded`] separately.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::TimedOut
        )
    }
}

/// The same ID identifies a command or interactive session across polling, cancellation and
/// event replay.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Execution {
    pub id: Uuid,
    pub sandbox_id: Uuid,
    /// Wait for a terminal state and check for [`ExecutionState::Succeeded`] before using the
    /// output as a successful result.
    pub state: ExecutionState,
    pub exit_code: Option<i32>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    /// If true, stdout and stderr events contain only part of the process output.
    pub output_truncated: bool,
    /// Collection status of resources owned by this execution.
    pub cleanup: CleanupState,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Started,
    /// A chunk of standard output (a terminal also sends merged output here).
    Stdout,
    Stderr,
    OutputTruncated,
    /// The execution reached a final outcome; inspect the execution state for success.
    Completed,
    Diagnostic,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExecutionEvent {
    /// Execution-local sequence number. Resume after the last number consumed.
    pub sequence: u64,
    pub execution_id: Uuid,
    pub timestamp: DateTime<Utc>,
    pub kind: EventKind,
    /// For stdout and stderr the payload is `{"encoding":"base64","data":"…"}`. Decode `data`
    /// as bytes before interpreting it as text.
    pub data: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotKind {
    /// Capture the root filesystem; restoration boots fresh processes.
    Rootfs,
    /// Capture managed volume data for independent restored volumes.
    Volumes,
    /// Capture memory and disk to continue a compatible guest.
    MemoryAndDisk,
}

/// Public compatibility and content information for a completed snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SnapshotManifest {
    pub format_version: u32,
    pub id: Uuid,
    pub source_sandbox_id: Uuid,
    pub kind: SnapshotKind,
    pub driver: String,
    pub architecture: String,
    /// Source image identity used in restore compatibility checks.
    pub image_digest: String,
    /// Content identities keyed by logical object names, such as a disk.
    pub objects: BTreeMap<String, String>,
    pub runtime_version: String,
    pub created_at: DateTime<Utc>,
}

/// Poll the ID returned by a mutation until [`OperationState::is_terminal`] is true. On failure
/// consult `error` for the API error code.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Operation {
    pub id: Uuid,
    pub resource_id: Uuid,
    pub state: OperationState,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub error: Option<crate::ApiError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum OperationState {
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl OperationState {
    /// Return whether the operation has succeeded, failed or been cancelled.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct RecentSandbox {
    #[serde(flatten)]
    pub sandbox: Sandbox,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desktop: Option<crate::DesktopLifecycleState>,
}

#[derive(Default, Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SandboxOverview {
    pub active: u64,
    pub running: u64,
    pub attention: u64,
    pub pending: u64,
    pub items: Vec<RecentSandbox>,
}

impl SandboxOverview {
    /// Retain the newest eight entries of each dashboard filter, deduplicated.
    pub fn trim(&mut self) {
        self.items
            .sort_by_key(|entry| std::cmp::Reverse((entry.sandbox.created_at, entry.sandbox.id)));
        let mut remaining = [8usize; 3];
        self.items.retain(|row| {
            let mut keep = false;
            for (left, eligible) in remaining.iter_mut().zip([
                true,
                row.sandbox.state == SandboxState::Running,
                matches!(
                    row.sandbox.state,
                    SandboxState::Failed | SandboxState::Unknown
                ),
            ]) {
                if eligible && *left > 0 {
                    *left -= 1;
                    keep = true;
                }
            }
            keep
        });
    }

    /// Merge per-installation counts and keep a deterministic global window per tab.
    pub fn merge(&mut self, other: Self) -> Result<(), crate::ApiError> {
        self.active = self.active.checked_add(other.active).ok_or_else(|| {
            crate::ApiError::new(crate::ErrorCode::Internal, "overview count overflow")
        })?;
        self.running = self.running.checked_add(other.running).ok_or_else(|| {
            crate::ApiError::new(crate::ErrorCode::Internal, "overview count overflow")
        })?;
        self.attention = self.attention.checked_add(other.attention).ok_or_else(|| {
            crate::ApiError::new(crate::ErrorCode::Internal, "overview count overflow")
        })?;
        self.pending = self.pending.checked_add(other.pending).ok_or_else(|| {
            crate::ApiError::new(crate::ErrorCode::Internal, "overview count overflow")
        })?;
        self.items.extend(other.items);
        self.trim();
        Ok(())
    }
}

/// Use an empty request to observe the live mount. A target only changes the
/// developer tmpfs ceiling, never the sandbox memory reservation or identity.
#[derive(Clone, Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceResize {
    #[serde(default)]
    pub workspace_mib: Option<u32>,
}

/// The node measures the mounted filesystem independently of Kubernetes intent.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct WorkspaceCapacity {
    pub sandbox_id: Uuid,
    pub workspace_mib: u32,
    pub requested_mib: u32,
    pub maximum_mib: u32,
}
