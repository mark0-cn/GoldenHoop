//! Control authorization and transaction tests with synthetic observations.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use chrono::{TimeDelta, Utc};
use goldenhoop_control::api;
use goldenhoop_protocol::*;
use goldenhoop_runtime::RuntimeHandle;
use goldenhoop_store::{Store, WorkerRegistration};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

const TOKEN: &str = "pool-http-bootstrap-token-0123456789abcdef";
const POOLS: &str = "/v1/sandbox-pools";

async fn request(
    app: &Router,
    token: &str,
    method: &str,
    path: &str,
    key: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let reply = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .header("idempotency-key", key)
                .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
                .unwrap(),
        )
        .await
        .unwrap();
    let (parts, body) = reply.into_parts();
    let bytes = to_bytes(body, 512 * 1024).await.unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        panic!(
            "non-JSON {} from {path}: {}",
            parts.status,
            String::from_utf8_lossy(&bytes)
        )
    });
    (parts.status, value)
}

fn worker() -> WorkerRegistration {
    WorkerRegistration {
        id: Uuid::new_v4(),
        token: "private-fixture".into(),
        endpoint: "http://127.0.0.1:17".into(),
        heartbeat: Utc::now(),
        profiles: vec![RuntimeProfile {
            id: "standby-fixture".into(),
            availability: Availability::Available,
            placement: Placement::Kubernetes,
            isolation: Isolation::Gvisor,
            capabilities: [
                Capability::Commands,
                Capability::Files,
                Capability::WarmPool,
                Capability::NetworkIsolation,
            ]
            .into(),
            max_resources: ResourceLimits::default(),
            max_ttl_seconds: 3600,
            reason: None,
            code_languages: Default::default(),
        }],
    }
}

