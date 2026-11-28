//! Public projection of authenticated native rootfs operations. No client-supplied
//! manifest, missing record or source intent is a materialization/cleanup receipt.
use super::*;
use crate::checkpoint::CaptureIdentity;
use crate::rootfs::{RootfsManifest, RootfsReference, storage::RootfsRefusalReceipt};
use goldenhoop_runtime::{
    RootfsCaptureObservation, RootfsCaptureRequest, RootfsCaptureState, RuntimeHandle,
};
use goldenhoop_runtime::{RootfsMaterialization, RootfsRestoreObservation, RootfsRestoreRequest};
use std::collections::BTreeMap;
#[cfg(test)]
pub(super) mod tests;

pub(super) fn restore_request(
    cfg: &DriverConfig,
    request: &RootfsRestoreRequest,
) -> std::result::Result<RootfsBootRequest, ApiError> {
    request.validate_identity()?;
    generation(cfg, &request.source)?;
    let reference: RootfsReference =
        serde_json::from_value(request.reference.clone()).map_err(|_| inconsistent())?;
    if cfg
        .rootfs
        .as_ref()
        .is_none_or(|p| p.inspector_image.is_none())
        || request.request.child_budget.is_some()
        || request.request.feature_limit.is_some()
        || request.request.network != NetworkPolicy::default()
    {
        return Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "native public rootfs restoration requires a pinned inspector and isolated feature set",
        ));
    }
    cfg.validate_rootfs_image_name(&request.request.image)
        .map_err(|_| inconsistent())?;
    if request.target.profile != PROFILE
        || reference.installation != cfg.installation_id
        || reference.capture != request.snapshot_id
        || reference.manifest_sha256.len() != 64
        || !reference
            .manifest_sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || request.request.ttl_seconds == 0
        || request.request.ttl_seconds > cfg.max_ttl_seconds
    {
        return Err(inconsistent());
    }
    let mut native = request.request.clone();
    native.required_capabilities.remove(&Capability::Artifacts);
    Ok(RootfsBootRequest {
        sandbox: request.target.clone(),
        request: native,
        reference,
        operation: request.restoration,
        expected_source: Some(request.source.clone()),
    })
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BootObservation {
    handle: RuntimeHandle,
    state: goldenhoop_runtime::ObservedState,
    request_sha256: String,
    reference: RootfsReference,
    operation: Uuid,
    copy: serde_json::Value,
}
pub(super) fn project_restore(
    cfg: &DriverConfig,
    request: &RootfsRestoreRequest,
    expected: &RuntimeHandle,
    value: serde_json::Value,
) -> std::result::Result<RootfsRestoreObservation, ApiError> {
    let native = restore_request(cfg, request)?;
    let actual: BootObservation = serde_json::from_value(value).map_err(|_| inconsistent())?;
    let digest = native.digest().map_err(|_| inconsistent())?;
    let generation = generation(cfg, &actual.handle)?;
    if actual.handle != *expected
        || actual.handle.sandbox_id != request.target.id
        || actual.state != goldenhoop_runtime::ObservedState::Running
        || actual.request_sha256 != digest
        || actual.reference != native.reference
        || actual.operation != native.operation
        || actual.copy["target"]["sandbox"] != serde_json::json!(request.target.id)
        || actual.copy["target"]["generation"] != serde_json::json!(generation)
        || actual.copy["target"]["operation"] != serde_json::json!(native.operation)
        || actual.copy["target"]["reference"]
            != serde_json::to_value(&native.reference).map_err(|_| inconsistent())?
        || actual.copy["target"]["request_sha256"] != digest
        || actual.copy["content"]["sha256"].as_str().is_none_or(|sha| {
            request.manifest.objects.get("disk") != Some(&format!("sha256:{sha}"))
        })
    {
        return Err(inconsistent());
    }
    let result = RootfsRestoreObservation {
        handle: actual.handle.clone(),
        materialization: RootfsMaterialization {
            snapshot_id: request.snapshot_id,
            restoration: request.restoration,
            source: request.source.clone(),
            target: actual.handle,
            request_sha256: request.fingerprint()?,
            receipt: actual.copy,
        },
    };
    result.validate_for(request)?;
    Ok(result)
}
fn inconsistent() -> ApiError {
    ApiError::new(
        ErrorCode::Conflict,
        "native rootfs observation differs from its original source",
    )
}
pub(super) fn generation(
    cfg: &DriverConfig,
    handle: &RuntimeHandle,
) -> std::result::Result<Uuid, ApiError> {
    let id = handle
        .backend_ref
        .split(':')
        .nth(2)
        .and_then(|v| Uuid::parse_str(v).ok())
        .ok_or_else(inconsistent)?;
    if id.is_nil() || handle != &driver::native_handle(cfg.installation_id, handle.sandbox_id, id) {
        return Err(inconsistent());
    }
    Ok(id)
}
fn bound(
    cfg: &DriverConfig,
    request: &RootfsCaptureRequest,
    source: &CaptureIdentity,
) -> std::result::Result<(), ApiError> {
    if source.installation != cfg.installation_id
        || source.sandbox != request.source.id
        || source.source_generation != generation(cfg, &request.handle)?
        || source.capture != request.id
        || source.request_sha256.len() != 64
        || !source
            .request_sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(inconsistent());
    }
    Ok(())
}
pub(super) fn validate(
    cfg: &DriverConfig,
    request: &RootfsCaptureRequest,
) -> std::result::Result<(), ApiError> {
    request.validate_identity()?;
    generation(cfg, &request.handle)?;
    if cfg
        .rootfs
        .as_ref()
        .is_none_or(|p| p.inspector_image.is_none())
    {
        return Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "native rootfs capture requires a configured pinned isolated inspector",
        ));
    }
    cfg.validate_rootfs_image_name(&request.source.image)
        .map_err(|_| {
            ApiError::new(
                ErrorCode::UnsupportedCapability,
                "native rootfs source image is outside the configured origin policy",
            )
        })?;
    cfg.rootfs_boot_contract().map_err(|_| inconsistent())?;
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Status {
    capture: Uuid,
    phase: String,
    reserved_bytes: u64,
    source_resumed: bool,
    #[serde(default)]
    source_released: bool,
    #[serde(default)]
    source_collected: bool,
    producer_settled: bool,
    inspection_verified: bool,
    #[serde(default)]
    manifest: Option<RootfsManifest>,
    #[serde(default)]
    reference: Option<RootfsReference>,
    #[serde(default)]
    error: Option<serde_json::Value>,
    #[serde(default)]
    inspector: Option<serde_json::Value>,
    #[serde(default)]
    refusal: Option<RootfsRefusalReceipt>,
    #[serde(default)]
    capture_outcome: Option<String>,
    #[serde(default)]
    objects_absent: Option<bool>,
    #[serde(default)]
    disk_absent: Option<bool>,
    #[serde(default, rename = "scope")]
    _scope: Option<String>,
}
pub(super) fn project(
    cfg: &DriverConfig,
    request: &RootfsCaptureRequest,
    value: serde_json::Value,
) -> std::result::Result<RootfsCaptureObservation, ApiError> {
    request.validate_identity()?;
    generation(cfg, &request.handle)?;
    let status: Status = serde_json::from_value(value).map_err(|_| inconsistent())?;
    if status.capture != request.id || status.phase != "refused" && status.refusal.is_some() {
        return Err(inconsistent());
    }
    if let Some(manifest) = &status.manifest {
        bound(cfg, request, &manifest.intent.source)?;
        manifest
            .validate(manifest.intent.disk_bytes)
            .map_err(|_| inconsistent())?;
        if status.reference.as_ref() != Some(&manifest.reference().map_err(|_| inconsistent())?) {
            return Err(inconsistent());
        }
    } else if status.reference.is_some() {
        return Err(inconsistent());
    }
    let state = match status.phase.as_str() {
        "refused" => {
            let receipt = status.refusal.ok_or_else(inconsistent)?;
            bound(cfg, request, &receipt.source)?;
            if receipt.format != 1
                || receipt.store.is_nil()
                || receipt.reason.code != ErrorCode::InvalidState
                || receipt.reason.message.len() > 1024
                || status.capture_outcome.as_deref() != Some("not_started")
                || status.objects_absent != Some(true)
                || status.reserved_bytes != 0
                || status.manifest.is_some()
                || status.reference.is_some()
                || !status.source_released
                || status.source_resumed
                || !status.producer_settled
                || status.inspection_verified
            {
                return Err(inconsistent());
            }
            RootfsCaptureState::Refused {
                reason: ApiError::new(
                    ErrorCode::InvalidState,
                    "native rootfs capture closed before reservation",
                ),
                receipt: serde_json::to_value(receipt).map_err(|_| inconsistent())?,
            }
        }
        "reserved" | "capturing" | "publishing" | "captured" => {
            let failed_inspection = status.inspector.as_ref().is_some_and(|i| {
                i["phase"] == "collected" && (i["result_observed"] != true || !i["error"].is_null())
            });
            // The parent saves its collected, validated result before the disk
            // store commits Ready. A read in between those two durable writes
            // must remain pending; it neither failed nor authorizes a boot.
            if status.reserved_bytes == 0 || status.inspection_verified {
                return Err(inconsistent());
            }
            if status.source_collected && !status.source_resumed {
                RootfsCaptureState::Failed(ApiError::new(
                    ErrorCode::InvalidState,
                    "original source was collected before capture recovery; retained content requires collection",
                ))
            } else if failed_inspection {
                RootfsCaptureState::Failed(ApiError::new(
                    ErrorCode::InvalidState,
                    "original rootfs inspection closed without an accepted result; content requires collection",
                ))
            } else {
                RootfsCaptureState::Pending
            }
        }
        "ready" => {
            if !status.source_released
                || !status.source_resumed
                || !status.producer_settled
                || !status.inspection_verified
                || status.error.is_some()
            {
                return Err(inconsistent());
            }
            let manifest = status.manifest.ok_or_else(inconsistent)?;
            let reference = status.reference.ok_or_else(inconsistent)?;
            manifest
                .admit(
                    &reference,
                    &cfg.rootfs_boot_contract_for_origin(&manifest.intent.origin)
                        .map_err(|_| inconsistent())?,
                    manifest.intent.disk_bytes,
                )
                .map_err(|_| inconsistent())?;
            let inventory = crate::rootfs::storage::inspector_fingerprint(
                &cfg.rootfs.as_ref().ok_or_else(inconsistent)?.inventory,
            )
            .map_err(|_| inconsistent())?;
            if status.reserved_bytes != manifest.disk.size_bytes
                || inventory != manifest.intent.inspector_inventory_sha256
                || cfg
                    .rootfs_image_name(&manifest.intent.origin)
                    .map_err(|_| inconsistent())?
                    != request.source.image
                || !status
                    .inspector
                    .as_ref()
                    .is_some_and(|i| i["phase"] == "collected" && i["result_observed"] == true)
            {
                return Err(inconsistent());
            }
            let public = SnapshotManifest {
                format_version: 1,
                id: request.id,
                source_sandbox_id: request.source.id,
                kind: SnapshotKind::Rootfs,
                driver: request.source.profile.clone(),
                architecture: manifest.intent.boot.architecture,
                image_digest: request.source.image.clone(),
                runtime_version: format!(
                    "firecracker-{}-rootfs-v1",
                    crate::api::SUPPORTED_VMM_VERSION
                ),
                objects: BTreeMap::from([(
                    "disk".into(),
                    format!("sha256:{}", manifest.disk.sha256),
                )]),
                created_at: request.created_at,
            };
            RootfsCaptureState::Ready {
                manifest: Box::new(public),
                reference: serde_json::to_value(reference).map_err(|_| inconsistent())?,
            }
        }
        "failed" => RootfsCaptureState::Failed(ApiError::new(
            ErrorCode::InvalidState,
            "native rootfs capture failed; original content requires collection",
        )),
        "collected"
            if status.reserved_bytes == 0
                && status.source_released
                && status.producer_settled
                && status.disk_absent != Some(false) =>
        {
            RootfsCaptureState::Collected
        }
        "collecting" => RootfsCaptureState::Pending,
        _ => return Err(inconsistent()),
    };
    Ok(RootfsCaptureObservation {
        id: request.id,
        source: request.handle.clone(),
        source_released: status.source_released,
        state,
    })
}
