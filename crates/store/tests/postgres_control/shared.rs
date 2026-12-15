use chrono::Utc;
use goldenhoop_core::request_fingerprint;
use goldenhoop_protocol::*;
use goldenhoop_runtime::RuntimeHandle;
use goldenhoop_store::{
    ExecutionOutputAck, FleetResource, Store, WorkerRegistration,
    postgres::{PostgresControl, RootCollection},
};
use uuid::Uuid;

const KEY: &str = "shared-root";

fn profile() -> RuntimeProfile {
    RuntimeProfile {
        id: "shared-store-fixture".into(),
        placement: Placement::Local,
        isolation: Isolation::Gvisor,
        availability: Availability::Available,
        capabilities: [Capability::NetworkIsolation, Capability::Commands].into(),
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

fn intent() -> CreateSandbox {
    CreateSandbox::new(profile().id, "fixture@sha256:shared")
}

fn pending_ack() -> ExecutionOutputAck {
    ExecutionOutputAck {
        execution_id: Uuid::new_v4(),
        agent_id: Uuid::new_v4(),
        agent_cursor: 1,
    }
}

async fn independent_event_writes(worker: &Store, inspection: &sqlx::PgPool) {
    use tokio::time::{Duration, timeout};

    let mut blocker = inspection.begin().await.unwrap();
    let ack = pending_ack();
    sqlx::query("SELECT pg_advisory_xact_lock($1,hashtext($2))")
        .bind(0x4748_4556_i32)
        .bind(ack.execution_id.to_string())
        .execute(&mut *blocker)
        .await
        .unwrap();
    let writer = worker.clone();
    let sandbox = Uuid::new_v4();
    let stalled = tokio::spawn(async move { writer.confirm_output_ack(sandbox, ack).await });
    timeout(Duration::from_secs(3), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM pg_locks WHERE locktype='advisory'
                 AND classid=CAST($1 AS oid) AND pg_backend_pid()=ANY(pg_blocking_pids(pid)))",
            )
            .bind(0x4748_4556_i32)
            .fetch_one(&mut *blocker)
            .await
            .unwrap();
            if waiting {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("first stream never reached its resource lock");
    timeout(
        Duration::from_secs(2),
        worker.confirm_output_ack(sandbox, pending_ack()),
    )
    .await
    .expect("unrelated stream was serialized")
    .unwrap();
    assert!(!stalled.is_finished());
    blocker.rollback().await.unwrap();
    stalled.await.unwrap().unwrap();
}

async fn check_busy_worker(worker: &Store, inspection: &sqlx::PgPool, owner: i32) {
    use std::time::Duration;

    let registration = worker.worker().await.unwrap();
    let mut blocker = inspection.begin().await.unwrap();
    sqlx::query("LOCK TABLE goldenhoop_control.meta IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await
        .unwrap();
    let writer = worker.clone();
    let pending = tokio::spawn(async move { writer.register_worker(&registration).await });

    // Confirm the writer actually reached the lock before probing it.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let blocked: bool =
                sqlx::query_scalar("SELECT cardinality(pg_catalog.pg_blocking_pids($1)) > 0")
                    .bind(owner)
                    .fetch_one(inspection)
                    .await
                    .unwrap();
            if blocked {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("worker never waited for the metadata lock");

    // Reading the ledger must not queue behind or impersonate the owner.
    tokio::time::timeout(
        Duration::from_secs(2),
        worker.pending_lifecycle_with_warm_slot(Uuid::new_v4()),
    )
    .await
    .expect("ledger read waited for the writer")
    .unwrap();

    // Span the watchdog deadline without borrowing or releasing the writer.
    for _ in 0..6 {
        worker.check_worker_ownership().await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert!(!pending.is_finished());
    blocker.rollback().await.unwrap();
    pending.await.unwrap().unwrap();
    worker.check_worker_ownership().await.unwrap();
}

async fn shared_contract(a: &Store, b: &Store) {
    let profile = profile();
    assert_eq!(a.installation_id(), b.installation_id());
    let worker = WorkerRegistration {
        id: Uuid::new_v4(),
        endpoint: "http://127.0.0.1:1".into(),
        token: "integration-fixture".into(),
        heartbeat: Utc::now(),
        profiles: vec![profile.clone()],
    };
    a.register_worker(&worker).await.unwrap();
    assert_eq!(b.worker().await.unwrap().id, worker.id);

    let input = intent();
    let (left, right) = tokio::join!(
        a.create_sandbox(&profile, &input, KEY),
        b.create_sandbox(&profile, &input, KEY)
    );
    let (left, right) = (left.unwrap(), right.unwrap());
    let id = left.sandbox.id;
    assert_eq!(id, right.sandbox.id);
    assert_eq!(left.operation.id, right.operation.id);
    let (pending, standby) = a.pending_lifecycle_with_warm_slot(id).await.unwrap();
    assert!(pending.create && !standby);

    let mut oversized = input.clone();
    oversized.resources.cpu_millis = profile.max_resources.cpu_millis;
    assert_eq!(
        a.create_sandbox(&profile, &oversized, "trial-key")
            .await
            .unwrap_err()
            .code,
        ErrorCode::QuotaExceeded
    );
    let extra = b
        .create_sandbox(&profile, &input, "trial-key")
        .await
        .unwrap();
    assert_ne!(extra.sandbox.id, id);

    let mut observed = a.sandbox(id).await.unwrap();
    assert_eq!(observed.sandbox.state, SandboxState::Pending);
    assert!(!a.snapshot_source_fenced(id).await.unwrap());
    observed.sandbox.state = SandboxState::Starting;
    a.observe(observed.clone()).await.unwrap();
    observed.sandbox.state = SandboxState::Running;
    observed.handle = Some(RuntimeHandle {
        sandbox_id: id,
        profile: profile.id.clone(),
        backend_ref: "fixture-runtime".into(),
    });
    b.observe(observed).await.unwrap();
    a.finish_operations(id, "create", OperationState::Succeeded, None)
        .await
        .unwrap();
    assert!(b.sandbox(id).await.unwrap().ever_running);
    let mut command = a
        .create_execution(id, &CommandSpec::new(["echo", "ok"]), "ack")
        .await
        .unwrap();
    let (start, pending) = b.execution_batch(id, 16).await.unwrap();
    assert_eq!((start, pending.len()), (0, 1));
    assert_eq!(pending[0].execution.id, command.id);
    command.state = ExecutionState::Succeeded;
    command.exit_code = Some(0);
    command.cleanup = CleanupState::Complete;
    command.finished_at = Some(Utc::now());
    let final_event = ExecutionEvent {
        execution_id: command.id,
        sequence: 1,
        timestamp: Utc::now(),
        kind: EventKind::Completed,
        data: serde_json::json!(command),
    };
    let ack = a
        .persist_execution(&command, std::slice::from_ref(&final_event))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(b.pending_output_acks(id).await.unwrap(), [ack]);
    b.confirm_output_ack(id, ack).await.unwrap();
    assert!(
        a.persist_execution(&command, &[final_event])
            .await
            .unwrap()
            .is_none()
    );
    assert!(a.pending_output_acks(id).await.unwrap().is_empty());
    assert_eq!(
        b.created(id).await.unwrap().operation.state,
        OperationState::Succeeded,
    );

    let batch = a
        .create_sandbox_batch(
            &profile,
            &CreateSandboxBatch {
                template: input,
                replicas: 2,
            },
            "shared-batch",
        )
        .await
        .unwrap();
    assert_eq!(batch.members.len(), 2);
    assert!(
        b.list_sandboxes(None, 10)
            .await
            .unwrap()
            .items
            .iter()
            .any(|root| root.id == id)
    );

    let stop = b
        .set_desired(id, DesiredState::Terminated, "shared-stop")
        .await
        .unwrap();
    let mut collected = a.sandbox(id).await.unwrap();
    collected.sandbox.state = SandboxState::Stopping;
    a.observe(collected.clone()).await.unwrap();
    collected.sandbox.state = SandboxState::Terminated;
    collected.sandbox.cleanup = CleanupState::Complete;
    collected.handle = None;
    b.observe(collected).await.unwrap();
    a.finish_operations(id, "terminate", OperationState::Succeeded, None)
        .await
        .unwrap();
    assert_eq!(
        b.operation(stop.id).await.unwrap().state,
        OperationState::Succeeded
    );
    assert!(
        b.work()
            .await
            .unwrap()
            .iter()
            .all(|root| root.sandbox.id != id)
    );
    assert!(!b.audit_page(0, 100).await.unwrap().items.is_empty());
}

#[tokio::test]
async fn sqlite_shared_contract_on_an_encoded_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state % # 元数据.db");
    let (a, b) = tokio::join!(Store::open(&path), Store::open(&path));
    let (a, b) = (a.unwrap(), b.unwrap());
    shared_contract(&a, &b).await;
    assert_eq!(a.image_job_database_path().await.unwrap(), path);
    a.close().await;
    b.close().await;
    let root = dir.path().to_owned();
    dir.close().unwrap();
    assert!(!root.exists());
}

#[tokio::test]
#[ignore = "requires a third fresh PostgreSQL database for the shared store"]
async fn postgres_shared_contract() {
    let url =
        std::env::var("GOLDENHOOP_TEST_CONTROL_POSTGRES_SHARED_URL").expect("shared database URL");
    let native = PostgresControl::open(&url).await.unwrap();
    let prior = native
        .create_root(&profile(), &intent(), "native")
        .await
        .unwrap();
    let id = prior.sandbox.id;
    let boot = native.claim_root_boot(id).await.unwrap().unwrap();
    assert_eq!(
        Store::open_postgres(&url).await.err().unwrap().code,
        ErrorCode::Conflict,
    );
    native.request_root_stop(id, "native-stop").await.unwrap();
    native
        .complete_root_stop(
            id,
            Some(&RootCollection {
                boot,
                handle: RuntimeHandle {
                    sandbox_id: id,
                    profile: profile().id,
                    backend_ref: "original-native-fixture".into(),
                },
            }),
        )
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        Store::open_postgres_worker(&url),
        Store::open_postgres(&url)
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.installation_id(), native.installation_id());
    a.check_worker_ownership().await.unwrap();
    assert_eq!(
        Store::open_postgres_worker(&url).await.err().unwrap().code,
        ErrorCode::Conflict,
    );
    assert_eq!(
        b.check_worker_ownership().await.unwrap_err().code,
        ErrorCode::Conflict,
    );
    assert_eq!(
        a.sandbox(id).await.unwrap().sandbox.cleanup,
        CleanupState::Complete
    );
    assert_eq!(
        native
            .create_root(&profile(), &intent(), "obsolete-writer")
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict,
    );
    assert_eq!(
        PostgresControl::open(&url).await.err().unwrap().code,
        ErrorCode::Conflict
    );
    assert_eq!(
        a.image_job_database_path().await.unwrap_err().code,
        ErrorCode::UnsupportedCapability
    );
    shared_contract(&a, &b).await;
    let inspection = sqlx::PgPool::connect(&url).await.unwrap();
    let wake = std::sync::Arc::new(tokio::sync::Notify::new());
    let receive = wake.clone();
    let listening = a.clone();
    let listener = tokio::spawn(async move { listening.watch_work(&receive).await });
    let wait = || tokio::time::timeout(std::time::Duration::from_secs(4), wake.notified());
    wait().await.expect("worker did not subscribe");
    assert!(b.signal_worker().await.unwrap());
    wait()
        .await
        .expect("committed work did not wake the worker");
    listener.abort();
    assert!(listener.await.unwrap_err().is_cancelled());
    let peer = Store::open_postgres(&url).await.unwrap();
    let owner = b
        .assign_fleet_worker("fleet-replay", "fingerprint", id)
        .await
        .unwrap();
    assert_eq!(
        owner,
        peer.assign_fleet_worker("fleet-replay", "fingerprint", Uuid::new_v4())
            .await
            .unwrap()
    );
    peer.bind_fleet_resources(owner, &[(FleetResource::Sandbox, id)])
        .await
        .unwrap();
    assert_eq!(
        b.fleet_sandboxes(None, 10).await.unwrap(),
        vec![(id, owner)]
    );
    peer.close().await;
    let owners: Vec<i32> = sqlx::query_scalar(
        "SELECT pid FROM pg_catalog.pg_locks WHERE locktype='advisory'
         AND classid=CAST($1 AS oid) AND objid=1 AND objsubid=2 AND granted
         AND database=(SELECT oid FROM pg_catalog.pg_database WHERE datname=current_database())",
    )
    .bind(0x4748_574b_i32)
    .fetch_all(&inspection)
    .await
    .unwrap();
    let [original] = owners.as_slice() else {
        panic!("expected one scoped worker session: {owners:?}");
    };
    independent_event_writes(&a, &inspection).await;
    check_busy_worker(&a, &inspection, *original).await;
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT pg_catalog.pg_terminate_backend($1,5000)")
            .bind(*original)
            .fetch_one(&inspection)
            .await
            .unwrap()
    );
    let replacement = Store::open_postgres_worker(&url).await.unwrap();
    replacement.check_worker_ownership().await.unwrap();
    assert_eq!(replacement.installation_id(), a.installation_id());
    replacement.pending_lifecycle_operations(id).await.unwrap();
    assert_eq!(
        a.pending_lifecycle_operations(id).await.unwrap_err().code,
        ErrorCode::Conflict,
    );
    assert_eq!(
        a.confirm_output_ack(id, pending_ack())
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict,
    );
    assert_eq!(
        a.check_worker_ownership().await.unwrap_err().code,
        ErrorCode::Conflict,
    );
    assert!(
        a.create_sandbox(&profile(), &intent(), "old-session")
            .await
            .is_err()
    );
    assert!(
        b.idempotent_resource(
            "sandboxes:create",
            "old-session",
            &request_fingerprint(&intent()).unwrap(),
        )
        .await
        .unwrap()
        .is_none()
    );
    replacement.check_worker_ownership().await.unwrap();
    replacement.close().await;
    a.close().await;
    b.close().await;
}

#[tokio::test]
#[ignore = "run after postgres_shared_contract and a PostgreSQL process restart"]
async fn postgres_shared_recovery() {
    let url =
        std::env::var("GOLDENHOOP_TEST_CONTROL_POSTGRES_SHARED_URL").expect("shared database URL");
    let store = Store::open_postgres(&url).await.unwrap();
    let id = store
        .idempotent_resource(
            "sandboxes:create",
            KEY,
            &request_fingerprint(&intent()).unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    let original = store.created(id).await.unwrap();
    assert_eq!(original.sandbox.cleanup, CleanupState::Complete);
    assert_eq!(original.operation.state, OperationState::Succeeded);
    assert!(
        store
            .work()
            .await
            .unwrap()
            .iter()
            .all(|root| root.sandbox.id != id)
    );
    assert_eq!(
        PostgresControl::open(&url).await.err().unwrap().code,
        ErrorCode::Conflict
    );
    store.close().await;
}

#[tokio::test]
#[ignore = "requires a fresh disposable PostgreSQL database"]
async fn shared_control_plane() {
    use goldenhoop_store::{WorkClass, WorkerRole};
    let url = std::env::var("GOLDENHOOP_TEST_PLANE_URL").expect("private test database");
    let api = Store::open_postgres(&url).await.unwrap();
    let old = Store::open_postgres_worker(&url).await.unwrap();
    assert!(
        Store::open_postgres_worker_for(&url, WorkerRole::Kubernetes)
            .await
            .is_err()
    );
    old.close().await;
    let kube = Store::open_postgres_worker_for(&url, WorkerRole::Kubernetes)
        .await
        .unwrap();
    let node = Store::open_postgres_worker_for(&url, WorkerRole::DesktopNode)
        .await
        .unwrap();
    assert!(
        Store::open_postgres_worker_for(&url, WorkerRole::Kubernetes)
            .await
            .is_err()
    );
    assert!(
        Store::open_postgres_worker_for(&url, WorkerRole::DesktopNode)
            .await
            .is_err()
    );
    assert!(Store::open_postgres_worker(&url).await.is_err());
    let register = |id: &str| WorkerRegistration {
        id: Uuid::new_v4(),
        endpoint: "http://127.0.0.1:1234".into(),
        token: "test".into(),
        heartbeat: Utc::now(),
        profiles: vec![RuntimeProfile {
            id: id.into(),
            ..profile()
        }],
    };
    let a = register("kubernetes-gvisor");
    let b = register("local-firecracker");
    kube.register_worker(&a).await.unwrap();
    node.register_worker(&b).await.unwrap();
    assert!(node.register_worker(&a).await.is_err());
    assert!(kube.register_worker(&b).await.is_err());
    assert_eq!(api.runtime_profiles().await.unwrap().len(), 2);
    let mut q = api.installation_quota().await.unwrap();
    q.limits.max_sandboxes = 2;
    api.update_installation_quota(&UpdateInstallationQuota {
        installation_id: q.installation_id,
        expected_revision: q.revision,
        limits: q.limits,
    })
    .await
    .unwrap();
    let create =
        |r: &WorkerRegistration| CreateSandbox::new(&r.profiles[0].id, "fixture@sha256:shared");
    let (x, y) = (create(&a), create(&b));
    let first = api
        .create_sandbox(&a.profiles[0], &x, "first")
        .await
        .unwrap()
        .sandbox
        .id;
    let peer = Store::open_postgres(&url).await.unwrap();
    let (one, two) = tokio::join!(
        api.create_sandbox(&a.profiles[0], &x, "contender-a"),
        peer.create_sandbox(&b.profiles[0], &y, "contender-b")
    );
    let (failed, second) = match (one, two) {
        (Err(err), Ok(created)) => (err, created.sandbox.id),
        (Ok(_), Err(err)) => {
            q.limits.max_sandboxes = 3;
            let revision = api.installation_quota().await.unwrap().revision;
            api.update_installation_quota(&UpdateInstallationQuota {
                installation_id: q.installation_id,
                expected_revision: revision,
                limits: q.limits,
            })
            .await
            .unwrap();
            (
                err,
                api.create_sandbox(&b.profiles[0], &y, "second")
                    .await
                    .unwrap()
                    .sandbox
                    .id,
            )
        }
        _ => panic!("one contender must win the last slot"),
    };
    assert_eq!(failed.code, ErrorCode::QuotaExceeded);
    assert_eq!(
        api.installation_quota().await.unwrap().available.sandboxes,
        0
    );
    assert_eq!(api.worker_for_sandbox(first).await.unwrap().id, a.id);
    assert_eq!(api.worker_for_sandbox(second).await.unwrap().id, b.id);
    for class in [WorkClass::Lifecycle, WorkClass::Inspection] {
        let tasks = kube.work_page(class, None, 32).await.unwrap();
        assert!(tasks.contains(&first) && !tasks.contains(&second));
        assert_eq!(node.work_page(class, None, 1).await.unwrap(), vec![second]);
    }
    for class in [WorkClass::Command, WorkClass::Cleanup, WorkClass::Artifact] {
        assert!(node.work_page(class, None, 8).await.unwrap().is_empty());
    }
    let stale = WorkerRegistration {
        heartbeat: Utc::now() - chrono::Duration::seconds(15),
        ..b.clone()
    };
    node.register_worker(&stale).await.unwrap();
    assert!(api.worker_for_sandbox(second).await.is_err());
    assert_eq!(api.worker_for_sandbox(first).await.unwrap().id, a.id);
    node.close().await;
    let successor = Store::open_postgres_worker_for(&url, WorkerRole::DesktopNode)
        .await
        .unwrap();
    let new = register("local-firecracker");
    successor.register_worker(&new).await.unwrap();
    assert_eq!(api.worker_for_sandbox(second).await.unwrap().id, new.id);
    kube.check_worker_ownership().await.unwrap();
    successor.close().await;
    kube.close().await;
    assert!(Store::open_postgres_worker(&url).await.is_err());
    peer.close().await;
    api.close().await;
}
