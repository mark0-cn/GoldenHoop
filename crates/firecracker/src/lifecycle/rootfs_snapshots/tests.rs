//! Synthetic authenticated-wire projection only; no runtime or cleanup claim.
use super::*;
use crate::rootfs::RootfsOrigin;
use goldenhoop_image_builder::{Content, RootfsGuestConfig, RootfsInspectionInventory};

pub(in crate::lifecycle) fn prepared_fixture() -> (
    DriverConfig,
    RootfsCaptureRequest,
    serde_json::Value,
    goldenhoop_images::ReadyImageInfo,
) {
    use goldenhoop_image_builder::{BuilderInventory, PreparedImage};
    use goldenhoop_images::{PreparedImageReference, ReadyImageInfo};
    let (mut cfg, mut request, mut value) = fixture();
    let inventory = &cfg.rootfs.as_ref().unwrap().inventory;
    let builder = BuilderInventory {
        format: 1,
        builder_version: inventory.builder_version.clone(),
        agent: inventory.agent.clone(),
        init: inventory.init.clone(),
        mke2fs: inventory.e2fsck.clone(),
        e2fsck: inventory.e2fsck.clone(),
    };
    let image = PreparedImage {
        format: 1,
        generation: Uuid::new_v4(),
        archive: Content {
            sha256: "a".repeat(64),
            size_bytes: 512,
        },
        agent: builder.agent.clone(),
        init: builder.init.clone(),
        disk: Content {
            sha256: "d".repeat(64),
            size_bytes: 64 * MIB,
        },
        mke2fs: builder.mke2fs.clone(),
        e2fsck: builder.e2fsck.clone(),
        created_at: request.created_at,
        builder_version: builder.builder_version.clone(),
    };
    let info = ReadyImageInfo {
        reference: PreparedImageReference::for_manifest(Uuid::new_v4(), &image).unwrap(),
        manifest: image,
    };
    cfg.prepared_images = Some(PreparedImagePolicy {
        inventory: builder,
        max_disk_bytes: 128 * MIB,
        disk_budget_bytes: 256 * MIB,
        staging_root: "/synthetic-no-preparation-job".into(),
        staging_bytes: 128 * MIB,
        allow_runc_development: false,
    });
    let mut manifest: RootfsManifest = serde_json::from_value(value["manifest"].clone()).unwrap();
    manifest.intent.origin = RootfsOrigin::Prepared {
        image: info.reference.id,
        generation: info.reference.generation,
        manifest_sha256: info.reference.manifest_sha256.clone(),
        disk: crate::rootfs::RootfsArtifact {
            sha256: info.manifest.disk.sha256.clone(),
            size_bytes: info.manifest.disk.size_bytes,
        },
    };
    manifest.intent.boot = cfg
        .rootfs_boot_contract_for_origin(&manifest.intent.origin)
        .unwrap();
    request.source.image = info.reference.to_string();
    value["reference"] = serde_json::to_value(manifest.reference().unwrap()).unwrap();
    value["manifest"] = serde_json::to_value(manifest).unwrap();
    (cfg, request, value, info)
}

#[test]
fn prepared_rootfs_projection_binds_original_image_and_fixed_guest_assets_without_image_job_io() {
    let (cfg, capture, ready, _) = prepared_fixture();
    validate(&cfg, &capture).unwrap();
    assert_ne!(
        ready["manifest"]["intent"]["boot"]["guest_config"],
        serde_json::to_value(&cfg.rootfs.as_ref().unwrap().guest_config).unwrap()
    );
    let RootfsCaptureState::Ready {
        manifest,
        reference,
    } = project(&cfg, &capture, ready.clone()).unwrap().state
    else {
        panic!("prepared Ready required")
    };
    assert_eq!(manifest.image_digest, capture.source.image);
    let mut create = CreateSandbox::new(PROFILE, capture.source.image.clone());
    create.ttl_seconds = 60;
    create.resources = capture.source.resources.clone();
    create.resources.pids = 64;
    let mut target = capture.source.clone();
    target.id = Uuid::new_v4();
    target.state = SandboxState::Pending;
    target.observed_at = None;
    target.resources = create.resources.clone();
    let restore = RootfsRestoreRequest {
        snapshot_id: capture.id,
        restoration: Uuid::new_v4(),
        source: capture.handle.clone(),
        target,
        request: create,
        manifest: *manifest,
        reference,
    };
    assert_eq!(
        restore_request(&cfg, &restore)
            .unwrap()
            .request
            .resources
            .pids,
        64
    );
    let mut wrong = capture.clone();
    wrong.source.image = cfg.image.clone();
    assert!(project(&cfg, &wrong, ready.clone()).is_err());
    let mut wrong = ready.clone();
    wrong["manifest"]["intent"]["origin"]["generation"] = serde_json::json!(Uuid::new_v4());
    let altered: RootfsManifest = serde_json::from_value(wrong["manifest"].clone()).unwrap();
    wrong["reference"] = serde_json::to_value(altered.reference().unwrap()).unwrap();
    assert!(project(&cfg, &capture, wrong).is_err());
    let mut wrong = ready.clone();
    wrong["manifest"]["intent"]["boot"]["guest_config"] =
        serde_json::to_value(&cfg.rootfs.as_ref().unwrap().guest_config).unwrap();
    let altered: RootfsManifest = serde_json::from_value(wrong["manifest"].clone()).unwrap();
    wrong["reference"] = serde_json::to_value(altered.reference().unwrap()).unwrap();
    assert!(project(&cfg, &capture, wrong).is_err());
    let mut changed = cfg.clone();
    changed
        .prepared_images
        .as_mut()
        .unwrap()
        .inventory
        .agent
        .sha256 = "c".repeat(64);
    assert!(project(&changed, &capture, ready.clone()).is_err());
    changed = cfg;
    changed.prepared_images = None;
    assert!(project(&changed, &capture, ready).is_err());
    assert!(restore_request(&changed, &restore).is_err());
}

