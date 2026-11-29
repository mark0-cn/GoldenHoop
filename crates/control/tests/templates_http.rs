//! Actual HTTP/SQLite contracts with synthetic source/pin observations; no KVM.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use chrono::Utc;
use futures_util::FutureExt;
use goldenhoop_control::api;
use goldenhoop_protocol::*;
use goldenhoop_runtime::{RootfsPinObservation, RootfsPinPhase, RuntimeHandle};
use goldenhoop_store::{Store, StoredTemplateVersion, TemplateDefinition, WorkerRegistration};
use serde_json::{Value, json};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::{future::Future, panic::AssertUnwindSafe};
use tower::ServiceExt;
use uuid::Uuid;
#[path = "templates_http/allocations.rs"]
mod allocations;
#[path = "templates_http/startups.rs"]
mod startups;
#[path = "templates_http/versions.rs"]
mod versions;
const ADMIN: &str = "template-http-admin-fixture-token-0123456789";
fn profile() -> RuntimeProfile {
    serde_json::from_value(json!({"id":"template-http-fixture","placement":"local","isolation":"firecracker","availability":"available","capabilities":["commands","files","pause","network_isolation","rootfs_snapshot"],"max_resources":{"cpu_millis":4000,"memory_bytes":4294967296_u64,"pids":1024},"max_ttl_seconds":3600})).unwrap()
}
async fn checked<F, Fut>(test: F)
where
    F: FnOnce(Store, SqlitePool) -> Fut,
    Fut: Future<Output = ()>,
{
    let directory = tempfile::Builder::new()
        .prefix("gh-template-http-")
        .tempdir()
        .unwrap();
    let path = directory.path().join("state.db");
    let store = Store::open(&path).await.unwrap();
    let peer = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    let result = AssertUnwindSafe(test(store.clone(), peer.clone()))
        .catch_unwind()
        .await;
    peer.close().await;
    store.close().await;
    let root = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!root.exists());
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}
async fn call(
    app: &Router,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    key: Option<&str>,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json");
    if let Some(key) = key {
        req = req.header("idempotency-key", key);
    }
    let response = app
        .clone()
        .oneshot(
            req.body(body.map_or_else(Body::empty, |v| Body::from(v.to_string())))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let data = to_bytes(response.into_body(), 256 * 1024).await.unwrap();
    (status, serde_json::from_slice(&data).unwrap())
}
async fn key(
    store: &Store,
    resources: KeyResources,
    permissions: impl IntoIterator<Item = KeyPermission>,
) -> String {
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
        .token
}
async fn source(store: &Store) -> (Uuid, Uuid, TemplateDefinition) {
    let defaults = CreateSandbox::new(profile().id, "synthetic-template-image");
    let created = store
        .create_sandbox(&profile(), &defaults, &Uuid::new_v4().to_string())
        .await
        .unwrap();
    let mut row = store.sandbox(created.sandbox.id).await.unwrap();
    row.sandbox.state = SandboxState::Starting;
    store.observe(row.clone()).await.unwrap();
    row.sandbox.state = SandboxState::Running;
    let handle = RuntimeHandle {
        sandbox_id: row.sandbox.id,
        profile: profile().id,
        backend_ref: format!("PRIVATE_NATIVE_GENERATION-{}", Uuid::new_v4()),
    };
    row.handle = Some(handle.clone());
    store.observe(row.clone()).await.unwrap();
    let snapshot = store
        .create_snapshot(
            &profile(),
            row.sandbox.id,
            &CreateSnapshot {
                kind: SnapshotKind::Rootfs,
            },
            &Uuid::new_v4().to_string(),
        )
        .await
        .unwrap()
        .snapshot;
    store
        .begin_snapshot_capture(snapshot.id, &handle)
        .await
        .unwrap();
    store
        .rootfs_source_released(snapshot.id, &handle)
        .await
        .unwrap();
    let manifest = SnapshotManifest {
        format_version: 1,
        id: snapshot.id,
        source_sandbox_id: row.sandbox.id,
        kind: SnapshotKind::Rootfs,
        driver: profile().id,
        architecture: "x86_64".into(),
        image_digest: defaults.image.clone(),
        objects: std::collections::BTreeMap::from([(
            "disk".into(),
            format!("sha256:{}", "d".repeat(64)),
        )]),
        runtime_version: "synthetic-http-content".into(),
        created_at: snapshot.created_at,
    };
    store
        .snapshot_capture_ready(
            snapshot.id,
            &handle,
            &manifest,
            &json!({"PRIVATE_NATIVE_REFERENCE":"synthetic-only"}),
        )
        .await
        .unwrap();
    (
        row.sandbox.id,
        snapshot.id,
        TemplateDefinition {
            defaults,
            startup: None,
        },
    )
}
fn observation(value: &StoredTemplateVersion, phase: RootfsPinPhase) -> RootfsPinObservation {
    RootfsPinObservation {
        request_sha256: value.pin.fingerprint().unwrap(),
        manifest: value.pin.manifest.clone(),
        phase,
        content_verified: phase == RootfsPinPhase::Held,
        startup: (phase == RootfsPinPhase::Held && value.definition.definition.startup.is_some())
            .then(|| goldenhoop_runtime::RootfsStartupEvidence {
                request_sha256: value.pin.fingerprint().unwrap(),
                boot_sha256: "b".repeat(64),
                task_ownership: TaskOwnershipInfo {
                    protocol: 1,
                    rooted_cgroup2: true,
                    max_parallel_commands: 4,
                },
            }),
        receipt: json!({"PRIVATE_NATIVE_RECEIPT":value.pin.version}),
    }
}

#[tokio::test]
async fn catalog_requires_explicit_global_management_grant_and_strict_idempotent_pages() {
    checked(|store, _| async move {
        let app = api::router(store.clone(), ADMIN).unwrap();
        let (status, created) = call(
            &app,
            ADMIN,
            "POST",
            "/v1/templates",
            Some(json!({"name":"  useful template  "})),
            Some("catalog"),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let id = created["template"]["id"].as_str().unwrap();
        let op = created["operation"]["id"].as_str().unwrap();
        let plain = key(
            &store,
            KeyResources::All,
            [KeyPermission::Read, KeyPermission::Write],
        )
        .await;
        let (source_id, _, _) = source(&store).await;
        let scoped = key(
            &store,
            KeyResources::Sandboxes([source_id].into()),
            [
                KeyPermission::Read,
                KeyPermission::Write,
                KeyPermission::Templates,
            ],
        )
        .await;
        for token in [&plain, &scoped] {
            for (method, path, body) in [
                ("GET", "/v1/templates".into(), None),
                ("GET", format!("/v1/templates/{id}"), None),
                ("GET", format!("/v1/operations/{op}"), None),
                ("DELETE", format!("/v1/templates/{id}"), None),
                (
                    "POST",
                    "/v1/templates".into(),
                    Some(json!({"name":"denied"})),
                ),
            ] {
                assert_eq!(
                    call(&app, token, method, &path, body, Some("denied"))
                        .await
                        .0,
                    StatusCode::FORBIDDEN
                );
            }
        }
        let read = key(
            &store,
            KeyResources::All,
            [KeyPermission::Read, KeyPermission::Templates],
        )
        .await;
        assert_eq!(
            call(&app, &read, "GET", "/v1/templates", None, None)
                .await
                .0,
            StatusCode::OK
        );
        assert_eq!(
            call(
                &app,
                &read,
                "POST",
                "/v1/templates",
                Some(json!({"name":"denied"})),
                Some("read-denied")
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(
                &app,
                ADMIN,
                "POST",
                "/v1/templates",
                Some(json!({"name":"useful template"})),
                Some("catalog")
            )
            .await
            .1,
            created
        );
        assert_eq!(
            call(
                &app,
                ADMIN,
                "POST",
                "/v1/templates",
                Some(json!({"name":"changed"})),
                Some("catalog")
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
        for path in [
            "/v1/templates?limit=0",
            "/v1/templates?limit=1001",
            "/v1/templates?after=00000000-0000-0000-0000-000000000000",
            "/v1/templates?sandbox_id=ignored",
            "/v1/templates?limit=1&limit=2",
        ] {
            assert_eq!(
                call(&app, ADMIN, "GET", path, None, None).await.0,
                StatusCode::BAD_REQUEST
            );
        }
        let (_, retired) = call(
            &app,
            ADMIN,
            "DELETE",
            &format!("/v1/templates/{id}"),
            None,
            Some("retire"),
        )
        .await;
        assert_eq!(retired["state"], "succeeded");
        assert_eq!(
            call(
                &app,
                ADMIN,
                "GET",
                &format!("/v1/templates/{id}"),
                None,
                None
            )
            .await
            .1["state"],
            "retired"
        );
    })
    .await;
}
