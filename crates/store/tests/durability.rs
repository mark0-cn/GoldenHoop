use std::{collections::BTreeSet, panic::AssertUnwindSafe};

use chrono::{Duration, Utc};
use futures_util::FutureExt;
use goldenhoop_protocol::*;
use goldenhoop_store::*;
use uuid::Uuid;

fn profile() -> RuntimeProfile {
    RuntimeProfile {
        id: "test-profile".into(),
        placement: Placement::Local,
        isolation: Isolation::Gvisor,
        availability: Availability::Available,
        capabilities: BTreeSet::from([
            Capability::Commands,
            Capability::Files,
            Capability::Pause,
            Capability::NetworkIsolation,
        ]),
        code_languages: Default::default(),
        max_resources: ResourceLimits {
            cpu_millis: 16000,
            memory_bytes: 32 * 1024 * 1024 * 1024,
            pids: 4096,
        },
        max_ttl_seconds: 86400,
        reason: None,
    }
}
fn request() -> CreateSandbox {
    serde_json::from_value(
        serde_json::json!({"profile":"test-profile","image":"workload@sha256:test"}),
    )
    .unwrap()
}

#[tokio::test]
async fn shared_reservations_charge_native_guests_until_collection_only() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("native-quota.db"))
        .await
        .unwrap();
    store
        .create_sandbox(&profile(), &request(), "container")
        .await
        .unwrap();
    assert_eq!(store.firecracker_reservations().await.unwrap().sandboxes, 0);
    let mut p = profile();
    p.id = "local-firecracker".into();
    let mut r = request();
    r.profile = p.id.clone();
    r.resources.cpu_millis = 2000;
    let vm = store.create_sandbox(&p, &r, "vm").await.unwrap().sandbox;
    let mut observed = store.sandbox(vm.id).await.unwrap();
    observed.sandbox.cleanup = CleanupState::Unknown;
    store.observe(observed.clone()).await.unwrap();
    let used = store.firecracker_reservations().await.unwrap();
    assert_eq!(used.sandboxes, 1);
    assert_eq!(used.cpu_millis, 2000);
    assert_eq!(used.memory_bytes, vm.resources.memory_bytes);
    assert_eq!(store.installation_quota().await.unwrap().used.sandboxes, 2);
    observed.sandbox.state = SandboxState::Failed;
    observed.sandbox.cleanup = CleanupState::Complete;
    store.observe(observed).await.unwrap();
    assert_eq!(store.firecracker_reservations().await.unwrap().sandboxes, 0);
    assert_eq!(store.installation_quota().await.unwrap().used.sandboxes, 1);
    store.close().await;
}

