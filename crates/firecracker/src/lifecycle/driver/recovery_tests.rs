//! Recovery must preserve unacknowledged intent and require observed absence.
use super::*;

struct Fixture {
    directory: tempfile::TempDir,
    cfg: DriverConfig,
    request: CreateSandbox,
    sandbox: Sandbox,
    record: VmJournal,
    engine: NativeEngine,
}

fn fixture() -> Fixture {
    let directory = tempfile::Builder::new()
        .prefix("gm-")
        .tempdir_in("/var/lib")
        .unwrap();
    let artifact_path = PathBuf::from("/usr/bin/true");
    let (sha256, size) = digest(trusted_file(&artifact_path).unwrap()).unwrap();
    let artifact = Artifact {
        path: artifact_path,
        sha256,
        size,
    };
    let supervisor_path = PathBuf::from("/usr/bin/sleep");
    let (sha256, size) = digest(trusted_file(&supervisor_path).unwrap()).unwrap();
    let resources = ResourceLimits {
        cpu_millis: 500,
        memory_bytes: 256 * MIB,
        pids: 32,
    };
    let cfg = DriverConfig {
        desktop_rootfs_sha256: None,
        native_volumes: None,
        volume_snapshots: None,
        installation_id: Uuid::new_v4(),
        data_root: directory.path().join("d"),
        artifacts: BootInput {
            firecracker: artifact.clone(),
            jailer: artifact.clone(),
            kernel: artifact.clone(),
            rootfs: artifact.clone(),
        },
        image: format!("sha256:{}", artifact.sha256),
        checkpoints: None,
        prepared_images: None,
        supervisor: Artifact {
            path: supervisor_path,
            sha256,
            size,
        },
        rootfs: None,
        max_resources: resources.clone(),
        capacity: HostCapacity::default(),
        max_ttl_seconds: 300,
    };
    let mut request = CreateSandbox::new(PROFILE, cfg.image.clone());
    request.resources = resources.clone();
    request.ttl_seconds = 120;
    let now = Utc::now();
    let id = Uuid::new_v4();
    let generation = Uuid::new_v4();
    let sandbox = Sandbox {
        gpu_count: None,
        id,
        profile: PROFILE.into(),
        image: cfg.image.clone(),
        state: SandboxState::Pending,
        desired_state: DesiredState::Running,
        cleanup: CleanupState::Pending,
        created_at: now,
        expires_at: now + chrono::Duration::seconds(120),
        observed_at: None,
        resources: resources.clone(),
        metadata: Default::default(),
        reason: None,
    };
    let lease = metadata::claim_installation(&cfg.data_root, cfg.installation_id).unwrap();
    for name in ["records", "vm"] {
        private_directory(&cfg.data_root.join(name)).unwrap();
    }
    let record = VmJournal {
        volume_boot: None,
        format: 1,
        owner: VmOwner {
            installation_id: cfg.installation_id,
            sandbox_id: id,
            generation,
            request_sha256: request_digest(&request).unwrap(),
            expires_at: sandbox.expires_at,
            host_boot_id: boot_id().unwrap(),
            boot_deadline_ns: boottime_ns().unwrap() + 120_000_000_000,
        },
        artifacts: cfg.artifacts.clone(),
        selected_image: None,
        rootfs_boot: None,
        capture_hold: None,
        rootfs_hold: None,
        volume_snapshot_hold: None,
        restore: None,
        profile_probe_context_sha256: None,
        resources,
        supervisor: None,
        supervisor_cgroup_identity: None,
        vm_cgroup_identity: None,
        vm_root: None,
        root_collection_started: false,
        supervisor_artifact: cfg.supervisor.clone(),
        original_cgroup: supervisor::original_cgroup().unwrap(),
        process: None,
        phase: "reserved".into(),
        ever_ready: false,
        error: None,
        console_tail: String::new(),
        supervisor_stderr_tail: String::new(),
        supervisor_cgroup_events: Default::default(),
    };
    atomic_json(&cfg.record_path(id), &record).unwrap();
    let engine = NativeEngine::connect(cfg.clone(), lease).unwrap();
    Fixture {
        directory,
        cfg,
        request,
        sandbox,
        record,
        engine,
    }
}

