//! Durable user jobs run in one explicitly chosen workspace. The server keeps command
//! contents private and returns execution references for authorized output replay.
use crate::{CommandSpec, ExecutionState};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct JobSpec {
    /// Display correlation only. Each target needs independent authorization,
    /// a separate request key and its own terminal result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<Uuid>,
    pub title: String,
    pub project: String,
    pub agent: String,
    pub command: CommandSpec,
    pub start_at: Option<DateTime<Utc>>,
    /// Minimum delay after the previous successful execution. At least 60 seconds.
    pub interval_seconds: Option<u32>,
    /// Total runs. Scheduled executions never overlap or outlive their sandbox.
    pub runs: u32,
    #[serde(default)]
    pub approval: bool,
    /// Larger values are dispatched first within a maintenance pass.
    #[serde(default)]
    pub priority: u8,
    /// Allow higher-priority work from this same principal on the same sandbox to cancel this task.
    #[serde(default)]
    pub preemptible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobPhase {
    AwaitingApproval,
    Scheduled,
    Running,
    Cancelling,
    Cancelled,
    Succeeded,
    Failed,
    Expired,
    Revoked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobAction {
    Approve,
    Cancel,
    Retry,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct JobControl {
    pub action: JobAction,
    pub expected_revision: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct JobAttempt {
    pub execution_id: Uuid,
    pub submitted_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub state: ExecutionState,
    pub exit_code: Option<i32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct Job {
    pub id: Uuid,
    /// Correlation is never used to authorize another sandbox or bulk action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<Uuid>,
    pub sandbox_id: Uuid,
    pub title: String,
    pub project: String,
    pub agent: String,
    pub phase: JobPhase,
    pub priority: u8,
    /// Allow higher-priority work from this same principal on the same sandbox to cancel this task.
    #[serde(default)]
    pub preemptible: bool,
    pub revision: u64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub next_at: Option<DateTime<Utc>>,
    pub interval_seconds: Option<u32>,
    pub runs: u32,
    pub completed: u32,
    pub attempts: Vec<JobAttempt>,
    /// Sum of observed execution times. This is not measured CPU usage.
    pub elapsed_ms: u64,
    pub reason: Option<String>,
    pub approval: bool,
    pub command_sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct JobPage {
    pub items: Vec<Job>,
    pub next_cursor: Option<Uuid>,
}

/// Delegate read-only access to the root HTTP document of one workload port.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreatePreviewLink {
    pub port: u16,
    pub ttl_seconds: u32,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct PreviewLink {
    pub id: Uuid,
    pub installation_id: Uuid,
    pub expires_at: DateTime<Utc>,
    /// Treat this short-lived link as a secret. It is returned once.
    pub relative_url: String,
}

/// Secret browser bootstrap URL. Never log or persist this value.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct InteractivePreview {
    pub id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub url: String,
}

/// A named project keeps one managed data volume. Its compute leases are replaceable.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProjectSpec {
    pub organization: String,
    pub name: String,
    pub image: String,
    pub ttl_seconds: u64,
    pub cpu_millis: u32,
    pub memory_mib: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct Project {
    /// Stable identity of the managed volume mounted as /workspace/volumes/project.
    pub id: Uuid,
    pub spec: ProjectSpec,
    pub volume: crate::Volume,
    pub active_sandbox: Option<Uuid>,
    pub sessions: u64,
    /// Cumulative CPU and RAM reservation time across observed sessions, not actual usage.
    pub cpu_millis_seconds: u64,
    pub memory_mib_seconds: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ProjectPage {
    pub items: Vec<Project>,
    pub next_cursor: Option<Uuid>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangeHandoff {
    /// Set to zero to release the current human-control window.
    pub seconds: u32,
    pub expected_revision: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct Handoff {
    pub sandbox_id: Uuid,
    pub revision: u64,
    pub until: Option<DateTime<Utc>>,
    pub active: bool,
}

/// Non-secret metadata used to revoke a preview after leaving the original tab.
#[derive(Serialize, Deserialize, ToSchema)]
pub struct PreviewAccess {
    pub id: Uuid,
    pub port: u16,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    FileWritten,
    FileDeleted,
    DesktopHibernate,
    DesktopResume,
    DesktopDiscard,
    HumanControl,
    AgentControl,
}

/// A lifecycle or file API acknowledgement. No command payload, credential or file body.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ActivityRecord {
    pub timestamp: DateTime<Utc>,
    pub kind: ActivityKind,
    pub path: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SandboxTimeline {
    pub sandbox_id: Uuid,
    pub executions: Vec<crate::Execution>,
    pub activity: Vec<ActivityRecord>,
    pub omitted: u64,
}
