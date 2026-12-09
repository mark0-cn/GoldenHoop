//! Protected local metadata and recovery tests. No VM/provider is exercised.
use super::*;

fn fixture(directory: &Path) -> (DriverConfig, RootfsProbe) {
    // Distribution layouts may make this known fixture tool a symlink.
    // Production inputs still pass unchanged through the strict reader below.
    let binary = std::fs::canonicalize("/usr/bin/true").unwrap();
    let (sha256, size) = digest(trusted_file(&binary).unwrap()).unwrap();
    let artifact = Artifact {
        path: binary,
        sha256,
        size,
    };
    let cfg = DriverConfig {
        desktop_rootfs_sha256: None,
        native_volumes: None,
        volume_snapshots: None,
        installation_id: Uuid::new_v4(),
        data_root: directory.join("d"),
        artifacts: BootInput {
            firecracker: artifact.clone(),
            jailer: artifact.clone(),
            kernel: artifact.clone(),
            rootfs: artifact.clone(),
        },
        supervisor: artifact.clone(),
        image: format!("sha256:{}", artifact.sha256),
        prepared_images: None,
        checkpoints: None,
        rootfs: None,
        max_resources: ResourceLimits {
            cpu_millis: 1000,
            memory_bytes: 256 * MIB,
            pids: 64,
        },
        capacity: HostCapacity::default(),
        max_ttl_seconds: 300,
    };
    let mut source_request = CreateSandbox::new(PROFILE, cfg.image.clone());
    source_request.resources = cfg.max_resources.clone();
    source_request.resources.pids = 32;
    source_request.ttl_seconds = 240;
    let mut target_request = source_request.clone();
    target_request.resources.pids = 64;
    let now = Utc::now();
    let source = Sandbox {
        gpu_count: None,
        id: Uuid::new_v4(),
        profile: PROFILE.into(),
        image: cfg.image.clone(),
        state: SandboxState::Pending,
        desired_state: DesiredState::Running,
        cleanup: CleanupState::Pending,
        created_at: now,
        expires_at: now + chrono::Duration::seconds(240),
        observed_at: None,
        resources: source_request.resources.clone(),
        metadata: Default::default(),
        reason: None,
    };
    let mut target = source.clone();
    target.id = Uuid::new_v4();
    target.resources = target_request.resources.clone();
    let probe = RootfsProbe {
        format: 1,
        id: Uuid::new_v4(),
        installation: cfg.installation_id,
        context_sha256: probe_context(&cfg).unwrap(),
        source,
        target,
        source_request,
        target_request,
        capture: Uuid::new_v4(),
        operation: Uuid::new_v4(),
        source_execution: Uuid::new_v4(),
        target_execution: Uuid::new_v4(),
        source_handle: None,
        reference: None,
        checked: false,
        collected: false,
        step: "reserved".into(),
        error: None,
        collection_errors: Vec::new(),
        startup: None,
    };
    (cfg, probe)
}

#[test]
fn startup_advertisement_needs_matching_task_boot_and_positive_collection() {
    let directory = tempfile::tempdir().unwrap();
    let (_, mut probe) = fixture(directory.path());
    let context = probe.context_sha256.clone();
    let boot = "a".repeat(64);
    probe.checked = true;
    probe.collected = true;
    assert!(!probe.supports_startup(&context, &boot));
    probe.format = 2;
    probe.startup = Some(StartupProbe {
        resident: Uuid::new_v4(),
        cancelled: Uuid::new_v4(),
        ordinary: Uuid::new_v4(),
        boot_sha256: Some(boot.clone()),
        checked: true,
        error: None,
    });
    assert!(probe.supports_startup(&context, &boot));
    assert!(!probe.supports_startup(&"b".repeat(64), &boot));
    assert!(!probe.supports_startup(&context, &"c".repeat(64)));
    probe.collected = false;
    assert!(!probe.supports_startup(&context, &boot));
    probe.collected = true;
    probe.checked = false;
    assert!(!probe.supports_startup(&context, &boot));
    probe.checked = true;
    probe.startup.as_mut().unwrap().checked = false;
    assert!(!probe.supports_startup(&context, &boot));
    probe.startup.as_mut().unwrap().checked = true;
    probe.startup.as_mut().unwrap().error = Some("collection uncertain".into());
    assert!(!probe.supports_startup(&context, &boot));
    probe.startup.as_mut().unwrap().error = None;
    probe.error = Some("basic rootfs proof failed".into());
    assert!(!probe.supports_startup(&context, &boot));
    let path = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!path.exists());
}

