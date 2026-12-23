use super::*;
use std::num::NonZeroU64;

#[tokio::test]
async fn policy_filters_ordinary_desktops_and_foreground_jobs() {
    let store = Store::memory().await.unwrap();
    check_policy_candidates(&store).await;
}

pub(super) async fn check_policy_candidates(store: &Store) {
    let runtime = RuntimeProfile {
        id: "local-firecracker".into(),
        ..profile()
    };
    let mut request = CreateSandbox::new(&runtime.id, "sha256:fixture-image");
    for opted_in in [false, true] {
        if opted_in {
            request
                .metadata
                .insert("desktop.policy".into(), "v1".into());
            request
                .metadata
                .insert("desktop.idle_seconds".into(), "30".into());
        }
        let (sandbox, handle) = source_request(store, &runtime, &request).await;
        store
            .finish_operations(sandbox.id, "create", OperationState::Succeeded, None)
            .await
            .unwrap();
        store
            .register_verified_desktop_binding(sandbox.id, &handle)
            .await
            .unwrap();
        let display = CommandSpec::new(["/usr/local/bin/goldenhoop-desktop", "serve"]);
        let execution = running_command(store, sandbox.id, &display).await;
        let candidates = store.desktop_policy_candidates().await.unwrap();
        if opted_in {
            assert!(matches!(candidates.as_slice(),
                [goldenhoop_store::DesktopPolicy::Idle { desktop, last_input, seconds: 30 }]
                if desktop.sandbox_id == sandbox.id && *last_input == execution.id));
            running(store, sandbox.id).await;
            assert!(store.desktop_policy_candidates().await.unwrap().is_empty());
        } else {
            assert!(candidates.is_empty());
        }
    }
}

