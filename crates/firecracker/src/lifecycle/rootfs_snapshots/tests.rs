//! Synthetic authenticated-wire projection only; no runtime or cleanup claim.
use super::*;
use goldenhoop_image_builder::{Content, RootfsGuestConfig, RootfsInspectionInventory};

fn fixture() -> (DriverConfig, RootfsCaptureRequest, serde_json::Value) {
    let mut manifest = crate::rootfs::tests::fixture();
    let content = |a: &crate::rootfs::RootfsArtifact| Content {
        sha256: a.sha256.clone(),
        size_bytes: a.size_bytes,
    };
    let inventory = RootfsInspectionInventory {
        format: 1,
        builder_version: env!("CARGO_PKG_VERSION").into(),
        agent: content(&manifest.intent.boot.agent),
        init: content(&manifest.intent.boot.init),
        e2fsck: Content {
            sha256: "e".repeat(64),
            size_bytes: 512,
        },
        debugfs: Content {
            sha256: "f".repeat(64),
            size_bytes: 512,
        },
    };
    manifest.intent.inspector_inventory_sha256 =
        crate::rootfs::storage::inspector_fingerprint(&inventory).unwrap();
    let boot = &manifest.intent.boot;
    let asset = |sha: &str, size| Artifact {
        path: "/synthetic-no-host-access".into(),
        sha256: sha.into(),
        size,
    };
    let RootfsOrigin::Configured { disk } = &manifest.intent.origin else {
        panic!("configured fixture required")
    };
    let cfg = DriverConfig {
        installation_id: manifest.intent.source.installation,
        data_root: "/synthetic-rootfs-projection".into(),
        artifacts: BootInput {
            firecracker: asset(&boot.firecracker_sha256, 512),
            jailer: asset(&boot.jailer_sha256, 512),
            kernel: asset(&boot.kernel.sha256, boot.kernel.size_bytes),
            rootfs: asset(&disk.sha256, disk.size_bytes),
        },
        supervisor: asset(&boot.firecracker_sha256, 512),
        image: "sha256:synthetic-baseline".into(),
        prepared_images: None,
        checkpoints: None,
        rootfs: Some(crate::machine::RootfsCapturePolicy {
            store: crate::rootfs::storage::RootfsStorePolicy {
                max_bytes: 128 * MIB,
                max_captures: 2,
            },
            inventory,
            guest: RootfsGuestConfig {
                control_port: 52,
                pids: boot.workload_pids,
            },
            guest_config: boot.guest_config.clone(),
            inspector_image: Some(format!("sha256:{}", "d".repeat(64))),
        }),
        max_resources: ResourceLimits {
            cpu_millis: 1000,
            memory_bytes: 256 * MIB,
            pids: 1024,
        },
        capacity: Default::default(),
        max_ttl_seconds: 300,
    };
    let now = Utc::now();
    let request = RootfsCaptureRequest {
        id: manifest.intent.source.capture,
        handle: driver::native_handle(
            cfg.installation_id,
            manifest.intent.source.sandbox,
            manifest.intent.source.source_generation,
        ),
        source: Sandbox {
            id: manifest.intent.source.sandbox,
            profile: PROFILE.into(),
            image: cfg.image.clone(),
            state: SandboxState::Running,
            desired_state: DesiredState::Running,
            cleanup: CleanupState::Pending,
            created_at: now,
            expires_at: now + chrono::Duration::seconds(60),
            observed_at: Some(now),
            resources: ResourceLimits {
                cpu_millis: 500,
                memory_bytes: 128 * MIB,
                pids: 32,
            },
            metadata: Default::default(),
            reason: None,
        },
        created_at: now,
    };
    let reference = manifest.reference().unwrap();
    let value = serde_json::json!({"capture":request.id,"phase":"ready","reserved_bytes":manifest.disk.size_bytes,
        "source_released":true,"source_collected":false,"source_resumed":true,"producer_settled":true,"inspection_verified":true,
        "manifest":manifest,"reference":reference,"error":null,"inspector":{"phase":"collected","pending":null,"result_observed":true,"error":null}});
    (cfg, request, value)
}

