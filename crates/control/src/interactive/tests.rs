use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

/// Simulate only the byte transport. Use real HTTP, upgrade and WebSocket codecs.
#[derive(Default)]
struct Guest(Mutex<HashMap<Uuid, Vec<u8>>>);
#[async_trait::async_trait]
impl Backend for Guest {
    async fn valid(&self) -> bool {
        true
    }
    async fn rpc(&self, request: PreviewRequest) -> Result<PreviewResponse, ApiError> {
        let mut open = self.0.lock().unwrap();
        Ok(match request {
            PreviewRequest::Ports => PreviewResponse::Ports { ports: vec![8080] },
            PreviewRequest::Open { port } => {
                assert_eq!(port, 8080);
                let stream = Uuid::new_v4();
                open.insert(stream, Vec::new());
                PreviewResponse::Opened { stream }
            }
            PreviewRequest::Exchange {
                stream,
                sequence,
                data_base64,
            } => {
                let buffer = open.get_mut(&stream).unwrap();
                buffer.extend(STANDARD.decode(data_base64).unwrap());
                let mut data = Vec::new();
                let mut eof = false;
                if buffer.starts_with(b"POST /save?test=1 ") && buffer.ends_with(b"message") {
                    let wire = String::from_utf8_lossy(buffer).to_lowercase();
                    assert!(wire.contains("host: localhost:8080"));
                    assert!(!wire.contains("cookie:") && !wire.contains("authorization:"));
                    data.extend_from_slice(b"HTTP/1.1 200 OK\r\nSet-Cookie: injected=x\r\nContent-Length: 5\r\n\r\nsaved");
                    eof = true;
                } else if buffer.starts_with(b"GET /socket ") && buffer.ends_with(b"\r\n\r\n") {
                    let wire = String::from_utf8_lossy(buffer);
                    let key = wire
                        .lines()
                        .find_map(|l| l.strip_prefix("sec-websocket-key: "))
                        .unwrap();
                    let accept = tokio_tungstenite::tungstenite::handshake::derive_accept_key(
                        key.as_bytes(),
                    );
                    data=format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").into_bytes();
                    buffer.clear();
                } else if buffer.starts_with(&[0x81, 0x82]) && buffer.len() == 8 {
                    assert_eq!([buffer[6] ^ buffer[2], buffer[7] ^ buffer[3]], *b"hi");
                    data = vec![0x81, 2, b'o', b'k'];
                    buffer.clear();
                }
                PreviewResponse::Data {
                    sequence,
                    data_base64: STANDARD.encode(data),
                    eof,
                }
            }
            PreviewRequest::Close { stream } => {
                open.remove(&stream);
                PreviewResponse::Closed
            }
        })
    }
}
#[tokio::test]
async fn one_time_browser_cookie_post_websocket_and_live_revocation() {
    let hub = Hub::loopback();
    let sandbox = Uuid::new_v4();
    let owner = Uuid::new_v4();
    let guest = Arc::new(Guest::default());
    let grant = hub
        .issue(
            sandbox,
            Some(owner),
            Utc::now() + chrono::Duration::seconds(60),
            CreatePreviewLink {
                port: 8080,
                ttl_seconds: 60,
            },
            guest.clone(),
        )
        .await
        .unwrap();
    assert!(hub.list(sandbox, Some(Uuid::new_v4())).unwrap().is_empty());
    let (origin, secret) = grant.url.split_once("/_goldenhoop/open#").unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    assert_eq!(client.get(origin).send().await.unwrap().status(), 403);
    let session = || {
        client
            .post(format!("{origin}/_goldenhoop/session"))
            .header("origin", origin)
            .header("x-goldenhoop-preview", secret)
    };
    let res = session().send().await.unwrap();
    assert_eq!(res.status(), 204);
    let cookie = res.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    assert_eq!(session().send().await.unwrap().status(), 403);
    for (name, value) in [
        ("origin", "http://other.invalid"),
        ("service-worker", "script"),
        ("host", "other.invalid"),
    ] {
        assert_eq!(
            client
                .get(origin)
                .header("cookie", cookie)
                .header(name, value)
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    let result = client
        .post(format!("{origin}/save?test=1"))
        .header("cookie", cookie)
        .bearer_auth("private")
        .body("message")
        .send()
        .await
        .unwrap();
    assert!(!result.headers().contains_key(header::SET_COOKIE));
    assert_eq!(result.text().await.unwrap(), "saved");
    let mut req = format!("{}/socket", origin.replace("http:", "ws:"))
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert(header::COOKIE, cookie.parse().unwrap());
    req.headers_mut()
        .insert(header::ORIGIN, origin.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    ws.send(Message::text("hi")).await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(4), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        Message::text("ok")
    );
    assert!(hub.revoke(sandbox, Some(Uuid::new_v4()), grant.id).is_err());
    hub.revoke(sandbox, Some(owner), grant.id).unwrap();
    let closed = timeout(Duration::from_secs(4), ws.next()).await.unwrap();
    assert!(!matches!(closed, Some(Ok(Message::Text(_)))));
    assert!(hub.list(sandbox, None).unwrap().is_empty());
}