#[test]
fn old_rootfs_proofs_and_boolean_startup_claims_cannot_gain_independent_task_authority() {
    let directory = tempfile::tempdir().unwrap();
    let (cfg, mut probe) = fixture(directory.path());
    probe.validate(&cfg, probe.id).unwrap();
    assert!(
        serde_json::to_value(&probe)
            .unwrap()
            .get("startup")
            .is_none()
    );
    probe.startup = Some(StartupProbe {
        resident: Uuid::new_v4(),
        cancelled: Uuid::new_v4(),
        ordinary: Uuid::new_v4(),
        boot_sha256: None,
        checked: false,
        error: None,
    });
    assert!(probe.validate(&cfg, probe.id).is_err());
    probe.format = 2;
    probe.validate(&cfg, probe.id).unwrap();
    probe.startup.as_mut().unwrap().checked = true;
    assert!(probe.validate(&cfg, probe.id).is_err());
    probe.startup.as_mut().unwrap().checked = false;
    probe.startup.as_mut().unwrap().ordinary = probe.source_execution;
    assert!(probe.validate(&cfg, probe.id).is_err());
}

#[tokio::test]
async fn native_create_requires_observed_startup_and_preserves_preallocation_resource_guards() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let directory = tempfile::Builder::new()
        .prefix("grp-")
        .tempdir_in("/var/lib")
        .unwrap();
    let path = directory.path().to_owned();
    let outcome = tokio::spawn(async move {
        let (cfg, mut probe) = fixture(&path);
        let lease = metadata::claim_installation(&cfg.data_root, cfg.installation_id).unwrap();
        let engine = NativeEngine::connect(cfg, lease).unwrap();
        probe
            .source_request
            .required_capabilities
            .insert(Capability::TemplateStartup);
        // Deliberately invalid hard limits stop the accepted feature at the
        // next guard, before a journal, copy, supervisor or VMM can be created.
        probe.source_request.resources.cpu_millis = 0;
        probe.source.resources = probe.source_request.resources.clone();
        let refused = engine
            .create(&probe.source, &probe.source_request)
            .await
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::UnsupportedCapability);
        engine
            .inner
            .profile
            .write()
            .await
            .capabilities
            .insert(Capability::TemplateStartup);
        let limits = engine
            .create(&probe.source, &probe.source_request)
            .await
            .unwrap_err();
        assert_eq!(limits.code, ErrorCode::InvalidRequest);
        assert!(limits.message.contains("native resource bounds"));
        probe
            .source_request
            .required_capabilities
            .insert(Capability::Pty);
        assert_eq!(
            engine
                .create(&probe.source, &probe.source_request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedCapability
        );
        probe
            .source_request
            .required_capabilities
            .remove(&Capability::Pty);
        engine
            .inner
            .profile
            .write()
            .await
            .capabilities
            .remove(&Capability::TemplateStartup);
        assert_eq!(
            engine
                .create(&probe.source, &probe.source_request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedCapability
        );
        assert!(engine.records().unwrap().is_empty());
    });
    let result = outcome.await;
    let path = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!path.exists());
    result.unwrap();
}

