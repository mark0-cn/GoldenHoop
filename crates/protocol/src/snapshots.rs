//! Public snapshot resources; backend references remain private worker state.
use crate::{
    ApiError, CleanupState, CreateSandbox, Execution, Operation, Sandbox, SnapshotKind,
    SnapshotManifest, VolumeMount,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateSnapshot {
    /// State to capture; the source profile must support this kind.
    pub kind: SnapshotKind,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotState {
    Pending,
    Capturing,
    Ready,
    Failed,
    Unknown,
    Collecting,
    Collected,
}

/// Inspect `state` for restore readiness and `cleanup` for collection. An absent manifest
/// cannot establish compatibility.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Snapshot {
    pub id: Uuid,
    pub source_sandbox_id: Uuid,
    pub kind: SnapshotKind,
    pub state: SnapshotState,
    pub cleanup: CleanupState,
    pub created_at: DateTime<Utc>,
    pub observed_at: Option<DateTime<Utc>>,
    /// Description of the captured content and restore requirements, when available.
    pub manifest: Option<SnapshotManifest>,
    pub error: Option<ApiError>,
}
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SnapshotCreated {
    pub snapshot: Snapshot,
    pub operation: Operation,
}
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SnapshotPage {
    pub items: Vec<Snapshot>,
    pub next_cursor: Option<Uuid>,
}

/// A restore creates a new sandbox. Memory continuation retains explicitly bound
/// executions; a filesystem-only boot creates fresh execution state.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RestoreSnapshot {
    /// Creation parameters for the new sandbox; they must be compatible with the captured
    /// snapshot.
    pub target: CreateSandbox,
}

/// Use the new execution ID to inspect a process retained through a memory-and-disk restore.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RestoredExecution {
    pub source_execution_id: Uuid,
    pub execution: Execution,
}

/// The new target has its own sandbox ID. Inspect the restore operation before using the target
/// or its returned resources.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SnapshotRestored {
    pub snapshot_id: Uuid,
    pub sandbox: Sandbox,
    pub operation: Operation,
    /// New public IDs explicitly bound to retained agent executions, never Start.
    pub executions: Vec<RestoredExecution>,
    /// The fresh independent volumes of a successful data-volume restore.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub volumes: Vec<VolumeMount>,
}

/// Explicit privileged request for another independent continuation of a retired, isolated guest.
pub const MEMORY_FORK_METADATA: &str = "goldenhoop.memory_fork";
pub const MEMORY_FORK_VERSION: &str = "private-v1";

/// Only an explicit fork may share immutable RAM pages. The default restore remains single-use.
pub fn memory_fork(request: &crate::CreateSandbox) -> bool {
    request
        .metadata
        .get(MEMORY_FORK_METADATA)
        .is_some_and(|v| v == MEMORY_FORK_VERSION)
}

/// A privileged copy of a retired, offline guest. Application secrets and in-memory
/// application state are duplicated. Confirm that this source is suitable for reuse.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ForkMemorySnapshot {
    pub acknowledge_private_state: bool,
    pub ttl_seconds: Option<u64>,
}
