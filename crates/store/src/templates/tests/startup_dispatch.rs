//! Actual SQLite identity/dispatch/reopen/continuation, synthetic runtime data.
use super::*;
use startups::{ready, startup_profile};

async fn materialized(store: &Store) -> (StoredTemplateAllocation, RuntimeHandle) {
    let version = ready(store).await;
    let value = store
        .create_template_allocation(
            version.pin.template,
            version.pin.version,
            &startup_profile(),
            "dispatch",
        )
        .await
        .unwrap();
    let id = value.restoration.request.target.id;
    store.begin_rootfs_restoration(id).await.unwrap();
    let mut target = store.sandbox(id).await.unwrap();
    target.sandbox.state = SandboxState::Starting;
    store.observe(target).await.unwrap();
    let copy = allocations::copied(&value);
    store
        .record_rootfs_materialization(id, &copy)
        .await
        .unwrap();
    (value, copy.handle)
}

async fn running(store: &Store, id: Uuid, handle: &RuntimeHandle) -> Execution {
    assert!(
        store
            .begin_template_startup(handle.sandbox_id, handle)
            .await
            .unwrap()
    );
    let mut value = store.execution(id).await.unwrap().execution;
    value.state = ExecutionState::Running;
    value.started_at = Some(Utc::now());
    value.cleanup = CleanupState::Pending;
    store
        .persist_execution(
            &value,
            &[ExecutionEvent {
                execution_id: id,
                sequence: 1,
                timestamp: Utc::now(),
                kind: EventKind::Started,
                data: serde_json::json!({"synthetic":true}),
            }],
        )
        .await
        .unwrap();
    assert!(
        store
            .acknowledge_template_startup(handle.sandbox_id, handle)
            .await
            .unwrap()
    );
    store
        .activate_rootfs_restoration(handle.sandbox_id, handle)
        .await
        .unwrap();
    value
}