pub(in crate::lifecycle) fn source_journal(cfg: &DriverConfig) -> VmJournal {
    VmJournal {
        volume_boot: None,
        format: 1,
        owner: VmOwner {
            installation_id: cfg.installation_id,
            sandbox_id: Uuid::new_v4(),
            generation: Uuid::new_v4(),
            request_sha256: "f".repeat(64),
            expires_at: Utc::now() + chrono::Duration::seconds(120),
            host_boot_id: Uuid::new_v4().to_string(),
            boot_deadline_ns: 1,
        },
        artifacts: cfg.artifacts.clone(),
        selected_image: None,
        rootfs_boot: None,
        profile_probe_context_sha256: None,
        capture_hold: None,
        rootfs_hold: None,
        volume_snapshot_hold: None,
        restore: None,
        resources: ResourceLimits {
            cpu_millis: 500,
            memory_bytes: 128 * MIB,
            pids: 64,
        },
        supervisor: None,
        supervisor_cgroup_identity: None,
        vm_cgroup_identity: None,
        vm_root: None,
        root_collection_started: false,
        supervisor_artifact: cfg.supervisor.clone(),
        original_cgroup: "/sys/fs/cgroup".into(),
        process: None,
        phase: "reserved".into(),
        ever_ready: false,
        error: None,
        console_tail: String::new(),
        supervisor_stderr_tail: String::new(),
        supervisor_cgroup_events: Default::default(),
    }
}

#[test]
fn recapturing_independent_rootfs_targets_preserves_image_origin_after_source_content_gc() {
    // Metadata/path admission only; no VM or runtime recovery claim.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    for prepared in [false, true] {
        let (mut cfg, _, ready) = if prepared {
            let (cfg, request, ready, _) = prepared_fixture();
            (cfg, request, ready)
        } else {
            fixture()
        };
        let directory = tempfile::Builder::new()
            .prefix("gho-")
            .tempdir_in("/tmp")
            .unwrap();
        cfg.data_root = directory.path().to_path_buf();
        std::fs::create_dir(cfg.data_root.join("vm")).unwrap();
        let manifest: RootfsManifest = serde_json::from_value(ready["manifest"].clone()).unwrap();
        let mut record = source_journal(&cfg);
        let target = crate::rootfs::storage::RootfsBootTarget::observe(
            manifest.reference().unwrap(),
            Uuid::new_v4(),
            record.owner.sandbox_id,
            record.owner.generation,
            record.owner.request_sha256.clone(),
            cfg.paths(record.owner.generation).unwrap().root,
        )
        .unwrap();
        let binding = RootfsBootBinding {
            target,
            manifest: manifest.clone(),
        };
        record.artifacts = cfg.rootfs_boot_artifacts(&binding).unwrap();
        record.rootfs_boot = Some(binding);
        record.validate(&cfg, record.owner.sandbox_id).unwrap();
        assert_ne!(record.artifacts.rootfs.sha256, cfg.artifacts.rootfs.sha256);
        assert_eq!(
            cfg.rootfs_source_origin(&record).unwrap(),
            manifest.intent.origin
        );
        // Neither original capture content nor prepared staging exists here.
        assert!(!cfg.data_root.join("rootfs").exists());
        let path = directory.path().to_path_buf();
        directory.close().unwrap();
        assert!(!path.exists());
    }
}

#[test]
fn prepared_capture_source_rejects_manifest_transposition_without_querying_mutable_jobs() {
    let (cfg, _, _, info) = prepared_fixture();
    let mut record = source_journal(&cfg);
    record.artifacts = cfg
        .selected_artifacts(record.owner.generation, &info)
        .unwrap();
    record.selected_image = Some(info);
    record.validate(&cfg, record.owner.sandbox_id).unwrap();
    let origin = cfg.rootfs_source_origin(&record).unwrap();
    assert_eq!(
        cfg.rootfs_image_name(&origin).unwrap(),
        record
            .selected_image
            .as_ref()
            .unwrap()
            .reference
            .to_string()
    );
    record.selected_image.as_mut().unwrap().manifest.disk.sha256 = "a".repeat(64);
    assert!(cfg.rootfs_source_origin(&record).is_err());
}

pub(in crate::lifecycle) fn fixture() -> (DriverConfig, RootfsCaptureRequest, serde_json::Value) {
    let mut manifest = crate::rootfs::tests::fixture();
    let content = |a: &crate::rootfs::RootfsArtifact| Content {
        sha256: a.sha256.clone(),
        size_bytes: a.size_bytes,
    };
    let inventory = RootfsInspectionInventory {
        format: 1,
        builder_version: goldenhoop_image_builder::BUILDER_VERSION.into(),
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
        desktop_rootfs_sha256: None,
        native_volumes: None,
        volume_snapshots: None,
        installation_id: manifest.intent.source.installation,
        data_root: "/synthetic-rfs".into(),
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
            gpu_count: None,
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
