//! Bounded binary RFB forwarding. There is no hostname, port, or generic proxy operation on the wire.
use std::{future::Future, time::Duration};

use axum::{
    body::Bytes,
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
};
use futures_util::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::{Instant, timeout},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message as PeerMessage, protocol::WebSocketConfig},
};

pub(crate) const PRIVATE_PROTOCOL: &str = "goldenhoop-rfb-v1";
pub(crate) const BANNER: &[u8; 12] = b"RFB 003.008\n";
pub(crate) const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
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
impl Endpoint {
    pub(crate) fn guest(io: Box<dyn DesktopIo>) -> Self {
        Self::Guest {
            io,
            read_buf: Box::new([0; 32768]),
        }
    }
    async fn receive(&mut self) -> Option<Packet> {
        match self {
            Self::Socket(ws) => match ws.recv().await?.ok()? {
                Message::Binary(b) => Some(Packet::Data(b)),
                Message::Ping(_) | Message::Pong(_) => Some(Packet::Control),
                _ => None,
            },
            Self::Peer(ws) => match ws.next().await?.ok()? {
                PeerMessage::Binary(b) => Some(Packet::Data(b)),
                PeerMessage::Ping(_) | PeerMessage::Pong(_) => Some(Packet::Control),
                _ => None,
            },
            Self::Guest { io, read_buf } => {
                let n = io.read(&mut read_buf[..]).await.ok()?;
                if n == 0 {
                    return None;
                }
                Some(Packet::Data(Bytes::copy_from_slice(&read_buf[..n])))
            }
        }
    }
    async fn send(&mut self, bytes: Bytes) -> bool {
        timeout(WRITE_TIMEOUT, async {
            match self {
                Self::Socket(ws) => ws.send(Message::Binary(bytes)).await.is_ok(),
                Self::Peer(ws) => ws.send(PeerMessage::Binary(bytes)).await.is_ok(),
                Self::Guest { io, .. } => io.write_all(&bytes).await.is_ok(),
            }
        })
        .await
        .unwrap_or(false)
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
/// Returns true when access lapsed. Writes and authorization both fail closed on timeout;
/// flow control holds at most one frame per direction. Pings cannot keep an idle desktop open.
pub(crate) async fn bridge<F, Fut>(mut a: Endpoint, mut b: Endpoint, mut authorized: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let mut activity = Instant::now();
    let mut rates = [Rate::default(), Rate::default()];
    let mut check = tokio::time::interval(AUTH_INTERVAL);
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let (incoming, other, rate) = tokio::select! {
            biased;
            _=check.tick()=>{
                if !timeout(AUTH_INTERVAL,authorized()).await.unwrap_or(false){return true;}
                if activity.elapsed()>=IDLE{break;}
                continue
            },
            item=a.receive()=>(item,&mut b,0),
            item=b.receive()=>(item,&mut a,1)
        };
        let Some(packet) = incoming else { break };
        let now = Instant::now();
        let bytes = match &packet {
            Packet::Data(b) => b.len(),
            Packet::Control => 0,
        };
        if !rates[rate].allow(bytes, now) {
            break;
        }
        if let Packet::Data(bytes) = packet {
            if bytes.is_empty() {
                continue;
            }
            // Recheck at every human input as well as periodically when idle or sending screen updates.
            if rate == 0 && !timeout(AUTH_INTERVAL, authorized()).await.unwrap_or(false) {
                return true;
            }
            if !other.send(bytes).await {
                break;
            }
            activity = now;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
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
