//! Synthetic authenticated-wire checks. No source files, VM or cleanup are used.
use super::*;
use goldenhoop_runtime::RootfsCaptureState;

fn fixture(prepared: bool) -> (DriverConfig, RootfsPinRequest, serde_json::Value) {
    let (cfg, capture, ready) = if prepared {
        let (cfg, capture, ready, _) = super::super::rootfs_snapshots::tests::prepared_fixture();
        (cfg, capture, ready)
    } else {
        super::super::rootfs_snapshots::tests::fixture()
    };
    let RootfsCaptureState::Ready {
        manifest,
        reference,
    } = super::super::rootfs_snapshots::project(&cfg, &capture, ready.clone())
        .unwrap()
        .state
    else {
        panic!("synthetic Ready fixture required")
    };
    let request = RootfsPinRequest {
        snapshot_id: capture.id,
        template: Uuid::new_v4(),
        version: Uuid::new_v4(),
        publication: Uuid::new_v4(),
        version_sha256: "a".repeat(64),
        source: capture.handle,
        manifest: *manifest,
        reference,
        defaults: None,
    };
    let pin = native_pin(&cfg, &request).unwrap();
    let value = serde_json::json!({"pin":pin,"phase":"held","content_verified":true,"manifest":ready["manifest"]});
    (cfg, request, value)
}

#[test]
fn configured_and_prepared_pins_project_without_reopening_source_vm_or_image_jobs() {
    for prepared in [false, true] {
        let (cfg, request, value) = fixture(prepared);
        project(&cfg, &request, Action::Verify, value.clone())
            .unwrap()
            .require_verified_held(&request)
            .unwrap();
        let mut inspected = value.clone();
        inspected["content_verified"] = serde_json::json!(false);
        let observed = project(&cfg, &request, Action::Inspect, inspected).unwrap();
        assert!(observed.require_verified_held(&request).is_err());
        assert!(observed.require_closed(&request).is_err());
        let mut closed = value;
        closed["phase"] = serde_json::json!("closed");
        closed["content_verified"] = serde_json::json!(false);
        for action in [Action::Verify, Action::Inspect, Action::Close] {
            let observed = project(&cfg, &request, action, closed.clone()).unwrap();
            observed.require_closed(&request).unwrap();
            assert!(observed.require_verified_held(&request).is_err());
        }
    }
}

#[test]
fn startup_mode_requires_the_exact_captured_and_prepared_boot_content_and_fresh_hold() {
    fn bind(
        cfg: &DriverConfig,
        request: &mut RootfsPinRequest,
        value: &mut serde_json::Value,
        manifest: &crate::rootfs::RootfsManifest,
    ) {
        request.reference = serde_json::to_value(manifest.reference().unwrap()).unwrap();
        value["pin"] = serde_json::to_value(native_pin(cfg, request).unwrap()).unwrap();
        value["manifest"] = serde_json::to_value(manifest).unwrap();
    }
    for prepared in [false, true] {
        let (cfg, mut request, mut value) = fixture(prepared);
        let legacy = project(&cfg, &request, Action::Verify, value.clone()).unwrap();
        assert_eq!(
            legacy.require_startup(&request).unwrap_err().code,
            ErrorCode::UnsupportedCapability
        );
        let mut manifest: crate::rootfs::RootfsManifest =
            serde_json::from_value(value["manifest"].clone()).unwrap();
        manifest.barrier.format = 2;
        manifest.barrier.task_ownership = Some(TaskOwnershipInfo {
            protocol: 1,
            rooted_cgroup2: true,
            max_parallel_commands: 4,
        });
        bind(&cfg, &mut request, &mut value, &manifest);
        let observed = project(&cfg, &request, Action::Verify, value.clone()).unwrap();
        observed.require_startup(&request).unwrap();
        assert_eq!(
            observed.startup.as_ref().unwrap().boot_sha256,
            manifest.intent.boot.fingerprint().unwrap()
        );
        let mut inspected = value.clone();
        inspected["content_verified"] = serde_json::json!(false);
        assert!(
            project(&cfg, &request, Action::Inspect, inspected)
                .unwrap()
                .require_startup(&request)
                .is_err()
        );
        let mut altered = manifest.clone();
        altered.intent.boot.guest_config.sha256 = "9".repeat(64);
        let mut crossed_request = request.clone();
        let mut crossed_value = value.clone();
        bind(&cfg, &mut crossed_request, &mut crossed_value, &altered);
        assert!(project(&cfg, &crossed_request, Action::Verify, crossed_value).is_err());
        // The capture hash must change with the actual observed task mode.
        let original_reference = request.reference.clone();
        manifest
            .barrier
            .task_ownership
            .as_mut()
            .unwrap()
            .rooted_cgroup2 = false;
        manifest
            .barrier
            .task_ownership
            .as_mut()
            .unwrap()
            .max_parallel_commands = 1;
        bind(&cfg, &mut request, &mut value, &manifest);
        assert_ne!(request.reference, original_reference);
        let unsupported = project(&cfg, &request, Action::Verify, value).unwrap();
        unsupported.require_verified_held(&request).unwrap();
        assert_eq!(
            unsupported.require_startup(&request).unwrap_err().code,
            ErrorCode::UnsupportedCapability
        );
    }
}

