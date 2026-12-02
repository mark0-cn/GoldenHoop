//! Interactive process sessions, ordered input controls and delivery receipts.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{ApiError, CommandSpec, Execution};

/// An interactive process and its observed execution. Use the execution ID to send input or resume events.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Session {
    pub execution: Execution,
    pub spec: SessionSpec,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SessionPage {
    pub items: Vec<Session>,
    /// Exclusive cursor for the next page, or `None` at the end.
    pub next_after: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum SessionSocketClientMessage {
    /// Submit or replay an ordered control for the attached process.
    Control(SessionControl),
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum SessionSocketServerMessage {
    /// Current session metadata on attachment.
    Session(Session),
    Event(crate::ExecutionEvent),
    Control(SessionControlReceipt),
    Error(ApiError),
}

/// An actual long-lived process. A terminal merges stdout and stderr.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionSpec {
    pub command: CommandSpec,
    /// Initial PTY size. `None` uses pipes with separate stdout and stderr.
    #[serde(default)]
    pub terminal: Option<TerminalSize>,
}

impl SessionSpec {
    /// Start `/bin/sh` with pipes and the default command limits.
    pub fn shell() -> Self {
        Self {
            command: CommandSpec::new(["/bin/sh"]),
            terminal: None,
        }
    }
}

/// Dimensions of a session's pseudoterminal, in character cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TerminalSize {
    pub rows: u16,
    pub columns: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionControl {
    /// Consecutive per-session number starting at 1. Replay only with the original action and content.
    pub sequence: u64,
    pub action: SessionAction,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SessionAction {
    Write {
        data_base64: String,
    },
    /// Close the input pipe to deliver EOF. A PTY does not support half-close.
    CloseInput,
    /// Resize an attached PTY. Pipe sessions cannot be resized.
    Resize {
        size: TerminalSize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionControlState {
    Pending,
    /// The agent confirmed the input or terminal change was delivered.
    Applied,
    Rejected,
    /// Delivery could not be confirmed. Some input may already have been consumed.
    Unknown,
}

/// Applied acknowledges delivery to the process/terminal, not code success.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SessionControlReceipt {
    pub execution_id: Uuid,
    pub sequence: u64,
    pub state: SessionControlState,
    pub observed_at: DateTime<Utc>,
    pub error: Option<ApiError>,
}