#[tokio::test]
async fn pool_slot_is_private_and_a_replacement_worker_must_observe_it_before_claim() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("pool.sqlite");
    let store = Store::open(&db).await.unwrap();
    let mut w = worker();
    store.register_worker(&w).await.unwrap();
    let app = api::router(store.clone(), TOKEN).unwrap();
    let spec = json!({"idle_replicas":1,"min_remaining_seconds":30,
        "template":{"profile":"standby-fixture","image":"fixture","ttl_seconds":120}});
    let (status, definition) = request(
        &app,
        TOKEN,
        "POST",
        POOLS,
        "pool-create",
        Some(spec.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{definition}");
    let pool: SandboxPool = serde_json::from_value(definition).unwrap();
    let (status, same) = request(
        &app,
        TOKEN,
        "POST",
        POOLS,
        "pool-create",
        Some(spec.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{same}");
    assert_eq!(same["id"], pool.id.to_string());
    let mut changed = spec;
    changed["idle_replicas"] = json!(2);
    assert_eq!(
        request(&app, TOKEN, "POST", POOLS, "pool-create", Some(changed))
            .await
            .0,
        StatusCode::CONFLICT
    );

    let claims = format!("{POOLS}/{}/claims", pool.id);
    assert_eq!(
        request(&app, TOKEN, "POST", &claims, "claim-left", None)
            .await
            .0,
        StatusCode::TOO_MANY_REQUESTS
    );
    store
        .refill_sandbox_pool(pool.id, w.id, Ok(()))
        .await
        .unwrap();
    let mut work = store.work().await.unwrap();
    assert_eq!(work.len(), 1);
    let mut slot = work.pop().unwrap();
    let id = slot.sandbox.id;
    let op = slot.create_operation;
    let path = format!("/v1/sandboxes/{id}");
    assert_eq!(
        request(&app, TOKEN, "GET", &path, "", None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(&app, TOKEN, "DELETE", &path, "must-not-stop", None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(
            &app,
            TOKEN,
            "GET",
            &format!("/v1/operations/{op}"),
            "",
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let escaped = id
        .to_string()
        .bytes()
        .map(|value| format!("%{value:02X}"))
        .collect::<String>();
    assert!(
        request(
            &app,
            TOKEN,
            "GET",
            &format!("/v1/sandboxes/{escaped}"),
            "",
            None
        )
        .await
        .0
        .is_client_error()
    );
    let (_, list) = request(&app, TOKEN, "GET", "/v1/sandboxes", "", None).await;
    assert_eq!(list["items"], json!([]));
    let grant = CreateApiKey {
        permissions: [KeyPermission::Read, KeyPermission::Write].into(),
        resources: KeyResources::Sandboxes([id].into()),
        expires_at: Utc::now() + TimeDelta::hours(1),
    };
    assert_eq!(
        store
            .issue_api_key(&grant, Uuid::new_v4())
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::NotFound
    );

    slot.handle = Some(RuntimeHandle {
        sandbox_id: id,
        profile: slot.sandbox.profile.clone(),
        backend_ref: "synthetic pool runtime".into(),
    });
    slot.sandbox.state = SandboxState::Starting;
    store.observe(slot.clone()).await.unwrap();
    store
        .finish_operations(id, "create", OperationState::Running, None)
        .await
        .unwrap();
    slot.sandbox.state = SandboxState::Running;
    store.observe(slot.clone()).await.unwrap();
    store
        .finish_operations(id, "create", OperationState::Succeeded, None)
        .await
        .unwrap();
    store
        .mark_warm_sandbox_ready(id, w.id, Utc::now())
        .await
        .unwrap();
    assert_eq!(store.sandbox_pool(pool.id).await.unwrap().ready, 1);
    let previous_worker = w.id;
    w.id = Uuid::new_v4();
    store.register_worker(&w).await.unwrap();
    assert_eq!(store.sandbox_pool(pool.id).await.unwrap().ready, 0);
    assert_eq!(
        request(&app, TOKEN, "POST", &claims, "claim-left", None)
            .await
            .0,
        StatusCode::TOO_MANY_REQUESTS
    );
    store
        .mark_warm_sandbox_ready(id, w.id, Utc::now())
        .await
        .unwrap();

    // A delayed observation from the old worker cannot take the slot back.
    store
        .mark_warm_sandbox_ready(id, previous_worker, Utc::now())
        .await
        .unwrap();
    assert_eq!(store.sandbox_pool(pool.id).await.unwrap().ready, 1);
    assert!(store.pending_lifecycle_with_warm_slot(id).await.unwrap().1);

    let (left, right) = tokio::join!(
        request(&app, TOKEN, "POST", &claims, "claim-left", None),
        request(&app, TOKEN, "POST", &claims, "claim-right", None),
    );
    let (won, won_key) = match (left.0, right.0) {
        (StatusCode::OK, StatusCode::TOO_MANY_REQUESTS) => (left.1, "claim-left"),
        (StatusCode::TOO_MANY_REQUESTS, StatusCode::OK) => (right.1, "claim-right"),
        _ => panic!("only one claim may win: {left:?} {right:?}"),
    };
    let claim: SandboxPoolClaim = serde_json::from_value(won).unwrap();
    assert_eq!(claim.allocation.sandbox.id, id);
    assert_eq!(claim.allocation.sandbox.expires_at, slot.sandbox.expires_at);
    assert_eq!(claim.allocation.operation.id, op);
    assert!(!store.pending_lifecycle_with_warm_slot(id).await.unwrap().1);
    assert_eq!(
        request(&app, TOKEN, "GET", &path, "", None).await.0,
        StatusCode::OK
    );
    let scoped = store.issue_api_key(&grant, Uuid::new_v4()).await.unwrap();
    assert_eq!(
        request(&app, &scoped.token, "POST", &claims, "scoped-denied", None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        request(&app, &scoped.token, "GET", &path, "", None).await.0,
        StatusCode::OK
    );
    let (_, retired) = request(
        &app,
        TOKEN,
        "DELETE",
        &format!("{POOLS}/{}", pool.id),
        "retire",
        None,
    )
    .await;
    assert!(retired["retired_at"].is_string());
    assert_eq!(
        store.sandbox(id).await.unwrap().sandbox.desired_state,
        DesiredState::Running
    );
    w.heartbeat = Utc::now() - TimeDelta::minutes(1);
    store.register_worker(&w).await.unwrap();
    let reopened = Store::open(&db).await.unwrap();
    let api = api::router(reopened, TOKEN).unwrap();
    let (status, replay) = request(&api, TOKEN, "POST", &claims, won_key, None).await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    let replay: SandboxPoolClaim = serde_json::from_value(replay).unwrap();
    assert_eq!(replay.claimed_at, claim.claimed_at);
    assert_eq!(replay.allocation.sandbox.id, id);
    assert_eq!(replay.allocation.operation.id, op);
    assert_eq!(
        request(&api, TOKEN, "POST", &claims, "new-key", None)
            .await
            .0,
        StatusCode::CONFLICT
    );
}
