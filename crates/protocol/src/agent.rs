//! Wire messages exchanged by the trusted worker and the agent inside a sandbox.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    ApiError, CodeContext, CodeContextEvent, CodeContextSpec, CodeRun, CodeRunSpec, CommandSpec,
    Execution, ExecutionEvent, SessionControl, SessionControlReceipt, SessionSpec,
};

/// Byte limit of one private newline-framed agent RPC, including its newline.
pub const AGENT_RPC_FRAME_LIMIT: usize = 24 * 1024 * 1024;

/// Exact compatibility identifier in the original private `Pong.version` field.
/// Keep it stable across product releases that retain this wire contract.
pub const AGENT_WIRE_ID: &str = "0.1.0-alpha.1";

/// A private loopback connection, never a host or user-provided IP address.
/// Exchange frames are ordered, at most once and limited to 64 KiB each.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum PreviewRequest {
    Ports,
    Open {
        port: u16,
    },
    Exchange {
        stream: Uuid,
        sequence: u64,
        data_base64: String,
    },
    Close {
        stream: Uuid,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PreviewResponse {
    Ports {
        ports: Vec<u16>,
    },
    Opened {
        stream: Uuid,
    },
    Data {
        sequence: u64,
        data_base64: String,
        eof: bool,
    },
    Closed,
}

/// A method on the private agent RPC channel. Public SDK callers use the service API instead.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentRequest {
    Ping,
    Preview {
        request: PreviewRequest,
    },
    TaskOwnership {},
    Start {
        id: Uuid,
        command: CommandSpec,
    },
    StartSession {
        id: Uuid,
        session: SessionSpec,
    },
    SessionControl {
        id: Uuid,
        control: SessionControl,
    },
    SessionControlStatus {
        id: Uuid,
        sequence: u64,
    },
    Inspect {
        id: Uuid,
    },
    Events {
        id: Uuid,
        /// Highest execution sequence already persisted by the worker. The agent can discard events through this cursor.
        after: u64,
    },
    Cancel {
        id: Uuid,
    },
    CodeContextCreate {
        id: Uuid,
        spec: CodeContextSpec,
    },
    CodeContextGet {
        id: Uuid,
    },
    CodeContextClose {
        id: Uuid,
    },
    CodeContextEvents {
        id: Uuid,
        /// Highest context event sequence already acknowledged by the worker.
        after: u64,
    },
    CodeRunStart {
        context_id: Uuid,
        id: Uuid,
        spec: CodeRunSpec,
    },
    CodeRunGet {
        context_id: Uuid,
        id: Uuid,
    },
    CodeRunCancel {
        context_id: Uuid,
        id: Uuid,
    },
    WriteFile {
        path: String,
        data_base64: String,
    },
    ReadFile {
        path: String,
        /// Maximum file size the caller will accept, in decoded bytes.
        max_bytes: u64,
    },
    ListFiles {
        path: String,
    },
    RemoveFile {
        path: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum AgentResponse {
    Preview(PreviewResponse),
    Pong {
        /// Wire contract identifier compared against [`AGENT_WIRE_ID`].
        version: String,
    },
    TaskOwnership(TaskOwnershipInfo),
    Execution(Execution),
    Events(Vec<ExecutionEvent>),
    SessionControl(SessionControlReceipt),
    CodeContext(CodeContext),
    CodeRun(CodeRun),
    CodeContextEvents(Vec<CodeContextEvent>),
    File {
        data_base64: String,
    },
    Files(Vec<FileInfo>),
    Ok,
}

/// Private authenticated agent information, never a public availability claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskOwnershipInfo {
    pub protocol: u16,
    pub rooted_cgroup2: bool,
    pub max_parallel_commands: u16,
}

impl TaskOwnershipInfo {
    /// Check for v1 rooted cgroup v2 ownership with four independent command slots.
    ///
    /// # Errors
    ///
    /// Returns [`crate::ErrorCode::UnsupportedCapability`] if any required property is absent.
    pub fn require_independent(&self) -> Result<(), ApiError> {
        if self.protocol != 1 || !self.rooted_cgroup2 || self.max_parallel_commands != 4 {
            return Err(ApiError::new(
                crate::ErrorCode::UnsupportedCapability,
                "agent has no verified independent command ownership contract",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", content = "data", rename_all = "snake_case")]
pub enum AgentReply {
    Success(AgentResponse),
    Error(ApiError),
}

impl AgentReply {
    pub fn into_result(self) -> Result<AgentResponse, ApiError> {
        match self {
            Self::Success(value) => Ok(value),
            Self::Error(error) => Err(error),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FileInfo {
    pub path: String,
    pub kind: FileKind,
    /// Logical size in bytes for a regular file; zero for other kinds.
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    File,
    Directory,
    Symlink,
    Other,
}
