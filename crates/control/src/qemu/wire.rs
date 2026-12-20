//! No workload NIC is needed for console access or guest commands. KubeVirt
//! serial and VNC subresources are private to the controller, never public URLs.
use super::cluster::{VMI, uid};
use super::*;
use futures_util::{SinkExt, StreamExt};
use goldenhoop_protocol::{AGENT_RPC_FRAME_LIMIT, AgentReply, AgentRequest};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::time::timeout;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::{client::generate_key, derive_accept_key},
        protocol::{Role, WebSocketConfig},
    },
};
const WS_PROTOCOL: &str = "plain.kubevirt.io";
pub(super) type Socket = WebSocketStream<reqwest::Upgraded>;
fn lost() -> ApiError {
    unavailable("KubeVirt guest channel closed or timed out")
}
// Preserve the greeting for the existing relay while verifying it before
// recording display readiness. WebSocket messages may split the RFB banner.
async fn greeting<S>(socket: &mut WebSocketStream<S>) -> Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let expected = crate::desktop_relay::BANNER;
    let mut offset = 0;
    while offset < expected.len() {
        match socket.next().await {
            Some(Ok(Message::Binary(data)))
                if !data.is_empty() && expected[offset..].starts_with(&data) =>
            {
                offset += data.len();
            }
            Some(Ok(Message::Ping(_))) => socket.flush().await.map_err(|_| lost())?,
            Some(Ok(Message::Pong(_))) => (),
            _ => return Err(unavailable("Missing or unsupported QEMU display greeting")),
        }
    }
    Ok(())
}
impl Cluster {
    pub(super) async fn socket(&self, name: &str, expected: Uuid, channel: &str) -> Result<Socket> {
        self.namespace().await?;
        if !matches!(channel, "vnc" | "console") || !label(name) {
            return Err(invalid("Unknown guest endpoint"));
        }
        let check = || async {
            let current = self.get(VMI, name).await?.ok_or_else(missing)?;
            if uid(&current)? != expected
                || !cluster::check_label(&current, cluster::PREFIX, self.config.installation)
                || current["status"]["phase"] != "Running"
                || !current["metadata"]["deletionTimestamp"].is_null()
            {
                return Err(conflict("QEMU guest was replaced or is no longer running"));
            }
            Ok(())
        };
        check().await?;
        let path = format!(
            "/apis/subresources.kubevirt.io/v1/namespaces/{}/virtualmachineinstances/{name}/{channel}",
            self.config.namespace
        );
        let key = generate_key();
        let response = timeout(
            Duration::from_secs(12),
            self.request(reqwest::Method::GET, &path)?
                .header("Connection", "Upgrade")
                .header("Upgrade", "websocket")
                .header("Sec-WebSocket-Version", "13")
                .header("Sec-WebSocket-Key", &key)
                .header("Sec-WebSocket-Protocol", WS_PROTOCOL)
                .send(),
        )
        .await
        .map_err(|_| lost())?
        .map_err(|_| lost())?;
        if response.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS
            || response
                .headers()
                .get("sec-websocket-accept")
                .and_then(|v| v.to_str().ok())
                != Some(derive_accept_key(key.as_bytes()).as_str())
            || response
                .headers()
                .get("sec-websocket-protocol")
                .is_none_or(|p| p != WS_PROTOCOL)
        {
            return Err(unavailable("KubeVirt console upgrade refused"));
        }
        let transport = response.upgrade().await.map_err(|_| lost())?;
        check().await?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(AGENT_RPC_FRAME_LIMIT))
            .max_frame_size(Some(AGENT_RPC_FRAME_LIMIT));
        Ok(WebSocketStream::from_raw_socket(transport, Role::Client, Some(config)).await)
    }
    pub(super) async fn display(&self, name: &str, id: Uuid) -> Result<DuplexStream> {
        let mut socket = self.socket(name, id, "vnc").await?;
        timeout(Duration::from_secs(6), greeting(&mut socket))
            .await
            .map_err(|_| lost())??;
        let (app, mut io) = tokio::io::duplex(128 * 1024);
        io.write_all(crate::desktop_relay::BANNER)
            .await
            .map_err(|_| lost())?;
        tokio::spawn(async move {
            let mut bytes = vec![0; 32 * 1024];
            loop {
                tokio::select! {
                    part=socket.next()=>match part{
                        Some(Ok(Message::Binary(data)))=>if io.write_all(&data).await.is_err(){break},
                        Some(Ok(Message::Ping(_)))=>if socket.flush().await.is_err(){break},
                        Some(Ok(Message::Pong(_)))=>(),
                        _=>break,
                    },
                    read=io.read(&mut bytes)=>match read{
                        Ok(n) if n>0=>if socket.send(Message::binary(bytes[..n].to_vec())).await.is_err(){break},
                        _=>break,
                    }
                }
            }
        });
        Ok(app)
    }
    /// Replies must echo a fresh nonce. A lost command reply is ambiguous
    /// and must be reconciled by execution ID, never replayed implicitly.
    pub(super) async fn exchange(
        &self,
        name: &str,
        id: Uuid,
        request: &AgentRequest,
    ) -> Result<AgentReply> {
        let mut socket = self.socket(name, id, "console").await?;
        Self::message(&mut socket, request).await
    }
    pub(super) async fn message(socket: &mut Socket, request: &AgentRequest) -> Result<AgentReply> {
        let nonce = Uuid::new_v4();
        let mut data = serde_json::to_vec(&json!({"nonce":nonce,"request":request}))
            .map_err(|_| invalid("Cannot encode guest command"))?;
        if data.len() + 2 > AGENT_RPC_FRAME_LIMIT {
            return Err(invalid("Guest frame exceeds limit"));
        }
        // Drop any partial line left by an interrupted write.
        data.insert(0, b'\n');
        data.push(b'\n');
        for chunk in data.chunks(32 * 1024) {
            socket
                .send(Message::binary(chunk.to_vec()))
                .await
                .map_err(|_| lost())?;
        }
        let mut buf = Vec::new();
        while let Some(msg) = socket.next().await {
            match msg.map_err(|_| lost())? {
                Message::Binary(bytes) => {
                    for byte in bytes {
                        if byte == b'\n' {
                            if let Ok(packet) = serde_json::from_slice::<Envelope>(&buf)
                                && packet.nonce == nonce
                            {
                                return Ok(packet.reply);
                            }
                            buf.clear()
                        } else if buf.len() < AGENT_RPC_FRAME_LIMIT {
                            buf.push(byte)
                        } else {
                            return Err(invalid("Guest response exceeds limit"));
                        }
                    }
                }
                Message::Ping(_) => socket.flush().await.map_err(|_| lost())?,
                Message::Pong(_) => (),
                _ => break,
            }
        }
        Err(lost())
    }
}
#[derive(Deserialize)]
struct Envelope {
    nonce: Uuid,
    reply: AgentReply,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn fragmented_greeting_is_verified_before_display_admission() {
        for (end, ok) in [
            (b"003.008\n".as_slice(), true),
            (b"003.003\n".as_slice(), false),
            (b"003.008".as_slice(), false),
        ] {
            let (a, b) = tokio::io::duplex(512);
            let mut client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
            let mut server = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
            server
                .send(Message::binary(b"RFB ".as_slice()))
                .await
                .unwrap();
            server.send(Message::binary(end)).await.unwrap();
            drop(server);
            assert_eq!(greeting(&mut client).await.is_ok(), ok);
        }
    }
}
