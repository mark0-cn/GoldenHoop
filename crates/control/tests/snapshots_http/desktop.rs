//! Endpoint authorization against a real SQLite restoration. Runtime observations are synthetic.

use super::*;

#[tokio::test]
async fn desktop_relays_binary_then_closes_both_legs_on_revocation() {
    use axum::extract::ws::{Message, WebSocketUpgrade};
    use futures_util::{SinkExt, StreamExt};
    use std::time::Duration;
    use tokio_tungstenite::tungstenite::{Message as ClientMessage, client::IntoClientRequest};
    let store = Store::memory().await.unwrap();
    let d = desktop(&store).await;
    let issued = store
        .issue_api_key(
            &CreateApiKey {
                resources: KeyResources::Sandboxes([d.workspace_id].into()),
                permissions: [KeyPermission::Execute].into(),
                expires_at: Utc::now() + chrono::Duration::hours(1),
            },
            Uuid::new_v4(),
        )
        .await
        .unwrap();
    let backend = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let id = Uuid::new_v4();
    let worker = WorkerRegistration {
        id,
        endpoint: format!("http://{}/", backend.local_addr().unwrap()),
        token: PRIVATE.into(),
        heartbeat: Utc::now(),
        profiles: vec![desktop_profile()],
    };
    store.register_worker(&worker).await.unwrap();
    let private_path = format!(
        "/internal/desktops/{}/{}/{}/{id}",
        d.workspace_id, d.generation, d.sandbox_id
    );
    let bad_banner = Arc::new(AtomicBool::new(false));
    let bad = bad_banner.clone();
    let (closed, mut recv) = tokio::sync::mpsc::channel(1);
    let fake = Router::new().route(
        &private_path,
        axum::routing::get(move |headers: HeaderMap, ws: WebSocketUpgrade| {
            let bad = bad.load(Ordering::SeqCst);
            let done = closed.clone();
            async move {
                assert_eq!(headers["authorization"], format!("Bearer {PRIVATE}"));
                assert_eq!(headers["sec-websocket-protocol"], "goldenhoop-rfb-v1");
                assert!(headers.get("origin").is_none() && headers.get("cookie").is_none());
                ws.protocols(["goldenhoop-rfb-v1"])
                    .on_upgrade(move |mut ws| async move {
                        if bad {
                            let _ = ws
                                .send(Message::Binary(b"not an RFB server".as_slice().into()))
                                .await;
                            return;
                        }
                        ws.send(Message::Binary(b"RFB 003.008\n".as_slice().into()))
                            .await
                            .unwrap();
                        let Some(Ok(Message::Binary(input))) = ws.recv().await else {
                            panic!("expected binary input")
                        };
                        assert_eq!(input.as_ref(), b"input");
                        ws.send(Message::Binary(b"pixels".as_slice().into()))
                            .await
                            .unwrap();
                        assert!(!matches!(ws.recv().await, Some(Ok(Message::Binary(_)))));
                        done.send(()).await.unwrap();
                    })
            }
        }),
    );
    let _backend = Server(tokio::spawn(async move {
        axum::serve(backend, fake).await.unwrap()
    }));
    let public = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}{}", public.local_addr().unwrap(), d.socket_path());
    let router = api::router_with_desktop_origin(store.clone(), ADMIN, None, Some(ORIGIN)).unwrap();
    let _public = Server(tokio::spawn(async move {
        axum::serve(public, router).await.unwrap()
    }));
    let request = || {
        let mut req = url.as_str().into_client_request().unwrap();
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {}", issued.token).parse().unwrap(),
        );
        req.headers_mut()
            .insert("sec-websocket-protocol", "binary".parse().unwrap());
        req
    };
    bad_banner.store(true, Ordering::SeqCst);
    assert!(
        matches!(tokio_tungstenite::connect_async(request()).await,Err(tokio_tungstenite::tungstenite::Error::Http(response)) if response.status()==StatusCode::SERVICE_UNAVAILABLE)
    );
    bad_banner.store(false, Ordering::SeqCst);
    let (mut client, res) = tokio_tungstenite::connect_async(request()).await.unwrap();
    assert_eq!(res.status(), StatusCode::SWITCHING_PROTOCOLS);
    assert_eq!(res.headers()["sec-websocket-protocol"], "binary");
    assert!(
        matches!(client.next().await,Some(Ok(ClientMessage::Binary(b))) if b.as_ref()==b"RFB 003.008\n")
    );
    client
        .send(ClientMessage::Binary(b"input".as_slice().into()))
        .await
        .unwrap();
    assert!(
        matches!(client.next().await,Some(Ok(ClientMessage::Binary(b))) if b.as_ref()==b"pixels")
    );
    store
        .revoke_api_key(issued.key.id, Uuid::new_v4())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        assert!(!matches!(
            client.next().await,
            Some(Ok(ClientMessage::Binary(_)))
        ));
        recv.recv().await.unwrap();
    })
    .await
    .expect("revocation closes both legs without waiting for client input");
    // The sockets close before the separate audit write, even if the database is busy.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if store
                .audit_page(0, 128)
                .await
                .unwrap()
                .items
                .iter()
                .any(|r| {
                    r.event.phase == AuditPhase::StreamRevoked
                        && r.event.target_id == Some(d.workspace_id)
                        && r.event.key_id == Some(issued.key.id)
                })
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("stream revocation recorded");
}

