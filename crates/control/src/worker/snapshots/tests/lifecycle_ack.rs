use super::*;

// Stop at the durable boundary between observing the native workload and
// confirming its original create operation.
async fn observe_running(store: &Store, id: Uuid) -> RuntimeHandle {
    let mut row = store.sandbox(id).await.unwrap();
    row.sandbox.state = SandboxState::Starting;
    store.observe(row.clone()).await.unwrap();
    store
        .finish_operations(id, "create", OperationState::Running, None)
        .await
        .unwrap();
    let handle = RuntimeHandle {
        sandbox_id: id,
        profile: row.sandbox.profile.clone(),
        backend_ref: format!("generation-{id}"),
    };
    row.handle = Some(handle.clone());
    row.sandbox.state = SandboxState::Running;
    store.observe(row).await.unwrap();
    handle
}

#[tokio::test]
async fn restarted_worker_confirms_the_original_create_after_the_running_observation() {
    checked(|first, backend, path| async move {
        let accepted = first
            .store
            .create_sandbox(
                &profile(),
                &CreateSandbox::new(profile().id, "fixture"),
                "create",
            )
            .await
            .unwrap();
        let id = accepted.sandbox.id;
        let handle = observe_running(&first.store, id).await;
        let op = accepted.operation.id;
        assert_eq!(
            first.store.operation(op).await.unwrap().state,
            OperationState::Running
        );
        first.store.close().await;
        let next = worker(
            Store::open(&path).await.unwrap(),
            backend.clone(),
            first.artifacts.clone(),
        );
        let result = AssertUnwindSafe(async {
            next.reconcile(id).await.unwrap();
            let done = next.store.created(id).await.unwrap();
            assert_eq!(done.operation.id, op);
            assert_eq!(done.operation.state, OperationState::Succeeded);
            assert!(done.operation.finished_at.is_some());
            next.reconcile(id).await.unwrap();
            assert_eq!(
                next.store.operation(op).await.unwrap().finished_at,
                done.operation.finished_at
            );
            let row = next.store.sandbox(id).await.unwrap();
            assert_eq!(row.sandbox.state, SandboxState::Running);
            assert_eq!(row.handle.as_ref(), Some(&handle));
            next.rpc(
                backend.as_ref(),
                &handle,
                &AgentRequest::ReadFile {
                    path: "hello.txt".into(),
                    max_bytes: 64,
                },
            )
            .await
            .unwrap();
            assert!(backend.rpc_finished.load(Ordering::SeqCst));
            assert_eq!(backend.removals.load(Ordering::SeqCst), 0);
        })
        .catch_unwind()
        .await;
        next.store.close().await;
        if let Err(error) = result {
            std::panic::resume_unwind(error);
        }
    })
    .await;
}

#[tokio::test]
async fn pause_and_resume_after_idle_wait_for_inherited_child_observations() {
    checked(|worker, backend, _| async move {
        let mut p = profile();
        p.capabilities.insert(Capability::IsolatedSessions);
        let mut request = CreateSandbox::new(&p.id, "fixture");
        request.child_budget = Some(ResourceLimits::default());
        let store = &worker.store;
        let root = store
            .create_sandbox(&p, &request, "root")
            .await
            .unwrap()
            .sandbox
            .id;
        observe_running(store, root).await;
        worker.reconcile(root).await.unwrap();
        let child = store
            .create_isolated_session(&p, root, &CreateIsolatedSession::default(), "child")
            .await
            .unwrap()
            .sandbox
            .id;
        observe_running(store, child).await;
        worker.reconcile(child).await.unwrap();
        worker.reconcile(root).await.unwrap();

        for (desired, native, observed, key) in [
            (
                DesiredState::Paused,
                READY,
                SandboxState::Paused,
                "later-pause",
            ),
            (
                DesiredState::Running,
                PENDING,
                SandboxState::Running,
                "later-resume",
            ),
        ] {
            let op = store.set_desired(root, desired, key).await.unwrap();
            assert_eq!(op.state, OperationState::Pending);
            // Native transition finished on both; only the parent has been
            // inspected. A parent's acknowledgment cannot stand in for its child.
            backend.state.store(native, Ordering::SeqCst);
            worker.reconcile(root).await.unwrap();
            assert_eq!(store.sandbox(root).await.unwrap().sandbox.state, observed);
            assert_ne!(store.sandbox(child).await.unwrap().sandbox.state, observed);
            assert_eq!(
                store.operation(op.id).await.unwrap().state,
                OperationState::Pending
            );
            worker.reconcile(child).await.unwrap();
            assert_eq!(store.sandbox(child).await.unwrap().sandbox.state, observed);
            worker.reconcile(root).await.unwrap();
            assert_eq!(
                store.operation(op.id).await.unwrap().state,
                OperationState::Succeeded
            );
        }
    })
    .await;
}