#[test]
fn rootfs_ready_requires_recovered_source_collected_inspector_and_exact_boot_inventory() {
    let (cfg, request, value) = fixture();
    validate(&cfg, &request).unwrap();
    let observed = project(&cfg, &request, value.clone()).unwrap();
    assert!(observed.source_released);
    let RootfsCaptureState::Ready { manifest, .. } = observed.state else {
        panic!("Ready required")
    };
    assert_eq!(manifest.kind, SnapshotKind::Rootfs);
    assert_eq!(manifest.objects.len(), 1);
    assert!(manifest.objects.contains_key("disk"));
    assert_eq!(request.source.resources.pids, 32);
    assert_eq!(cfg.rootfs.as_ref().unwrap().guest.pids, 256);
    for field in [
        "source_released",
        "source_resumed",
        "producer_settled",
        "inspection_verified",
    ] {
        let mut wrong = value.clone();
        wrong[field] = serde_json::Value::Bool(false);
        assert!(project(&cfg, &request, wrong).is_err(), "{field}");
    }
    let mut wrong = value.clone();
    wrong["inspector"]["phase"] = serde_json::json!("result_observed");
    assert!(project(&cfg, &request, wrong).is_err());
    let mut wrong = value.clone();
    wrong["manifest"]["intent"]["source"]["source_generation"] = serde_json::json!(Uuid::new_v4());
    assert!(project(&cfg, &request, wrong).is_err());
    let mut changed = cfg.clone();
    changed.rootfs.as_mut().unwrap().inventory.e2fsck.sha256 = "a".repeat(64);
    assert!(project(&changed, &request, value.clone()).is_err());
    let mut changed = cfg;
    changed.artifacts.kernel.sha256 = "a".repeat(64);
    assert!(project(&changed, &request, value).is_err());
}

#[test]
fn collected_inspector_result_waits_for_outer_ready_commit_instead_of_failing_capture() {
    let (cfg, request, ready) = fixture();
    let mut intermediate = ready.clone();
    intermediate["phase"] = serde_json::json!("captured");
    intermediate["inspection_verified"] = serde_json::json!(false);
    // This is the actual interval between save_inspection_job(Collected) and
    // confirm_parent_inspection(), including a lost final acknowledgement.
    assert!(matches!(
        project(&cfg, &request, intermediate.clone()).unwrap().state,
        RootfsCaptureState::Pending
    ));
    assert!(matches!(
        project(&cfg, &request, ready).unwrap().state,
        RootfsCaptureState::Ready { .. }
    ));
    intermediate["inspector"]["error"] = serde_json::json!("original inspector failed");
    assert!(matches!(
        project(&cfg, &request, intermediate.clone()).unwrap().state,
        RootfsCaptureState::Failed(_)
    ));
    intermediate["inspector"]["error"] = serde_json::Value::Null;
    intermediate["inspector"]["result_observed"] = serde_json::json!(false);
    assert!(matches!(
        project(&cfg, &request, intermediate).unwrap().state,
        RootfsCaptureState::Failed(_)
    ));
}

#[test]
fn disk_gc_is_distinct_from_source_collection_and_failed_inspection_never_becomes_ready() {
    let (cfg, request, mut value) = fixture();
    value["phase"] = serde_json::json!("captured");
    value["inspection_verified"] = serde_json::json!(false);
    value["inspector"] = serde_json::Value::Null;
    assert!(matches!(
        project(&cfg, &request, value.clone()).unwrap().state,
        RootfsCaptureState::Pending
    ));
    value["inspector"] = serde_json::json!({"phase":"collected","result_observed":false,"error":"synthetic lost result"});
    assert!(matches!(
        project(&cfg, &request, value.clone()).unwrap().state,
        RootfsCaptureState::Failed(_)
    ));
    value["inspector"] = serde_json::Value::Null;
    value["source_collected"] = serde_json::json!(true);
    value["source_resumed"] = serde_json::json!(false);
    assert!(matches!(
        project(&cfg, &request, value.clone()).unwrap().state,
        RootfsCaptureState::Failed(_)
    ));
    value["phase"] = serde_json::json!("collected");
    value["reserved_bytes"] = serde_json::json!(0);
    value["disk_absent"] = serde_json::json!(true);
    value["scope"] = serde_json::json!("synthetic independent-content collection");
    // Source continuation is legal when only the independent content was GC'd.
    value["source_collected"] = serde_json::json!(false);
    value["source_resumed"] = serde_json::json!(true);
    assert!(matches!(
        project(&cfg, &request, value.clone()).unwrap().state,
        RootfsCaptureState::Collected
    ));
    value["disk_absent"] = serde_json::json!(false);
    assert!(project(&cfg, &request, value).is_err());
}

