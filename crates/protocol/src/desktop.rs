//! Desktop attachment metadata. A workspace keeps its identity across sandbox restores.

use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// The workspace's current desktop binding. Re-read it after restoring a workspace;
/// a client holding the previous generation must not control the replacement sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WorkspaceDesktop {
    pub workspace_id: Uuid,
    pub sandbox_id: Uuid,
    /// Starts at one and advances when the workspace moves to a restored sandbox.
    #[schema(value_type = u64, minimum = 1)]
    pub generation: NonZeroU64,
    pub transport: DesktopTransport,
}

/// Durable state, readable even when the previous VM has already been collected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DesktopLifecycleState {
    pub workspace_id: Uuid,
    pub sandbox_id: Uuid,
    #[schema(value_type = u64, minimum = 1)]
    pub generation: NonZeroU64,
    pub phase: DesktopPhase,
}

/// Current workspace generations in ascending workspace ID order.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DesktopPage {
    pub items: Vec<DesktopLifecycleState>,
    pub next_cursor: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DesktopPhase {
    Active,
    Hibernating,
    Hibernated,
    Resuming,
    Discarding,
    Discarded,
    Failed,
    Unavailable,
}

/// Protocol designated for the desktop connection, not a probe of gateway availability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum DesktopTransport {
    /// Binary RFB over a WebSocket, as used by noVNC.
    Novnc,
}

/// Short-lived, single-use secret exchanged by the browser, scoped to a desktop generation.
/// Transport it in the viewer URL fragment or a POST body, never in the query string.
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DesktopTicket {
    pub ticket: String,
}

impl std::fmt::Debug for DesktopTicket {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fmt.write_str("DesktopTicket([redacted])")
    }
}

impl WorkspaceDesktop {
    /// Path on the configured GoldenHoop endpoint. It contains no credential and does not
    /// grant access. The gateway checks authorization and generation separately on connection.
    pub fn socket_path(&self) -> String {
        format!(
            "/v1/workspaces/{}/desktop/{}/socket",
            self.workspace_id, self.generation
        )
    }
}
