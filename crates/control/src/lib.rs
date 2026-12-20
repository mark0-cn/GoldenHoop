//! Authenticated public API and separately supervised runtime worker.
mod admission;
pub mod api;
mod desktop_grants;
mod desktop_relay;
pub mod fleet;
pub mod host_process;
pub mod http;
pub mod interactive;
pub mod qemu;
pub mod security;
mod telemetry;
pub mod worker;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InternalFileCall {
    pub sandbox_id: uuid::Uuid,
    pub request: goldenhoop_protocol::AgentRequest,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InternalSandboxCall {
    pub sandbox_id: uuid::Uuid,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InternalSnapshotCall {
    pub sandbox_id: uuid::Uuid,
    pub request: goldenhoop_protocol::CreateSnapshot,
    pub idempotency_key: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InternalVolumeCall {
    pub request: goldenhoop_protocol::CreateVolume,
    pub idempotency_key: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InternalRestoreCall {
    pub snapshot_id: uuid::Uuid,
    pub request: goldenhoop_protocol::RestoreSnapshot,
    pub idempotency_key: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InternalTemplateAllocationCall {
    pub template_id: uuid::Uuid,
    pub request: goldenhoop_protocol::AllocateTemplateVersion,
    pub idempotency_key: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InternalArtifactCall {
    pub artifact_id: uuid::Uuid,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InternalWorkspaceCall {
    pub sandbox_id: uuid::Uuid,
    pub request: goldenhoop_protocol::WorkspaceResize,
}
