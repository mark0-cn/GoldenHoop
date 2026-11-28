//! Public gateway/real SQLite admission only; no backend observation is physical.
use super::*;

fn rootfs_profile() -> RuntimeProfile {
    let mut value = profile();
    value.capabilities.remove(&Capability::MemorySnapshot);
    value.capabilities.insert(Capability::RootfsSnapshot);
    value
}

async fn ready(store: &Store, created: &SnapshotCreated) {
    let id = created.snapshot.id;
    let source = store
        .sandbox(created.snapshot.source_sandbox_id)
        .await
        .unwrap();
    let handle = source.handle.unwrap();
    store.begin_snapshot_capture(id, &handle).await.unwrap();
    store.rootfs_source_released(id, &handle).await.unwrap();
    let manifest = SnapshotManifest {
        format_version: 1,
        id,
        source_sandbox_id: source.sandbox.id,
        kind: SnapshotKind::Rootfs,
        driver: source.sandbox.profile,
        architecture: "x86_64".into(),
        image_digest: source.sandbox.image,
        objects: [("disk".into(), format!("sha256:{}", "d".repeat(64)))].into(),
        runtime_version: "synthetic-rootfs-http-fixture".into(),
        created_at: created.snapshot.created_at,
    };
    store
        .snapshot_capture_ready(
            id,
            &handle,
            &manifest,
            &json!({"private_reference":"never-public"}),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn rootfs_only_profile_routes_capture_and_multiple_fresh_restores_with_durable_retries() {
    checked(|store, _| async move {
        let src = source(&store, "rootfs-source").await;
        let foreign = source(&store, "foreign").await;
        let capture_calls = Arc::new(AtomicUsize::new(0));
        let restore_calls = Arc::new(AtomicUsize::new(0));
        let handler_store = store.clone();
        let captures = capture_calls.clone();
        let restores = restore_calls.clone();
        let restore_store = store.clone();
        let private = Router::new()
            .route("/internal/snapshots", post(move |headers: HeaderMap, Json(call): Json<InternalSnapshotCall>| {
                let store = handler_store.clone(); let calls = captures.clone();
                async move {
                    assert_eq!(headers["authorization"], format!("Bearer {PRIVATE}"));
                    calls.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(call.request.kind, SnapshotKind::Rootfs);
                    let created = store.create_snapshot(&rootfs_profile(), call.sandbox_id, &call.request, &call.idempotency_key).await.unwrap();
                    let mut value = json!(created); value["private_reference"] = json!("never-public");
                    (StatusCode::ACCEPTED, Json(value))
                }
            }))
            .route("/internal/restorations", post(move |headers: HeaderMap, Json(call): Json<goldenhoop_control::InternalRestoreCall>| {
                let store = restore_store.clone(); let calls = restores.clone();
                async move {
                    assert_eq!(headers["authorization"], format!("Bearer {PRIVATE}"));
                    let index = calls.fetch_add(1, Ordering::SeqCst);
                    let created = store.create_rootfs_restoration(&rootfs_profile(), call.snapshot_id, &call.request, &call.idempotency_key).await.unwrap();
                    if index == 0 {
                        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!(ApiError::new(ErrorCode::BackendUnavailable, "synthetic lost restore admission reply"))));
                    }
                    let mut value = json!(created); value["private_reference"] = json!("never-public");
                    (StatusCode::ACCEPTED, Json(value))
                }
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut registration = WorkerRegistration {
            id: Uuid::new_v4(), endpoint: format!("http://{}/", listener.local_addr().unwrap()),
            token: PRIVATE.into(), heartbeat: Utc::now(), profiles: vec![rootfs_profile()],
        };
        let _server = Server(tokio::spawn(async move { axum::serve(listener, private).await.unwrap(); }));
        store.register_worker(&registration).await.unwrap();
        let app = api::router(store.clone(), ADMIN).unwrap();
        let path = format!("/v1/sandboxes/{src}/snapshots");
        let foreign_key = key(&store, foreign, true).await;
        assert_eq!(call(&app, Some(&foreign_key), "POST", &path, Some(json!({"kind":"rootfs"})), Some("capture")).await.0, StatusCode::FORBIDDEN);
        for kind in ["memory_and_disk", "volumes"] {
            assert_eq!(call(&app, Some(ADMIN), "POST", &path, Some(json!({"kind":kind})), Some(kind)).await.0, StatusCode::UNPROCESSABLE_ENTITY);
        }
        assert_eq!(capture_calls.load(Ordering::SeqCst), 0);
        let (status, admitted) = call(&app, Some(ADMIN), "POST", &path, Some(json!({"kind":"rootfs"})), Some("capture")).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{admitted}");
        assert!(admitted.get("private_reference").is_none());
        let captured: SnapshotCreated = serde_json::from_value(admitted.clone()).unwrap();
        assert_eq!(capture_calls.load(Ordering::SeqCst), 1);
        assert!(store.snapshot_source_fenced(src).await.unwrap());
        ready(&store, &captured).await;
        assert_eq!(store.sandbox(src).await.unwrap().sandbox.state, SandboxState::Running);
        let snapshot = captured.snapshot.id;
        let restore_path = format!("/v1/snapshots/{snapshot}/restore");
        let mut request = RestoreSnapshot { target: store.sandbox(src).await.unwrap().request };
        request.target.resources.pids = 48;
        let owner = key(&store, src, true).await;
        assert_eq!(call(&app, Some(&owner), "POST", &restore_path, Some(json!(request)), Some("first")).await.0, StatusCode::FORBIDDEN);
        let (status, _) = call(&app, Some(ADMIN), "POST", &restore_path, Some(json!(request)), Some("first")).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        let first = store.prior_restoration(snapshot, &request, "first").await.unwrap().unwrap();
        assert!(first.executions.is_empty());
        let (status, retry) = call(&app, Some(ADMIN), "POST", &restore_path, Some(json!(request)), Some("first")).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(retry, json!(first));
        assert_eq!(restore_calls.load(Ordering::SeqCst), 1);
        let mut second_request = request.clone(); second_request.target.resources.pids = 64;
        let (status, second) = call(&app, Some(ADMIN), "POST", &restore_path, Some(json!(second_request)), Some("second")).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{second}");
        assert_ne!(second["sandbox"]["id"], json!(first.sandbox.id));
        assert_eq!(second["sandbox"]["resources"]["pids"], 64);
        assert_eq!(second["executions"], json!([]));
        assert!(second.get("private_reference").is_none());
        assert_eq!(restore_calls.load(Ordering::SeqCst), 2);
        registration.heartbeat = Utc::now()-chrono::Duration::minutes(10);
        registration.profiles.clear(); store.register_worker(&registration).await.unwrap();
        let (status, retry) = call(&app, Some(ADMIN), "POST", &restore_path, Some(json!(request)), Some("first")).await;
        assert_eq!(status, StatusCode::ACCEPTED); assert_eq!(retry, json!(first));
        assert_eq!(restore_calls.load(Ordering::SeqCst), 2);
        assert_eq!(call(&app, Some(ADMIN), "POST", &restore_path, Some(json!(second_request)), Some("first")).await.0, StatusCode::CONFLICT);
        assert_eq!(store.sandbox(src).await.unwrap().sandbox.desired_state, DesiredState::Running);
    }).await;
}
