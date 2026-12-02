//! Synthetic retained guest state through the actual worker/store boundary.
use super::*;

#[tokio::test]
async fn startup_cancellation_before_launch_after_launch_and_timeout_collect_the_original_target() {
    for mode in 0..3 {
        checked(|w, backend, _, _| async move {
            let (_, id, startup, _) = target(&w, &backend).await;
            if mode != 0 {
                // Keep the full worker future out of this test's stack frame.
                Box::pin(w.reconcile(id)).await.unwrap();
            }
            if mode == 2 {
                backend.complete(startup, ExecutionState::TimedOut);
            } else {
                w.store.cancel_execution(startup).await.unwrap();
            }
            Box::pin(w.reconcile(id)).await.unwrap();
            let execution = w.store.execution(startup).await.unwrap().execution;
            assert_eq!(
                execution.state,
                if mode == 2 {
                    ExecutionState::TimedOut
                } else {
                    ExecutionState::Cancelled
                }
            );
            assert_eq!(execution.cleanup, CleanupState::Complete);
            let sandbox = w.store.sandbox(id).await.unwrap().sandbox;
            assert_eq!(sandbox.state, SandboxState::Failed);
            assert_eq!(sandbox.cleanup, CleanupState::Complete);
            assert_eq!(
                backend.starts.load(Ordering::SeqCst),
                if mode == 0 { 0 } else { 1 }
            );
        })
        .await;
    }
}

#[tokio::test]
async fn paused_resident_startup_expires_at_original_sandbox_deadline_and_is_never_restarted() {
    checked(|w, backend, _, _| async move {
        let (_, id, startup, _) = target_with_ttl(&w, &backend, 2).await;
        w.reconcile(id).await.unwrap();
        w.store
            .set_desired(id, DesiredState::Paused, "pause-startup")
            .await
            .unwrap();
        w.reconcile(id).await.unwrap();
        assert_eq!(
            w.store.sandbox(id).await.unwrap().sandbox.state,
            SandboxState::Paused
        );
        tokio::time::sleep(Duration::from_millis(2100)).await;
        w.reconcile(id).await.unwrap();
        let sandbox = w.store.sandbox(id).await.unwrap().sandbox;
        assert_eq!(sandbox.state, SandboxState::Terminated);
        assert_eq!(sandbox.cleanup, CleanupState::Complete);
        assert_eq!(
            w.store.execution(startup).await.unwrap().execution.state,
            ExecutionState::TimedOut
        );
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);
    })
    .await;
}

#[tokio::test]
async fn finite_success_before_activation_keeps_a_terminal_result_and_original_target() {
    checked(|w, backend, path, pools| async move {
        let (_, id, startup, handle) = target(&w, &backend).await;
        backend.succeeded.store(true, Ordering::SeqCst);
        assert!(
            w.sync_template_startup(&handle, backend.as_ref())
                .await
                .unwrap()
        );
        assert!(w.store.pending_output_acks(id).await.unwrap().is_empty());
        w.store.close().await;
        let reopened = Store::open(&path).await.unwrap();
        pools.lock().unwrap().push(reopened.clone());
        let w = worker(reopened, backend.clone(), w.artifacts.clone());
        w.reconcile(id).await.unwrap();
        let execution = w.store.execution(startup).await.unwrap().execution;
        assert_eq!(execution.state, ExecutionState::Succeeded);
        assert_eq!(execution.exit_code, Some(0));
        assert_eq!(execution.cleanup, CleanupState::Complete);
        assert_eq!(
            w.store.sandbox(id).await.unwrap().sandbox.state,
            SandboxState::Running
        );
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);
    })
    .await;
}

#[tokio::test]
async fn memory_target_observes_the_captured_startup_and_later_failure_without_replaying_start() {
    checked(|w, backend, _, _| async move {
        let (_, id, startup, handle) = target(&w, &backend).await;
        w.reconcile(id).await.unwrap();
        let original = w.store.execution(startup).await.unwrap().execution;
        let source = w.store.sandbox(id).await.unwrap().sandbox;
        let capture = w
            .store
            .create_snapshot(
                &profile(),
                id,
                &CreateSnapshot {
                    kind: SnapshotKind::MemoryAndDisk,
                },
                "memory-capture",
            )
            .await
            .unwrap()
            .snapshot;
        w.store
            .begin_snapshot_capture(capture.id, &handle)
            .await
            .unwrap();
        let manifest = SnapshotManifest {
            format_version: 1,
            id: capture.id,
            source_sandbox_id: id,
            kind: SnapshotKind::MemoryAndDisk,
            driver: source.profile.clone(),
            architecture: "x86_64".into(),
            image_digest: source.image.clone(),
            objects: ["disk", "memory", "state"]
                .into_iter()
                .map(|role| (role.into(), format!("sha256:{}", "d".repeat(64))))
                .collect(),
            runtime_version: "synthetic-startup-memory".into(),
            created_at: capture.created_at,
        };
        w.store
            .snapshot_capture_ready(
                capture.id,
                &handle,
                &manifest,
                &serde_json::json!({"synthetic_capture":capture.id}),
            )
            .await
            .unwrap();
        w.store
            .set_desired(id, DesiredState::Terminated, "capture-source-stop")
            .await
            .unwrap();
        let mut stopped = w.store.sandbox(id).await.unwrap();
        stopped.sandbox.state = SandboxState::Stopping;
        w.store.observe(stopped.clone()).await.unwrap();
        w.store.rootfs_restoration_collected(id).await.unwrap();
        stopped.sandbox.state = SandboxState::Terminated;
        stopped.sandbox.cleanup = CleanupState::Complete;
        stopped.handle = None;
        w.store.observe(stopped).await.unwrap();
        let request = w.store.sandbox(id).await.unwrap().request;
        let restored = w
            .store
            .create_restoration(
                &profile(),
                capture.id,
                &RestoreSnapshot { target: request },
                "memory-target",
            )
            .await
            .unwrap();
        w.reconcile(restored.sandbox.id).await.unwrap();
        let bound = w
            .store
            .template_startup(restored.sandbox.id)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(bound.execution, startup);
        assert_eq!(bound.started_at, original.started_at);
        assert_eq!(bound.retained.as_ref().unwrap().agent_id, startup);
        assert_eq!(
            w.store
                .sandbox(restored.sandbox.id)
                .await
                .unwrap()
                .sandbox
                .state,
            SandboxState::Running
        );
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);
        backend.complete(startup, ExecutionState::Failed);
        w.reconcile(restored.sandbox.id).await.unwrap();
        let ended = w.store.sandbox(restored.sandbox.id).await.unwrap().sandbox;
        assert_eq!(ended.state, SandboxState::Failed);
        assert_eq!(ended.cleanup, CleanupState::Complete);
        assert_eq!(
            w.store
                .execution(bound.execution)
                .await
                .unwrap()
                .execution
                .state,
            ExecutionState::Failed
        );
        assert_eq!(backend.starts.load(Ordering::SeqCst), 1);
    })
    .await;
}
