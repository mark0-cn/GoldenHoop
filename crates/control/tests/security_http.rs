//! Public HTTP/transport authorization over synthetic domain state. Native
//! workload and credential datapath acceptance is a separate stage gate.
use std::{collections::BTreeSet, time::Duration};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use chrono::Utc;
use goldenhoop_control::api;
use goldenhoop_protocol::*;
use goldenhoop_store::{Store, WorkerRegistration};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN: &str = "security-http-bootstrap-token-0123456789abcdef";

#[tokio::test]
async fn accepted_delete_wakes_the_registered_worker_after_commit() {
    let store = Store::memory().await.unwrap();
    let id = source(&store, "wakeup").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let token = "worker-wakeup-private-token-023456789abcdef";
    store
        .register_worker(&WorkerRegistration {
            id: Uuid::new_v4(),
            endpoint: format!("http://{}/", listener.local_addr().unwrap()),
            token: token.into(),
            heartbeat: Utc::now(),
            profiles: vec![],
        })
        .await
        .unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let worker = store.clone();
    let private = Router::new().route(
        "/internal/wake",
        axum::routing::post(move |headers: axum::http::HeaderMap| {
            let worker = worker.clone();
            let tx = tx.clone();
            async move {
                assert_eq!(headers["authorization"], format!("Bearer {token}"));
                let desired = worker.sandbox(id).await.unwrap().sandbox.desired_state;
                tx.send(desired).await.unwrap();
                axum::Json(())
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, private).await.unwrap() });
    let app = api::router(store.clone(), ADMIN).unwrap();
    let url = format!("/v1/sandboxes/{id}");
    assert_eq!(
        call(&app, ADMIN, "DELETE", &url, None).await.status(),
        StatusCode::ACCEPTED
    );
    let received = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await;
    server.abort();
    let _ = server.await;
    assert_eq!(received.unwrap(), Some(DesiredState::Terminated));
    store.close().await;
}

async fn call(
    app: &Router,
    token: &str,
    method: &str,
    path: &str,
    value: Option<Value>,
) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .header("idempotency-key", "security-http-request")
                .body(value.map_or_else(Body::empty, |v| Body::from(v.to_string())))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn source(store: &Store, key: &str) -> Uuid {
    let profile:RuntimeProfile=serde_json::from_value(json!({"id":"fixture","placement":"local","isolation":"gvisor","availability":"available","capabilities":["commands","files","shell_sessions","network_isolation"],"max_resources":{"cpu_millis":16000,"memory_bytes":17179869184_u64,"pids":4096},"max_ttl_seconds":86400})).unwrap();
    let created = store
        .create_sandbox(&profile, &CreateSandbox::new("fixture", "fixture"), key)
        .await
        .unwrap();
    let id = created.sandbox.id;
    let mut stored = store.sandbox(id).await.unwrap();
    stored.sandbox.state = SandboxState::Starting;
    store.observe(stored.clone()).await.unwrap();
    stored.sandbox.state = SandboxState::Running;
    store.observe(stored).await.unwrap();
    id
}

async fn issue(
    store: &Store,
    resources: KeyResources,
    permissions: impl IntoIterator<Item = KeyPermission>,
) -> ApiKeyIssued {
    store
        .issue_api_key(
            &CreateApiKey {
                resources,
                permissions: permissions.into_iter().collect(),
                expires_at: Utc::now() + chrono::Duration::hours(1),
            },
            Uuid::new_v4(),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn quota_changes_require_bootstrap_and_an_observed_revision() {
    let store = Store::memory().await.unwrap();
    let app = api::router(store.clone(), ADMIN).unwrap();
    let status = store.installation_quota().await.unwrap();
    let global = issue(
        &store,
        KeyResources::All,
        [KeyPermission::Read, KeyPermission::Write],
    )
    .await;
    let scoped = issue(
        &store,
        KeyResources::Sandboxes([source(&store, "quota-reader").await].into()),
        [KeyPermission::Read],
    )
    .await;
    let path = "/v1/quota";
    assert_eq!(
        call(&app, &scoped.token, "GET", path, None).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, &global.token, "GET", path, None).await.status(),
        StatusCode::OK
    );
    let body = json!({"installation_id":status.installation_id,"expected_revision":0,
        "limits":{"max_sandboxes":500,"cpu_cores":256,"memory_gib":1024,"max_pids":131072}});
    assert_eq!(
        call(&app, &global.token, "PUT", path, Some(body.clone()))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, ADMIN, "PUT", path, Some(body)).await.status(),
        StatusCode::OK
    );
    let now = store.installation_quota().await.unwrap();
    assert_eq!(now.revision, 1);
    assert_eq!(now.available.sandboxes, 499);
    assert_eq!(now.available.cpu_millis + now.used.cpu_millis, 256000);
    store.close().await;
}

#[tokio::test]
async fn liveness_readiness_and_metrics_keep_their_access_and_observation_boundaries() {
    let store = Store::memory().await.unwrap();
    let app = api::router(store.clone(), ADMIN).unwrap();
    let response = app
        .clone()
        .oneshot(Request::get("/livez").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(to_bytes(response.into_body(), 0).await.unwrap().is_empty());
    for (path, status) in [
        ("/readyz", StatusCode::SERVICE_UNAVAILABLE),
        ("/metrics", StatusCode::OK),
    ] {
        assert_eq!(
            call(&app, "", "GET", path, None).await.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(call(&app, ADMIN, "GET", path, None).await.status(), status);
    }

    let stale = source(&store, "stale").await;
    let missing = source(&store, "missing").await;
    for (id, observed_at, cleanup) in [
        (
            stale,
            Some(Utc::now() - chrono::Duration::minutes(6)),
            CleanupState::Unknown,
        ),
        (missing, None, CleanupState::Pending),
    ] {
        store
            .set_desired(id, DesiredState::Terminated, "terminate")
            .await
            .unwrap();
        let mut record = store.sandbox(id).await.unwrap();
        record.sandbox.observed_at = observed_at;
        record.sandbox.cleanup = cleanup;
        store.observe(record).await.unwrap();
    }
    let scoped = issue(
        &store,
        KeyResources::Sandboxes(BTreeSet::from([stale])),
        [KeyPermission::Read],
    )
    .await;
    let operator = issue(&store, KeyResources::All, [KeyPermission::Read]).await;
    let mut worker = WorkerRegistration {
        id: Uuid::new_v4(),
        endpoint: "http://127.0.0.1:1234".into(),
        token: "private-worker-token".into(),
        heartbeat: Utc::now(),
        profiles: Vec::new(),
    };
    store.register_worker(&worker).await.unwrap();
    assert_eq!(
        call(&app, &scoped.token, "GET", "/readyz", None)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&app, &scoped.token, "GET", "/metrics", None)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );

    let create = call(
        &app,
        ADMIN,
        "POST",
        "/v1/sandboxes",
        Some(json!({
            "profile": "unknown", "image": "debian:bookworm-slim"
        })),
    )
    .await;
    assert!(create.status().is_client_error());

    let response = call(&app, &operator.token, "GET", "/metrics", None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
    let metrics = std::str::from_utf8(&bytes).unwrap();
    for sample in [
        "goldenhoop_worker_ready 1",
        "goldenhoop_cleanup_unknown 1",
        "goldenhoop_termination_cleanup_pending 2",
        "goldenhoop_termination_observation_stale 1",
        "goldenhoop_termination_observation_missing 1",
        "goldenhoop_create_request_duration_seconds_count 1",
        "goldenhoop_executions_pending 0",
        "goldenhoop_execution_stream_connections 0",
        "goldenhoop_execution_stream_executions 0",
        "goldenhoop_execution_stream_refreshes_total 0",
        "goldenhoop_execution_stream_cache_hits_total 0",
        "goldenhoop_file_transfers_active 0",
    ] {
        assert!(
            metrics.lines().any(|line| line == sample),
            "{sample} missing from {metrics}"
        );
    }
    for private in [&worker.token, &worker.endpoint, &stale.to_string()] {
        assert!(!metrics.contains(private));
    }

    worker.heartbeat = Utc::now() - chrono::Duration::seconds(15);
    store.register_worker(&worker).await.unwrap();
    assert_eq!(
        call(&app, ADMIN, "GET", "/readyz", None).await.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    let stale_metrics = call(&app, ADMIN, "GET", "/metrics", None).await;
    let bytes = to_bytes(stale_metrics.into_body(), 64 * 1024)
        .await
        .unwrap();
    assert!(
        std::str::from_utf8(&bytes)
            .unwrap()
            .contains("\ngoldenhoop_worker_ready 0\n")
    );
}

#[tokio::test]
async fn grants_cover_resource_ownership_collections_mutations_and_key_management() {
    let store = Store::memory().await.unwrap();
    let left = source(&store, "left").await;
    let right = source(&store, "right").await;
    let command = store
        .create_execution(left, &CommandSpec::new(["true"]), "command")
        .await
        .unwrap();
    let other = store
        .create_execution(right, &CommandSpec::new(["true"]), "command")
        .await
        .unwrap();
    let issued = issue(
        &store,
        KeyResources::Sandboxes(BTreeSet::from([left])),
        [KeyPermission::Read],
    )
    .await;
    let app = api::router(store.clone(), ADMIN).unwrap();
    for (method, path, status) in [
        ("GET", format!("/v1/sandboxes/{left}"), StatusCode::OK),
        (
            "GET",
            format!("/v1/sandboxes/{right}"),
            StatusCode::FORBIDDEN,
        ),
        (
            "GET",
            format!("/v1/executions/{}", command.id),
            StatusCode::OK,
        ),
        (
            "GET",
            format!("/v1/executions/{}", other.id),
            StatusCode::FORBIDDEN,
        ),
        (
            "GET",
            format!("/v1/sandboxes/{left}/isolated-sessions"),
            StatusCode::FORBIDDEN,
        ),
        ("GET", "/v1/sandboxes".into(), StatusCode::FORBIDDEN),
        ("GET", "/v1/sandbox-overview".into(), StatusCode::FORBIDDEN),
        (
            "GET",
            format!("/v1/sandboxes/{left}/timeline"),
            StatusCode::OK,
        ),
        (
            "GET",
            format!("/v1/sandboxes/{right}/timeline"),
            StatusCode::FORBIDDEN,
        ),
        (
            "GET",
            format!("/v1/sessions?sandbox_id={left}"),
            StatusCode::OK,
        ),
        (
            "GET",
            format!("/v1/sessions?sandbox_id={right}"),
            StatusCode::FORBIDDEN,
        ),
        (
            "GET",
            format!("/v1/sessions?sandbox_id={left}&sandbox_id={right}"),
            StatusCode::FORBIDDEN,
        ),
        (
            "POST",
            format!("/v1/sandboxes/{left}/commands"),
            StatusCode::FORBIDDEN,
        ),
        (
            "DELETE",
            format!("/v1/sandboxes/{left}"),
            StatusCode::FORBIDDEN,
        ),
        (
            "PUT",
            format!("/v1/sandboxes/{left}/network-policy"),
            StatusCode::FORBIDDEN,
        ),
        ("POST", "/v1/api-keys".into(), StatusCode::FORBIDDEN),
        ("GET", "/v1/audit".into(), StatusCode::FORBIDDEN),
        (
            "GET",
            format!("/v1/api-keys/{}", issued.key.id),
            StatusCode::FORBIDDEN,
        ),
    ] {
        assert_eq!(
            call(&app, &issued.token, method, &path, None)
                .await
                .status(),
            status,
            "{method} {path}"
        );
    }
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .header("authorization", format!("Bearer {ADMIN}"))
                .header("authorization", format!("Bearer {}", issued.token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let events = store.audit_page(0, 1000).await.unwrap();
    let serialized = serde_json::to_string(&events).unwrap();
    assert!(!serialized.contains(&issued.token));
    assert!(!serialized.contains(ADMIN));
    assert!(
        events
            .items
            .iter()
            .any(|r| r.event.key_id == Some(issued.key.id)
                && r.event.phase == AuditPhase::AuthorizationDenied)
    );
    store.close().await;
}

#[tokio::test]
async fn api_mints_once_returns_only_metadata_on_read_and_revoke_denies_future_requests() {
    let store = Store::memory().await.unwrap();
    let app = api::router(store.clone(), ADMIN).unwrap();
    let response=call(&app,ADMIN,"POST","/v1/api-keys",Some(json!({"permissions":["read"],"resources":"all","expires_at":Utc::now()+chrono::Duration::minutes(10)}))).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let issued: ApiKeyIssued =
        serde_json::from_slice(&to_bytes(response.into_body(), 16384).await.unwrap()).unwrap();
    assert_eq!(
        call(&app, &issued.token, "GET", "/healthz", None)
            .await
            .status(),
        StatusCode::OK
    );
    let path = format!("/v1/api-keys/{}", issued.key.id);
    let response = call(&app, ADMIN, "GET", &path, None).await;
    let metadata = to_bytes(response.into_body(), 16384).await.unwrap();
    assert!(!String::from_utf8_lossy(&metadata).contains(&issued.token));
    assert_eq!(
        call(&app, ADMIN, "DELETE", &path, None).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        call(&app, &issued.token, "GET", "/healthz", None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&app, ADMIN, "DELETE", &path, None).await.status(),
        StatusCode::OK
    );
    store.close().await;
}

#[tokio::test]
async fn revocation_collects_an_already_polled_idle_sse_body_without_cancelling_execution() {
    let store = Store::memory().await.unwrap();
    let id = source(&store, "source").await;
    let command = store
        .create_execution(id, &CommandSpec::new(["sleep", "100"]), "run")
        .await
        .unwrap();
    let issued = issue(
        &store,
        KeyResources::Sandboxes(BTreeSet::from([id])),
        [KeyPermission::Read],
    )
    .await;
    let app = api::router(store.clone(), ADMIN).unwrap();
    let response = call(
        &app,
        &issued.token,
        "GET",
        &format!("/v1/executions/{}/events", command.id),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let reading = tokio::spawn(to_bytes(response.into_body(), 16384));
    // Remain open across repeated authorization checks before revocation.
    // An unfinished idle body read must not pin the sole store connection.
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert!(!reading.is_finished());
    let start = std::time::Instant::now();
    store
        .revoke_api_key(issued.key.id, Uuid::new_v4())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), reading)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(!store.execution(command.id).await.unwrap().cancel_requested);
    assert!(
        store
            .audit_page(0, 1000)
            .await
            .unwrap()
            .items
            .iter()
            .any(|r| r.event.phase == AuditPhase::StreamRevoked)
    );
    store.close().await;
}

#[tokio::test]
async fn revocation_closes_a_real_websocket_and_rejects_later_controls() {
    use futures_util::{FutureExt, StreamExt};
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let store = Store::memory().await.unwrap();
    let id = source(&store, "socket-source").await;
    let session = store
        .create_session(id, &SessionSpec::shell(), "shell")
        .await
        .unwrap();
    let issued = issue(
        &store,
        KeyResources::Sandboxes(BTreeSet::from([id])),
        [KeyPermission::Execute],
    )
    .await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = api::router(store.clone(), ADMIN).unwrap();
    let (shutdown, done) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = done.await;
            })
            .await
            .unwrap()
    });
    let result = std::panic::AssertUnwindSafe(async {
        let mut request = format!("ws://{address}/v1/sessions/{}/socket", session.execution.id)
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            "authorization",
            format!("Bearer {}", issued.token).parse().unwrap(),
        );
        let (mut socket, response) = tokio_tungstenite::connect_async(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        let initial = tokio::time::timeout(Duration::from_secs(2), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(initial.is_text());
        let started = std::time::Instant::now();
        store
            .revoke_api_key(issued.key.id, Uuid::new_v4())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(Ok(message)) = socket.next().await {
                if message.is_close() {
                    break;
                }
            }
        })
        .await
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(
            !store
                .execution(session.execution.id)
                .await
                .unwrap()
                .cancel_requested
        );
        drop(socket);
    })
    .catch_unwind()
    .await;
    let _ = shutdown.send(());
    tokio::time::timeout(Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
    store.close().await;
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[tokio::test]
async fn expiry_is_enforced_after_issuance_and_audit_exports_have_a_frozen_upper_bound() {
    let store = Store::memory().await.unwrap();
    let app = api::router(store.clone(), ADMIN).unwrap();
    let issued = store
        .issue_api_key(
            &CreateApiKey {
                permissions: [KeyPermission::Read].into(),
                resources: KeyResources::All,
                expires_at: Utc::now() + chrono::Duration::milliseconds(100),
            },
            Uuid::new_v4(),
        )
        .await
        .unwrap();
    assert_eq!(
        call(&app, &issued.token, "GET", "/healthz", None)
            .await
            .status(),
        StatusCode::OK
    );
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        call(&app, &issued.token, "GET", "/healthz", None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let response = call(&app, ADMIN, "GET", "/v1/audit?limit=1", None).await;
    let first: AuditPage =
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
    let through = first.through_sequence;
    let mut cursor = first.items.last().unwrap().sequence;
    loop {
        let path = format!("/v1/audit?after={cursor}&limit=1&through={through}");
        let response = call(&app, ADMIN, "GET", &path, None).await;
        let page: AuditPage =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(page.through_sequence, through);
        for item in &page.items {
            assert!(item.sequence > cursor && item.sequence <= through);
            cursor = item.sequence;
        }
        if page.next_after.is_none() {
            break;
        }
    }
    assert_eq!(cursor, through);
    assert!(store.audit_page(0, 1000).await.unwrap().through_sequence > through);
    store.close().await;
}

#[tokio::test]
async fn create_body_cannot_bypass_network_permission_on_roots_or_children() {
    let store = Store::memory().await.unwrap();
    let id = source(&store, "parent").await;
    let issued = issue(&store, KeyResources::All, [KeyPermission::Write]).await;
    let app = api::router(store.clone(), ADMIN).unwrap();
    let input = json!({"profile":"fixture","image":"fixture","network":{"default_action":"allow","rules":[]}});
    assert_eq!(
        call(&app, &issued.token, "POST", "/v1/sandboxes", Some(input))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let input = json!({"network":{"default_action":"allow","rules":[]}});
    assert_eq!(
        call(
            &app,
            &issued.token,
            "POST",
            &format!("/v1/sandboxes/{id}/isolated-sessions"),
            Some(input)
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    // A default-deny create still reaches the normal unavailable-worker check.
    let input = json!({"profile":"fixture","image":"fixture"});
    assert_eq!(
        call(&app, &issued.token, "POST", "/v1/sandboxes", Some(input))
            .await
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    store.close().await;
}

#[tokio::test]
async fn scheduled_jobs_have_separate_review_and_execution_authorities() {
    let store = Store::memory().await.unwrap();
    let sid = source(&store, "job-source").await;
    let other = source(&store, "job-other").await;
    let profile:RuntimeProfile=serde_json::from_value(json!({"id":"fixture","placement":"local","isolation":"gvisor","availability":"available","capabilities":["commands","files","shell_sessions","network_isolation"],"max_resources":{"cpu_millis":16000,"memory_bytes":17179869184_u64,"pids":4096},"max_ttl_seconds":86400})).unwrap();
    store
        .register_worker(&WorkerRegistration {
            id: Uuid::new_v4(),
            endpoint: "http://127.0.0.1:17".into(),
            token: "test-only-worker".into(),
            heartbeat: Utc::now(),
            profiles: vec![profile],
        })
        .await
        .unwrap();
    let agent = issue(
        &store,
        KeyResources::Sandboxes([sid].into()),
        [KeyPermission::Read, KeyPermission::Execute],
    )
    .await;
    let reader = issue(
        &store,
        KeyResources::Sandboxes([sid].into()),
        [KeyPermission::Read],
    )
    .await;
    let app = api::router(store.clone(), ADMIN).unwrap();
    let path = format!("/v1/sandboxes/{sid}/jobs");
    let body = json!({"title":"probe","project":"samples","agent":"test","approval":true,"runs":1,
        "command":{"argv":["echo","literal-test-output"]}});
    assert_eq!(
        call(&app, &reader.token, "POST", &path, Some(body.clone()))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, &agent.token, "GET", "/v1/jobs", None)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, &agent.token, "GET", "/v1/projects", None)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &app,
            &agent.token,
            "POST",
            &format!("/v1/sandboxes/{other}/jobs"),
            Some(body.clone())
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    let reply = call(&app, &agent.token, "POST", &path, Some(body)).await;
    assert_eq!(reply.status(), StatusCode::ACCEPTED);
    let job: Job =
        serde_json::from_slice(&to_bytes(reply.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(job.phase, JobPhase::AwaitingApproval);
    let route = format!("{path}/{}", job.id);
    assert_eq!(
        call(&app, &reader.token, "GET", &route, None)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, ADMIN, "GET", &route, None).await.status(),
        StatusCode::OK
    );
    let approve = json!({"action":"approve","expected_revision":job.revision});
    assert_eq!(
        call(&app, &agent.token, "POST", &route, Some(approve.clone()))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, ADMIN, "POST", &route, Some(approve))
            .await
            .status(),
        StatusCode::OK
    );
    let hold = format!("/v1/sandboxes/{sid}/handoff");
    let change = json!({"seconds":600,"expected_revision":0});
    assert_eq!(
        call(&app, &agent.token, "POST", &hold, Some(change.clone()))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, ADMIN, "POST", &hold, Some(change))
            .await
            .status(),
        StatusCode::OK
    );
    store.advance_jobs(false).await.unwrap();
    let page = store.jobs(Some(sid), None, 1).await.unwrap();
    assert!(page.items[0].attempts.is_empty());
}