#[tokio::test]
async fn installation_quota_serializes_admission_and_edits_across_connections() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("quota.db");
    let a = Store::open(&file).await.unwrap();
    let b = Store::open(&file).await.unwrap();
    let original = a.installation_quota().await.unwrap();
    assert_eq!(original.limits, InstallationQuota::default());
    let mut change = UpdateInstallationQuota {
        installation_id: original.installation_id,
        expected_revision: 0,
        limits: InstallationQuota {
            max_sandboxes: 1,
            ..original.limits
        },
    };
    let saved = a.update_installation_quota(&change).await.unwrap();
    assert_eq!(saved, b.update_installation_quota(&change).await.unwrap());
    let p = profile();
    let r = request();
    let (left, right) = tokio::join!(
        a.create_sandbox(&p, &r, "left"),
        b.create_sandbox(&p, &r, "right")
    );
    let (created, refused) = match (left, right) {
        (Ok(created), Err(err)) | (Err(err), Ok(created)) => (created, err),
        _ => panic!("the single remaining slot must have exactly one owner"),
    };
    assert_eq!(refused.code, ErrorCode::QuotaExceeded);
    assert!(refused.message.contains("sandboxes"));
    let mut pending = a.sandbox(created.sandbox.id).await.unwrap();
    pending.sandbox.cleanup = CleanupState::Unknown;
    a.observe(pending).await.unwrap();
    assert_eq!(b.installation_quota().await.unwrap().available.sandboxes, 0);
    change.limits.max_sandboxes = 50;
    assert_eq!(
        a.update_installation_quota(&change).await.unwrap_err().code,
        ErrorCode::Conflict
    );
    change.expected_revision = saved.revision;
    let mut concurrent = change.clone();
    concurrent.limits.max_sandboxes = 60;
    let (one, two) = tokio::join!(
        a.update_installation_quota(&change),
        b.update_installation_quota(&concurrent)
    );
    assert_ne!(one.is_ok(), two.is_ok());
    let active = one.or(two).unwrap();
    assert_eq!(active.revision, 2);
    assert_eq!(active.used.sandboxes, 1);
    b.create_sandbox(&p, &r, "next").await.unwrap();
    change.expected_revision = active.revision;
    change.limits.max_sandboxes = 1;
    assert_eq!(
        a.update_installation_quota(&change).await.unwrap_err().code,
        ErrorCode::QuotaExceeded
    );
    a.close().await;
    b.close().await;
    let reopened = Store::open(&file).await.unwrap();
    let now = reopened.installation_quota().await.unwrap();
    assert_eq!(now.limits, active.limits);
    assert_eq!(now.used.sandboxes, 2);
    assert_eq!(now.revision, 2);
    reopened.close().await;
}
fn spec() -> CommandSpec {
    serde_json::from_value(serde_json::json!({"argv":["printf","hello"]})).unwrap()
}

#[tokio::test]
async fn execution_batches_reach_the_tail_and_wrap_when_the_front_finishes() {
    let store = Store::memory().await.unwrap();
    let sandbox = running(&store).await.id;
    let mut expected = BTreeSet::new();
    for i in 0..37 {
        let command = store
            .create_execution(sandbox, &spec(), &format!("command-{i}"))
            .await
            .unwrap();
        expected.insert(command.id);
    }
    let last = store
        .execution_work(sandbox)
        .await
        .unwrap()
        .pop()
        .unwrap()
        .execution
        .id;
    store.cancel_execution(last).await.unwrap();
    let mut seen = BTreeSet::new();
    for (offset, count) in [(0, 16), (16, 16), (32, 5)] {
        let (start, page) = store.execution_batch(sandbox, offset).await.unwrap();
        assert_eq!((start, page.len()), (offset, count));
        if start == 0 {
            assert_eq!(page[0].execution.id, last);
            assert!(page[0].cancel_requested);
        }
        for record in page {
            assert!(seen.insert(record.execution.id));
        }
    }
    assert_eq!(seen, expected);
    let full = store.execution_work(sandbox).await.unwrap();
    assert_eq!(full.len(), 37);
    for record in &full[..32] {
        store
            .finish_execution(record.execution.id, ExecutionState::Cancelled, "complete")
            .await
            .unwrap();
    }
    let (start, page) = store.execution_batch(sandbox, 32).await.unwrap();
    assert_eq!((start, page.len()), (0, 5));
    assert_eq!(page[0].execution.id, full[32].execution.id);
}

#[tokio::test]
async fn scheduler_pages_recover_pending_commands_and_stops_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scheduler.db");
    let store = Store::open(&path).await.unwrap();
    let command = running(&store).await.id;
    let stop = running(&store).await.id;
    for key in ["first", "second"] {
        store.create_execution(command, &spec(), key).await.unwrap();
    }
    store
        .set_desired(stop, DesiredState::Terminated, "stop")
        .await
        .unwrap();
    let create = store
        .create_sandbox(&profile(), &request(), "create")
        .await
        .unwrap()
        .sandbox
        .id;
    store.close().await;
    let reopened = Store::open(&path).await.unwrap();
    for (class, id) in [
        (WorkClass::Lifecycle, create),
        (WorkClass::Cleanup, stop),
        (WorkClass::Command, command),
    ] {
        assert_eq!(reopened.work_page(class, None, 16).await.unwrap(), vec![id]);
        assert!(
            reopened
                .work_page(class, Some(id), 16)
                .await
                .unwrap()
                .is_empty()
        );
    }
    assert!(
        reopened
            .work_page(WorkClass::Artifact, None, 16)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        reopened
            .work_page(WorkClass::Cleanup, None, 0)
            .await
            .is_err()
    );
    assert!(
        reopened
            .work_page(WorkClass::Command, None, 129)
            .await
            .is_err()
    );
    reopened.close().await;
}

