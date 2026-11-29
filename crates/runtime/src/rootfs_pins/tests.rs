//! Synthetic identity and acknowledgement contracts, not native content evidence.
use super::*;
use chrono::Utc;
use std::collections::BTreeMap;

fn request() -> RootfsPinRequest {
    let snapshot_id = Uuid::new_v4();
    let source = RuntimeHandle {
        sandbox_id: Uuid::new_v4(),
        profile: "synthetic".into(),
        backend_ref: "synthetic-source-generation".into(),
    };
    RootfsPinRequest {
        snapshot_id,
        template: Uuid::new_v4(),
        version: Uuid::new_v4(),
        publication: Uuid::new_v4(),
        version_sha256: "a".repeat(64),
        manifest: SnapshotManifest {
            format_version: 1,
            id: snapshot_id,
            source_sandbox_id: source.sandbox_id,
            kind: SnapshotKind::Rootfs,
            driver: source.profile.clone(),
            architecture: "x86_64".into(),
            image_digest: format!("sha256:{}", "b".repeat(64)),
            runtime_version: "synthetic-contract-only".into(),
            objects: BTreeMap::from([("disk".into(), format!("sha256:{}", "c".repeat(64)))]),
            created_at: Utc::now(),
        },
        source,
        reference: serde_json::json!({"capture":snapshot_id,"manifest_sha256":"d".repeat(64)}),
        defaults: None,
    }
}
fn observation(request: &RootfsPinRequest) -> RootfsPinObservation {
    RootfsPinObservation {
        request_sha256: request.fingerprint().unwrap(),
        manifest: request.manifest.clone(),
        phase: RootfsPinPhase::Held,
        content_verified: true,
        startup: None,
        receipt: serde_json::json!({"scope":"synthetic binding only"}),
    }
}

#[test]
fn startup_requires_original_content_mode_and_fresh_verification_together() {
    let original = request();
    let mut observed = observation(&original);
    assert_eq!(
        observed.require_startup(&original).unwrap_err().code,
        ErrorCode::UnsupportedCapability
    );
    observed.startup = Some(RootfsStartupEvidence {
        request_sha256: original.fingerprint().unwrap(),
        boot_sha256: "b".repeat(64),
        task_ownership: TaskOwnershipInfo {
            protocol: 1,
            rooted_cgroup2: true,
            max_parallel_commands: 4,
        },
    });
    observed.require_startup(&original).unwrap();
    let mut crossed = observed.clone();
    crossed.startup.as_mut().unwrap().request_sha256 = "c".repeat(64);
    assert_eq!(
        crossed.require_startup(&original).unwrap_err().code,
        ErrorCode::Conflict
    );
    crossed = observed.clone();
    crossed
        .startup
        .as_mut()
        .unwrap()
        .task_ownership
        .rooted_cgroup2 = false;
    assert_eq!(
        crossed.require_startup(&original).unwrap_err().code,
        ErrorCode::UnsupportedCapability
    );
    observed.content_verified = false;
    assert_eq!(
        observed.require_startup(&original).unwrap_err().code,
        ErrorCode::InvalidState
    );
    observed.phase = RootfsPinPhase::Closed;
    assert!(observed.require_closed(&original).is_err());
    observed.startup = None;
    observed.require_closed(&original).unwrap();
}

#[test]
fn only_a_complete_rootfs_publication_intent_can_cross_the_runtime_boundary() {
    let request = request();
    request.validate_identity().unwrap();
    for field in ["snapshot_id", "template", "version", "publication"] {
        let mut value = serde_json::to_value(&request).unwrap();
        value[field] = serde_json::json!(Uuid::nil());
        let changed: RootfsPinRequest = serde_json::from_value(value).unwrap();
        assert_eq!(
            changed.validate_identity().unwrap_err().code,
            ErrorCode::Conflict
        );
    }
    let edits: [fn(&mut RootfsPinRequest); 12] = [
        |r| r.manifest.kind = SnapshotKind::MemoryAndDisk,
        |r| r.manifest.id = Uuid::new_v4(),
        |r| r.manifest.source_sandbox_id = Uuid::new_v4(),
        |r| r.manifest.driver = "another-driver".into(),
        |r| r.source.backend_ref.clear(),
        |r| r.source.sandbox_id = Uuid::nil(),
        |r| r.version_sha256 = "A".repeat(64),
        |r| r.reference = serde_json::Value::Null,
        |r| {
            r.manifest.objects.insert("memory".into(), "present".into());
        },
        |r| {
            r.manifest
                .objects
                .insert("disk".into(), format!("sha256:{}", "A".repeat(64)));
        },
        |r| r.manifest.architecture.clear(),
        |r| r.manifest.runtime_version.clear(),
    ];
    for edit in edits {
        let mut changed = request.clone();
        edit(&mut changed);
        assert!(changed.validate_identity().is_err());
    }
    let mut unknown = serde_json::to_value(request).unwrap();
    unknown["authority"] = serde_json::json!(true);
    assert!(serde_json::from_value::<RootfsPinRequest>(unknown).is_err());
}

