//! Real worker/SQLite state transitions with synthetic target-copy observations.
use super::*;

async fn ready(worker: &Worker, backend: &Backend) -> (Sandbox, Uuid) {
    let src = source(worker).await;
    backend.released.store(true, Ordering::SeqCst);
    backend.mode.store(READY, Ordering::SeqCst);
    let id = worker
        .admit_snapshot(src.id, &intent(), "capture")
        .await
        .unwrap()
        .snapshot
        .id;
    worker.reconcile_snapshot(id).await.unwrap();
    (src, id)
}
fn target(source: &Sandbox) -> RestoreSnapshot {
    let mut request = CreateSandbox::new(source.profile.clone(), source.image.clone());
    request.resources = source.resources.clone();
    request.resources.cpu_millis = 500;
    request.resources.pids = 64;
    RestoreSnapshot { target: request }
}

#[tokio::test]
async fn fresh_rootfs_targets_have_no_execution_bindings_and_outlive_source_content_gc() {
    checked(|worker, backend, _| async move {
        let (src, snapshot) = ready(&worker, &backend).await;
        let request = target(&src);
        let first = worker
            .admit_restoration(snapshot, &request, "first")
            .await
            .unwrap();
        let second = worker
            .admit_restoration(snapshot, &request, "second")
            .await
            .unwrap();
        assert_ne!(first.sandbox.id, second.sandbox.id);
        assert!(first.executions.is_empty() && second.executions.is_empty());
        worker.reconcile(first.sandbox.id).await.unwrap();
        assert_eq!(
            worker
                .store
                .delete_snapshot(snapshot, "delete")
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
        worker.reconcile(second.sandbox.id).await.unwrap();
        assert_eq!(backend.allocations.load(Ordering::SeqCst), 2);
        for id in [first.sandbox.id, second.sandbox.id] {
            let state = worker.store.rootfs_restoration(id).await.unwrap().unwrap();
            assert!(state.active && state.materialized);
            assert_eq!(state.request.request.resources.pids, 64);
            assert_eq!(
                worker.store.restored(id).await.unwrap().operation.state,
                OperationState::Succeeded
            );
        }
        worker
            .store
            .delete_snapshot(snapshot, "delete")
            .await
            .unwrap();
        backend.collect_mode.store(COLLECTED, Ordering::SeqCst);
        worker.reconcile_snapshot(snapshot).await.unwrap();
        assert_eq!(
            worker
                .store
                .snapshot(snapshot)
                .await
                .unwrap()
                .snapshot
                .state,
            SnapshotState::Collected
        );
        assert_eq!(
            worker.store.sandbox(src.id).await.unwrap().sandbox.state,
            SandboxState::Running
        );
        for id in [first.sandbox.id, second.sandbox.id] {
            assert_eq!(
                worker.store.sandbox(id).await.unwrap().sandbox.state,
                SandboxState::Running
            );
        }
        assert_eq!(
            worker
                .admit_restoration(snapshot, &request, "first")
                .await
                .unwrap()
                .sandbox
                .id,
            first.sandbox.id
        );
        assert_eq!(
            worker
                .admit_restoration(snapshot, &request, "new-after-gc")
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
    })
    .await;
}

#[tokio::test]
async fn lost_rootfs_restore_reply_reopens_original_intent_and_reuses_same_target_generation() {
    checked(|worker, backend, ctx| async move {
        let (src, snapshot) = ready(&worker, &backend).await;
        let created = worker
            .admit_restoration(snapshot, &target(&src), "restore")
            .await
            .unwrap();
        let id = created.sandbox.id;
        backend.restore_reply_lost.store(true, Ordering::SeqCst);
        worker.reconcile(id).await.unwrap();
        assert_eq!(
            worker.store.sandbox(id).await.unwrap().sandbox.state,
            SandboxState::Unknown
        );
        let original = backend.restored.lock().unwrap()[&id].handle.clone();
        let stored = worker.store.rootfs_restoration(id).await.unwrap().unwrap();
        assert!(stored.dispatched && !stored.materialized && !stored.active);
        let digest = stored.request.fingerprint().unwrap();
        worker.store.close().await;
        let restarted = ctx.worker(backend.clone()).await;
        restarted.reconcile(id).await.unwrap();
        let after = restarted
            .store
            .rootfs_restoration(id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(after.handle.as_ref(), Some(&original));
        assert!(after.active && after.materialized);
        assert_eq!(after.request.fingerprint().unwrap(), digest);
        assert_eq!(backend.allocations.load(Ordering::SeqCst), 1);
        assert_eq!(backend.restores.load(Ordering::SeqCst), 2);
        assert_eq!(
            restarted
                .store
                .operation(created.operation.id)
                .await
                .unwrap()
                .state,
            OperationState::Succeeded
        );
    })
    .await;
}

#[tokio::test]
async fn cancelling_an_unstarted_rootfs_target_closes_id_without_allocating_or_recreating_it() {
    checked(|worker, backend, _| async move {
        let (src, snapshot) = ready(&worker, &backend).await;
        let created = worker
            .admit_restoration(snapshot, &target(&src), "restore")
            .await
            .unwrap();
        let id = created.sandbox.id;
        worker
            .store
            .set_desired(id, DesiredState::Terminated, "cancel")
            .await
            .unwrap();
        worker.reconcile(id).await.unwrap();
        let state = worker.store.rootfs_restoration(id).await.unwrap().unwrap();
        assert!(state.collected && !state.dispatched && !state.active && !state.materialized);
        assert_eq!(backend.allocations.load(Ordering::SeqCst), 0);
        assert_eq!(backend.restores.load(Ordering::SeqCst), 0);
        assert_eq!(
            worker.store.sandbox(id).await.unwrap().sandbox.cleanup,
            CleanupState::Complete
        );
        assert_eq!(
            worker
                .store
                .operation(created.operation.id)
                .await
                .unwrap()
                .state,
            OperationState::Cancelled
        );
        assert_eq!(
            backend
                .restore_rootfs(&state.request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
        assert_eq!(
            worker.store.sandbox(src.id).await.unwrap().sandbox.state,
            SandboxState::Running
        );
    })
    .await;
}

#[tokio::test]
async fn cancellation_during_late_copy_acknowledgement_collects_original_target_without_activation()
{
    checked(|worker, backend, _| async move {
        let (src, snapshot) = ready(&worker, &backend).await;
        let created = worker
            .admit_restoration(snapshot, &target(&src), "restore")
            .await
            .unwrap();
        let id = created.sandbox.id;
        backend.hold_restore.store(true, Ordering::SeqCst);
        let running = {
            let worker = worker.clone();
            tokio::spawn(async move { worker.reconcile(id).await })
        };
        backend.restore_entered.notified().await;
        worker
            .store
            .set_desired(id, DesiredState::Terminated, "cancel")
            .await
            .unwrap();
        backend.restore_release.notify_one();
        running.await.unwrap().unwrap();
        let state = worker.store.rootfs_restoration(id).await.unwrap().unwrap();
        assert!(state.collected && state.materialized && !state.active);
        let sandbox = worker.store.sandbox(id).await.unwrap();
        assert_eq!(sandbox.sandbox.state, SandboxState::Terminated);
        assert_eq!(sandbox.sandbox.cleanup, CleanupState::Complete);
        assert!(!sandbox.ever_running);
        assert_eq!(
            worker
                .store
                .operation(created.operation.id)
                .await
                .unwrap()
                .state,
            OperationState::Cancelled
        );
        assert_eq!(backend.allocations.load(Ordering::SeqCst), 1);
    })
    .await;
}

#[tokio::test]
async fn rootfs_target_cleanup_failure_retains_source_hold_and_quota_until_positive_closure() {
    checked(|worker, backend, _| async move {
        let (src, snapshot) = ready(&worker, &backend).await;
        let created = worker
            .admit_restoration(snapshot, &target(&src), "restore")
            .await
            .unwrap();
        let id = created.sandbox.id;
        worker
            .store
            .set_desired(id, DesiredState::Terminated, "cancel")
            .await
            .unwrap();
        backend
            .restore_collection_fails
            .store(true, Ordering::SeqCst);
        let failure = worker.reconcile(id).await.unwrap_err();
        worker.record_error(id, &failure).await.unwrap();
        assert!(
            !worker
                .store
                .rootfs_restoration(id)
                .await
                .unwrap()
                .unwrap()
                .collected
        );
        assert_ne!(
            worker.store.sandbox(id).await.unwrap().sandbox.cleanup,
            CleanupState::Complete
        );
        assert_eq!(
            worker
                .store
                .delete_snapshot(snapshot, "delete")
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
        backend
            .restore_collection_fails
            .store(false, Ordering::SeqCst);
        worker.reconcile(id).await.unwrap();
        assert!(
            worker
                .store
                .rootfs_restoration(id)
                .await
                .unwrap()
                .unwrap()
                .collected
        );
        assert_eq!(
            worker.store.sandbox(id).await.unwrap().sandbox.cleanup,
            CleanupState::Complete
        );
        assert_eq!(
            worker
                .store
                .operation(created.operation.id)
                .await
                .unwrap()
                .state,
            OperationState::Cancelled
        );
        worker
            .store
            .delete_snapshot(snapshot, "delete")
            .await
            .unwrap();
    })
    .await;
}