#[test]
fn native_preflight_rejects_foreign_installation_generation_reference_and_manifest_kind() {
    let (cfg, request, _) = fixture(true);
    let edits: [fn(&mut RootfsPinRequest); 8] = [
        |r| r.source.backend_ref = "invented-native-generation".into(),
        |r| r.source.profile = "unrelated-runtime".into(),
        |r| r.reference["installation"] = serde_json::json!(Uuid::new_v4()),
        |r| r.reference["capture"] = serde_json::json!(Uuid::new_v4()),
        |r| r.reference["manifest_sha256"] = serde_json::json!("A".repeat(64)),
        |r| r.manifest.kind = SnapshotKind::MemoryAndDisk,
        |r| r.manifest.architecture = "aarch64".into(),
        |r| r.manifest.runtime_version = "another-version".into(),
    ];
    for edit in edits {
        let mut changed = request.clone();
        edit(&mut changed);
        assert!(native_pin(&cfg, &changed).is_err());
    }
    let mut changed = cfg;
    changed.rootfs.as_mut().unwrap().inspector_image = None;
    assert_eq!(
        native_pin(&changed, &request).unwrap_err().code,
        ErrorCode::UnsupportedCapability
    );
}

#[test]
fn crossed_pin_or_native_source_manifests_cannot_authorize_publication_or_closure() {
    for prepared in [false, true] {
        let (cfg, request, value) = fixture(prepared);
        for field in ["template", "version", "publication"] {
            let mut changed = value.clone();
            changed["pin"][field] = serde_json::json!(Uuid::new_v4());
            assert!(project(&cfg, &request, Action::Verify, changed).is_err());
        }
        let mut changed = value.clone();
        changed["pin"]["version_sha256"] = serde_json::json!("b".repeat(64));
        assert!(project(&cfg, &request, Action::Verify, changed).is_err());
        for field in ["installation", "capture"] {
            let mut changed = value.clone();
            changed["pin"]["reference"][field] = serde_json::json!(Uuid::new_v4());
            assert!(project(&cfg, &request, Action::Verify, changed).is_err());
        }
        let mut changed = value.clone();
        changed["manifest"]["disk"]["sha256"] = serde_json::json!("b".repeat(64));
        assert!(project(&cfg, &request, Action::Verify, changed).is_err());
        let mut changed_request = request.clone();
        changed_request
            .manifest
            .objects
            .insert("disk".into(), format!("sha256:{}", "b".repeat(64)));
        assert!(project(&cfg, &changed_request, Action::Verify, value.clone()).is_err());
        let mut changed_request = request.clone();
        changed_request.source = super::super::driver::native_handle(
            cfg.installation_id,
            request.source.sandbox_id,
            Uuid::new_v4(),
        );
        native_pin(&cfg, &changed_request).unwrap();
        assert!(project(&cfg, &changed_request, Action::Verify, value.clone()).is_err());
        let mut changed_request = request.clone();
        changed_request.source.sandbox_id = Uuid::new_v4();
        changed_request.manifest.source_sandbox_id = changed_request.source.sandbox_id;
        changed_request.source = super::super::driver::native_handle(
            cfg.installation_id,
            changed_request.source.sandbox_id,
            Uuid::new_v4(),
        );
        native_pin(&cfg, &changed_request).unwrap();
        assert!(project(&cfg, &changed_request, Action::Verify, value.clone()).is_err());
        let mut changed = value;
        changed["phase"] = serde_json::json!("closed");
        changed["pin"]["publication"] = serde_json::json!(Uuid::new_v4());
        changed["content_verified"] = serde_json::json!(false);
        assert!(project(&cfg, &request, Action::Close, changed).is_err());
    }
}

