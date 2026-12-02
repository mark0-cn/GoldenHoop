//! State, results and replay cursors for stateful kernel sessions inside a sandbox.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::CleanupState;

/// Language requested for a stateful kernel. Check the profile and workload image for available kernels.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CodeLanguage {
    #[default]
    Python,
    Java,
    Go,
    #[serde(rename = "typescript")]
    TypeScript,
    Bash,
    #[serde(rename = "javascript")]
    JavaScript,
}
impl CodeLanguage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::Java => "java",
            Self::Go => "go",
            Self::TypeScript => "typescript",
            Self::Bash => "bash",
            Self::JavaScript => "javascript",
        }
    }

    /// All language identifiers recognized by this protocol revision.
    pub const ALL: [Self; 6] = [
        Self::Python,
        Self::Java,
        Self::Go,
        Self::TypeScript,
        Self::Bash,
        Self::JavaScript,
    ];
}

/// Settings for a kernel whose state persists across code runs.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeContextSpec {
    /// Kernel language, defaulting to Python.
    #[serde(default)]
    pub language: CodeLanguage,
    /// Working directory inside the sandbox, defaulting to `/workspace`.
    #[serde(default = "cwd")]
    pub cwd: String,
}
fn cwd() -> String {
    "/workspace".into()
}
impl Default for CodeContextSpec {
    fn default() -> Self {
        Self {
            language: CodeLanguage::Python,
            cwd: cwd(),
        }
    }
}

/// Observed kernel lifecycle, separate from the requested [`CodeContextDesiredState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CodeContextState {
    Starting,
    Ready,
    Closing,
    /// The context has closed. Consult its cleanup field for resource collection.
    Closed,
    Failed,
    Unknown,
}

/// Lifecycle requested by the caller and reconciled by the worker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CodeContextDesiredState {
    #[default]
    Open,
    Closed,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeContext {
    pub id: Uuid,
    pub sandbox_id: Uuid,
    pub spec: CodeContextSpec,
    pub state: CodeContextState,
    #[serde(default)]
    pub desired_state: CodeContextDesiredState,
    /// Whether resources owned by this context have been collected.
    pub cleanup: CleanupState,
    pub created_at: DateTime<Utc>,
    pub ready_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    /// Kernel-reported metadata from startup, when available.
    pub kernel_info: Option<serde_json::Value>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeContextPage {
    pub items: Vec<CodeContext>,
    /// Exclusive context ID cursor for the next page, if any.
    pub next_after: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeRunPage {
    pub items: Vec<CodeRun>,
    /// Exclusive run ID cursor for the next page, if any.
    pub next_after: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CodeRunSpec {
    pub code: String,
    /// Run deadline in seconds. The default is 60.
    #[serde(default = "timeout")]
    pub timeout_seconds: u64,
    /// Output byte budget for the run. The default is 1 MiB.
    #[serde(default = "output_limit")]
    pub max_output_bytes: u64,
}
fn timeout() -> u64 {
    60
}
fn output_limit() -> u64 {
    1024 * 1024
}
impl CodeRunSpec {
    /// Create a run with a 60-second timeout and a 1 MiB output budget.
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            timeout_seconds: timeout(),
            max_output_bytes: output_limit(),
        }
    }
}

/// Code acceptance and kernel observations. These do not prove application correctness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CodeRunState {
    Pending,
    Running,
    KernelSucceeded,
    KernelFailed,
    Cancelled,
    TimedOut,
    Rejected,
    Unknown,
}
impl CodeRunState {
    /// Return whether a final run outcome has been recorded. An unknown outcome remains unsettled.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::KernelSucceeded
                | Self::KernelFailed
                | Self::Cancelled
                | Self::TimedOut
                | Self::Rejected
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeRun {
    pub id: Uuid,
    pub context_id: Uuid,
    /// Public context cursor at acceptance, retained when a create key is replayed.
    #[serde(default)]
    pub events_after: u64,
    pub state: CodeRunState,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub output_truncated: bool,
    /// Matching execute-reply plus IOPub idle, not an OS exit code.
    pub kernel_status: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CodeContextEventKind {
    Ready,
    RunStarted,
    Stdout,
    Stderr,
    /// A kernel execution result, potentially carrying MIME data.
    Result,
    /// Display data or a display update from the kernel.
    Display,
    KernelError,
    OutputTruncated,
    RunCompleted,
    Diagnostic,
    Closed,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CodeContextEvent {
    /// Cursor within this context; request events after this value to resume.
    pub sequence: u64,
    pub context_id: Uuid,
    /// Associated run, or `None` for context-level events.
    pub run_id: Option<Uuid>,
    pub timestamp: DateTime<Utc>,
    pub kind: CodeContextEventKind,
    pub data: serde_json::Value,
}