#[test]
fn a_receipt_cannot_be_reused_for_changed_version_source_manifest_or_reference() {
    let request = request();
    let observed = observation(&request);
    observed.require_verified_held(&request).unwrap();
    let edits: [fn(&mut RootfsPinRequest); 9] = [
        |r| r.template = Uuid::new_v4(),
        |r| r.version = Uuid::new_v4(),
        |r| r.publication = Uuid::new_v4(),
        |r| r.version_sha256 = "e".repeat(64),
        |r| r.source.backend_ref = "another-original-generation".into(),
        |r| r.manifest.created_at += chrono::Duration::seconds(1),
        |r| r.manifest.image_digest = format!("sha256:{}", "f".repeat(64)),
        |r| {
            r.manifest
                .objects
                .insert("disk".into(), format!("sha256:{}", "e".repeat(64)));
        },
        |r| r.reference["manifest_sha256"] = serde_json::json!("e".repeat(64)),
    ];
    for edit in edits {
        let mut changed = request.clone();
        edit(&mut changed);
        changed.validate_identity().unwrap();
        assert_eq!(
            observed.validate_for(&changed).unwrap_err().code,
            ErrorCode::Conflict
        );
    }
    let mut changed = observed.clone();
    changed.manifest.created_at += chrono::Duration::seconds(1);
    assert!(changed.validate_for(&request).is_err());
    let mut changed = observed;
    changed.receipt = serde_json::json!({});
    assert!(changed.validate_for(&request).is_err());
}

#[test]
fn inspected_holds_and_closed_keys_are_neither_fresh_ready_nor_unconfirmed_release() {
    let request = request();
    let mut observed = observation(&request);
    observed.require_verified_held(&request).unwrap();
    assert_eq!(
        observed.require_closed(&request).unwrap_err().code,
        ErrorCode::InvalidState
    );
    observed.content_verified = false;
    observed.validate_for(&request).unwrap();
    assert_eq!(
        observed.require_verified_held(&request).unwrap_err().code,
        ErrorCode::InvalidState
    );
    assert!(observed.require_closed(&request).is_err());
    observed.phase = RootfsPinPhase::Closed;
    observed.require_closed(&request).unwrap();
    assert!(observed.require_verified_held(&request).is_err());
    observed.content_verified = true;
    assert_eq!(
        observed.validate_for(&request).unwrap_err().code,
        ErrorCode::Conflict
    );
}

#[test]
fn machine_defaults_bind_every_retry_but_legacy_content_only_encoding_stays_unchanged() {
    let legacy = request();
    let encoded = serde_json::to_value(&legacy).unwrap();
    assert!(encoded.get("defaults").is_none());
    let decoded: RootfsPinRequest = serde_json::from_value(encoded.clone()).unwrap();
    assert!(decoded.defaults.is_none());
    let mut digest = Sha256::new();
    digest.update(b"goldenhoop.runtime-rootfs-pin.v1\0");
    digest.update(serde_json::to_vec(&legacy).unwrap());
    assert_eq!(
        decoded.fingerprint().unwrap(),
        format!("{:x}", digest.finalize())
    );

    let mut bound = legacy.clone();
    bound.defaults = Some(Box::new(CreateSandbox::new(
        bound.source.profile.clone(),
        bound.manifest.image_digest.clone(),
    )));
    let observed = observation(&bound);
    assert_ne!(legacy.fingerprint().unwrap(), bound.fingerprint().unwrap());
    assert!(observed.validate_for(&legacy).is_err());
    for edit in [
        |r: &mut CreateSandbox| r.resources.cpu_millis += 1,
        |r: &mut CreateSandbox| r.resources.memory_bytes += 1,
        |r: &mut CreateSandbox| r.resources.pids += 1,
        |r: &mut CreateSandbox| r.ttl_seconds += 1,
        |r: &mut CreateSandbox| {
            r.metadata.insert("changed".into(), "value".into());
        },
    ] {
        let mut changed = bound.clone();
        edit(changed.defaults.as_mut().unwrap());
        changed.validate_identity().unwrap();
        assert!(observed.validate_for(&changed).is_err());
    }
    for edit in [
        |r: &mut CreateSandbox| r.profile = "another-profile".into(),
        |r: &mut CreateSandbox| r.image = "another-image".into(),
    ] {
        let mut changed = bound.clone();
        edit(changed.defaults.as_mut().unwrap());
        assert!(changed.validate_identity().is_err());
    }
}
