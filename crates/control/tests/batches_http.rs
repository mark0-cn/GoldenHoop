//! Control admission and durable batch membership. Native Pod behavior is
//! covered by the separate real kind Gateway contract.
use std::collections::BTreeSet;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
    response::Response,
};
use chrono::{TimeDelta, Utc};
use goldenhoop_control::api;
use goldenhoop_protocol::*;
use goldenhoop_store::{Store, WorkerRegistration};
use serde_json::{Value, json};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN: &str = "batch-http-bootstrap-token-0123456789abcdef";
const ROUTE: &str = "/v1/sandbox-batches";

async fn call(
    app: &Router,
    token: &str,
    method: &str,
    path: &str,
    key: &str,
    payload: Option<Value>,
) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .header("idempotency-key", key)
                .body(payload.map_or_else(Body::empty, |v| Body::from(v.to_string())))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn decode<T: serde::de::DeserializeOwned>(response: Response, expected: StatusCode) -> T {
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(status, expected, "{}", String::from_utf8_lossy(&bytes));
    serde_json::from_slice(&bytes).unwrap()
}

fn payload(replicas: u32) -> Value {
    json!({
        "replicas":replicas,
        "template":{"profile":"fixture","image":"fixture","ttl_seconds":600}
    })
}

fn member_ids(batch: &SandboxBatch) -> Vec<(Uuid, Uuid)> {
    batch
        .members
        .iter()
        .map(|m| (m.sandbox.id, m.create_operation.id))
        .collect()
}

fn stop_ids(batch: &SandboxBatch) -> Vec<Uuid> {
    batch
        .members
        .iter()
        .map(|m| m.termination_operation.as_ref().unwrap().id)
        .collect()
}

