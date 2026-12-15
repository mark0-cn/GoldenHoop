//! Bounded binary RFB forwarding. There is no hostname, port, or generic proxy operation on the wire.
use std::{future::Future, io, time::Duration};

use axum::{
    body::Bytes,
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
};
use futures_util::{SinkExt, StreamExt};
use goldenhoop_protocol::WorkspaceDesktop;
use serde::Serialize;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::{Instant, timeout},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Error as WsError, Message as PeerMessage, error::ProtocolError, protocol::WebSocketConfig,
    },
};

pub(crate) const PRIVATE_PROTOCOL: &str = "goldenhoop-rfb-v1";
pub(crate) const BANNER: &[u8; 12] = b"RFB 003.008\n";
// A loopback VNC server may inspect the client for a WebSocket preface
// before sending the RFB greeting. Include the supervised Pod round trips.
pub(crate) const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
const FRAME: usize = 64 * 1024;
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const AUTH_INTERVAL: Duration = Duration::from_millis(500);
const IDLE: Duration = Duration::from_secs(300);

pub(crate) fn bounded(ws: WebSocketUpgrade) -> WebSocketUpgrade {
    ws.max_frame_size(FRAME)
        .max_message_size(FRAME)
        .write_buffer_size(0)
        .max_write_buffer_size(2 * FRAME)
}

pub(crate) fn client_limits() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_frame_size(Some(FRAME))
        .max_message_size(Some(FRAME))
        .write_buffer_size(0)
        .max_write_buffer_size(2 * FRAME)
}

pub(crate) trait DesktopIo: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> DesktopIo for T {}

pub(crate) enum Endpoint {
    Socket(WebSocket),
    Peer(WebSocketStream<TcpStream>),
    Guest {
        io: Box<dyn DesktopIo>,
        read_buf: Box<[u8; 32768]>,
    },
}

