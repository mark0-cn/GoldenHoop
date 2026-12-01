use chrono::Utc;
use goldenhoop_core::request_fingerprint;
use goldenhoop_protocol::*;
use goldenhoop_runtime::RuntimeHandle;
use goldenhoop_store::{
    Store, WorkerRegistration,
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
        capabilities: [Capability::NetworkIsolation].into(),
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
    assert!(a.check_worker_ownership().await.is_err());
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