#[test]
fn never_dispatched_refusal_needs_original_source_and_positive_closed_id_receipt() {
    let (cfg, request, ready) = fixture();
    let reason = ApiError::new(
        ErrorCode::InvalidState,
        "native rootfs capture closed before reservation",
    );
    let source = ready["manifest"]["intent"]["source"].clone();
    let mut value = serde_json::json!({"capture":request.id,"phase":"refused","capture_outcome":"not_started","reserved_bytes":0,
        "objects_absent":true,"source_released":true,"source_resumed":false,"producer_settled":true,"inspection_verified":false,
        "manifest":null,"reference":null,"error":reason,"refusal":{"format":1,"store":Uuid::new_v4(),"source":source,"reason":reason}});
    assert!(matches!(
        project(&cfg, &request, value.clone()).unwrap().state,
        RootfsCaptureState::Refused { .. }
    ));
    value["refusal"]["source"]["source_generation"] = serde_json::json!(Uuid::new_v4());
    assert!(project(&cfg, &request, value.clone()).is_err());
    value["refusal"]["source"] = source;
    value["objects_absent"] = serde_json::json!(false);
    assert!(project(&cfg, &request, value).is_err());
}

#[test]
fn rootfs_restore_copy_acknowledgement_binds_original_native_operation_generation_and_content() {
    let (cfg, capture, ready) = fixture();
    let RootfsCaptureState::Ready {
        manifest,
        reference,
    } = project(&cfg, &capture, ready).unwrap().state
    else {
        panic!("Ready fixture required")
    };
    let mut create = CreateSandbox::new(PROFILE, cfg.image.clone());
    create.ttl_seconds = 60;
    create.resources = capture.source.resources.clone();
    create.resources.pids = 64;
    let mut target = capture.source.clone();
    target.id = Uuid::new_v4();
    target.state = SandboxState::Pending;
    target.observed_at = None;
    target.resources = create.resources.clone();
    let request = RootfsRestoreRequest {
        snapshot_id: capture.id,
        restoration: Uuid::new_v4(),
        source: capture.handle,
        target,
        request: create,
        manifest: *manifest,
        reference,
    };
    let native = restore_request(&cfg, &request).unwrap();
    assert_eq!(native.request.resources.pids, 64);
    assert_eq!(cfg.rootfs.as_ref().unwrap().guest.pids, 256);
    let generation = Uuid::new_v4();
    let handle = driver::native_handle(cfg.installation_id, request.target.id, generation);
    let sha = request.manifest.objects["disk"]
        .strip_prefix("sha256:")
        .unwrap();
    let value = serde_json::json!({"handle":handle,"state":"running","request_sha256":native.digest().unwrap(),
        "reference":native.reference,"operation":native.operation,"copy":{"target":{"sandbox":request.target.id,
        "generation":generation,"operation":native.operation,"reference":native.reference,"request_sha256":native.digest().unwrap()},
        "content":{"sha256":sha,"size_bytes":64*MIB}}});
    let result = project_restore(&cfg, &request, &handle, value.clone()).unwrap();
    result.validate_for(&request).unwrap();
    for field in ["generation", "operation", "sandbox"] {
        let mut wrong = value.clone();
        wrong["copy"]["target"][field] = serde_json::json!(Uuid::new_v4());
        assert!(
            project_restore(&cfg, &request, &handle, wrong).is_err(),
            "{field}"
        );
    }
    let mut wrong = value.clone();
    wrong["state"] = serde_json::json!("exited");
    assert!(project_restore(&cfg, &request, &handle, wrong).is_err());
    let mut wrong = value.clone();
    wrong["copy"]["content"]["sha256"] = serde_json::json!("1".repeat(64));
    assert!(project_restore(&cfg, &request, &handle, wrong).is_err());
    let mut changed = request;
    changed.target.created_at += chrono::Duration::seconds(1);
    assert!(project_restore(&cfg, &changed, &handle, value).is_err());
}