#[tokio::test]
async fn recovered_unacknowledged_intent_never_replays_or_signals_on_create_error() {
    // SAFETY: geteuid takes no arguments and only reads process credentials.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let Fixture {
        directory,
        cfg,
        request,
        sandbox,
        record,
        engine,
    } = fixture();
    let id = sandbox.id;
    let paths = cfg.paths(record.owner.generation).unwrap();
    assert!(!paths.root.exists() && !paths.vm_cgroup.exists() && !paths.supervisor_cgroup.exists());
    let snapshot = std::fs::read(cfg.record_path(id)).unwrap();
    let observed = engine.observe_recovery().await.unwrap();
    assert_eq!(observed.len(), 1);
    assert!(!observed[0].authenticated && observed[0].observed_state == ObservedState::Unknown);
    let outcome = tokio::time::timeout(
        Duration::from_millis(80),
        engine.create_owned(&sandbox, &request, None, None, None, None),
    )
    .await;
    let unchanged = std::fs::read(cfg.record_path(id)).unwrap() == snapshot;
    let absent =
        !paths.root.exists() && !paths.vm_cgroup.exists() && !paths.supervisor_cgroup.exists();
    let no_children = engine.inner.children.lock().unwrap().is_empty();
    // The fixture uses no KVM and grants no runtime capability. If a
    // regression dispatched its inert helper, use only normal owned drain.
    if !absent || !no_children {
        let handle = engine.handle(&record);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let _ = engine.reap_children();
            if engine.remove(&handle).await.is_ok() {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                let retained = directory.keep();
                panic!(
                    "unexpected owned dispatch retained for reconciliation: {}",
                    retained.display()
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    assert!(
        outcome.is_err(),
        "must wait for the original effect instead of replaying create"
    );
    assert!(
        unchanged && absent && no_children,
        "recovery dispatched or rewrote an unacknowledged reservation"
    );
    assert_eq!(
        engine.inner.profile.read().await.availability,
        Availability::Unverified
    );

    // This real process is intentionally absent from this engine's owned
    // child registry, as a previous manager's supervisor would be. The
    // fixture parent still owns its final kill/wait; no KVM is involved.
    let mut child = tokio::process::Command::new(&cfg.supervisor.path)
        .arg("60")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let identity = process_identity(child.id().unwrap()).unwrap();
    let mut pending = record.clone();
    pending.supervisor = Some(identity.clone());
    pending.phase = "preparing".into();
    atomic_json(&cfg.record_path(id), &pending).unwrap();
    let snapshot = std::fs::read(cfg.record_path(id)).unwrap();
    let mut expired = sandbox.clone();
    expired.created_at = Utc::now() - chrono::Duration::seconds(121);
    expired.expires_at = expired.created_at + chrono::Duration::seconds(120);
    let result =
        tokio::time::timeout(Duration::from_secs(2), engine.create(&expired, &request)).await;
    let preserved = child.try_wait().unwrap().is_none()
        && std::fs::read(cfg.record_path(id)).unwrap() == snapshot;
    child.kill().await.unwrap();
    child.wait().await.unwrap();
    assert!(super::super::reaper::process_absent(&identity).unwrap());
    assert!(result.is_ok_and(|value| value.is_err()));
    assert!(
        preserved,
        "a rejected create retry signalled or rewrote an unacknowledged adopted supervisor"
    );
    drop(engine);
    let path = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!path.exists());
}

#[tokio::test]
async fn closed_initial_boot_requires_exact_intent_and_physical_absence() {
    // SAFETY: geteuid takes no arguments and only reads process credentials.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let Fixture {
        directory,
        cfg,
        request,
        sandbox,
        mut record,
        engine,
    } = fixture();
    let mut unknown = sandbox.clone();
    unknown.id = Uuid::new_v4();
    for original in [&unknown, &sandbox] {
        assert!(
            engine
                .observe_initial_boot_closure(original, &request, vec![])
                .await
                .unwrap()
                .is_none()
        );
    }

    let path = cfg.record_path(sandbox.id);
    record.phase = "collected".into();
    atomic_json(&path, &record).unwrap();
    assert!(engine.discover().await.unwrap().is_empty());
    let mut foreign = request.clone();
    foreign.metadata.insert("request".into(), "changed".into());
    let mut changed_deadline = sandbox.clone();
    changed_deadline.expires_at += chrono::Duration::seconds(1);
    for (target, input) in [(&sandbox, &foreign), (&changed_deadline, &request)] {
        assert_eq!(
            engine
                .observe_initial_boot_closure(target, input, vec![])
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
    }
    let vm_root = cfg.paths(record.owner.generation).unwrap().root;
    std::fs::create_dir(&vm_root).unwrap();
    let still_present = engine
        .observe_initial_boot_closure(&sandbox, &request, vec![])
        .await;
    assert!(vm_root.is_dir());
    std::fs::remove_dir(vm_root).unwrap();
    assert_eq!(
        still_present.unwrap_err().code,
        ErrorCode::BackendUnavailable
    );

    record.phase = "vm_collected".into();
    atomic_json(&path, &record).unwrap();
    assert_eq!(
        engine
            .observe_initial_boot_closure(&sandbox, &request, vec![])
            .await
            .unwrap(),
        Some(InitialBootClosure {
            handle: engine.handle(&record),
            ever_ready: false
        })
    );
    assert_eq!(engine.load(sandbox.id).unwrap().phase, "collected");

    drop(engine);
    let path = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!path.exists());
}
