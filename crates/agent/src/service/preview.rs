//! Loopback-only relay owned by the agent. Never launch a second UID-scoped
//! command beside a long-running application merely to forward its traffic.
use super::*;
use std::collections::BTreeSet;
use tokio::{net::TcpStream, time::timeout};

#[derive(Default)]
pub(super) struct Streams(Mutex<HashMap<Uuid, Connection>>);
struct Connection {
    io: TcpStream,
    next: u64,
    last: tokio::time::Instant,
}

fn unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "sandbox service is unavailable",
    )
}

async fn ports() -> Result<Vec<u16>, ApiError> {
    let mut ports = BTreeSet::new();
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let contents = match tokio::fs::read_to_string(file).await {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && file.ends_with('6') => continue,
            Err(_) => return Err(unavailable()),
        };
        for row in contents.lines().skip(1) {
            let columns: Vec<_> = row.split_ascii_whitespace().collect();
            if columns.get(3) != Some(&"0A")
                || columns.get(7).and_then(|v| v.parse::<u32>().ok()) != Some(WORKLOAD_UID)
            {
                continue;
            }
            if let Some((addr, hex)) = columns[1].split_once(':')
                && matches!(
                    addr,
                    "00000000" | "0100007F" | "00000000000000000000000000000000"
                )
                && let Ok(port @ 1024..) = u16::from_str_radix(hex, 16)
            {
                ports.insert(port);
            }
        }
    }
    Ok(ports.into_iter().collect())
}

impl Streams {
    pub(super) async fn reap(&self) {
        self.0
            .lock()
            .await
            .retain(|_, s| s.last.elapsed() < Duration::from_secs(30));
    }

    pub(super) async fn handle(
        &self,
        request: PreviewRequest,
    ) -> Result<PreviewResponse, ApiError> {
        match request {
            PreviewRequest::Ports => Ok(PreviewResponse::Ports {
                ports: ports().await?,
            }),
            PreviewRequest::Open { port } => {
                if !ports().await?.contains(&port) {
                    return Err(unavailable());
                }
                let mut map = self.0.lock().await;
                if map.len() >= 32 {
                    return Err(ApiError::new(
                        ErrorCode::QuotaExceeded,
                        "too many preview connections",
                    ));
                }
                let io = timeout(
                    Duration::from_secs(1),
                    TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
                )
                .await
                .map_err(|_| unavailable())?
                .map_err(|_| unavailable())?;
                let stream = Uuid::new_v4();
                map.insert(
                    stream,
                    Connection {
                        io,
                        next: 1,
                        last: tokio::time::Instant::now(),
                    },
                );
                Ok(PreviewResponse::Opened { stream })
            }
            PreviewRequest::Close { stream } => {
                self.0.lock().await.remove(&stream);
                Ok(PreviewResponse::Closed)
            }
            PreviewRequest::Exchange {
                stream,
                sequence,
                data_base64,
            } => {
                if data_base64.len() > 87384 {
                    return Err(unavailable());
                }
                let data = STANDARD.decode(data_base64).map_err(|_| unavailable())?;
                if data.len() > 65536 {
                    return Err(unavailable());
                }
                let mut map = self.0.lock().await;
                if map.get(&stream).is_none_or(|c| {
                    c.next != sequence || c.last.elapsed() >= Duration::from_secs(30)
                }) {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "stale preview stream or sequence",
                    ));
                }
                let c = map.get_mut(&stream).ok_or_else(unavailable)?;
                // A partial write is never replayable. Invalidate the sequence first.
                c.next = c.next.checked_add(1).ok_or_else(unavailable)?;
                let result = timeout(Duration::from_secs(2), exchange(&mut c.io, &data)).await;
                let Ok(Ok((bytes, eof))) = result else {
                    map.remove(&stream);
                    return Err(unavailable());
                };
                c.last = tokio::time::Instant::now();
                if eof {
                    map.remove(&stream);
                }
                Ok(PreviewResponse::Data {
                    sequence,
                    data_base64: STANDARD.encode(bytes),
                    eof,
                })
            }
        }
    }
}

async fn exchange(socket: &mut TcpStream, data: &[u8]) -> std::io::Result<(Vec<u8>, bool)> {
    socket.write_all(data).await?;
    let mut bytes = vec![0u8; 65536];
    match timeout(Duration::from_millis(40), socket.read(&mut bytes)).await {
        Ok(size) => {
            bytes.truncate(size?);
            let eof = bytes.is_empty();
            Ok((bytes, eof))
        }
        Err(_) => Ok((Vec::new(), false)),
    }
}