#[tokio::test]
async fn scheduler_deadline_discovers_a_live_idle_sandbox_without_a_stop_request() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("expiry.db");
    let store = Store::open(&path).await.unwrap();
    let sandbox = running(&store).await;
    assert!(
        store
            .work_page(WorkClass::Cleanup, None, 1)
            .await
            .unwrap()
            .is_empty()
    );
    let mut fixture = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    sqlx::query("UPDATE sandboxes SET payload=json_set(payload,'$.expires_at',$1) WHERE id=$2")
        .bind((Utc::now() - Duration::seconds(10)).to_rfc3339())
        .bind(sandbox.id.to_string())
        .execute(&mut fixture)
        .await
        .unwrap();
    fixture.close().await.unwrap();
    assert_eq!(
        store.work_page(WorkClass::Cleanup, None, 1).await.unwrap(),
        vec![sandbox.id]
    );
    assert_eq!(
        store.effective_desired(sandbox.id).await.unwrap(),
        DesiredState::Terminated
    );
    store.close().await;
}

#[tokio::test]
async fn scheduler_pages_visit_every_id_with_varying_capacity() {
    let store = Store::memory().await.unwrap();
    store
        .update_installation_quota(&UpdateInstallationQuota {
            installation_id: store.installation_id(),
            expected_revision: 0,
            limits: InstallationQuota {
                max_sandboxes: 128,
                cpu_cores: 128,
                memory_gib: 128,
                max_pids: 32768,
            },
        })
        .await
        .unwrap();
    let mut expected = Vec::new();
    for n in 1..=104 {
        expected.push(
            store
                .create_sandbox(&profile(), &request(), &format!("root-{n}"))
                .await
                .unwrap()
                .sandbox
                .id,
        );
        if !matches!(n, 16 | 104) {
            continue;
        }
        expected.sort();
        for class in [WorkClass::Lifecycle, WorkClass::Inspection] {
            let mut visited = Vec::new();
            for size in [1, 3, 2, 4].into_iter().cycle().take(n + 1) {
                let page = store
                    .work_page(class, visited.last().copied(), size)
                    .await
                    .unwrap();
                assert!(page.len() <= size as usize);
                if page.is_empty() {
                    break;
                }
                visited.extend(page);
            }
            assert_eq!(visited, expected);
        }
    }
}

async fn running(store: &Store) -> Sandbox {
    let created = store
        .create_sandbox(&profile(), &request(), &Uuid::new_v4().to_string())
        .await
        .unwrap();
    let mut stored = store.sandbox(created.sandbox.id).await.unwrap();
    stored.sandbox.state = SandboxState::Starting;
    store.observe(stored.clone()).await.unwrap();
    stored.sandbox.state = SandboxState::Running;
    store.observe(stored).await.unwrap();
    store
        .finish_operations(
            created.sandbox.id,
            "create",
            OperationState::Succeeded,
            None,
        )
        .await
        .unwrap();
    store.sandbox(created.sandbox.id).await.unwrap().sandbox
}
fn event(record: &Execution, sequence: u64, kind: EventKind) -> ExecutionEvent {
    ExecutionEvent {
        sequence,
        execution_id: record.id,
        timestamp: Utc::now(),
        kind,
        data: if kind == EventKind::Completed {
            serde_json::to_value(record).unwrap()
        } else {
            serde_json::json!({})
        },
    }
}