#[test]
fn missing_unverified_or_contradictory_replies_never_become_ready_or_closed() {
    let (cfg, request, value) = fixture(false);
    for action in [Action::Inspect, Action::Close] {
        assert!(project(&cfg, &request, action, value.clone()).is_err());
    }
    let mut unverified = value.clone();
    unverified["content_verified"] = serde_json::json!(false);
    assert!(project(&cfg, &request, Action::Verify, unverified.clone()).is_err());
    assert!(project(&cfg, &request, Action::Close, unverified).is_err());
    for changed in [
        serde_json::Value::Null,
        serde_json::json!({}),
        serde_json::json!({"phase":"closed"}),
    ] {
        assert!(project(&cfg, &request, Action::Close, changed).is_err());
    }
    let mut changed = value.clone();
    changed["unexpected_authority"] = serde_json::json!(true);
    assert!(project(&cfg, &request, Action::Verify, changed).is_err());
    let mut changed = value;
    changed["phase"] = serde_json::json!("closed");
    for action in [Action::Verify, Action::Inspect, Action::Close] {
        assert!(project(&cfg, &request, action, changed.clone()).is_err());
    }
}

#[test]
fn native_machine_constraints_reject_before_verification_but_never_block_original_closure() {
    for prepared in [false, true] {
        let (cfg, mut request, value) = fixture(prepared);
        let mut defaults = CreateSandbox::new(PROFILE, request.manifest.image_digest.clone());
        defaults.resources.memory_bytes = 128 * MIB;
        defaults.resources.pids = 16;
        defaults.ttl_seconds = 60;
        request.defaults = Some(Box::new(defaults));
        validate_defaults(&cfg, &request).unwrap();
        project(&cfg, &request, Action::Verify, value.clone()).unwrap();
        for edit in [
            |d: &mut CreateSandbox| d.resources.cpu_millis = 0,
            |d: &mut CreateSandbox| d.resources.cpu_millis = u32::MAX,
            |d: &mut CreateSandbox| d.resources.memory_bytes = 127 * MIB,
            |d: &mut CreateSandbox| d.resources.memory_bytes += 1,
            |d: &mut CreateSandbox| d.resources.memory_bytes = u64::MAX,
            |d: &mut CreateSandbox| d.resources.pids = 15,
            |d: &mut CreateSandbox| d.resources.pids = u32::MAX,
            |d: &mut CreateSandbox| d.ttl_seconds = 0,
            |d: &mut CreateSandbox| d.ttl_seconds = u64::MAX,
            |d: &mut CreateSandbox| {
                d.required_capabilities.insert(Capability::Pty);
            },
            |d: &mut CreateSandbox| {
                d.required_capabilities.insert(Capability::MemorySnapshot);
            },
            |d: &mut CreateSandbox| d.child_budget = Some(ResourceLimits::default()),
            |d: &mut CreateSandbox| d.feature_limit = Some(Default::default()),
            |d: &mut CreateSandbox| d.network.default_action = NetworkAction::Allow,
        ] {
            let mut changed = request.clone();
            edit(changed.defaults.as_mut().unwrap());
            assert!(validate_defaults(&cfg, &changed).is_err());
            assert!(project(&cfg, &changed, Action::Verify, value.clone()).is_err());
            let mut inspected = value.clone();
            inspected["content_verified"] = serde_json::json!(false);
            project(&cfg, &changed, Action::Inspect, inspected.clone()).unwrap();
            inspected["phase"] = serde_json::json!("closed");
            for action in [Action::Verify, Action::Inspect, Action::Close] {
                project(&cfg, &changed, action, inspected.clone())
                    .unwrap()
                    .require_closed(&changed)
                    .unwrap();
            }
        }
    }
}