#[tokio::test]
async fn schema_upgrades_a_v29_database_and_reopens_with_batches_and_pools() {
    let dir = tempfile::tempdir().unwrap();
    let file = tempfile::NamedTempFile::new_in(dir.path())
        .unwrap()
        .into_temp_path();
    let options = SqliteConnectOptions::new().filename(&file);
    let legacy = SqlitePool::connect_with(options).await.unwrap();
    sqlx::raw_sql(include_str!("../../store/src/schema.sql"))
        .execute(&legacy)
        .await
        .unwrap();
    let owner = Uuid::new_v4();
    sqlx::query("INSERT INTO meta(key,value) VALUES('installation_id',?),('schema_version','1')")
        .bind(owner.to_string())
        .execute(&legacy)
        .await
        .unwrap();
    // Build the prior schema only from its forward migrations. Do not drop
    // tables from a current database, which can leave newer metadata behind.
    for sql in [
        include_str!("../../store/src/schema-v2.sql"),
        include_str!("../../store/src/schema-v3.sql"),
        include_str!("../../store/src/schema-v4.sql"),
        include_str!("../../store/src/schema-v5.sql"),
        include_str!("../../store/src/schema-v6.sql"),
        include_str!("../../store/src/schema-v7.sql"),
        include_str!("../../store/src/schema-v8.sql"),
        include_str!("../../store/src/schema-v9.sql"),
        include_str!("../../store/src/schema-v10.sql"),
        include_str!("../../store/src/schema-v11.sql"),
        include_str!("../../store/src/schema-v12.sql"),
        include_str!("../../store/src/schema-v13.sql"),
        include_str!("../../store/src/schema-v14.sql"),
        include_str!("../../store/src/schema-v15.sql"),
        include_str!("../../store/src/schema-v16.sql"),
        include_str!("../../store/src/schema-v17.sql"),
        include_str!("../../store/src/schema-v18.sql"),
        include_str!("../../store/src/schema-v19.sql"),
        include_str!("../../store/src/schema-v20.sql"),
        include_str!("../../store/src/schema-v21.sql"),
        include_str!("../../store/src/schema-v22.sql"),
        include_str!("../../store/src/schema-v23.sql"),
        include_str!("../../store/src/schema-v24.sql"),
        include_str!("../../store/src/schema-v25.sql"),
        include_str!("../../store/src/schema-v26.sql"),
        include_str!("../../store/src/schema-v27.sql"),
        include_str!("../../store/src/schema-v28.sql"),
        include_str!("../../store/src/schema-v29.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&legacy).await.unwrap();
    }
    let old_version: String =
        sqlx::query_scalar("SELECT value FROM meta WHERE key='schema_version'")
            .fetch_one(&legacy)
            .await
            .unwrap();
    assert_eq!(old_version, "29");
    legacy.close().await;
    for _ in 0..2 {
        let store = Store::open(&file).await.unwrap();
        assert_eq!(store.installation_id(), owner);
        assert!(
            store
                .sandbox_batches(None, 20)
                .await
                .unwrap()
                .items
                .is_empty()
        );
        assert!(
            store
                .sandbox_pools(None, 20)
                .await
                .unwrap()
                .items
                .is_empty()
        );
        store.close().await;
    }
    file.close().unwrap();
    dir.close().unwrap();
}

async fn issue(store: &Store, resources: KeyResources, permissions: &[KeyPermission]) -> String {
    store
        .issue_api_key(
            &CreateApiKey {
                resources,
                permissions: permissions.iter().copied().collect(),
                expires_at: Utc::now() + TimeDelta::hours(1),
            },
            Uuid::new_v4(),
        )
        .await
        .unwrap()
        .token
}

#[tokio::test]
async fn batch_admission_rolls_back_and_preserves_identity_and_member_cleanup_operations() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("control.sqlite");
    let store = Store::open(&path).await.unwrap();
    let other = Store::open(&path).await.unwrap();
    let app = api::router(store.clone(), ADMIN).unwrap();
    let concurrent = api::router(other.clone(), ADMIN).unwrap();
    let worker = WorkerRegistration {
        id: Uuid::new_v4(),
        endpoint: "http://127.0.0.1:1".into(),
        token: "batch-http-worker-token-0123456789".into(),
        heartbeat: Utc::now(),
        profiles: vec![RuntimeProfile {
            id: "fixture".into(),
            placement: Placement::Kubernetes,
            isolation: Isolation::Gvisor,
            availability: Availability::Available,
            capabilities: [Capability::Commands, Capability::NetworkIsolation].into(),
            code_languages: Default::default(),
            max_resources: ResourceLimits {
                cpu_millis: 16_000,
                memory_bytes: 32_u64 << 30,
                pids: 4096,
            },
            max_ttl_seconds: 86400,
            reason: None,
        }],
    };
    store.register_worker(&worker).await.unwrap();

    let (left, right) = tokio::join!(
        call(&app, ADMIN, "POST", ROUTE, "group-first", Some(payload(3))),
        call(
            &concurrent,
            ADMIN,
            "POST",
            ROUTE,
            "group-first",
            Some(payload(3))
        )
    );
    let batch: SandboxBatch = decode(left, StatusCode::ACCEPTED).await;
    let retry: SandboxBatch = decode(right, StatusCode::ACCEPTED).await;
    assert_eq!(batch.id, retry.id);
    assert_eq!(member_ids(&batch), member_ids(&retry));
    assert_eq!(batch.members.len(), 3);
    assert_eq!(store.work().await.unwrap().len(), 3);
    assert!(batch.members.iter().all(|member| {
        member.sandbox.expires_at == batch.expires_at
            && member.create_operation.state == OperationState::Pending
    }));
    assert_eq!(
        call(&app, ADMIN, "POST", ROUTE, "group-first", Some(payload(2)))
            .await
            .status(),
        StatusCode::CONFLICT
    );

    // Force a failure after the first complete member was inserted. Neither
    // the first member nor the idempotency reservation may escape rollback.
    let sql = SqlitePool::connect_with(SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER fixture_second_member_failure
                 BEFORE INSERT ON sandbox_batch_members WHEN NEW.ordinal=1
                 BEGIN SELECT RAISE(ABORT,'fixture member insert failed'); END",
    )
    .execute(&sql)
    .await
    .unwrap();
    assert!(
        call(
            &app,
            ADMIN,
            "POST",
            ROUTE,
            "late-rollback",
            Some(payload(2))
        )
        .await
        .status()
        .is_server_error()
    );
    assert_eq!(store.work().await.unwrap().len(), 3);
    assert_eq!(
        store.sandbox_batches(None, 20).await.unwrap().items.len(),
        1
    );
    sqlx::query("DROP TRIGGER fixture_second_member_failure")
        .execute(&sql)
        .await
        .unwrap();
    sql.close().await;
    let admitted: SandboxBatch = decode(
        call(
            &app,
            ADMIN,
            "POST",
            ROUTE,
            "late-rollback",
            Some(payload(2)),
        )
        .await,
        StatusCode::ACCEPTED,
    )
    .await;
    assert_eq!(admitted.members.len(), 2);
    assert_eq!(
        call(&app, ADMIN, "POST", ROUTE, "quota-over", Some(payload(12)))
            .await
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(store.work().await.unwrap().len(), 5);

    let path = format!("{ROUTE}/{}", batch.id);
    let first = batch.members[0].sandbox.id;
    let scoped = issue(
        &store,
        KeyResources::Sandboxes(BTreeSet::from([first])),
        &[KeyPermission::Read, KeyPermission::Write],
    )
    .await;
    for (method, route) in [
        ("GET", ROUTE),
        ("GET", path.as_str()),
        ("POST", ROUTE),
        ("DELETE", path.as_str()),
    ] {
        assert_eq!(
            call(&app, &scoped, method, route, "scoped-denied", None)
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        call(
            &app,
            &scoped,
            "GET",
            &format!("/v1/sandboxes/{first}"),
            "read-one",
            None
        )
        .await
        .status(),
        StatusCode::OK
    );
    let reader = issue(&store, KeyResources::All, &[KeyPermission::Read]).await;
    assert_eq!(
        call(&app, &reader, "GET", &path, "global-read", None)
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        call(&app, &reader, "DELETE", &path, "global-read", None)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let writer = issue(&store, KeyResources::All, &[KeyPermission::Write]).await;
    let mut network = payload(2);
    network["template"]["network"] = json!({"default_action":"deny","rules":[
        {"destination":"example.invalid","ports":[443],"action":"allow"}
    ]});
    assert_eq!(
        call(&app, &writer, "POST", ROUTE, "no-network", Some(network))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );

    let member_stop = store
        .set_desired(first, DesiredState::Terminated, "individual-stop")
        .await
        .unwrap();
    let stop: SandboxBatch = decode(
        call(&app, ADMIN, "DELETE", &path, "group-stop", None).await,
        StatusCode::ACCEPTED,
    )
    .await;
    assert_eq!(stop_ids(&stop)[0], member_stop.id);
    assert!(stop.members.iter().all(|member| {
        member.sandbox.desired_state == DesiredState::Terminated
            && member.sandbox.cleanup == CleanupState::Pending
            && member.termination_operation.as_ref().unwrap().state == OperationState::Pending
    }));
    store
        .register_worker(&WorkerRegistration {
            heartbeat: Utc::now() - TimeDelta::minutes(1),
            ..worker
        })
        .await
        .unwrap();
    let retry: SandboxBatch = decode(
        call(&app, ADMIN, "POST", ROUTE, "group-first", Some(payload(3))).await,
        StatusCode::ACCEPTED,
    )
    .await;
    assert_eq!(member_ids(&retry), member_ids(&batch));
    assert_eq!(stop_ids(&retry), stop_ids(&stop));

    drop((app, concurrent));
    store.close().await;
    other.close().await;
    let store = Store::open(&dir.path().join("control.sqlite"))
        .await
        .unwrap();
    let reopened = store.terminate_sandbox_batch(batch.id).await.unwrap();
    assert_eq!(stop_ids(&reopened), stop_ids(&stop));
    assert_eq!(
        reopened.termination_requested_at,
        stop.termination_requested_at
    );
    let first_page = store.sandbox_batches(None, 1).await.unwrap();
    let second_page = store
        .sandbox_batches(first_page.next_cursor, 1)
        .await
        .unwrap();
    assert_eq!(first_page.items.len(), 1);
    assert_eq!(second_page.items.len(), 1);
    assert!(first_page.items[0].id < second_page.items[0].id);
    assert!(second_page.next_cursor.is_none());
    store.close().await;
    dir.close().unwrap();
}
