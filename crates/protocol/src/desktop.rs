//! Desktop attachment metadata. A workspace keeps its identity across sandbox restores.

use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Desktop creation reserves one minute for startup and another for snapshot admission.
pub const DESKTOP_TTL_SECONDS: u64 = 1_200;
pub const DESKTOP_SERVICE_SECONDS: u64 = DESKTOP_TTL_SECONDS - 60;
pub const DESKTOP_SNAPSHOT_RESERVE_SECONDS: u64 = 60;
pub const DESKTOP_MIN_IDLE_SECONDS: u32 = 30;
pub const DESKTOP_MAX_IDLE_SECONDS: u32 =
    (DESKTOP_SERVICE_SECONDS - DESKTOP_SNAPSHOT_RESERVE_SECONDS) as u32;
pub const DESKTOP_MIN_RETENTION_SECONDS: u32 = 3_600;

/// Validate opt-in desktop policy on new requests. Existing admissions remain replayable.
pub fn validate_desktop_policy(spec: &crate::CreateSandbox) -> Result<(), crate::ApiError> {
    if spec.metadata.get("desktop.policy").map(String::as_str) != Some("v1") {
        return Ok(());
    }
    if let Some(value) = spec.metadata.get("desktop.idle_seconds") {
        let available = spec.ttl_seconds.saturating_sub(
            DESKTOP_TTL_SECONDS - DESKTOP_SERVICE_SECONDS + DESKTOP_SNAPSHOT_RESERVE_SECONDS,
        );
        if !value.parse::<u32>().is_ok_and(|idle| {
            (DESKTOP_MIN_IDLE_SECONDS..=DESKTOP_MAX_IDLE_SECONDS).contains(&idle)
                && u64::from(idle) <= available
        }) {
            return Err(crate::ApiError::new(
                crate::ErrorCode::InvalidRequest,
                "desktop idle time must leave time for startup and snapshot admission",
            ));
        }
    }
    if spec
        .metadata
        .get("desktop.retention_seconds")
        .is_some_and(|value| {
            !value
                .parse::<u32>()
                .is_ok_and(|keep| keep >= DESKTOP_MIN_RETENTION_SECONDS)
        })
    {
        return Err(crate::ApiError::new(
            crate::ErrorCode::InvalidRequest,
            "desktop retention must be at least one hour",
        ));
    }
    Ok(())
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_window_reserves_time_for_both_startup_and_checkpoint() {
        let mut spec = crate::CreateSandbox::new("local-firecracker", "desktop");
        spec.metadata.insert("desktop.policy".into(), "v1".into());
        for (idle, ttl, valid) in [
            (29, 1200, false),
            (30, 150, true),
            (30, 149, false),
            (1080, 1200, true),
            (1081, 1200, false),
            (1199, 1200, false),
        ] {
            spec.ttl_seconds = ttl;
            spec.metadata
                .insert("desktop.idle_seconds".into(), idle.to_string());
            assert_eq!(validate_desktop_policy(&spec).is_ok(), valid);
        }
    }
}
