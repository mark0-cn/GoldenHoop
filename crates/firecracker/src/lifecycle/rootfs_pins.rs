//! Bind the private generic publication intent to authenticated native pin replies.
//! No public client can supply a reply as content verification or closure authority.
use super::*;
use crate::rootfs::{
    RootfsReference,
    storage::{RootfsContentPin, RootfsContentPinPhase, RootfsContentPinStatus},
};
use goldenhoop_runtime::{RootfsPinObservation, RootfsPinPhase, RootfsPinRequest};

#[cfg(test)]
mod tests;

fn inconsistent() -> ApiError {
    ApiError::new(
        ErrorCode::Conflict,
        "native rootfs pin differs from its original publication or source",
    )
}
pub(super) fn native_pin(
    cfg: &DriverConfig,
    request: &RootfsPinRequest,
) -> std::result::Result<RootfsContentPin, ApiError> {
    request.validate_identity()?;
    super::rootfs_snapshots::generation(cfg, &request.source)?;
    if cfg
        .rootfs
        .as_ref()
        .is_none_or(|p| p.inspector_image.is_none())
    {
        return Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "native rootfs pins require a configured pinned isolated inspector",
        ));
    }
    cfg.validate_rootfs_image_name(&request.manifest.image_digest)
        .map_err(|_| inconsistent())?;
    let reference: RootfsReference =
        serde_json::from_value(request.reference.clone()).map_err(|_| inconsistent())?;
    if reference.installation != cfg.installation_id
        || reference.capture != request.snapshot_id
        || request.manifest.architecture != "x86_64"
        || request.manifest.runtime_version
            != format!(
                "firecracker-{}-rootfs-v1",
                crate::api::SUPPORTED_VMM_VERSION
            )
    {
        return Err(inconsistent());
    }
    let pin = RootfsContentPin {
        reference,
        template: request.template,
        version: request.version,
        publication: request.publication,
        version_sha256: request.version_sha256.clone(),
    };
    pin.validate().map_err(|_| inconsistent())?;
    Ok(pin)
}

/// Pure configured checks before native reservation; closure deliberately uses
/// only native_pin so an invalid/obsolete machine spec cannot strand a hold.
pub(super) fn validate_defaults(
    cfg: &DriverConfig,
    request: &RootfsPinRequest,
) -> std::result::Result<(), ApiError> {
    native_pin(cfg, request)?;
    let Some(defaults) = &request.defaults else {
        return Ok(());
    };
    if defaults.child_budget.is_some()
        || defaults.feature_limit.is_some()
        || defaults.network != NetworkPolicy::default()
        || defaults.required_capabilities.iter().any(|capability| {
            !matches!(
                capability,
                Capability::Commands
                    | Capability::Files
                    | Capability::Pause
                    | Capability::NetworkIsolation
                    | Capability::RootfsSnapshot
                    | Capability::TemplateStartup
                    | Capability::Artifacts
            ) && !(*capability == Capability::MemorySnapshot && cfg.checkpoints.is_some())
        })
    {
        return Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "native template defaults request an unsupported feature",
        ));
    }
    if defaults.ttl_seconds == 0 || defaults.ttl_seconds > cfg.max_ttl_seconds {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "native template TTL exceeds configured bounds",
        ));
    }
    super::validate_resources(&defaults.resources, &cfg.max_resources).map_err(|_| {
        ApiError::new(
            ErrorCode::InvalidRequest,
            "native template resource bounds or memory granularity are invalid",
        )
    })
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Verify,
    Inspect,
    Close,
}
pub(super) fn project(
    cfg: &DriverConfig,
    request: &RootfsPinRequest,
    action: Action,
    value: serde_json::Value,
) -> std::result::Result<RootfsPinObservation, ApiError> {
    let expected = native_pin(cfg, request)?;
    let observed: RootfsContentPinStatus =
        serde_json::from_value(value.clone()).map_err(|_| inconsistent())?;
    if matches!(action, Action::Verify) && observed.phase == RootfsContentPinPhase::Held {
        validate_defaults(cfg, request)?;
    }
    let manifest = &observed.manifest;
    manifest
        .admit(
            &expected.reference,
            &cfg.rootfs_boot_contract_for_origin(&manifest.intent.origin)
                .map_err(|_| inconsistent())?,
            manifest.intent.disk_bytes,
        )
        .map_err(|_| inconsistent())?;
    let inventory = crate::rootfs::storage::inspector_fingerprint(
        &cfg.rootfs.as_ref().ok_or_else(inconsistent)?.inventory,
    )
    .map_err(|_| inconsistent())?;
    if observed.pin != expected
        || manifest.intent.source.sandbox != request.source.sandbox_id
        || manifest.intent.source.source_generation
            != super::rootfs_snapshots::generation(cfg, &request.source)?
        || manifest.intent.inspector_inventory_sha256 != inventory
        || request.manifest.image_digest
            != cfg
                .rootfs_image_name(&manifest.intent.origin)
                .map_err(|_| inconsistent())?
        || request.manifest.architecture != manifest.intent.boot.architecture
        || request.manifest.objects.get("disk") != Some(&format!("sha256:{}", manifest.disk.sha256))
        || match action {
            Action::Verify => {
                observed.content_verified != (observed.phase == RootfsContentPinPhase::Held)
            }
            Action::Inspect => observed.content_verified,
            Action::Close => {
                observed.phase != RootfsContentPinPhase::Closed || observed.content_verified
            }
        }
    {
        return Err(inconsistent());
    }
    let startup = if observed.phase == RootfsContentPinPhase::Held {
        manifest
            .barrier
            .task_ownership
            .as_ref()
            .filter(|mode| mode.require_independent().is_ok())
            .map(|mode| {
                Ok::<_, ApiError>(goldenhoop_runtime::RootfsStartupEvidence {
                    request_sha256: request.fingerprint()?,
                    boot_sha256: manifest
                        .intent
                        .boot
                        .fingerprint()
                        .map_err(|_| inconsistent())?,
                    task_ownership: mode.clone(),
                })
            })
            .transpose()?
    } else {
        None
    };
    let observation = RootfsPinObservation {
        request_sha256: request.fingerprint()?,
        manifest: request.manifest.clone(),
        phase: match observed.phase {
            RootfsContentPinPhase::Held => RootfsPinPhase::Held,
            RootfsContentPinPhase::Closed => RootfsPinPhase::Closed,
        },
        content_verified: observed.content_verified,
        startup,
        receipt: value,
    };
    observation.validate_for(request)?;
    Ok(observation)
}