async fn scoped(store: &Store, sandboxes: &[Uuid], permission: KeyPermission) -> String {
    store
        .issue_api_key(
            &CreateApiKey {
                permissions: [permission].into(),
                resources: KeyResources::Sandboxes(sandboxes.iter().copied().collect()),
                expires_at: Utc::now() + chrono::Duration::hours(1),
            },
            Uuid::new_v4(),
        )
        .await
        .unwrap()
        .token
}

async fn get(app: &Router, token: Option<&str>, path: &str, expected: StatusCode) -> Value {
    let (status, value) = call(app, token, "GET", path, None, None).await;
    assert_eq!(status, expected, "{path}: {value}");
    value
}

fn desktop_profile() -> RuntimeProfile {
    RuntimeProfile {
        id: "local-firecracker".into(),
        ..profile()
    }
}

async fn desktop(store: &Store) -> WorkspaceDesktop {
    let id = source_with_profile(store, "desktop-source", &desktop_profile()).await;
    store
        .finish_operations(id, "create", OperationState::Succeeded, None)
        .await
        .unwrap();
    store
        .register_verified_desktop_binding(
            id,
            store.sandbox(id).await.unwrap().handle.as_ref().unwrap(),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn desktop_opt_in_permissions_and_socket_without_gateway() {
    let store = Store::memory().await.unwrap();
    let app = api::router(store.clone(), ADMIN).unwrap();
    let original = desktop(&store).await;
    let workspace = original.workspace_id;
    let path = format!("/v1/workspaces/{workspace}/desktop");
    let socket = original.socket_path();
    let reader = scoped(&store, &[workspace], KeyPermission::Read).await;
    for inventory in ["/v1/nodes", "/v1/host-resources", "/v1/workspaces"] {
        get(&app, Some(&reader), inventory, StatusCode::FORBIDDEN).await;
        get(&app, Some(ADMIN), inventory, StatusCode::OK).await;
    }
    let operator = scoped(&store, &[workspace], KeyPermission::Execute).await;
    let other = source_with_profile(&store, "ordinary-vm", &desktop_profile()).await;
    let other_path = format!("/v1/workspaces/{other}/desktop");
    let discard = format!("{path}/1/discard");
    let unrelated = scoped(&store, &[other], KeyPermission::Write).await;
    for (token, expected) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some(reader.as_str()), StatusCode::FORBIDDEN),
        (Some(operator.as_str()), StatusCode::FORBIDDEN),
        (Some(unrelated.as_str()), StatusCode::FORBIDDEN),
        (Some(ADMIN), StatusCode::CONFLICT), // active; no retained backing to discard
    ] {
        assert_eq!(
            call(&app, token, "POST", &discard, None, None).await.0,
            expected
        );
    }
    assert_eq!(
        call(
            &app,
            Some(&operator),
            "POST",
            &format!("{path}/1/tickets"),
            None,
            None
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    get(&app, None, &path, StatusCode::UNAUTHORIZED).await;
    get(
        &app,
        None,
        &format!("{socket}?access_token={operator}"),
        StatusCode::UNAUTHORIZED,
    )
    .await;
    get(&app, Some(ADMIN), &other_path, StatusCode::NOT_FOUND).await;
    get(&app, Some(&reader), &other_path, StatusCode::FORBIDDEN).await;
    get(
        &app,
        Some(&reader),
        &format!("/v1/workspaces/{}/desktop", Uuid::new_v4()),
        StatusCode::FORBIDDEN,
    )
    .await;
    get(&app, Some(&operator), &path, StatusCode::FORBIDDEN).await;
    get(&app, Some(&reader), &socket, StatusCode::FORBIDDEN).await;
    let metadata = app
        .clone()
        .oneshot(
            Request::get(&path)
                .header("authorization", format!("Bearer {reader}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(metadata.status(), StatusCode::OK);
    assert_eq!(metadata.headers()["cache-control"], "no-store");
    let data: Value =
        serde_json::from_slice(&to_bytes(metadata.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(
        data,
        json!({"workspace_id":workspace,"sandbox_id":workspace,"generation":1,"transport":"novnc"})
    );
    for (url, token) in [
        (format!("{path}?host=127.0.0.1&port=9000"), &reader),
        (format!("{socket}?target={other}"), &operator),
    ] {
        get(&app, Some(token), &url, StatusCode::BAD_REQUEST).await;
    }
    get(
        &app,
        Some(&operator),
        &format!("{path}/0/socket"),
        StatusCode::BAD_REQUEST,
    )
    .await;

    let response = app
        .clone()
        .oneshot(
            Request::get(&socket)
                .header("authorization", format!("Bearer {operator}"))
                .header("connection", "upgrade")
                .header("upgrade", "websocket")
                .header("sec-websocket-version", "13")
                .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(!response.headers().contains_key("sec-websocket-accept"));
    let error: ApiError =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(error.code, ErrorCode::UnsupportedCapability);
}

const ORIGIN: &str = "https://desktop.example.test";

async fn browser_call(
    app: &Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> axum::response::Response {
    let mut request = Request::builder().method(method).uri(path);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    for &(key, value) in headers {
        request = request.header(key, value);
    }
    app.clone()
        .oneshot(
            request
                .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn launch_ticket(app: &Router, path: &str, bearer: &str) -> Value {
    let response = browser_call(app, "POST", path, &[("authorization", bearer)], None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap();
    assert_eq!(body.as_object().unwrap().len(), 1);
    assert!(!body["ticket"].as_str().unwrap().is_empty());
    body
}

#[tokio::test]
async fn browser_ticket_exchange_and_socket_never_transfer_bearer_authority() {
    let store = Store::memory().await.unwrap();
    let app = api::router_with_desktop_origin(store.clone(), ADMIN, None, Some(ORIGIN)).unwrap();
    let original = desktop(&store).await;
    let workspace = original.workspace_id;
    let api_key = store
        .issue_api_key(
            &CreateApiKey {
                resources: KeyResources::Sandboxes([workspace].into()),
                permissions: [KeyPermission::Execute].into(),
                expires_at: Utc::now() + chrono::Duration::hours(1),
            },
            Uuid::new_v4(),
        )
        .await
        .unwrap();
    let bearer = format!("Bearer {}", api_key.token);
    let reader = scoped(&store, &[workspace], KeyPermission::Read).await;
    let base = format!("/v1/workspaces/{workspace}/desktop/1");
    let tickets = format!("{base}/tickets");
    let exchange = format!("{base}/exchange");
    let socket = original.socket_path();
    let origin = ("origin", ORIGIN);
    let bad_origin = ("origin", "https://other.example.test");
    assert_eq!(
        call(&app, Some(&reader), "POST", &tickets, None, None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        browser_call(
            &app,
            "POST",
            &tickets,
            &[("authorization", &bearer), bad_origin],
            None
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    let ticket = launch_ticket(&app, &tickets, &bearer).await;
    let mut extra = ticket.clone();
    extra["target"] = json!(Uuid::new_v4());
    assert_eq!(
        browser_call(&app, "POST", &exchange, &[origin], Some(extra))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    for headers in [vec![], vec![bad_origin], vec![origin, origin]] {
        assert_eq!(
            browser_call(&app, "POST", &exchange, &headers, Some(ticket.clone()))
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        browser_call(
            &app,
            "POST",
            &exchange,
            &[origin, ("authorization", &bearer)],
            Some(ticket.clone())
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    let r = browser_call(&app, "POST", &exchange, &[origin], Some(ticket.clone())).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(r.headers()["cache-control"], "no-store");
    let header = r.headers()["set-cookie"].to_str().unwrap();
    let cookie = header.split(';').next().unwrap();
    for attribute in [
        "Secure",
        "HttpOnly",
        "SameSite=Strict",
        &format!("Path={socket}"),
    ] {
        assert!(
            header.split(';').skip(1).any(|s| s.trim() == attribute),
            "missing {attribute}"
        );
    }
    assert_eq!(
        browser_call(&app, "POST", &exchange, &[origin], Some(ticket))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let cookie = ("cookie", cookie);
    assert_eq!(
        browser_call(&app, "GET", "/v1/profiles", &[origin, cookie], None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    for headers in [
        vec![cookie],
        vec![bad_origin, cookie],
        vec![origin, origin, cookie],
    ] {
        assert_eq!(
            browser_call(&app, "GET", &socket, &headers, None)
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    for headers in [
        vec![origin, cookie, ("authorization", &bearer)],
        vec![
            origin,
            cookie,
            ("sec-websocket-protocol", "binary"),
            ("sec-websocket-protocol", "binary"),
        ],
    ] {
        assert_eq!(
            browser_call(&app, "GET", &socket, &headers, None)
                .await
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        browser_call(&app, "GET", &socket, &[origin, cookie, cookie], None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        browser_call(&app, "GET", &socket, &[origin, cookie], None)
            .await
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        browser_call(&app, "GET", &socket, &[origin, cookie], None)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // Credentials issued before revocation cannot be exchanged or admitted after it.
    let before_exchange = launch_ticket(&app, &tickets, &bearer).await;
    let before_handshake = launch_ticket(&app, &tickets, &bearer).await;
    let r = browser_call(&app, "POST", &exchange, &[origin], Some(before_handshake)).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let cookie = r.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    store
        .revoke_api_key(api_key.key.id, Uuid::new_v4())
        .await
        .unwrap();
    assert_eq!(
        browser_call(&app, "POST", &exchange, &[origin], Some(before_exchange))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        browser_call(&app, "GET", &socket, &[origin, ("cookie", cookie)], None)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn restored_desktop_requires_both_sandbox_grants_and_current_generation() {
    let store = Store::memory().await.unwrap();
    let app = api::router_with_desktop_origin(store.clone(), ADMIN, None, Some(ORIGIN)).unwrap();
    let original = desktop(&store).await;
    let workspace = original.workspace_id;
    let path = format!("/v1/workspaces/{workspace}/desktop");
    let old_ticket = launch_ticket(
        &app,
        &format!("{path}/1/tickets"),
        &format!("Bearer {ADMIN}"),
    )
    .await;
    let profile = desktop_profile();
    let (snapshot, _) = restoration::ready_with_profile(&store, workspace, &profile).await;
    get(&app, Some(ADMIN), &path, StatusCode::CONFLICT).await;
    let request = RestoreSnapshot {
        target: store.sandbox(workspace).await.unwrap().request,
    };
    let target = store
        .create_restoration(&profile, snapshot, &request, "restore-desktop")
        .await
        .unwrap()
        .sandbox
        .id;
    let handle = RuntimeHandle {
        sandbox_id: target,
        profile: profile.id,
        backend_ref: "private-restored-handle".into(),
    };
    store.begin_restoration(target).await.unwrap();
    store
        .bind_restoration_handle(target, &handle)
        .await
        .unwrap();
    store.activate_restoration(target, &handle).await.unwrap();
    let restored = store
        .advance_desktop_binding(workspace, original.generation, workspace, snapshot, target)
        .await
        .unwrap();
    let old_exchange = browser_call(
        &app,
        "POST",
        &format!("{path}/1/exchange"),
        &[("origin", ORIGIN)],
        Some(old_ticket),
    )
    .await;
    assert_eq!(old_exchange.status(), StatusCode::FORBIDDEN);
    assert!(!old_exchange.headers().contains_key("set-cookie"));

    for ids in [[workspace], [target]] {
        let read = scoped(&store, &ids, KeyPermission::Read).await;
        let execute = scoped(&store, &ids, KeyPermission::Execute).await;
        get(&app, Some(&read), &path, StatusCode::FORBIDDEN).await;
        get(
            &app,
            Some(&execute),
            &original.socket_path(),
            StatusCode::FORBIDDEN,
        )
        .await;
        get(
            &app,
            Some(&execute),
            &restored.socket_path(),
            StatusCode::FORBIDDEN,
        )
        .await;
    }
    let read = scoped(&store, &[workspace, target], KeyPermission::Read).await;
    let execute = scoped(&store, &[workspace, target], KeyPermission::Execute).await;
    assert_eq!(
        get(&app, Some(&read), &path, StatusCode::OK).await,
        json!({"workspace_id":workspace,"sandbox_id":target,"generation":2,"transport":"novnc"})
    );
    get(
        &app,
        Some(&execute),
        &original.socket_path(),
        StatusCode::CONFLICT,
    )
    .await;
    get(
        &app,
        Some(&execute),
        &restored.socket_path(),
        StatusCode::SERVICE_UNAVAILABLE,
    )
    .await;
    let audit = store.audit_page(0, 256).await.unwrap();
    for (action, status) in [
        (AuditAction::Read, 200),
        (AuditAction::Execute, 409),
        (AuditAction::Execute, 503),
    ] {
        assert!(
            audit.items.iter().any(|item| {
                let e = &item.event;
                e.phase == AuditPhase::HttpReturned
                    && e.action == action
                    && e.target_id == Some(workspace)
                    && e.sandbox_id == Some(target)
                    && e.http_status == Some(status)
            }),
            "missing {action:?} on restored target with status {status}"
        );
    }
    // A grant on the old sandbox must not become a probe of the target's
    // lifecycle, even when an in-scope caller can see that it is shutting down.
    store
        .set_desired(target, DesiredState::Terminated, "finish-desktop")
        .await
        .unwrap();
    let old = scoped(&store, &[workspace], KeyPermission::Read).await;
    get(&app, Some(&old), &path, StatusCode::FORBIDDEN).await;
    get(&app, Some(&read), &path, StatusCode::CONFLICT).await;
}
