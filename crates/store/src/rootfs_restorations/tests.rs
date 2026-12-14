//! Actual SQLite transactions/reopen; backend copy/recovery/collection
//! observations are synthetic and confer no hardware acceptance.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn profile() -> RuntimeProfile {
    RuntimeProfile {
        id: "rootfs-store-fixture".into(),
        placement: Placement::Local,
        isolation: Isolation::Firecracker,
        availability: Availability::Available,
        capabilities: BTreeSet::from([
            Capability::Commands,
            Capability::Files,
            Capability::Pause,
            Capability::NetworkIsolation,
            Capability::RootfsSnapshot,
            Capability::MemorySnapshot,
        ]),
        code_languages: Default::default(),
        max_resources: ResourceLimits {
            cpu_millis: 4000,
            memory_bytes: 4 * 1024 * 1024 * 1024,
            pids: 1024,
        },
        max_ttl_seconds: 3600,
        reason: None,
    }
}
async fn source(store: &Store) -> (Sandbox, RuntimeHandle, Execution) {
    let request = CreateSandbox::new(profile().id, "sha256:synthetic-image");
    let created = store
        .create_sandbox(&profile(), &request, &Uuid::new_v4().to_string())
        .await
        .unwrap();
    let mut s = store.sandbox(created.sandbox.id).await.unwrap();
    s.sandbox.state = SandboxState::Starting;
    store.observe(s.clone()).await.unwrap();
    s.sandbox.state = SandboxState::Running;
    let handle = RuntimeHandle {
        sandbox_id: s.sandbox.id,
        profile: s.sandbox.profile.clone(),
        backend_ref: Uuid::new_v4().to_string(),
    };
    s.handle = Some(handle.clone());
    store.observe(s.clone()).await.unwrap();
    let mut execution = store
        .create_execution(
            s.sandbox.id,
            &CommandSpec::new(["synthetic-running-counter"]),
            "command",
        )
        .await
        .unwrap();
    execution.state = ExecutionState::Running;
    execution.started_at = Some(Utc::now());
    execution.cleanup = CleanupState::Pending;
    store
        .persist_execution(
            &execution,
            &[ExecutionEvent {
                sequence: 1,
                execution_id: execution.id,
                timestamp: Utc::now(),
                kind: EventKind::Started,
                data: serde_json::json!({}),
            }],
        )
        .await
        .unwrap();
    (s.sandbox, handle, execution)
}
async fn ready(store: &Store, src: &Sandbox, handle: &RuntimeHandle, kind: SnapshotKind) -> Uuid {
    let id = store
        .create_snapshot(
            &profile(),
            src.id,
            &CreateSnapshot { kind },
            &Uuid::new_v4().to_string(),
        )
        .await
        .unwrap()
        .snapshot
        .id;
    store.begin_snapshot_capture(id, handle).await.unwrap();
    let roles = if kind == SnapshotKind::Rootfs {
        vec!["disk"]
    } else {
        vec!["state", "memory", "disk"]
    };
    let manifest = SnapshotManifest {
        format_version: 1,
        id,
        source_sandbox_id: src.id,
        kind,
        driver: src.profile.clone(),
        architecture: "x86_64".into(),
        image_digest: src.image.clone(),
        objects: roles
            .into_iter()
            .map(|role| (role.into(), format!("sha256:{}", "d".repeat(64))))
            .collect::<BTreeMap<_, _>>(),
        runtime_version: "synthetic-fixture-v1".into(),
        created_at: store.snapshot(id).await.unwrap().snapshot.created_at,
    };
    let reference = serde_json::json!({"synthetic_capture":id});
    if kind == SnapshotKind::Rootfs {
        assert_eq!(
            store
                .snapshot_capture_ready(id, handle, &manifest, &reference)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        let mut foreign = handle.clone();
        foreign.backend_ref.push_str("-foreign");
        assert_eq!(
            store
                .rootfs_source_released(id, &foreign)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        store.rootfs_source_released(id, handle).await.unwrap();
    }
    store
        .snapshot_capture_ready(id, handle, &manifest, &reference)
        .await
        .unwrap();
    id
}
fn request(src: &Sandbox) -> RestoreSnapshot {
    let mut target = CreateSandbox::new(src.profile.clone(), src.image.clone());
    target.resources = src.resources.clone();
    target.resources.pids = 32;
    target.resources.cpu_millis = 500;
    RestoreSnapshot { target }
}
async fn acknowledgement(store: &Store, target: Uuid) -> RootfsRestoreObservation {
    let r = store.rootfs_restoration(target).await.unwrap().unwrap();
    let handle = RuntimeHandle {
        sandbox_id: target,
        profile: r.request.target.profile.clone(),
        backend_ref: format!("synthetic-target-{target}"),
    };
    RootfsRestoreObservation {
        handle: handle.clone(),
        materialization: RootfsMaterialization {
            snapshot_id: r.request.snapshot_id,
            restoration: r.request.restoration,
            source: r.request.source.clone(),
            target: handle,
            request_sha256: r.request.fingerprint().unwrap(),
            receipt: serde_json::json!({"synthetic_independent_copy":target}),
        },
    }
}

#[tokio::test]
async fn multi_target_copy_references_fence_gc_independently_without_retained_executions() {
    let store = Store::memory().await.unwrap();
    let (src, handle, _) = source(&store).await;
    let snapshot = ready(&store, &src, &handle, SnapshotKind::Rootfs).await;
    let candidates: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM snapshot_execution_candidates WHERE snapshot_id=?",
    )
    .bind(snapshot.to_string())
    .fetch_one(&store.pool)
    .await
    .unwrap();
    assert_eq!(candidates, 0);
    let intent = request(&src);
    let supported = profile();
    let (a, b) = tokio::join!(
        store.create_rootfs_restoration(&supported, snapshot, &intent, "first"),
        store.create_rootfs_restoration(&supported, snapshot, &intent, "first"),
    );
    let first = a.unwrap();
    assert_eq!(first.sandbox.id, b.unwrap().sandbox.id);
    assert!(first.executions.is_empty());
    assert_ne!(first.sandbox.resources, src.resources);
    assert_eq!(
        store
            .prior_restoration(snapshot, &intent, "first")
            .await
            .unwrap()
            .unwrap()
            .sandbox
            .id,
        first.sandbox.id
    );
    let mut changed = intent.clone();
    changed.target.resources.pids += 1;
    assert_eq!(
        store
            .create_rootfs_restoration(&profile(), snapshot, &changed, "first")
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    let second = store
        .create_rootfs_restoration(&profile(), snapshot, &intent, "second")
        .await
        .unwrap();
    assert_ne!(first.sandbox.id, second.sandbox.id);
    assert!(store.restoration(first.sandbox.id).await.unwrap().is_none());
    assert_eq!(
        store
            .delete_snapshot(snapshot, "delete")
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    let copy = acknowledgement(&store, first.sandbox.id).await;
    assert_eq!(
        store
            .record_rootfs_materialization(first.sandbox.id, &copy)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    store
        .begin_rootfs_restoration(first.sandbox.id)
        .await
        .unwrap();
    let mut foreign = copy.clone();
    foreign.materialization.restoration = Uuid::new_v4();
    assert_eq!(
        store
            .record_rootfs_materialization(first.sandbox.id, &foreign)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    store
        .record_rootfs_materialization(first.sandbox.id, &copy)
        .await
        .unwrap();
    store
        .record_rootfs_materialization(first.sandbox.id, &copy)
        .await
        .unwrap();
    foreign = copy.clone();
    foreign.materialization.receipt = serde_json::json!({"different_receipt":true});
    assert_eq!(
        store
            .record_rootfs_materialization(first.sandbox.id, &foreign)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    store
        .activate_rootfs_restoration(first.sandbox.id, &copy.handle)
        .await
        .unwrap();
    assert_eq!(
        store
            .delete_snapshot(snapshot, "delete")
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    store
        .rootfs_restoration_collected(second.sandbox.id)
        .await
        .unwrap(); // synthetic positive closure
    let deletion = store.delete_snapshot(snapshot, "delete").await.unwrap();
    assert_eq!(deletion.state, OperationState::Pending);
    store
        .begin_snapshot_collection(snapshot, &handle)
        .await
        .unwrap();
    store
        .complete_snapshot_collection(snapshot, &handle, None)
        .await
        .unwrap(); // synthetic positive GC
    assert_eq!(
        store.sandbox(src.id).await.unwrap().sandbox.state,
        SandboxState::Running
    );
    assert_eq!(
        store.sandbox(first.sandbox.id).await.unwrap().sandbox.state,
        SandboxState::Running
    );
    assert_eq!(
        store
            .rootfs_restored(first.sandbox.id)
            .await
            .unwrap()
            .operation
            .state,
        OperationState::Succeeded
    );
    assert_eq!(
        store
            .create_rootfs_restoration(&profile(), snapshot, &intent, "first")
            .await
            .unwrap()
            .sandbox
            .id,
        first.sandbox.id
    );
    assert_eq!(
        store
            .create_rootfs_restoration(&profile(), snapshot, &intent, "new-after-gc")
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    store.close().await;
}

#[tokio::test]
async fn cancelled_or_failed_target_cannot_be_activated_by_a_late_copy_acknowledgement() {
    let store = Store::memory().await.unwrap();
    let (src, handle, _) = source(&store).await;
    let snapshot = ready(&store, &src, &handle, SnapshotKind::Rootfs).await;
    for (key, before_dispatch) in [
        ("cancel-before", true),
        ("cancel-after", false),
        ("failed-after", false),
    ] {
        let target = store
            .create_rootfs_restoration(&profile(), snapshot, &request(&src), key)
            .await
            .unwrap()
            .sandbox
            .id;
        if !before_dispatch {
            store.begin_rootfs_restoration(target).await.unwrap();
        }
        if key.starts_with("cancel") {
            store
                .set_desired(target, DesiredState::Terminated, "terminate")
                .await
                .unwrap();
        }
        if before_dispatch {
            assert_eq!(
                store
                    .begin_rootfs_restoration(target)
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::Conflict
            );
        } else {
            if key == "failed-after" {
                store
                    .rootfs_restoration_failed(target, &conflict("synthetic backend failure"))
                    .await
                    .unwrap();
            }
            let copy = acknowledgement(&store, target).await;
            store
                .record_rootfs_materialization(target, &copy)
                .await
                .unwrap();
            assert_eq!(
                store
                    .activate_rootfs_restoration(target, &copy.handle)
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::Conflict
            );
        }
        store
            .rootfs_restoration_failed(target, &conflict("synthetic terminal outcome"))
            .await
            .unwrap();
        assert_eq!(
            store
                .begin_rootfs_restoration(target)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        let mut observed = store.sandbox(target).await.unwrap();
        assert_eq!(observed.sandbox.state, SandboxState::Failed);
        assert_ne!(observed.sandbox.cleanup, CleanupState::Complete);
        observed.sandbox.cleanup = CleanupState::Complete;
        observed.handle = None;
        assert_eq!(
            store.observe(observed.clone()).await.unwrap_err().code,
            ErrorCode::Conflict
        );
        store.rootfs_restoration_collected(target).await.unwrap(); // synthetic positive closure
        store.observe(observed).await.unwrap();
        assert_eq!(
            store.rootfs_restored(target).await.unwrap().operation.state,
            if key.starts_with("cancel") {
                OperationState::Cancelled
            } else {
                OperationState::Failed
            }
        );
    }
    store.close().await;
}

#[tokio::test]
async fn persisted_rootfs_source_release_survives_later_source_collection_but_rejects_foreign_handle()
 {
    let store = Store::memory().await.unwrap();
    let (src, handle, _) = source(&store).await;
    let capture = ready(&store, &src, &handle, SnapshotKind::Rootfs).await;
    assert!(!store.snapshot(capture).await.unwrap().source_fenced);
    store
        .set_desired(src.id, DesiredState::Terminated, "collect-released-source")
        .await
        .unwrap();
    let mut collected = store.sandbox(src.id).await.unwrap();
    collected.sandbox.state = SandboxState::Stopping;
    store.observe(collected.clone()).await.unwrap();
    collected.sandbox.state = SandboxState::Terminated;
    collected.sandbox.cleanup = CleanupState::Complete;
    collected.handle = None;
    store.observe(collected).await.unwrap(); // synthetic positive native GC
    store
        .rootfs_source_released(capture, &handle)
        .await
        .unwrap();
    let mut foreign = handle.clone();
    foreign.backend_ref.push_str("-foreign");
    assert_eq!(
        store
            .rootfs_source_released(capture, &foreign)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert!(!store.snapshot(capture).await.unwrap().source_fenced);
    assert!(store.sandbox(src.id).await.unwrap().handle.is_none());
    assert_eq!(
        store.sandbox(src.id).await.unwrap().sandbox.state,
        SandboxState::Terminated
    );
    store.close().await;
}

#[tokio::test]
async fn source_release_preserves_a_later_capture_fence_and_never_releases_memory_capture() {
    let store = Store::memory().await.unwrap();
    let (src, handle, _) = source(&store).await;
    let previous = ready(&store, &src, &handle, SnapshotKind::Rootfs).await;
    let memory = store
        .create_snapshot(
            &profile(),
            src.id,
            &CreateSnapshot {
                kind: SnapshotKind::MemoryAndDisk,
            },
            "memory-after-rootfs",
        )
        .await
        .unwrap()
        .snapshot
        .id;
    store.begin_snapshot_capture(memory, &handle).await.unwrap();
    assert_eq!(
        store
            .rootfs_source_released(memory, &handle)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    // Re-observing an old completed recovery cannot release a new operation.
    store
        .rootfs_source_released(previous, &handle)
        .await
        .unwrap();
    assert!(store.snapshot_source_fenced(src.id).await.unwrap());
    assert_eq!(
        store
            .create_snapshot(
                &profile(),
                src.id,
                &CreateSnapshot {
                    kind: SnapshotKind::Rootfs
                },
                "concurrent-rootfs"
            )
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    assert_eq!(
        store
            .create_execution(
                src.id,
                &CommandSpec::new(["must-not-dispatch"]),
                "blocked-command"
            )
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    assert_eq!(
        store.sandbox(src.id).await.unwrap().sandbox.state,
        SandboxState::Running
    );
    store.close().await;
}

#[tokio::test]
async fn schema21_upgrade_preserves_memory_claims_and_rootfs_intents_survive_real_reopen() {
    use futures_util::FutureExt;
    use sqlx::Connection;
    let directory = tempfile::Builder::new()
        .prefix("gh-rootfs-store-")
        .tempdir()
        .unwrap();
    let path = directory.path().join("state.db");
    let mut pools = Vec::new();
    let outcome = std::panic::AssertUnwindSafe(async {
        let store = Store::open(&path).await.unwrap(); pools.push(store.clone());
        let installation = store.installation_id();
        let (memory_src, memory_handle, original_execution) = source(&store).await;
        let memory = ready(&store, &memory_src, &memory_handle, SnapshotKind::MemoryAndDisk).await;
        store.set_desired(memory_src.id, DesiredState::Terminated, "collect-memory-source").await.unwrap();
        let mut observed = store.sandbox(memory_src.id).await.unwrap();
        observed.sandbox.state = SandboxState::Stopping; store.observe(observed.clone()).await.unwrap();
        observed.sandbox.state = SandboxState::Terminated; observed.sandbox.cleanup = CleanupState::Complete; observed.handle = None;
        store.observe(observed).await.unwrap();
        let mut intent = request(&memory_src); intent.target.resources = memory_src.resources.clone();
        let old = store.create_restoration(&profile(), memory, &intent, "old-memory").await.unwrap();
        assert_eq!(old.executions.len(), 1);
        let retained = old.executions[0].execution.id;
        store.close().await;
        let mut connection = sqlx::SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path).foreign_keys(true)).await.unwrap();
        // Remove schema22-24 additions, leaving the actual schema21
        // memory claim/candidate/binding rows untouched before a real upgrade.
        let downgraded = sqlx::raw_sql("DROP TABLE desktop_workspace_generations;DROP TABLE execution_output_acks;DROP TABLE sandbox_pool_slots;DROP TABLE sandbox_pools;DROP TABLE sandbox_batch_members;DROP TABLE sandbox_batches;DROP TRIGGER volume_snapshot_restore_lease_fence;DROP TRIGGER volume_snapshot_restore_source_fence;DROP TABLE volume_snapshot_restore_slots;DROP TABLE volume_snapshot_restorations;DROP TRIGGER volume_snapshot_dispatch_required;DROP TABLE volume_snapshot_dispatches;DROP TABLE managed_volume_attachments;DROP TABLE managed_volumes;DROP TRIGGER sandbox_startup_execution_identity;DROP TRIGGER sandbox_startup_execution_started;DROP TABLE sandbox_startups;DROP TRIGGER template_allocation_retirement_fence;DROP TRIGGER template_target_immutable;DROP TRIGGER template_target_release_permanent;DROP TABLE template_allocations;DROP TRIGGER template_source_collection_fence;DROP TABLE template_versions;DROP TABLE templates;DROP TRIGGER memory_restorations_separate_target; DROP TABLE rootfs_snapshot_restorations; UPDATE meta SET value='21' WHERE key='schema_version';").execute(&mut connection).await;
        connection.close().await.unwrap(); downgraded.unwrap();
        let store = Store::open(&path).await.unwrap(); pools.push(store.clone());
        assert_eq!(store.installation_id(), installation);
        assert_eq!(store.restored(old.sandbox.id).await.unwrap().executions[0].execution.id, retained);
        assert_eq!(store.create_restoration(&profile(), memory, &intent, "another-memory").await.unwrap_err().code, ErrorCode::Conflict);
        let (src, handle, rootfs_execution) = source(&store).await;
        let snapshot = ready(&store, &src, &handle, SnapshotKind::Rootfs).await;
        let first = store.create_rootfs_restoration(&profile(), snapshot, &request(&src), "rootfs-first").await.unwrap().sandbox.id;
        let second = store.create_rootfs_restoration(&profile(), snapshot, &request(&src), "rootfs-second").await.unwrap().sandbox.id;
        store.begin_rootfs_restoration(first).await.unwrap();
        let copy = acknowledgement(&store, first).await;
        store.record_rootfs_materialization(first, &copy).await.unwrap();
        let frozen = store.rootfs_restoration(first).await.unwrap().unwrap().request.fingerprint().unwrap();
        // Both execution FKs resolve; only the rootfs target's absence from the
        // memory-restoration table must prevent a retained execution binding.
        let error = sqlx::query("INSERT INTO restored_execution_bindings(execution_id,target_id,source_execution_id,agent_id,agent_sandbox_id,event_offset) VALUES(?,?,?,?,?,0)")
            .bind(rootfs_execution.id.to_string()).bind(first.to_string()).bind(original_execution.id.to_string())
            .bind(Uuid::new_v4().to_string()).bind(src.id.to_string()).execute(&store.pool).await.unwrap_err();
        assert!(error.as_database_error().is_some_and(|e| e.is_foreign_key_violation()));
        store.close().await;
        let store = Store::open(&path).await.unwrap(); pools.push(store.clone());
        let reloaded = store.rootfs_restoration(first).await.unwrap().unwrap();
        assert_eq!(reloaded.request.fingerprint().unwrap(), frozen);
        assert!(reloaded.dispatched && reloaded.materialized && !reloaded.active && !reloaded.collected);
        assert_eq!(reloaded.materialization.as_ref(), Some(&copy.materialization));
        assert!(!store.rootfs_restoration(second).await.unwrap().unwrap().materialized);
        assert_eq!(store.delete_snapshot(snapshot, "delete").await.unwrap_err().code, ErrorCode::InvalidState);
        store.activate_rootfs_restoration(first, &copy.handle).await.unwrap();
        assert!(store.restored(first).await.unwrap().executions.is_empty());
        assert_eq!(store.restored_execution_binding(retained).await.unwrap().unwrap().source_execution_id, original_execution.id);
        assert_eq!(store.sandbox(src.id).await.unwrap().sandbox.state, SandboxState::Running);
        let version: String = sqlx::query_scalar("SELECT value FROM meta WHERE key='schema_version'").fetch_one(&store.pool).await.unwrap();
        assert_eq!(version, crate::SQLITE_SCHEMA_VERSION.to_string());
    }).catch_unwind().await;
    for store in pools {
        store.close().await;
    }
    let root = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!root.exists());
    if let Err(error) = outcome {
        std::panic::resume_unwind(error);
    }
}