#[tokio::test]
async fn dispatch_is_spent_before_rpc_and_reopen_cannot_grant_another_start_or_pending_ack() {
    checked(|store, path| async move {
        let (allocation, handle) = materialized(&store).await;
        let target = handle.sandbox_id;
        let (first, second) = tokio::join!(
            store.begin_template_startup(target, &handle),
            store.begin_template_startup(target, &handle)
        );
        assert_ne!(first.unwrap(), second.unwrap());
        assert!(
            !store
                .acknowledge_template_startup(target, &handle)
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .activate_rootfs_restoration(target, &handle)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        store.close().await;
        let reopened = Store::open(&path).await.unwrap();
        let outcome = AssertUnwindSafe(async {
            assert!(
                !reopened
                    .begin_template_startup(target, &handle)
                    .await
                    .unwrap()
            );
            let startup = reopened.template_startup(target).await.unwrap().unwrap();
            assert!(startup.dispatched && !startup.acknowledged);
            assert_eq!(startup.execution, allocation.startup.unwrap().execution);
            assert!(
                reopened
                    .events(startup.execution, 0)
                    .await
                    .unwrap()
                    .is_empty()
            );
            let mut foreign = handle.clone();
            foreign.backend_ref.push_str("-foreign");
            assert_eq!(
                reopened
                    .begin_template_startup(target, &foreign)
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::Conflict
            );
        })
        .catch_unwind()
        .await;
        reopened.close().await;
        if let Err(error) = outcome {
            std::panic::resume_unwind(error);
        }
    })
    .await;
}

#[tokio::test]
async fn launch_observation_fences_start_identity_cancellation_and_new_ordinary_work() {
    checked(|store, _| async move {
        let (allocation, handle) = materialized(&store).await;
        let startup = allocation.startup.unwrap();
        let original = running(&store, startup.execution, &handle).await;
        assert_eq!(
            store
                .template_startup(handle.sandbox_id)
                .await
                .unwrap()
                .unwrap()
                .started_at,
            original.started_at
        );
        store
            .create_execution(
                handle.sandbox_id,
                &CommandSpec::new(["independent"]),
                "ordinary",
            )
            .await
            .unwrap();
        let mut altered = original.clone();
        altered.started_at = original
            .started_at
            .map(|time| time + chrono::Duration::milliseconds(1));
        assert!(store.persist_execution(&altered, &[]).await.is_err());
        store.cancel_execution(startup.execution).await.unwrap();
        assert!(
            !store
                .acknowledge_template_startup(handle.sandbox_id, &handle)
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .create_execution(
                    handle.sandbox_id,
                    &CommandSpec::new(["after-cancel"]),
                    "cancelled"
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        assert_eq!(
            store
                .execution(startup.execution)
                .await
                .unwrap()
                .execution
                .started_at,
            original.started_at
        );
    })
    .await;
}

async fn captured(store: &Store, handle: &RuntimeHandle) -> Uuid {
    let source = store.sandbox(handle.sandbox_id).await.unwrap().sandbox;
    let capture = store
        .create_snapshot(
            &startup_profile(),
            source.id,
            &CreateSnapshot {
                kind: SnapshotKind::MemoryAndDisk,
            },
            &Uuid::new_v4().to_string(),
        )
        .await
        .unwrap()
        .snapshot;
    store
        .begin_snapshot_capture(capture.id, handle)
        .await
        .unwrap();
    let manifest = SnapshotManifest {
        format_version: 1,
        id: capture.id,
        source_sandbox_id: source.id,
        kind: SnapshotKind::MemoryAndDisk,
        driver: source.profile.clone(),
        architecture: "x86_64".into(),
        image_digest: source.image.clone(),
        runtime_version: "synthetic-startup-memory".into(),
        objects: ["disk", "memory", "state"]
            .into_iter()
            .map(|role| (role.into(), format!("sha256:{}", "d".repeat(64))))
            .collect(),
        created_at: capture.created_at,
    };
    store
        .snapshot_capture_ready(
            capture.id,
            handle,
            &manifest,
            &serde_json::json!({"synthetic_capture":capture.id}),
        )
        .await
        .unwrap();
    store
        .set_desired(
            source.id,
            DesiredState::Terminated,
            &Uuid::new_v4().to_string(),
        )
        .await
        .unwrap();
    let mut stopping = store.sandbox(source.id).await.unwrap();
    stopping.sandbox.state = SandboxState::Stopping;
    store.observe(stopping).await.unwrap();
    if store.rootfs_restoration(source.id).await.unwrap().is_some() {
        store.rootfs_restoration_collected(source.id).await.unwrap();
    } else {
        store.restoration_collected(source.id).await.unwrap();
    }
    let mut ended = store.sandbox(source.id).await.unwrap();
    ended.sandbox.state = SandboxState::Terminated;
    ended.sandbox.cleanup = CleanupState::Complete;
    ended.handle = None;
    store.observe(ended).await.unwrap();
    capture.id
}

#[tokio::test]
async fn repeated_memory_continuation_preserves_original_agent_start_and_cursor_without_start() {
    checked(|store, _| async move {
        let (allocation, original_handle) = materialized(&store).await;
        let original = allocation.startup.unwrap();
        let execution = running(&store, original.execution, &original_handle).await;
        let mut previous_handle = original_handle.clone();
        let mut previous_execution = execution.clone();
        for index in 0..2 {
            let source = store
                .sandbox(previous_handle.sandbox_id)
                .await
                .unwrap()
                .request;
            let snapshot = captured(&store, &previous_handle).await;
            let restored = store
                .create_restoration(
                    &startup_profile(),
                    snapshot,
                    &RestoreSnapshot { target: source },
                    &format!("memory-{index}"),
                )
                .await
                .unwrap();
            let startup = store
                .template_startup(restored.sandbox.id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(startup.origin_target, original_handle.sandbox_id);
            assert_eq!(startup.source_execution, Some(previous_execution.id));
            assert!(startup.dispatched && !startup.acknowledged);
            assert_ne!(startup.execution, previous_execution.id);
            assert_eq!(startup.started_at, execution.started_at);
            let binding = startup.retained.unwrap();
            assert_eq!(binding.agent_id, original.execution);
            assert_eq!(binding.agent_sandbox_id, original_handle.sandbox_id);
            assert_eq!(binding.event_offset, 1);
            let handle = RuntimeHandle {
                sandbox_id: restored.sandbox.id,
                profile: previous_handle.profile.clone(),
                backend_ref: format!("synthetic-memory-{index}"),
            };
            store.begin_restoration(handle.sandbox_id).await.unwrap();
            store
                .bind_restoration_handle(handle.sandbox_id, &handle)
                .await
                .unwrap();
            assert_eq!(
                store
                    .begin_template_startup(handle.sandbox_id, &handle)
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::Conflict
            );
            assert!(
                store
                    .activate_restoration(handle.sandbox_id, &handle)
                    .await
                    .is_err()
            );
            let mut actual = store.execution(startup.execution).await.unwrap().execution;
            actual.state = ExecutionState::Running;
            actual.reason = None;
            store.persist_execution(&actual, &[]).await.unwrap();
            assert!(
                store
                    .acknowledge_template_startup(handle.sandbox_id, &handle)
                    .await
                    .unwrap()
            );
            store
                .activate_restoration(handle.sandbox_id, &handle)
                .await
                .unwrap();
            actual.reason = Some("PRIVATE_NATIVE_RETAINED_STARTUP".into());
            store.persist_execution(&actual, &[]).await.unwrap();
            let public = store.public_restoration(store.restored(handle.sandbox_id).await.unwrap()).await.unwrap();
            assert_eq!(public.executions[0].execution.id, startup.execution);
            assert_eq!(public.executions[0].execution.started_at, execution.started_at);
            assert!(!serde_json::to_string(&public).unwrap().contains("PRIVATE_NATIVE"));
            assert_eq!(store.execution(startup.execution).await.unwrap().execution.reason, actual.reason);
            actual.reason = None;
            store.persist_execution(&actual, &[]).await.unwrap();
            previous_handle = handle;
            previous_execution = actual;
        }
        sqlx::query("UPDATE restored_execution_bindings SET event_offset=event_offset+1 WHERE execution_id=?")
            .bind(previous_execution.id.to_string()).execute(&store.pool).await.unwrap();
        assert_eq!(store.template_startup(previous_handle.sandbox_id).await.unwrap_err().code,ErrorCode::Conflict);
    })
    .await;
}

#[tokio::test]
async fn completed_finite_startup_is_historical_and_is_not_replayed_by_memory_continuation() {
    checked(|store, _| async move {
        let (allocation, handle) = materialized(&store).await;
        let startup = allocation.startup.unwrap();
        let mut execution = running(&store, startup.execution, &handle).await;
        execution.state = ExecutionState::Succeeded;
        execution.exit_code = Some(0);
        execution.finished_at = Some(Utc::now());
        execution.cleanup = CleanupState::Complete;
        let ack = store
            .persist_execution(
                &execution,
                &[ExecutionEvent {
                    execution_id: execution.id,
                    sequence: 2,
                    timestamp: Utc::now(),
                    kind: EventKind::Completed,
                    data: serde_json::to_value(&execution).unwrap(),
                }],
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!((ack.agent_id, ack.agent_cursor), (execution.id, 2));
        store
            .confirm_output_ack(handle.sandbox_id, ack)
            .await
            .unwrap();
        let request = store.sandbox(handle.sandbox_id).await.unwrap().request;
        let snapshot = captured(&store, &handle).await;
        let restored = store
            .create_restoration(
                &startup_profile(),
                snapshot,
                &RestoreSnapshot { target: request },
                "finite-memory",
            )
            .await
            .unwrap();
        assert!(restored.executions.is_empty());
        assert!(
            store
                .template_startup(restored.sandbox.id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .execution_work(restored.sandbox.id)
                .await
                .unwrap()
                .is_empty()
        );
        let target = RuntimeHandle {
            sandbox_id: restored.sandbox.id,
            profile: handle.profile,
            backend_ref: "finite-memory-target".into(),
        };
        store.begin_restoration(target.sandbox_id).await.unwrap();
        store
            .bind_restoration_handle(target.sandbox_id, &target)
            .await
            .unwrap();
        store
            .activate_restoration(target.sandbox_id, &target)
            .await
            .unwrap();
        assert_eq!(
            store
                .sandbox(target.sandbox_id)
                .await
                .unwrap()
                .sandbox
                .state,
            SandboxState::Running
        );
    })
    .await;
}

#[tokio::test]
async fn schema25_upgrade_preserves_fresh_uuids_and_original_v1_binding_hash() {
    checked(|store,path|async move {
        let version=ready(&store).await;
        let value=store.create_template_allocation(version.pin.template,version.pin.version,&startup_profile(),"legacy25").await.unwrap();
        let original=value.startup.unwrap();
        sqlx::raw_sql("CREATE TEMP TABLE kept_startup AS SELECT target_id,origin_target_id,version_id,execution_id,version_sha256,command_sha256,binding_sha256,dispatched,acknowledged,created_at FROM sandbox_startups;DROP TABLE desktop_workspace_generations;DROP TABLE execution_output_acks;DROP TABLE sandbox_pool_slots;DROP TABLE sandbox_pools;DROP TABLE sandbox_batch_members;DROP TABLE sandbox_batches;DROP TRIGGER volume_snapshot_restore_lease_fence;DROP TRIGGER volume_snapshot_restore_source_fence;DROP TABLE volume_snapshot_restore_slots;DROP TABLE volume_snapshot_restorations;DROP TRIGGER volume_snapshot_dispatch_required;DROP TABLE volume_snapshot_dispatches;DROP TABLE managed_volume_attachments;DROP TABLE managed_volumes;DROP TRIGGER sandbox_startup_execution_identity;DROP TRIGGER sandbox_startup_execution_started;DROP TABLE sandbox_startups;").execute(&store.pool).await.unwrap();
        sqlx::raw_sql(include_str!("../../schema-v25.sql")).execute(&store.pool).await.unwrap();
        sqlx::raw_sql("INSERT INTO sandbox_startups SELECT * FROM kept_startup;DROP TABLE kept_startup;").execute(&store.pool).await.unwrap();
        store.close().await;
        let reopened=Store::open(&path).await.unwrap();
        let outcome=AssertUnwindSafe(async {
            let kept=reopened.template_startup(original.target).await.unwrap().unwrap();
            assert_eq!(kept.binding_sha256,original.binding_sha256);assert_eq!(kept.execution,original.execution);
            assert!(kept.source_execution.is_none() && kept.started_at.is_none());
        }).catch_unwind().await;
        reopened.close().await;if let Err(error)=outcome{std::panic::resume_unwind(error);}
    }).await;
}
