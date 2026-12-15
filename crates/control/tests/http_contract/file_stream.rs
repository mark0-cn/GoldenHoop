//! A worker fixture changes the file after advertising its digest. HTTP clients
//! must observe an incomplete body, never a successful download of new bytes.
use super::*;
use axum::{
    Json, Router,
    routing::{get, post},
};
use goldenhoop_control::InternalFileCall;
use goldenhoop_protocol::{
    AgentRequest, AgentResponse, Availability, Capability, CreateSandbox, FileTransfer, Isolation,
    Placement, RuntimeProfile, SandboxState,
};
use goldenhoop_store::WorkerRegistration;
use sha2::{Digest, Sha256};
use std::time::Duration;
use uuid::Uuid;

#[tokio::test]
async fn slow_downloads_hold_slots_and_mutated_bytes_cannot_finish() {
    // Private file RPCs resolve their owner from the persisted sandbox profile.
    let store = Store::memory().await.unwrap();
    let profile = RuntimeProfile {
        id: "file-stream".into(),
        placement: Placement::Local,
        isolation: Isolation::Gvisor,
        availability: Availability::Available,
        capabilities: [
            Capability::Commands,
            Capability::Files,
            Capability::NetworkIsolation,
        ]
        .into(),
        code_languages: Default::default(),
        max_resources: Default::default(),
        max_ttl_seconds: 3600,
        reason: None,
    };
    let sandbox = store
        .create_sandbox(
            &profile,
            &CreateSandbox::new(&profile.id, "fixture"),
            "download",
        )
        .await
        .unwrap()
        .sandbox
        .id;
    for state in [SandboxState::Starting, SandboxState::Running] {
        let mut saved = store.sandbox(sandbox).await.unwrap();
        saved.sandbox.state = state;
        store.observe(saved).await.unwrap();
    }
    let (send, mut aborted) = tokio::sync::mpsc::channel(16);
    let worker = Router::new()
        .route(
            "/internal/files",
            post(move |Json(call): Json<InternalFileCall>| {
                let send = send.clone();
                async move {
                    assert_eq!(call.sandbox_id, sandbox);
                    match call.request {
                        AgentRequest::Transfer {
                            request: FileTransfer::Download { .. },
                            ..
                        } => Json(AgentResponse::TransferInfo {
                            size: 3,
                            sha256: format!("{:x}", Sha256::digest(b"old")),
                            suffix_sha256: None,
                        }),
                        AgentRequest::Transfer {
                            id,
                            request: FileTransfer::Abort,
                        } => {
                            send.send(id).await.unwrap();
                            Json(AgentResponse::Ok)
                        }
                        _ => panic!("unexpected transfer"),
                    }
                }
            }),
        )
        .route(
            "/internal/file-chunks/{sandbox}/{id}/{offset}",
            get(|| async { "new" }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    store
        .register_worker(&WorkerRegistration {
            id: Uuid::new_v4(),
            endpoint: format!("http://{}", listener.local_addr().unwrap()),
            token: "private-workspace-test-token-only".into(),
            heartbeat: chrono::Utc::now(),
            profiles: vec![profile],
        })
        .await
        .unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, worker).await.unwrap() });
    let app = api::router(store.clone(), TOKEN).unwrap();
    let missing = Request::get(format!(
        "/v1/sandboxes/{}/files/content?path=a.bin",
        Uuid::new_v4()
    ))
    .header("authorization", format!("Bearer {TOKEN}"))
    .body(Body::empty())
    .unwrap();
    assert_eq!(
        app.clone().oneshot(missing).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    let path = format!("/v1/sandboxes/{sandbox}/files/content?path=a.bin");
    let request = || Request::get(&path).header("authorization", format!("Bearer {TOKEN}"));
    let get = || app.clone().oneshot(request().body(Body::empty()).unwrap());
    let invalid_range = request()
        .header("range", "bytes=18446744073709551616-")
        .header("if-match", "\"old\"")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(invalid_range).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    let mut held = Vec::new();
    for _ in 0..8 {
        let response = get().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        held.push(response);
    }
    assert_eq!(get().await.unwrap().status(), StatusCode::TOO_MANY_REQUESTS);
    let changed = held.pop().unwrap();
    assert!(to_bytes(changed.into_body(), 10).await.is_err());
    drop(held);
    let mut ids = std::collections::HashSet::new();
    for _ in 0..8 {
        let id = tokio::time::timeout(Duration::from_secs(5), aborted.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(ids.insert(id));
    }
    server.abort();
    let _ = server.await;
    store.close().await;
}