pub(super) async fn admission_and_restore(store: &Store) -> WorkspaceDesktop {
    let p = RuntimeProfile {
        id: "local-firecracker".into(),
        ..profile()
    };
    let (ordinary, ordinary_handle) = source(store).await;
    assert_eq!(
        store
            .register_verified_desktop_binding(ordinary.id, &ordinary_handle)
            .await
            .unwrap_err()
            .code,
        ErrorCode::UnsupportedCapability
    );
    let (origin, mut handle) = source_on(store, &p).await;
    let workspace = origin.id;
    let first = NonZeroU64::MIN;
    assert_eq!(
        store.desktop_binding(workspace).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        store
            .register_verified_desktop_binding(workspace, &handle)
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    store
        .finish_operations(workspace, "create", OperationState::Succeeded, None)
        .await
        .unwrap();
    let other = RuntimeHandle {
        backend_ref: "prior-instance".into(),
        ..handle.clone()
    };
    assert_eq!(
        store
            .register_verified_desktop_binding(workspace, &other)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    let initial = store
        .register_verified_desktop_binding(workspace, &handle)
        .await
        .unwrap();
    assert_eq!(initial.generation, first);
    assert_eq!(
        store
            .register_verified_desktop_binding(workspace, &handle)
            .await
            .unwrap(),
        initial
    );
    let anchor_only = KeyResources::Sandboxes([workspace].into());
    let mut binding = initial;
    let mut last = None;
    for _ in 0..2 {
        let source_id = binding.sandbox_id;
        let source = store.sandbox(source_id).await.unwrap().sandbox;
        let snap = store
            .create_snapshot(&p, source_id, &capture(), "capture")
            .await
            .unwrap()
            .snapshot;
        assert_eq!(
            store.desktop_binding(workspace).await.unwrap_err().code,
            ErrorCode::InvalidState
        );
        if source_id != workspace {
            assert_eq!(
                store
                    .scoped_desktop_binding(workspace, &anchor_only)
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::Forbidden
            );
        }
        store
            .begin_snapshot_capture(snap.id, &handle)
            .await
            .unwrap();
        let mut m = manifest(snap.id, &source);
        m.created_at = snap.created_at;
        store
            .snapshot_capture_ready(
                snap.id,
                &handle,
                &m,
                &serde_json::json!({"retained": snap.id}),
            )
            .await
            .unwrap();
        if source_id != workspace {
            store.restoration_collected(source_id).await.unwrap();
        }
        collection::explicit_source_collection(store, source_id).await;
        let mut target = CreateSandbox::new(p.id.clone(), source.image);
        target.resources = source.resources;
        let target_id = store
            .create_restoration(&p, snap.id, &RestoreSnapshot { target }, "resume")
            .await
            .unwrap()
            .sandbox
            .id;
        let step = |old, snap_id, new| {
            store.advance_desktop_binding(workspace, binding.generation, old, snap_id, new)
        };
        assert_eq!(
            step(source_id, snap.id, target_id).await.unwrap_err().code,
            ErrorCode::Conflict
        );
        store.begin_restoration(target_id).await.unwrap();
        handle = RuntimeHandle {
            sandbox_id: target_id,
            profile: p.id.clone(),
            backend_ref: Uuid::new_v4().to_string(),
        };
        store
            .bind_restoration_handle(target_id, &handle)
            .await
            .unwrap();
        store
            .activate_restoration(target_id, &handle)
            .await
            .unwrap();
        assert_eq!(
            store
                .register_verified_desktop_binding(target_id, &handle)
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidState
        );
        for (wrong_source, wrong_snapshot, wrong_target) in [
            (ordinary.id, snap.id, target_id),
            (source_id, Uuid::new_v4(), target_id),
            (source_id, snap.id, ordinary.id),
        ] {
            assert_eq!(
                step(wrong_source, wrong_snapshot, wrong_target)
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::Conflict
            );
        }
        let (left, right) = tokio::join!(
            step(source_id, snap.id, target_id),
            step(source_id, snap.id, target_id)
        );
        let next = left.unwrap();
        assert_eq!(right.unwrap(), next);
        assert_eq!(
            (next.workspace_id, next.sandbox_id, next.generation.get()),
            (workspace, target_id, binding.generation.get() + 1)
        );
        assert_eq!(
            store
                .scoped_desktop_binding(workspace, &anchor_only)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Forbidden
        );
        let target_only = KeyResources::Sandboxes([target_id].into());
        assert_eq!(
            store
                .scoped_desktop_binding(workspace, &target_only)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Forbidden
        );
        assert_eq!(
            store
                .scoped_desktop_binding(
                    workspace,
                    &KeyResources::Sandboxes([workspace, target_id].into())
                )
                .await
                .unwrap(),
            next
        );
        if let Some((generation, source, snapshot, target)) = last {
            assert_eq!(
                store
                    .advance_desktop_binding(workspace, generation, source, snapshot, target)
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::Conflict
            );
        }
        last = Some((binding.generation, source_id, snap.id, target_id));
        binding = next;
    }
    binding
}

pub(super) async fn managed_capture(store: &Store) -> (Uuid, Uuid, RuntimeHandle) {
    let p = RuntimeProfile {
        id: "local-firecracker".into(),
        ..profile()
    };
    let (source, handle) = source_on(store, &p).await;
    let id = source.id;
    store
        .finish_operations(id, "create", OperationState::Succeeded, None)
        .await
        .unwrap();
    store
        .register_verified_desktop_binding(id, &handle)
        .await
        .unwrap();
    let first = NonZeroU64::MIN;
    let scoped = KeyResources::Sandboxes([id].into());
    let page = store.desktop_page(None, 100).await.unwrap();
    assert!(
        page.items
            .iter()
            .any(|s| s.workspace_id == id && s.phase == DesktopPhase::Active)
    );
    assert!(store.desktop_page(None, 0).await.is_err());
    assert_eq!(
        store.scoped_desktop_state(id, &scoped).await.unwrap().phase,
        DesktopPhase::Active
    );
    assert_eq!(
        store
            .desktop_resume_plan(id, first, &scoped)
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::Forbidden
    );
    let plan = store
        .desktop_hibernate_plan(id, first, &scoped)
        .await
        .unwrap()
        .unwrap();
    let req = capture();
    let (first, second) = tokio::join!(
        store.create_snapshot(&p, id, &req, &plan.idempotency_key),
        store.create_snapshot(&p, id, &req, &plan.idempotency_key)
    );
    let snap = first.unwrap().snapshot;
    assert_eq!(second.unwrap().snapshot.id, snap.id);
    assert!(
        store
            .desktop_hibernate_plan(id, NonZeroU64::MIN, &scoped)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.scoped_desktop_state(id, &scoped).await.unwrap().phase,
        DesktopPhase::Hibernating
    );
    assert_eq!(
        store.sandbox(id).await.unwrap().sandbox.desired_state,
        DesiredState::Running
    );
    (id, snap.id, handle)
}

async fn fully_hibernate(store: &Store, id: Uuid, snap: Uuid, handle: &RuntimeHandle) {
    let all = KeyResources::All;
    let first = NonZeroU64::MIN;
    let source = store.sandbox(id).await.unwrap();
    let captured = store.snapshot(snap).await.unwrap().snapshot;
    let dispatch = store.begin_snapshot_capture(snap, handle).await.unwrap();
    assert!(dispatch.first_dispatch);
    let operation = dispatch.snapshot.create_operation;
    let busy = ApiError::new(ErrorCode::BackendUnavailable, "checkpoint observation busy");
    store.snapshot_capture_unknown(snap, &busy).await.unwrap();
    let unconfirmed = store.snapshot(snap).await.unwrap();
    assert_eq!(unconfirmed.snapshot.state, SnapshotState::Unknown);
    assert_eq!(unconfirmed.snapshot.cleanup, CleanupState::Unknown);
    assert_eq!(
        store.operation(operation).await.unwrap().state,
        OperationState::Running
    );
    assert_eq!(
        store.scoped_desktop_state(id, &all).await.unwrap().phase,
        DesktopPhase::Hibernating
    );
    assert!(
        store
            .desktop_hibernate_plan(id, first, &all)
            .await
            .unwrap()
            .is_none()
    );
    assert!(store.desktop_resume_plan(id, first, &all).await.is_err());
    assert!(store.discard_desktop(id, first, &all).await.is_err());
    let inspection = store.begin_snapshot_capture(snap, handle).await.unwrap();
    assert!(!inspection.first_dispatch);
    assert_eq!(inspection.snapshot.create_operation, operation);
    let mut m = manifest(snap, &source.sandbox);
    m.created_at = captured.created_at;
    store
        .snapshot_capture_ready(snap, handle, &m, &serde_json::json!({"retained":snap}))
        .await
        .unwrap();
    assert_eq!(
        store.sandbox(id).await.unwrap().sandbox.desired_state,
        DesiredState::Terminated
    );
    assert!(
        store.desktop_resume_plan(id, first, &all).await.is_err(),
        "ready is not source collection"
    );
    collection::explicit_source_collection(store, id).await;
    assert_eq!(
        store.scoped_desktop_state(id, &all).await.unwrap().phase,
        DesktopPhase::Hibernated
    );
    let (live, desktops) = store.current_workbench().await.unwrap();
    assert!(!live.iter().any(|s| s.id == id));
    assert!(
        desktops
            .iter()
            .any(|d| d.workspace_id == id && d.phase == DesktopPhase::Hibernated)
    );
}

#[tokio::test]
async fn only_due_retention_is_discovered_and_collection_rechecks_the_anchor() {
    use sqlx::{
        Connection,
        sqlite::{SqliteConnectOptions, SqliteConnection},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("policy.db");
    let store = Store::open(&path).await.unwrap();
    let (id, snap, handle) = managed_capture(&store).await;
    fully_hibernate(&store, id, snap, &handle).await;
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    // Move only this fixture's retention clock. The real discard path re-reads its
    // snapshot receipt and generation under the normal admission transaction.
    sqlx::query(r#"UPDATE sandboxes SET request=json_set(request,
        '$.metadata."desktop.policy"','v1','$.metadata."desktop.retention_seconds"','3600') WHERE id=$1"#)
        .bind(id.to_string()).execute(&mut db).await.unwrap();
    assert!(store.desktop_policy_candidates().await.unwrap().is_empty());
    sqlx::query("UPDATE snapshots SET payload=json_set(payload,'$.observed_at',$1) WHERE id=$2")
        .bind((Utc::now() - chrono::Duration::hours(2)).to_rfc3339())
        .bind(snap.to_string())
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    let candidates = store.desktop_policy_candidates().await.unwrap();
    let [goldenhoop_store::DesktopPolicy::Expire { desktop, seconds }] = candidates.as_slice()
    else {
        panic!("expected one expired desktop");
    };
    assert_eq!(desktop.workspace_id, id);
    assert_eq!(*seconds, 3600);
    store
        .expire_desktop_checkpoint(*desktop, *seconds)
        .await
        .unwrap();
    assert!(store.desktop_policy_candidates().await.unwrap().is_empty());
    store.close().await;
    dir.close().unwrap();
}

#[tokio::test]
async fn unknown_capture_requires_a_running_operation_and_retryable_observation() {
    use sqlx::{
        Connection,
        sqlite::{SqliteConnectOptions, SqliteConnection},
    };

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing-proof.db");
    let store = Store::open(&path).await.unwrap();
    let (id, snap, handle) = managed_capture(&store).await;
    let dispatch = store.begin_snapshot_capture(snap, &handle).await.unwrap();
    let all = KeyResources::All;
    let phase = || store.scoped_desktop_state(id, &all);

    let mut hard = ApiError::new(ErrorCode::BackendUnavailable, "no trusted observation");
    hard.retryable = false;
    let mut conflict = ApiError::new(ErrorCode::Conflict, "source does not match");
    conflict.retryable = true;
    for error in [&hard, &conflict] {
        store.snapshot_capture_unknown(snap, error).await.unwrap();
        assert_eq!(phase().await.unwrap().phase, DesktopPhase::Unavailable);
    }

    let busy = ApiError::new(ErrorCode::BackendUnavailable, "no trusted observation");
    store.snapshot_capture_unknown(snap, &busy).await.unwrap();
    assert_eq!(phase().await.unwrap().phase, DesktopPhase::Hibernating);
    // Lose only the corroborating running receipt in this disposable database:
    // the snapshot and retry hint are unchanged, so neither can stand in for it.
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    let changed = sqlx::query("UPDATE operations SET state='pending',payload=json_set(payload,'$.state','pending') WHERE id=$1")
        .bind(dispatch.snapshot.create_operation.to_string()).execute(&mut db).await.unwrap();
    assert_eq!(changed.rows_affected(), 1);
    assert_eq!(phase().await.unwrap().phase, DesktopPhase::Unavailable);
    assert!(
        store
            .desktop_resume_plan(id, NonZeroU64::MIN, &all)
            .await
            .is_err()
    );
    assert!(
        store
            .discard_desktop(id, NonZeroU64::MIN, &all)
            .await
            .is_err()
    );
    db.close().await.unwrap();
    // A positive failure receipt from the original backend settles the operation
    // even when its reported error happens to suggest retrying.
    store
        .snapshot_capture_failed(snap, &handle, &busy)
        .await
        .unwrap();
    assert_eq!(phase().await.unwrap().phase, DesktopPhase::Failed);
    assert_eq!(
        store
            .operation(dispatch.snapshot.create_operation)
            .await
            .unwrap()
            .state,
        OperationState::Failed
    );
    store.close().await;
}

pub(super) async fn managed_resume(
    store: &Store,
    id: Uuid,
    snap: Uuid,
    handle: &RuntimeHandle,
) -> Uuid {
    let p = RuntimeProfile {
        id: "local-firecracker".into(),
        ..profile()
    };
    let first = NonZeroU64::MIN;
    let all = KeyResources::All;
    fully_hibernate(store, id, snap, handle).await;
    let plan = store
        .desktop_resume_plan(id, first, &all)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(plan.snapshot_id, snap);
    assert_eq!(
        store
            .delete_snapshot(snap, "premature")
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    assert_eq!(
        store
            .create_restoration(&p, snap, &plan.request, "raw-restore")
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    let (a, b) = tokio::join!(
        store.create_restoration(&p, snap, &plan.request, &plan.idempotency_key),
        store.create_restoration(&p, snap, &plan.request, &plan.idempotency_key)
    );
    let target = a.unwrap().sandbox.id;
    assert_eq!(b.unwrap().sandbox.id, target);
    assert!(
        store.discard_desktop(id, first, &all).await.is_err(),
        "restore already owns this generation"
    );
    assert!(
        store
            .desktop_resume_plan(id, first, &all)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.scoped_desktop_state(id, &all).await.unwrap().phase,
        DesktopPhase::Resuming
    );
    target
}

pub(super) async fn managed_activate(store: &Store, id: Uuid, target: Uuid) {
    let h = RuntimeHandle {
        sandbox_id: target,
        profile: "local-firecracker".into(),
        backend_ref: Uuid::new_v4().to_string(),
    };
    store.begin_restoration(target).await.unwrap();
    store.bind_restoration_handle(target, &h).await.unwrap();
    store.activate_restoration(target, &h).await.unwrap();
    store.activate_restoration(target, &h).await.unwrap();
    let s = store
        .scoped_desktop_state(id, &KeyResources::All)
        .await
        .unwrap();
    assert_eq!(
        (s.workspace_id, s.sandbox_id, s.generation.get(), s.phase),
        (id, target, 2, DesktopPhase::Active)
    );
    assert!(
        store
            .desktop_resume_plan(id, NonZeroU64::MIN, &KeyResources::All)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .desktop_hibernate_plan(id, NonZeroU64::MIN, &KeyResources::All)
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::Conflict
    );
    assert_eq!(
        store
            .scoped_desktop_state(id, &KeyResources::Sandboxes([id].into()))
            .await
            .unwrap_err()
            .code,
        ErrorCode::Forbidden
    );
}

// The worker can report a definite refusal without stopping the source. That
// must never cause the workspace to silently relaunch the capture or a target.
#[tokio::test]
async fn managed_refusal_is_durable_and_cannot_be_resumed() {
    let store = Store::memory().await.unwrap();
    let (id, snap, h) = managed_capture(&store).await;
    store.begin_snapshot_capture(snap, &h).await.unwrap();
    let error = ApiError::new(ErrorCode::UnsupportedCapability, "fixture rejected capture");
    store
        .snapshot_capture_refused(snap, &h, &error, &serde_json::json!({"refused":true}))
        .await
        .unwrap();
    let scope = KeyResources::All;
    assert_eq!(
        store.scoped_desktop_state(id, &scope).await.unwrap().phase,
        DesktopPhase::Failed
    );
    assert!(
        store
            .desktop_hibernate_plan(id, NonZeroU64::MIN, &scope)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .desktop_resume_plan(id, NonZeroU64::MIN, &scope)
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::InvalidState
    );
    assert_eq!(
        store.sandbox(id).await.unwrap().sandbox.desired_state,
        DesiredState::Running
    );
    store.close().await;
}

/// Leave an accepted discard with a missing backend reply in the database so
/// the caller can reopen it before acknowledging physical collection.
pub(super) async fn pending_discard(store: &Store) -> (Uuid, Uuid, RuntimeHandle, Uuid) {
    let (id, snap, h) = managed_capture(store).await;
    let g = NonZeroU64::MIN;
    let scope = KeyResources::Sandboxes([id].into());
    assert!(
        store.discard_desktop(id, g, &scope).await.is_err(),
        "capture in progress"
    );
    fully_hibernate(store, id, snap, &h).await;
    assert_eq!(
        store
            .discard_desktop(id, g, &KeyResources::Sandboxes([Uuid::new_v4()].into()))
            .await
            .unwrap_err()
            .code,
        ErrorCode::Forbidden
    );
    assert!(
        store
            .discard_desktop(id, NonZeroU64::new(2).unwrap(), &scope)
            .await
            .is_err()
    );
    let resume = store
        .desktop_resume_plan(id, g, &KeyResources::All)
        .await
        .unwrap()
        .unwrap();
    let (a, b) = tokio::join!(
        store.discard_desktop(id, g, &scope),
        store.discard_desktop(id, g, &scope)
    );
    assert_eq!(a.unwrap().phase, DesktopPhase::Discarding);
    assert_eq!(b.unwrap().phase, DesktopPhase::Discarding);
    let p = RuntimeProfile {
        id: "local-firecracker".into(),
        ..profile()
    };
    assert!(
        store
            .create_restoration(&p, snap, &resume.request, &resume.idempotency_key)
            .await
            .is_err(),
        "lost resume admission race"
    );
    let s = store.snapshot(snap).await.unwrap();
    assert_eq!(s.snapshot.state, SnapshotState::Collecting);
    let op = s.collect_operation.unwrap();
    store.begin_snapshot_collection(snap, &h).await.unwrap();
    store
        .snapshot_collection_unknown(
            snap,
            &ApiError::new(ErrorCode::BackendUnavailable, "lost collector reply"),
        )
        .await
        .unwrap();
    assert_eq!(
        store.scoped_desktop_state(id, &scope).await.unwrap().phase,
        DesktopPhase::Discarding
    );
    (id, snap, h, op)
}
pub(super) async fn confirm_discard(
    store: &Store,
    (id, snap, h, op): (Uuid, Uuid, RuntimeHandle, Uuid),
) {
    let scope = KeyResources::Sandboxes([id].into());
    let g = NonZeroU64::MIN;
    assert_eq!(
        store.discard_desktop(id, g, &scope).await.unwrap().phase,
        DesktopPhase::Discarding
    );
    assert_eq!(
        store.snapshot(snap).await.unwrap().collect_operation,
        Some(op)
    );
    let wrong = RuntimeHandle {
        backend_ref: "different-vm".into(),
        ..h.clone()
    };
    assert!(
        store
            .complete_snapshot_collection(snap, &wrong, None)
            .await
            .is_err()
    );
    assert_eq!(
        store.scoped_desktop_state(id, &scope).await.unwrap().phase,
        DesktopPhase::Discarding
    );
    store
        .complete_snapshot_collection(snap, &h, None)
        .await
        .unwrap();
    assert_eq!(
        store.operation(op).await.unwrap().state,
        OperationState::Succeeded
    );
    let s = store.snapshot(snap).await.unwrap();
    assert!(s.snapshot.manifest.is_some());
    assert!(s.runtime_reference.is_none());
    assert_eq!(s.snapshot.cleanup, CleanupState::Complete);
    assert_eq!(
        store.discard_desktop(id, g, &scope).await.unwrap().phase,
        DesktopPhase::Discarded
    );
    assert!(
        store
            .desktop_resume_plan(id, g, &KeyResources::All)
            .await
            .is_err()
    );
}
pub(super) async fn resume_races_discard(store: &Store) {
    let (id, snap, h) = managed_capture(store).await;
    fully_hibernate(store, id, snap, &h).await;
    let g = NonZeroU64::MIN;
    let all = KeyResources::All;
    let p = RuntimeProfile {
        id: "local-firecracker".into(),
        ..profile()
    };
    let resume = store
        .desktop_resume_plan(id, g, &all)
        .await
        .unwrap()
        .unwrap();
    let (a, b) = tokio::join!(
        store.create_restoration(&p, snap, &resume.request, &resume.idempotency_key),
        store.discard_desktop(id, g, &all)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let state = store.scoped_desktop_state(id, &all).await.unwrap();
    assert_eq!(
        state.phase,
        if a.is_ok() {
            DesktopPhase::Resuming
        } else {
            DesktopPhase::Discarding
        }
    );
}

#[tokio::test]
async fn simultaneous_memory_copies_leave_one_original_resume() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("copies.db")).await.unwrap();
    let (id, snap, handle) = managed_capture(&store).await;
    fully_hibernate(&store, id, snap, &handle).await;
    let p = RuntimeProfile {
        id: "local-firecracker".into(),
        ..profile()
    };
    let plan = store
        .desktop_resume_plan(id, NonZeroU64::MIN, &KeyResources::All)
        .await
        .unwrap()
        .unwrap();
    let mut copy = plan.request.clone();
    copy.target
        .metadata
        .insert(MEMORY_FORK_METADATA.into(), MEMORY_FORK_VERSION.into());
    let (left, right) = tokio::join!(
        store.create_restoration(&p, snap, &copy, "fork-a"),
        store.create_restoration(&p, snap, &copy, "fork-b")
    );
    let a = left.unwrap().sandbox.id;
    let b = right.unwrap().sandbox.id;
    assert_ne!(a, b);
    assert_eq!(
        store
            .create_restoration(&p, snap, &copy, "fork-b")
            .await
            .unwrap()
            .sandbox
            .id,
        b
    );
    for sandbox_id in [a, b] {
        let h = RuntimeHandle {
            sandbox_id,
            profile: p.id.clone(),
            backend_ref: Uuid::new_v4().to_string(),
        };
        store.begin_restoration(sandbox_id).await.unwrap();
        store.bind_restoration_handle(sandbox_id, &h).await.unwrap();
        store.activate_restoration(sandbox_id, &h).await.unwrap();
        let child = store
            .scoped_desktop_state(sandbox_id, &KeyResources::All)
            .await
            .unwrap();
        assert_eq!(child.phase, DesktopPhase::Active);
        assert_eq!(child.workspace_id, sandbox_id);
        assert_eq!(child.generation, NonZeroU64::MIN);
    }
    assert_eq!(
        store
            .scoped_desktop_state(id, &KeyResources::All)
            .await
            .unwrap()
            .phase,
        DesktopPhase::Hibernated
    );
    assert!(store.delete_snapshot(snap, "not-yet").await.is_err());
    let parent = store
        .create_restoration(&p, snap, &plan.request, &plan.idempotency_key)
        .await
        .unwrap()
        .sandbox
        .id;
    assert!(![a, b, id].contains(&parent));
    assert!(
        store
            .create_restoration(&p, snap, &copy, "fork-after-resume")
            .await
            .is_err()
    );
}
