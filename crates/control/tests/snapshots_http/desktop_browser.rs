//! Disposable SQLite and HTTP fixture driven by tests/desktop_browser_contract.py.
//! The sandbox observation and the RFB framebuffer are synthetic. The public router and viewer are real.
use super::*;
use axum::{
    extract::{
        Request as Incoming, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::header,
    middleware::{self, Next},
    response::Response,
    routing::get,
};
use std::{collections::VecDeque, time::Duration};
use tokio::io::AsyncReadExt;

async fn record(request: Incoming, next: Next) -> Response {
    let headers = request.headers();
    let mut event = json!({
        "path": request.uri().path(), "query": request.uri().query().is_some(),
        "method": request.method().as_str(), "authorization": headers.contains_key(header::AUTHORIZATION),
        "cookie": headers.contains_key(header::COOKIE), "upgrade": headers.contains_key(header::UPGRADE),
        "origin": headers.get(header::ORIGIN).and_then(|value| value.to_str().ok()),
    });
    let response = next.run(request).await;
    event["status"] = json!(response.status().as_u16());
    println!("GH_BROWSER_EVENT {event}");
    response
}

async fn receive(ws: &mut WebSocket, pending: &mut VecDeque<u8>, size: usize) -> Vec<u8> {
    while pending.len() < size {
        match ws.recv().await.expect("RFB client closed").unwrap() {
            Message::Binary(data) => pending.extend(data.iter().copied()),
            frame => panic!("unexpected RFB frame: {frame:?}"),
        }
        assert!(pending.len() <= 65536);
    }
    pending.drain(..size).collect()
}

async fn send(ws: &mut WebSocket, bytes: &[u8]) {
    ws.send(Message::Binary(bytes.to_vec().into()))
        .await
        .unwrap();
}

#[derive(Clone, Copy)]
enum Frame {
    Pixel,
    Desktop,
    Disconnect,
}

async fn framebuffer(
    mut ws: WebSocket,
    frame: Frame,
    mut release: tokio::sync::watch::Receiver<u8>,
) {
    let mut queue = VecDeque::new();
    let banner = b"RFB 003.008\n";
    send(&mut ws, banner).await;
    assert_eq!(receive(&mut ws, &mut queue, 12).await, banner);
    send(&mut ws, &[1, 1]).await; // One security type: None on this authenticated fixture leg.
    assert_eq!(receive(&mut ws, &mut queue, 1).await, [1]);
    send(&mut ws, &[0; 4]).await;
    receive(&mut ws, &mut queue, 1).await; // ClientInit
    let (w, h): (u16, u16) = if matches!(frame, Frame::Pixel) {
        (4, 3)
    } else {
        (1024, 768)
    };
    let mut server_init = w.to_be_bytes().to_vec();
    server_init.extend_from_slice(&h.to_be_bytes());
    server_init.extend_from_slice(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
    server_init.extend_from_slice(&4u32.to_be_bytes());
    server_init.extend_from_slice(b"test");
    send(&mut ws, &server_init).await;

    let mut shifts = [16, 8, 0];
    let mut big_endian = false;
    loop {
        match receive(&mut ws, &mut queue, 1).await[0] {
            0 => {
                // SetPixelFormat
                let format = receive(&mut ws, &mut queue, 19).await;
                assert_eq!(format[3], 32);
                assert_eq!(format[6], 1);
                assert_eq!(&format[7..13], &[0, 255, 0, 255, 0, 255]);
                shifts.copy_from_slice(&format[13..16]);
                big_endian = format[5] != 0;
            }
            2 => {
                // SetEncodings
                let header = receive(&mut ws, &mut queue, 3).await;
                let count = u16::from_be_bytes([header[1], header[2]]);
                assert!(count < 256);
                receive(&mut ws, &mut queue, usize::from(count) * 4).await;
            }
            3 => {
                // FramebufferUpdateRequest
                receive(&mut ws, &mut queue, 9).await;
                break;
            }
            kind => panic!("unexpected RFB initialization message {kind}"),
        }
    }
    let updates = if matches!(frame, Frame::Desktop) {
        2
    } else {
        1
    };
    for sequence in 0..updates {
        // Private stdin releases this gate only after the real browser reported
        // 101 + Connected. No timing assumptions about the machine are needed.
        if !matches!(frame, Frame::Pixel)
            && (release.wait_for(|&ready| ready > sequence).await.is_err()
                || matches!(frame, Frame::Disconnect))
        {
            return;
        }
        let mut update = vec![0, 0, 0, 1, 0, 0, 0, 0];
        update.extend_from_slice(&w.to_be_bytes());
        update.extend_from_slice(&h.to_be_bytes());
        update.extend_from_slice(&[0; 4]); // one raw RFB rectangle
        for y in 0..h {
            for x in 0..w {
                let rgb = [
                    27 + u32::from(x / 8),
                    149 + u32::from(y / 8),
                    215 - 30 * u32::from(sequence),
                ];
                let pixel = (rgb[0] << shifts[0]) | (rgb[1] << shifts[1]) | (rgb[2] << shifts[2]);
                let bytes = if big_endian {
                    pixel.to_be_bytes()
                } else {
                    pixel.to_le_bytes()
                };
                update.extend_from_slice(&bytes);
            }
        }
        for chunk in update.chunks(32 * 1024) {
            send(&mut ws, chunk).await;
        }
    }
    while matches!(
        ws.recv().await,
        Some(Ok(Message::Binary(_) | Message::Pong(_) | Message::Ping(_)))
    ) {}
}

async fn synthetic_worker(
    store: Store,
    desktop: WorkspaceDesktop,
    profile: RuntimeProfile,
    frame: Frame,
    release: tokio::sync::watch::Receiver<u8>,
) -> Server {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let registration = WorkerRegistration {
        id: Uuid::new_v4(),
        endpoint: format!("http://{}/", listener.local_addr().unwrap()),
        token: Uuid::new_v4().simple().to_string(),
        heartbeat: Utc::now(),
        profiles: vec![profile],
    };
    let path = format!(
        "/internal/desktops/{}/{}/{}/{}",
        desktop.workspace_id, desktop.generation, desktop.sandbox_id, registration.id
    );
    let bearer = format!("Bearer {}", registration.token);
    let worker = Router::new().route(
        &path,
        get(move |headers: HeaderMap, upgrade: WebSocketUpgrade| {
            let release = release.clone();
            async move {
                assert_eq!(headers[header::AUTHORIZATION], bearer);
                assert_eq!(headers[header::SEC_WEBSOCKET_PROTOCOL], "goldenhoop-rfb-v1");
                upgrade
                    .protocols(["goldenhoop-rfb-v1"])
                    .on_upgrade(move |ws| framebuffer(ws, frame, release))
            }
        }),
    );
    store.register_worker(&registration).await.unwrap();
    Server(tokio::spawn(async move {
        let heartbeat = async {
            let mut registration = registration;
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                registration.heartbeat = Utc::now();
                store.register_worker(&registration).await.unwrap();
            }
        };
        tokio::select! {
            result = axum::serve(listener, worker).into_future() => result.unwrap(),
            () = heartbeat => {}
        }
    }))
}

#[tokio::test]
#[ignore = "requires the interactive Edge/Chromium browser contract driver"]
async fn serve() {
    assert_eq!(
        std::env::var("GOLDENHOOP_BROWSER_FIXTURE").as_deref(),
        Ok("1")
    );
    let store = Store::memory().await.unwrap();
    let profile = RuntimeProfile {
        id: "local-firecracker".into(),
        ..profile()
    };
    let workspace = source_with_profile(&store, "browser-source", &profile).await;
    store
        .finish_operations(workspace, "create", OperationState::Succeeded, None)
        .await
        .unwrap();
    let stored = store.sandbox(workspace).await.unwrap();
    let desktop = store
        .register_verified_desktop_binding(workspace, stored.handle.as_ref().unwrap())
        .await
        .unwrap();
    let (release, gate) = tokio::sync::watch::channel(0u8);
    let frame = match std::env::var("GOLDENHOOP_BROWSER_RFB").as_deref() {
        Ok("0") => None,
        Ok("1") => Some(Frame::Pixel),
        Ok("desktop") => Some(Frame::Desktop),
        Ok("disconnect") => Some(Frame::Disconnect),
        _ => panic!("unknown private fixture mode"),
    };
    let worker = match frame {
        Some(frame) => Some(synthetic_worker(store.clone(), desktop, profile, frame, gate).await),
        None => None,
    };
    let scoped = store
        .issue_api_key(
            &CreateApiKey {
                permissions: [KeyPermission::Read, KeyPermission::Execute].into(),
                resources: KeyResources::Sandboxes([workspace].into()),
                expires_at: Utc::now() + chrono::Duration::minutes(5),
            },
            Uuid::new_v4(),
        )
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = api::router_with_desktop_origin(
        store.clone(),
        &Uuid::new_v4().simple().to_string(),
        None,
        Some(&origin),
    )
    .unwrap()
    .merge(
        api::desktop_asset_routes(std::path::Path::new(
            &std::env::var_os("GH_DESKTOP_ASSETS").expect("the production noVNC asset bundle"),
        ))
        .unwrap(),
    )
    .layer(middleware::from_fn(record));
    // Only the harness reads this private stdout pipe. Browser requests never receive this key.
    println!(
        "GH_BROWSER_READY {}",
        json!({"origin":origin, "binding":desktop, "issuer":scoped.token})
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(240), async move {
                let mut input = tokio::io::stdin();
                while let Ok(b'f') = input.read_u8().await {
                    release.send_modify(|n| *n = n.saturating_add(1));
                }
            })
            .await;
        })
        .await
        .unwrap();
    drop(worker);
    store.close().await;
}