#[tokio::test]
async fn pending_lifecycle_operations_can_be_read_while_sqlite_has_a_writer() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("metadata.sqlite");
    let store = Store::open(&path).await.unwrap();
    let idle = running(&store).await.id;
    let changing = running(&store).await.id;
    store
        .set_desired(changing, DesiredState::Paused, "pause")
        .await
        .unwrap();

    let mut writer = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    let tx = writer.begin_with("BEGIN IMMEDIATE").await.unwrap();
    assert_eq!(
        store.pending_lifecycle_operations(idle).await.unwrap(),
        PendingLifecycleOperations::default()
    );
    assert_eq!(
        store.pending_lifecycle_operations(changing).await.unwrap(),
        PendingLifecycleOperations {
            pause: true,
            ..Default::default()
        }
    );
    tx.rollback().await.unwrap();
    writer.close().await.unwrap();
    store.close().await;
}

#[tokio::test]
async fn concurrent_idempotency_and_failed_reservation_rollback() {
    let store = Store::memory().await.unwrap();
    let profile = profile();
    let mut request = request();
    request.resources.cpu_millis = 16000;
    let (left, right) = tokio::join!(
        store.create_sandbox(&profile, &request, "same-key"),
        store.create_sandbox(&profile, &request, "same-key")
    );
    let left = left.unwrap();
    assert_eq!(left.sandbox.id, right.unwrap().sandbox.id);
    let mut changed = request.clone();
    changed.resources.cpu_millis = 1000;
    assert_eq!(
        store
            .create_sandbox(&profile, &changed, "same-key")
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert_eq!(
        store
            .create_sandbox(&profile, &changed, "retry-after-cleanup")
            .await
            .unwrap_err()
            .code,
        ErrorCode::QuotaExceeded
    );
    let mut failed = store.sandbox(left.sandbox.id).await.unwrap();
    failed.sandbox.state = SandboxState::Failed;
    failed.sandbox.cleanup = CleanupState::Unknown;
    store.observe(failed.clone()).await.unwrap();
    assert_eq!(
        store
            .create_sandbox(&profile, &changed, "retry-after-cleanup")
            .await
            .unwrap_err()
            .code,
        ErrorCode::QuotaExceeded
    );
    failed.sandbox.cleanup = CleanupState::Complete;
    store.observe(failed).await.unwrap();
    store
        .create_sandbox(&profile, &changed, "retry-after-cleanup")
        .await
        .unwrap();
    store.close().await;
}

#[tokio::test]
async fn stale_observation_preserves_desired_termination_and_absolute_expiry() {
    let store = Store::memory().await.unwrap();
    let sandbox = running(&store).await;
    let mut stale = store.sandbox(sandbox.id).await.unwrap();
    let delete = store
        .set_desired(sandbox.id, DesiredState::Terminated, "delete")
        .await
        .unwrap();
    assert_eq!(
        store
            .set_desired(sandbox.id, DesiredState::Terminated, "another-delete-key")
            .await
            .unwrap()
            .id,
        delete.id
    );
    stale.sandbox.expires_at += Duration::days(1);
    stale.sandbox.image = "changed".into();
    store.observe(stale).await.unwrap();
    let observed = store.sandbox(sandbox.id).await.unwrap();
    assert_eq!(observed.sandbox.desired_state, DesiredState::Terminated);
    assert_eq!(observed.sandbox.expires_at, sandbox.expires_at);
    assert_eq!(observed.sandbox.image, sandbox.image);
    assert_eq!(
        store
            .finish_operations(sandbox.id, "terminate", OperationState::Succeeded, None)
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    let mut stopped = observed;
    stopped.sandbox.state = SandboxState::Stopping;
    store.observe(stopped.clone()).await.unwrap();
    stopped.sandbox.state = SandboxState::Terminated;
    stopped.sandbox.cleanup = CleanupState::Unknown;
    assert_eq!(
        store.observe(stopped.clone()).await.unwrap_err().code,
        ErrorCode::InvalidState
    );
    stopped.sandbox.cleanup = CleanupState::Complete;
    store.observe(stopped).await.unwrap();
    assert_eq!(
        store.work_page(WorkClass::Cleanup, None, 4).await.unwrap(),
        vec![sandbox.id]
    );
    store
        .finish_operations(sandbox.id, "terminate", OperationState::Succeeded, None)
        .await
        .unwrap();
    assert!(
        store
            .work_page(WorkClass::Cleanup, None, 4)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.operation(delete.id).await.unwrap().state,
        OperationState::Succeeded
    );
    assert_eq!(
        store
            .set_desired(sandbox.id, DesiredState::Running, "cannot-revive")
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    store.close().await;
}

#[tokio::test]
async fn terminal_result_requires_atomic_completion_and_confirmed_cleanup() {
    let store = Store::memory().await.unwrap();
    let sandbox = running(&store).await;
    let mut record = store
        .create_execution(sandbox.id, &spec(), "command")
        .await
        .unwrap();
    assert_eq!(
        store
            .create_execution(sandbox.id, &spec(), "command")
            .await
            .unwrap()
            .id,
        record.id
    );
    record.state = ExecutionState::Succeeded;
    record.exit_code = Some(0);
    record.cleanup = CleanupState::Complete;
    record.finished_at = Some(Utc::now());
    assert_eq!(
        store
            .persist_execution(&record, &[])
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    assert_eq!(store.execution(record.id).await.unwrap().cursor, 0);
    assert_eq!(
        store
            .persist_execution(&record, &[event(&record, 2, EventKind::Completed)])
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert!(store.events(record.id, 0).await.unwrap().is_empty());
    assert!(
        store
            .pending_output_acks(sandbox.id)
            .await
            .unwrap()
            .is_empty()
    );
    let events = vec![
        event(&record, 1, EventKind::Started),
        event(&record, 2, EventKind::Completed),
    ];
    store.persist_execution(&record, &events).await.unwrap();
    store.persist_execution(&record, &events).await.unwrap();
    assert_eq!(store.execution(record.id).await.unwrap().cursor, 2);
    assert_eq!(store.events(record.id, 1).await.unwrap().len(), 1);
    assert_eq!(
        store
            .persist_execution(&record, &[event(&record, 3, EventKind::Completed)])
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    record.state = ExecutionState::Failed;
    assert_eq!(
        store
            .persist_execution(&record, &[])
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    store.close().await;
}

#[tokio::test]
async fn unknown_is_not_completion_and_worker_progress_preserves_cancellation() {
    let store = Store::memory().await.unwrap();
    let sandbox = running(&store).await;
    let mut record = store
        .create_execution(sandbox.id, &spec(), "command")
        .await
        .unwrap();
    store.cancel_execution(record.id).await.unwrap();
    record.state = ExecutionState::Unknown;
    record.cleanup = CleanupState::Unknown;
    assert_eq!(
        store
            .persist_execution(&record, &[event(&record, 1, EventKind::Completed)])
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    store
        .persist_execution(&record, &[event(&record, 1, EventKind::Diagnostic)])
        .await
        .unwrap();
    let observed = store.execution(record.id).await.unwrap();
    assert!(observed.cancel_requested);
    assert!(!observed.execution.state.is_terminal());
    store
        .finish_execution(
            record.id,
            ExecutionState::Failed,
            "worker confirmed whole-sandbox termination",
        )
        .await
        .unwrap();
    assert!(
        store
            .pending_output_acks(sandbox.id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .events(record.id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|event| event.kind == EventKind::Completed)
            .count(),
        1
    );
    store.close().await;
}

#[tokio::test]
async fn gpu_request_is_refused_without_capability_and_bound_to_the_original_reservation() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.db");
    let store = Store::open(&path).await.unwrap();
    let mut requested = request();
    requested.gpu_count = Some(1);
    let mut advertised = profile();
    let key = "gpu-reservation";
    assert_eq!(
        store
            .create_sandbox(&advertised, &requested, key)
            .await
            .unwrap_err()
            .code,
        ErrorCode::UnsupportedCapability
    );
    assert!(
        store
            .list_sandboxes(None, 10)
            .await
            .unwrap()
            .items
            .is_empty()
    );

    // A controlled profile supplies the capability for the metadata test.
    advertised.capabilities.insert(Capability::Gpu);
    let original = store
        .create_sandbox(&advertised, &requested, key)
        .await
        .unwrap();
    assert_eq!(original.sandbox.gpu_count, Some(1));
    store.close().await;

    let reopened = Store::open(&path).await.unwrap();
    let stored = reopened.sandbox(original.sandbox.id).await.unwrap();
    assert_eq!(stored.request.gpu_count, Some(1));
    assert_eq!(stored.sandbox.gpu_count, Some(1));
    let replay = reopened
        .create_sandbox(&advertised, &requested, key)
        .await
        .unwrap();
    assert_eq!(replay.sandbox.id, original.sandbox.id);
    assert_eq!(replay.operation.id, original.operation.id);
    requested.gpu_count = Some(2);
    assert_eq!(
        reopened
            .create_sandbox(&advertised, &requested, key)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    reopened.close().await;
    directory.close().unwrap();
}

#[tokio::test]
async fn sqlite_restart_keeps_identity_requests_results_and_replay_cursor() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.db");
    let store = Store::open(&path).await.unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let mut reopened_store = None;
    let result = AssertUnwindSafe(async {
        let installation = store.installation_id();
        let sandbox = running(&store).await;
        let mut record = store
            .create_execution(sandbox.id, &spec(), "command")
            .await
            .unwrap();
        record.state = ExecutionState::Failed;
        record.exit_code = Some(23);
        record.cleanup = CleanupState::Complete;
        record.finished_at = Some(Utc::now());
        store
            .persist_execution(&record, &[event(&record, 1, EventKind::Completed)])
            .await
            .unwrap();
        store.close().await;
        reopened_store = Some(Store::open(&path).await.unwrap());
        let reopened = reopened_store.as_ref().unwrap();
        assert_eq!(reopened.installation_id(), installation);
        assert_eq!(
            reopened
                .execution(record.id)
                .await
                .unwrap()
                .execution
                .exit_code,
            Some(23)
        );
        assert_eq!(reopened.execution(record.id).await.unwrap().cursor, 1);
        assert_eq!(reopened.events(record.id, 0).await.unwrap().len(), 1);
        reopened.close().await;
    })
    .catch_unwind()
    .await;
    store.close().await;
    if let Some(reopened) = reopened_store {
        reopened.close().await;
    }
    directory.close().unwrap();
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn stale_worker_registration_cannot_advertise_live_capabilities() {
    let store = Store::memory().await.unwrap();
    let mut worker = WorkerRegistration {
        id: Uuid::new_v4(),
        endpoint: "http://127.0.0.1:1234".into(),
        token: "private-test-token".into(),
        heartbeat: Utc::now(),
        profiles: vec![profile()],
    };
    store.register_worker(&worker).await.unwrap();
    assert_eq!(store.worker().await.unwrap().id, worker.id);
    worker.heartbeat = Utc::now() - Duration::seconds(11);
    store.register_worker(&worker).await.unwrap();
    assert_eq!(
        store.worker().await.err().unwrap().code,
        ErrorCode::BackendUnavailable
    );
    store.close().await;
}

#[tokio::test]
async fn opposite_desired_state_waits_for_a_new_worker_observation() {
    let store = Store::memory().await.unwrap();
    let sandbox = running(&store).await;
    // No pause operation exists, and there is no native pause observation.
    assert_eq!(
        store
            .finish_operations(sandbox.id, "pause", OperationState::Succeeded, None)
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidState
    );
    let pause = store
        .set_desired(sandbox.id, DesiredState::Paused, "pause")
        .await
        .unwrap();
    let resume = store
        .set_desired(sandbox.id, DesiredState::Running, "resume")
        .await
        .unwrap();
    assert_eq!(resume.state, OperationState::Pending);
    assert_eq!(
        store.operation(pause.id).await.unwrap().state,
        OperationState::Cancelled
    );
    store.close().await;
}
