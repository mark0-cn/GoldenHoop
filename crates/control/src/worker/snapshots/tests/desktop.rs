//! Real TCP, public API, worker, SQLite and snapshot fencing; only the guest byte stream is synthetic.
use super::*;
use crate::desktop_relay::{BANNER, DesktopIo};
use crate::worker::driver::DesktopBackend;
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

#[async_trait]
impl DesktopBackend for Backend {
    async fn connect_desktop(
        &self,
        handle: &RuntimeHandle,
    ) -> Result<Box<dyn DesktopIo>, ApiError> {
        assert_eq!(self.desktop_handle.lock().unwrap().as_ref(), Some(handle));
        let (stream, mut guest) = tokio::io::duplex(256);
        let bad = self.wrong_desktop_banner.load(Ordering::SeqCst);
        tokio::spawn(async move {
            if guest
                .write_all(if bad { b"RFB 000.000\n" } else { BANNER })
                .await
                .is_err()
            {
                return;
            }
            let mut byte = [0; 1];
            while guest.read_exact(&mut byte).await.is_ok() {
                if guest.write_all(&byte).await.is_err() {
                    break;
                }
            }
        });
        Ok(Box::new(stream))
    }
}

#[tokio::test]
async fn desktop_enroll_checks_real_worker_reply_and_capture_detaches_the_viewer() {
    let store = Store::memory().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let blobs =
        goldenhoop_artifacts::BlobStore::local(&root.path().join("blobs"), store.installation_id())
            .unwrap();
    let backend = Arc::new(Backend::default());
    let profile = RuntimeProfile {
        id: "local-firecracker".into(),
        ..profile()
    };
    let private = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let public = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let public_addr = public.local_addr().unwrap();
    let mut worker = worker(store.clone(), backend.clone(), blobs);
    let w = Arc::get_mut(&mut worker).unwrap();
    w.registration.endpoint = format!("http://{}/", private.local_addr().unwrap());
    w.registration.profiles = vec![profile.clone()];
    w.drivers = HashMap::from([(profile.id.clone(), backend.clone() as Arc<dyn WorkerDriver>)]);
    store.register_worker(&worker.registration).await.unwrap();
    let sandbox = store
        .create_sandbox(
            &profile,
            &CreateSandbox::new(&profile.id, "fixture"),
            "desktop",
        )
        .await
        .unwrap()
        .sandbox
        .id;
    let mut row = store.sandbox(sandbox).await.unwrap();
    row.sandbox.state = SandboxState::Starting;
    store.observe(row.clone()).await.unwrap();
    let handle = RuntimeHandle {
        sandbox_id: sandbox,
        profile: profile.id,
        backend_ref: "verified-vm".into(),
    };
    row.handle = Some(handle.clone());
    row.sandbox.state = SandboxState::Running;
    store.observe(row).await.unwrap();
    store
        .finish_operations(sandbox, "create", OperationState::Succeeded, None)
        .await
        .unwrap();
    *backend.desktop_handle.lock().unwrap() = Some(handle);
    let wr = worker.router().unwrap();
    let private_task = tokio::spawn(async move { axum::serve(private, wr).await.unwrap() });
    let api = crate::api::router_with_desktop_origin(
        store.clone(),
        TOKEN,
        None,
        Some("https://desktop.example"),
    )
    .unwrap();
    let public_task = tokio::spawn(async move { axum::serve(public, api).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let path = format!("http://{public_addr}/v1/sandboxes/{sandbox}/desktop");
    for (resources, permissions) in [
        (KeyResources::All, [KeyPermission::Write].into()),
        (KeyResources::All, [KeyPermission::Execute].into()),
        (
            KeyResources::Sandboxes([sandbox].into()),
            [KeyPermission::Write, KeyPermission::Execute].into(),
        ),
    ] {
        let key = store
            .issue_api_key(
                &CreateApiKey {
                    resources,
                    permissions,
                    expires_at: Utc::now() + chrono::Duration::hours(1),
                },
                Uuid::new_v4(),
            )
            .await
            .unwrap();
        assert_eq!(
            client
                .post(&path)
                .bearer_auth(key.token)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        client
            .post(format!("{path}?port=5900"))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        client
            .post(&path)
            .bearer_auth(TOKEN)
            .json(&serde_json::json!({"host":"localhost"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    backend.wrong_desktop_banner.store(true, Ordering::SeqCst);
    assert_eq!(
        client
            .post(&path)
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        store.desktop_binding(sandbox).await.unwrap_err().code,
        ErrorCode::NotFound
    );
    backend.wrong_desktop_banner.store(false, Ordering::SeqCst);
    let d: WorkspaceDesktop = client
        .post(&path)
        .bearer_auth(TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(d.workspace_id, sandbox);
    assert_eq!(d.generation.get(), 1);
    let mut req = format!("ws://{public_addr}{}", d.socket_path())
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("authorization", format!("Bearer {TOKEN}").parse().unwrap());
    let (mut ws, response) = tokio_tungstenite::connect_async(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
    assert!(matches!(ws.next().await,Some(Ok(Message::Binary(bytes))) if bytes.as_ref()==BANNER));
    ws.send(Message::Binary(b"x".as_slice().into()))
        .await
        .unwrap();
    assert!(matches!(ws.next().await,Some(Ok(Message::Binary(bytes))) if bytes.as_ref()==b"x"));
    let cap = worker
        .admit_snapshot(sandbox, &intent(), "hibernate-current-desktop")
        .await
        .unwrap();
    assert_eq!(cap.snapshot.source_sandbox_id, sandbox);
    assert!(!matches!(
        tokio::time::timeout(Duration::from_secs(3), ws.next())
            .await
            .unwrap(),
        Some(Ok(Message::Binary(_)))
    ));
    assert_eq!(
        store.desktop_binding(sandbox).await.unwrap_err().code,
        ErrorCode::InvalidState
    );
    private_task.abort();
    public_task.abort();
    let _ = private_task.await;
    let _ = public_task.await;
    store.close().await;
    root.close().unwrap();
}