#[tokio::test]
async fn interrupted_unstarted_intent_reopens_for_collection_without_proving_support() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let directory = tempfile::Builder::new()
        .prefix("grp-")
        .tempdir_in("/var/lib")
        .unwrap();
    let path = directory.path().to_owned();
    let outcome = tokio::spawn(async move {
        let (cfg, mut probe) = fixture(&path);
        let lease = metadata::claim_installation(&cfg.data_root, cfg.installation_id).unwrap();
        let engine = NativeEngine::connect(cfg.clone(), lease).unwrap();
        assert!(engine.rootfs_probes().unwrap().is_empty());
        metadata::initial_json(&probe.path(&cfg), &probe).unwrap();
        drop(engine);
        let lease = metadata::claim_installation(&cfg.data_root, cfg.installation_id).unwrap();
        let reopened = NativeEngine::connect(cfg.clone(), lease).unwrap();
        assert_eq!(reopened.rootfs_probes().unwrap().len(), 1);
        reopened.collect_rootfs_probe(&mut probe).await.unwrap();
        assert!(probe.collected && !probe.checked);
        assert!(reopened.records().unwrap().is_empty());
        assert!(
            !reopened
                .inner
                .profile
                .read()
                .await
                .capabilities
                .contains(&Capability::RootfsSnapshot)
        );
        assert!(probe.boot_request().is_err());
        let mut changed = probe.clone();
        changed.checked = true;
        assert!(changed.save(&cfg).is_err());
        changed = probe.clone();
        changed.target.id = changed.source.id;
        assert!(changed.save(&cfg).is_err());
        changed = probe.clone();
        changed.target_request.resources.pids = 32;
        assert!(changed.save(&cfg).is_err());
        changed.target.resources.pids = 32;
        assert!(changed.validate(&cfg, changed.id).is_ok());
        assert!(!reopened.rootfs_probes().unwrap()[0].checked);
    });
    let result = outcome.await;
    let path = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!path.exists());
    result.unwrap();
}

#[tokio::test]
async fn missing_original_source_cannot_turn_a_stored_handle_into_collection_or_support() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let directory = tempfile::Builder::new()
        .prefix("grp-")
        .tempdir_in("/var/lib")
        .unwrap();
    let path = directory.path().to_owned();
    let outcome = tokio::spawn(async move {
        let (cfg, mut probe) = fixture(&path);
        let lease = metadata::claim_installation(&cfg.data_root, cfg.installation_id).unwrap();
        let engine = NativeEngine::connect(cfg.clone(), lease).unwrap();
        engine.rootfs_probes().unwrap();
        probe.source_handle = Some(native_handle(
            cfg.installation_id,
            probe.source.id,
            Uuid::new_v4(),
        ));
        probe.reference = Some(RootfsReference {
            installation: cfg.installation_id,
            capture: probe.capture,
            manifest_sha256: "a".repeat(64),
        });
        metadata::initial_json(&probe.path(&cfg), &probe).unwrap();
        assert!(engine.collect_rootfs_probe(&mut probe).await.is_err());
        assert!(!probe.checked && !probe.collected);
        let stored = &engine.rootfs_probes().unwrap()[0];
        assert!(!stored.checked && !stored.collected);
        assert_eq!(stored.collection_errors.len(), 1);
        assert!(!cfg.record_path(probe.target.id).exists());
        assert!(engine.records().unwrap().is_empty());
        let request = stored.boot_request().unwrap();
        assert_eq!(request.request.resources.pids, 64);
        assert_eq!(request.sandbox.id, probe.target.id);
        assert_eq!(request.operation, probe.operation);
        let mut foreign = probe.clone();
        foreign.reference.as_mut().unwrap().installation = Uuid::new_v4();
        assert!(foreign.save(&cfg).is_err());
        foreign = probe.clone();
        foreign.source_handle.as_mut().unwrap().sandbox_id = Uuid::new_v4();
        assert!(foreign.save(&cfg).is_err());
        assert_eq!(
            engine.rootfs_probes().unwrap()[0].source_handle,
            probe.source_handle
        );
    });
    let result = outcome.await;
    let path = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!path.exists());
    result.unwrap();
}
