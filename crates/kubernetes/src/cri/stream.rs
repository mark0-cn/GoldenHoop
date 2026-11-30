//! CRI v4 remote-command WebSocket for a single newline-framed agent call.
//! An exec token from a trusted socket never leaves the node worker.
use std::net::{Ipv4Addr, SocketAddrV4};

use futures_util::{SinkExt, StreamExt};
use goldenhoop_protocol::AgentReply;
use serde::Deserialize;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    client_async_with_config,
    tungstenite::{
        Message,
        client::IntoClientRequest,
        http::{HeaderValue, header::SEC_WEBSOCKET_PROTOCOL},
        protocol::WebSocketConfig,
    },
};

use crate::NodeExecError;

// Same envelope as the in-sandbox agent. Multiple smaller WebSocket
// messages avoid turning a single file RPC into an unbounded message.
pub(crate) use goldenhoop_protocol::AGENT_RPC_FRAME_LIMIT as AGENT_FRAME_LIMIT;
const CHUNK: usize = 64 * 1024;
const STATUS_LIMIT: usize = 4096;
const V4: &str = "v4.channel.k8s.io";

struct Endpoint<'a> {
    port: u16,
    token: &'a str,
}

fn endpoint(url: &str) -> Result<Endpoint<'_>, NodeExecError> {
    let (port, token) = url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|suffix| suffix.split_once("/exec/"))
        .ok_or(NodeExecError::RuntimeIdentity)?;
    let parsed: u16 = port.parse().map_err(|_| NodeExecError::RuntimeIdentity)?;
    if parsed == 0
        || parsed.to_string() != port
        || !(8..=128).contains(&token.len())
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(NodeExecError::RuntimeIdentity);
    }
    Ok(Endpoint {
        port: parsed,
        token,
    })
}

#[derive(Deserialize)]
struct TerminalStatus {
    status: String,
    reason: Option<String>,
    details: Option<serde_json::Value>,
    code: Option<i32>,
}

pub(crate) async fn consume_agent_stream(
    uri: &str,
    input: &[u8],
) -> Result<AgentReply, NodeExecError> {
    if input.is_empty() || input.len() >= AGENT_FRAME_LIMIT || input.contains(&b'\n') {
        return Err(NodeExecError::Intent);
    }
    let Endpoint { port, token } = endpoint(uri)?;
    // No URL-based dialer, proxies, redirects, or pod-supplied address.
    let socket = TcpStream::connect(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|_| NodeExecError::Unconfirmed)?;
    let mut request = format!("ws://127.0.0.1:{port}/exec/{token}")
        .into_client_request()
        .map_err(|_| NodeExecError::Unconfirmed)?;
    request
        .headers_mut()
        .insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static(V4));
    let config = WebSocketConfig::default()
        .max_frame_size(Some(4 * CHUNK))
        .max_message_size(Some(4 * CHUNK));
    let (mut stream, response) = client_async_with_config(request, socket, Some(config))
        .await
        .map_err(|_| NodeExecError::Unconfirmed)?;
    if response
        .headers()
        .get(SEC_WEBSOCKET_PROTOCOL)
        .and_then(|v| v.to_str().ok())
        != Some(V4)
    {
        return Err(NodeExecError::Unconfirmed);
    }
    for chunk in input.chunks(CHUNK) {
        let mut packet = Vec::with_capacity(chunk.len() + 1);
        packet.push(0);
        packet.extend_from_slice(chunk);
        stream
            .send(Message::Binary(packet.into()))
            .await
            .map_err(|_| NodeExecError::Unconfirmed)?;
    }
    // The agent consumes a line. The CRI v4 stream has no stdin half-close.
    stream
        .send(Message::Binary(vec![0, b'\n'].into()))
        .await
        .map_err(|_| NodeExecError::Unconfirmed)?;
    let mut reply = Vec::new();
    while let Some(message) = stream.next().await {
        match message.map_err(|_| NodeExecError::Unconfirmed)? {
            Message::Binary(bytes) => match bytes.split_first() {
                Some((&1, stdout))
                    if reply.len().saturating_add(stdout.len()) <= AGENT_FRAME_LIMIT =>
                {
                    reply.extend_from_slice(stdout);
                }
                Some((&1, _)) => return Err(NodeExecError::OutputLimit),
                Some((&2, [])) => {}
                Some((&3, terminal)) if terminal.len() <= STATUS_LIMIT => {
                    let status: TerminalStatus =
                        serde_json::from_slice(terminal).map_err(|_| NodeExecError::Unconfirmed)?;
                    if status.status != "Success"
                        || status.reason.is_some()
                        || status.details.is_some()
                        || status.code.is_some_and(|code| code != 0)
                    {
                        return Err(NodeExecError::Unconfirmed);
                    }
                    let frame = reply
                        .strip_suffix(b"\n")
                        .filter(|r| !r.contains(&b'\n'))
                        .ok_or(NodeExecError::Unconfirmed)?;
                    return serde_json::from_slice(frame).map_err(|_| NodeExecError::Unconfirmed);
                }
                _ => return Err(NodeExecError::Unconfirmed),
            },
            Message::Ping(_) | Message::Pong(_) => {}
            _ => return Err(NodeExecError::Unconfirmed),
        }
    }
    Err(NodeExecError::Unconfirmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

    #[test]
    fn literal_loopback_and_one_opaque_exec_path() {
        assert!(endpoint("http://127.0.0.1:1234/exec/aBcd-_01").is_ok());
        for url in [
            "http://localhost:1234/exec/aBcd-_01",
            "http://127.0.0.1:0/exec/aBcd-_01",
            "http://127.0.0.1:1234/exec/aBcd-_01/attach",
            "http://127.0.0.1:1234/exec/aBcd-_01?next=x",
            "http://127.0.0.1:1234/exec/aBcd%2f01",
            "http://127.0.0.1:1234@127.0.0.1/exec/aBcd-_01",
        ] {
            assert!(endpoint(url).is_err(), "{url}");
        }
    }

    #[tokio::test]
    async fn complete_agent_frame_without_native_status_is_unconfirmed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/exec/abcdef_1", listener.local_addr().unwrap());
        let worker = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            // The tungstenite callback fixes the rejection response type.
            #[allow(clippy::result_large_err)]
            let mut stream =
                tokio_tungstenite::accept_hdr_async(socket, |_: &Request, mut reply: Response| {
                    reply
                        .headers_mut()
                        .insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static(V4));
                    Ok(reply)
                })
                .await
                .unwrap();
            for expected in [
                b"\x00{\"method\":\"ping\"}".as_slice(),
                b"\x00\n".as_slice(),
            ] {
                assert_eq!(
                    stream.next().await.unwrap().unwrap().into_data().as_ref(),
                    expected
                );
            }
            stream.send(Message::Binary(b"\x01{\"status\":\"success\",\"data\":{\"kind\":\"pong\",\"value\":{\"version\":\"fixture\"}}}\n".to_vec().into())).await.unwrap();
            stream.close(None).await.unwrap();
        });
        assert!(matches!(
            tokio::time::timeout(
                std::time::Duration::from_secs(3),
                consume_agent_stream(&url, br#"{"method":"ping"}"#)
            )
            .await
            .unwrap(),
            Err(NodeExecError::Unconfirmed)
        ));
        worker.await.unwrap();
    }
}
