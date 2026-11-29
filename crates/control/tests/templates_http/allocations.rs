//! Real public HTTP/SQLite; the private admission peer supplies synthetic IO.
use super::*;
use axum::{Json, extract::State, routing::post};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn ready(store: &Store) -> StoredTemplateVersion {
    let (_, snapshot, definition) = source(store).await;
    let catalog = store
        .create_template("allocations", &Uuid::new_v4().to_string())
        .await
        .unwrap();
    let version = store
        .create_template_version(
            catalog.id,
            snapshot,
            &definition,
            None,
            &profile(),
            "version",
        )
        .await
        .unwrap();
    store
        .begin_template_publication(version.pin.version)
        .await
        .unwrap();
    store
        .template_publication_ready(
            version.pin.version,
            &observation(&version, RootfsPinPhase::Held),
        )
        .await
        .unwrap()
}

struct Peer(tokio::task::JoinHandle<()>);
impl Drop for Peer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn peer(store: &Store, mode: u8) -> (Peer, Arc<AtomicUsize>) {
    #[derive(Clone)]
    struct Context {
        store: Store,
        calls: Arc<AtomicUsize>,
        mode: u8,
    }
    async fn handle(
        State(ctx): State<Context>,
        headers: axum::http::HeaderMap,
        Json(call): Json<goldenhoop_control::InternalTemplateAllocationCall>,
    ) -> axum::response::Response {
        use axum::response::IntoResponse;
        assert_eq!(
            headers["authorization"],
            "Bearer allocation-http-private-worker-token-0123456789"
        );
        ctx.calls.fetch_add(1, Ordering::SeqCst);
        if ctx.mode == 1 {
            return (
                StatusCode::CONFLICT,
                Json(ApiError::new(
                    ErrorCode::Conflict,
                    "PRIVATE_NATIVE_REFERENCE_BACKEND_TEXT",
                )),
            )
                .into_response();
        }
        let target = ctx
            .store
            .create_template_allocation(
                call.template_id,
                call.request.version_id,
                &profile(),
                &call.idempotency_key,
            )
            .await
            .unwrap();
        let mut view = ctx
            .store
            .template_allocation_view(target.restoration.request.target.id)
            .await
            .unwrap();
        if ctx.mode == 2 {
            view.version_id = Uuid::new_v4();
        }
        (StatusCode::ACCEPTED, Json(view)).into_response()
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route("/internal/template-allocations", post(handle))
        .with_state(Context {
            store: store.clone(),
            calls: calls.clone(),
            mode,
        });
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    store
        .register_worker(&WorkerRegistration {
            id: Uuid::new_v4(),
            endpoint,
            token: "allocation-http-private-worker-token-0123456789".into(),
            heartbeat: Utc::now(),
            profiles: vec![profile()],
        })
        .await
        .unwrap();
    (Peer(task), calls)
}

#[tokio::test]
async fn allocation_use_requires_its_own_global_grant_and_never_grants_catalog_or_source_authority()
{
    checked(|store, _| async move {
        let version = ready(&store).await;
        let app = api::router(store.clone(), ADMIN).unwrap();
        let body = json!({"version_id":version.pin.version});
        let path = format!("/v1/templates/{}/allocations", version.pin.template);
        for (resources, permissions) in [
            (
                KeyResources::All,
                vec![KeyPermission::Write, KeyPermission::Templates],
            ),
            (KeyResources::All, vec![KeyPermission::Write]),
            (KeyResources::All, vec![KeyPermission::TemplateUse]),
            (
                KeyResources::Sandboxes([version.pin.source.sandbox_id].into()),
                vec![KeyPermission::Write, KeyPermission::TemplateUse],
            ),
        ] {
            let token = key(&store, resources, permissions).await;
            assert_eq!(
                call(
                    &app,
                    &token,
                    "POST",
                    &path,
                    Some(body.clone()),
                    Some("denied")
                )
                .await
                .0,
                StatusCode::FORBIDDEN
            );
        }
        let (peer, calls) = peer(&store, 0).await;
        let token = key(
            &store,
            KeyResources::All,
            [
                KeyPermission::Read,
                KeyPermission::Write,
                KeyPermission::TemplateUse,
            ],
        )
        .await;
        assert_eq!(
            call(
                &app,
                &token,
                "GET",
                &format!("/v1/templates/{}", version.pin.template),
                None,
                None
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
        for malformed in [
            json!({"version_id":Uuid::nil()}),
            json!({"version_id":version.pin.version,"target":{}}),
        ] {
            assert_eq!(
                call(
                    &app,
                    &token,
                    "POST",
                    &path,
                    Some(malformed),
                    Some("malformed")
                )
                .await
                .0,
                StatusCode::BAD_REQUEST
            );
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let (status, value) = call(&app, &token, "POST", &path, Some(body), Some("original")).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(value["version_id"], version.pin.version.to_string());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!value.to_string().contains("PRIVATE_NATIVE"));
        let target: Uuid = value["sandbox"]["id"].as_str().unwrap().parse().unwrap();
        let read = key(
            &store,
            KeyResources::Sandboxes([target].into()),
            [KeyPermission::Read],
        )
        .await;
        let source = key(
            &store,
            KeyResources::Sandboxes([version.pin.source.sandbox_id].into()),
            [KeyPermission::Read],
        )
        .await;
        for route in [
            format!("/v1/sandboxes/{target}/template-allocation"),
            format!(
                "/v1/operations/{}",
                value["operation"]["id"].as_str().unwrap()
            ),
        ] {
            assert_eq!(
                call(&app, &read, "GET", &route, None, None).await.0,
                StatusCode::OK
            );
            assert_eq!(
                call(&app, &source, "GET", &route, None, None).await.0,
                StatusCode::FORBIDDEN
            );
        }
        drop(peer);
    })
    .await;
}

#[tokio::test]
async fn accepted_target_replays_before_worker_availability_and_never_follows_changed_current_or_version()
 {
    checked(|store, _| async move {
        let version = ready(&store).await;
        let app = api::router(store.clone(), ADMIN).unwrap();
        let (peer, calls) = peer(&store, 0).await;
        let path = format!("/v1/templates/{}/allocations", version.pin.template);
        let body = json!({"version_id":version.pin.version});
        let (status, first) = call(
            &app,
            ADMIN,
            "POST",
            &path,
            Some(body.clone()),
            Some("original"),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED);
        store
            .retire_template(version.pin.template, "retire")
            .await
            .unwrap();
        let mut stale = store.worker().await.unwrap();
        drop(peer);
        stale.heartbeat = Utc::now() - chrono::Duration::hours(1);
        store.register_worker(&stale).await.unwrap();
        let (status, retry) = call(&app, ADMIN, "POST", &path, Some(body), Some("original")).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(retry["sandbox"]["id"], first["sandbox"]["id"]);
        assert_eq!(retry["operation"]["id"], first["operation"]["id"]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            call(
                &app,
                ADMIN,
                "POST",
                &path,
                Some(json!({"version_id":Uuid::new_v4()})),
                Some("original")
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
    })
    .await;
}

#[tokio::test]
async fn native_admission_errors_and_private_target_reasons_are_redacted_and_crossed_replies_recover_original_target()
 {
    checked(|store, _| async move {
        let version = ready(&store).await;
        let app = api::router(store.clone(), ADMIN).unwrap();
        let path = format!("/v1/templates/{}/allocations", version.pin.template);
        let body = json!({"version_id":version.pin.version});
        let (bad, _) = peer(&store, 1).await;
        let (status, error) =
            call(&app, ADMIN, "POST", &path, Some(body.clone()), Some("bad")).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(!error.to_string().contains("PRIVATE_NATIVE"));
        assert!(
            store
                .prior_template_allocation(version.pin.template, version.pin.version, "bad")
                .await
                .unwrap()
                .is_none()
        );
        drop(bad);
        let (crossed, calls) = peer(&store, 2).await;
        assert_eq!(
            call(
                &app,
                ADMIN,
                "POST",
                &path,
                Some(body.clone()),
                Some("original")
            )
            .await
            .0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        let original = store
            .prior_template_allocation(version.pin.template, version.pin.version, "original")
            .await
            .unwrap()
            .unwrap();
        let target = original.restoration.request.target.id;
        store
            .rootfs_restoration_failed(
                target,
                &ApiError::new(
                    ErrorCode::Conflict,
                    "PRIVATE_NATIVE_REFERENCE_AND_HOST_PATH",
                ),
            )
            .await
            .unwrap();
        let (_, retry) = call(&app, ADMIN, "POST", &path, Some(body), Some("original")).await;
        assert_eq!(retry["sandbox"]["id"], target.to_string());
        assert!(!retry.to_string().contains("PRIVATE_NATIVE"));
        for route in [
            format!("/v1/sandboxes/{target}"),
            format!("/v1/sandboxes/{target}/template-allocation"),
            format!(
                "/v1/operations/{}",
                original.restoration.request.restoration
            ),
            "/v1/sandboxes".into(),
        ] {
            let (status, value) = call(&app, ADMIN, "GET", &route, None, None).await;
            assert_eq!(status, StatusCode::OK);
            assert!(!value.to_string().contains("PRIVATE_NATIVE"), "{route}");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        drop(crossed);
    })
    .await;
}