enum Packet {
    Data(Bytes),
    Control,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Hop {
    ApiWorker,
    WorkerGuest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Direction {
    ClientToBackend,
    BackendToClient,
    Session,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reason {
    AuthorizationRejected,
    AuthorizationTimeout,
    ReadEof,
    PeerClose,
    PeerReset,
    ProtocolError,
    ReadError,
    ReadTimeout,
    WriteError,
    WriteTimeout,
    RateLimit,
    Idle,
    SnapshotDrain,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RelayEnd {
    direction: Direction,
    reason: Reason,
}

impl RelayEnd {
    pub(crate) fn session(reason: Reason) -> Self {
        Self {
            direction: Direction::Session,
            reason,
        }
    }
    pub(crate) fn revoked(&self) -> bool {
        matches!(
            self.reason,
            Reason::AuthorizationRejected | Reason::AuthorizationTimeout
        )
    }
    pub(crate) fn record(&self, hop: Hop, binding: WorkspaceDesktop) {
        // Neither transport errors nor WebSocket close reasons are safe log fields.
        // They can contain data supplied by the peer.
        use io::Write;
        let event = serde_json::json!({
            "event": "desktop_relay_closed", "at_unix_ms": chrono::Utc::now().timestamp_millis(),
            "hop": hop, "direction": self.direction,
            "reason": self.reason, "workspace_id": binding.workspace_id, "generation": binding.generation,
        });
        let _ = writeln!(io::stderr().lock(), "{event}");
    }
}

fn read_io(e: &io::Error) -> Reason {
    match e.kind() {
        io::ErrorKind::UnexpectedEof => Reason::ReadEof,
        io::ErrorKind::TimedOut => Reason::ReadTimeout,
        io::ErrorKind::ConnectionReset => Reason::PeerReset,
        _ => Reason::ReadError,
    }
}
fn read_ws(e: &WsError) -> Reason {
    match e {
        WsError::AlreadyClosed | WsError::ConnectionClosed => Reason::PeerClose,
        WsError::Protocol(ProtocolError::ResetWithoutClosingHandshake) => Reason::PeerReset,
        WsError::Capacity(_) | WsError::Protocol(_) | WsError::Utf8(_) => Reason::ProtocolError,
        WsError::Io(e) => read_io(e),
        _ => Reason::ReadError,
    }
}

async fn check_auth(check: impl Future<Output = bool>) -> Result<(), Reason> {
    match timeout(AUTH_INTERVAL, check).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(Reason::AuthorizationRejected),
        Err(_) => Err(Reason::AuthorizationTimeout),
    }
}

pub(crate) async fn send_banner(socket: &mut WebSocket) -> Result<(), RelayEnd> {
    let result = timeout(
        WRITE_TIMEOUT,
        socket.send(Message::Binary(Bytes::from_static(BANNER))),
    )
    .await;
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(RelayEnd {
            direction: Direction::BackendToClient,
            reason: Reason::WriteError,
        }),
        Err(_) => Err(RelayEnd {
            direction: Direction::BackendToClient,
            reason: Reason::WriteTimeout,
        }),
    }
}

impl Endpoint {
    pub(crate) fn guest(io: Box<dyn DesktopIo>) -> Self {
        Self::Guest {
            io,
            read_buf: Box::new([0; 32768]),
        }
    }
    async fn receive(&mut self) -> Result<Packet, Reason> {
        match self {
            Self::Socket(ws) => match ws.recv().await.ok_or(Reason::ReadEof)?.map_err(|e| {
                e.into_inner()
                    .downcast_ref::<WsError>()
                    .map_or(Reason::ReadError, read_ws)
            })? {
                Message::Binary(b) => Ok(Packet::Data(b)),
                Message::Ping(_) | Message::Pong(_) => Ok(Packet::Control),
                Message::Close(_) => Err(Reason::PeerClose),
                Message::Text(_) => Err(Reason::ProtocolError),
            },
            Self::Peer(ws) => match ws
                .next()
                .await
                .ok_or(Reason::ReadEof)?
                .map_err(|e| read_ws(&e))?
            {
                PeerMessage::Binary(b) => Ok(Packet::Data(b)),
                PeerMessage::Ping(_) | PeerMessage::Pong(_) => Ok(Packet::Control),
                PeerMessage::Close(_) => Err(Reason::PeerClose),
                PeerMessage::Text(_) | PeerMessage::Frame(_) => Err(Reason::ProtocolError),
            },
            Self::Guest { io, read_buf } => {
                let n = io.read(&mut read_buf[..]).await.map_err(|e| read_io(&e))?;
                if n == 0 {
                    return Err(Reason::ReadEof);
                }
                Ok(Packet::Data(Bytes::copy_from_slice(&read_buf[..n])))
            }
        }
    }
    async fn send(&mut self, bytes: Bytes) -> Result<(), Reason> {
        timeout(WRITE_TIMEOUT, async {
            match self {
                Self::Socket(ws) => ws
                    .send(Message::Binary(bytes))
                    .await
                    .map_err(|_| Reason::WriteError),
                Self::Peer(ws) => ws
                    .send(PeerMessage::Binary(bytes))
                    .await
                    .map_err(|_| Reason::WriteError),
                Self::Guest { io, .. } => io.write_all(&bytes).await.map_err(|e| {
                    if e.kind() == io::ErrorKind::TimedOut {
                        Reason::WriteTimeout
                    } else {
                        Reason::WriteError
                    }
                }),
            }
        })
        .await
        .map_err(|_| Reason::WriteTimeout)?
    }
}

#[derive(Default)]
struct Rate {
    frames: u32,
    bytes: usize,
    since: Option<Instant>,
}
impl Rate {
    fn allow(&mut self, bytes: usize, now: Instant) -> bool {
        if self
            .since
            .is_none_or(|since| now.duration_since(since) >= Duration::from_secs(1))
        {
            *self = Self {
                since: Some(now),
                ..Self::default()
            };
        }
        self.frames += 1;
        self.bytes += bytes;
        self.frames <= 1024 && self.bytes <= 16 * 1024 * 1024
    }
}
/// Writes and authorization both fail closed on timeout;
/// flow control holds at most one frame per direction. Pings cannot keep an idle desktop open.
pub(crate) async fn bridge<F, Fut>(mut a: Endpoint, mut b: Endpoint, mut authorized: F) -> RelayEnd
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let mut activity = Instant::now();
    let mut rates = [Rate::default(), Rate::default()];
    let mut check = tokio::time::interval(AUTH_INTERVAL);
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let (incoming, other, rate, direction) = tokio::select! {
            biased;
            _=check.tick()=>{
                if let Err(reason) = check_auth(authorized()).await {return RelayEnd::session(reason);}
                if activity.elapsed()>=IDLE{return RelayEnd::session(Reason::Idle);}
                continue
            },
            item=a.receive()=>(item,&mut b,0,Direction::ClientToBackend),
            item=b.receive()=>(item,&mut a,1,Direction::BackendToClient)
        };
        let packet = match incoming {
            Ok(packet) => packet,
            Err(reason) => return RelayEnd { direction, reason },
        };
        let now = Instant::now();
        let bytes = match &packet {
            Packet::Data(b) => b.len(),
            Packet::Control => 0,
        };
        if !rates[rate].allow(bytes, now) {
            return RelayEnd {
                direction,
                reason: Reason::RateLimit,
            };
        }
        if let Packet::Data(bytes) = packet {
            if bytes.is_empty() {
                continue;
            }
            // Recheck at every human input as well as periodically when idle or sending screen updates.
            if rate == 0
                && let Err(reason) = check_auth(authorized()).await
            {
                return RelayEnd { direction, reason };
            }
            if let Err(reason) = other.send(bytes).await {
                return RelayEnd { direction, reason };
            }
            activity = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream_pair() -> (Endpoint, tokio::io::DuplexStream) {
        let (io, peer) = tokio::io::duplex(32);
        (Endpoint::guest(Box::new(io)), peer)
    }

    #[tokio::test]
    async fn desktop_relay_distinguishes_failed_authorization_from_its_deadline() {
        let (a, _client) = stream_pair();
        let (b, _guest) = stream_pair();
        assert_eq!(
            bridge(a, b, || async { false }).await,
            RelayEnd::session(Reason::AuthorizationRejected)
        );
        let (a, _client) = stream_pair();
        let (b, _guest) = stream_pair();
        let timed_out = bridge(a, b, std::future::pending).await;
        assert_eq!(timed_out, RelayEnd::session(Reason::AuthorizationTimeout));
        assert!(timed_out.revoked());
    }

    #[tokio::test]
    async fn desktop_relay_reports_guest_eof_and_client_write_backpressure_separately() {
        let (a, _client) = stream_pair();
        let (b, guest) = stream_pair();
        drop(guest);
        let end = bridge(a, b, || async { true }).await;
        assert_eq!(
            end,
            RelayEnd {
                direction: Direction::BackendToClient,
                reason: Reason::ReadEof
            }
        );
        assert!(!end.revoked());

        let (a, mut client) = stream_pair();
        let (io, _blocked_guest) = tokio::io::duplex(1);
        client.write_all(b"hello").await.unwrap();
        let end = bridge(a, Endpoint::guest(Box::new(io)), || async { true }).await;
        assert_eq!(
            end,
            RelayEnd {
                direction: Direction::ClientToBackend,
                reason: Reason::WriteTimeout
            }
        );
        assert!(!end.revoked());
    }

    #[tokio::test]
    async fn desktop_relay_reports_protocol_violations_without_peer_text() {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (incoming, client) = tokio::join!(
            listener.accept(),
            TcpStream::connect(listener.local_addr().unwrap())
        );
        let mut peer =
            WebSocketStream::from_raw_socket(incoming.unwrap().0, Role::Server, None).await;
        let client = WebSocketStream::from_raw_socket(client.unwrap(), Role::Client, None).await;
        peer.send(PeerMessage::Text("untrusted diagnostic".into()))
            .await
            .unwrap();
        let (a, _browser) = stream_pair();
        let end = bridge(a, Endpoint::Peer(client), || async { true }).await;
        assert_eq!(
            end,
            RelayEnd {
                direction: Direction::BackendToClient,
                reason: Reason::ProtocolError
            }
        );
    }

    #[test]
    fn desktop_limits_count_control_frames_and_bound_bytes_in_each_window() {
        let now = Instant::now();
        let mut control = Rate::default();
        for _ in 0..1024 {
            assert!(control.allow(0, now));
        }
        assert!(!control.allow(0, now));
        assert!(control.allow(0, now + Duration::from_secs(1)));
        let mut data = Rate::default();
        for _ in 0..256 {
            assert!(data.allow(FRAME, now));
        }
        assert!(!data.allow(1, now));
        assert!(data.allow(1, now + Duration::from_secs(1)));
    }
}
