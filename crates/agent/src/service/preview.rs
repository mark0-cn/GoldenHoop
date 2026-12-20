//! Loopback-only relay owned by the agent. Never launch a second UID-scoped
//! command beside a long-running application merely to forward its traffic.
use super::*;
#[cfg(target_os = "linux")]
use std::collections::BTreeSet;
use tokio::{net::TcpStream, time::timeout};

#[derive(Default)]
pub(super) struct Streams(Mutex<HashMap<Uuid, Arc<Mutex<Connection>>>>);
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

#[cfg(target_os = "linux")]
fn owns_listener(uid: Option<u32>, users: Option<&session_users::SessionUsers>) -> bool {
    uid.is_some_and(|id| id == WORKLOAD_UID || users.is_some_and(|u| u.is_active(id)))
}

#[cfg(target_os = "linux")]
async fn ports(users: Option<&session_users::SessionUsers>) -> Result<Vec<u16>, ApiError> {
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
                || !owns_listener(columns.get(7).and_then(|v| v.parse::<u32>().ok()), users)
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

#[cfg(windows)]
async fn ports() -> Result<Vec<u16>, ApiError> {
    win::ports()
}
impl Streams {
    pub(super) async fn reap(&self) {
        self.0.lock().await.retain(|_, s| {
            s.try_lock()
                .ok()
                .is_none_or(|c| c.last.elapsed() < Duration::from_secs(30))
        });
    }

    pub(super) async fn handle(
        &self,
        request: PreviewRequest,
        #[cfg(target_os = "linux")] users: Option<&session_users::SessionUsers>,
    ) -> Result<PreviewResponse, ApiError> {
        match request {
            PreviewRequest::Ports => Ok(PreviewResponse::Ports {
                ports: ports(
                    #[cfg(target_os = "linux")]
                    users,
                )
                .await?,
            }),
            PreviewRequest::Open { port } => {
                if !ports(
                    #[cfg(target_os = "linux")]
                    users,
                )
                .await?
                .contains(&port)
                {
                    return Err(unavailable());
                }
                if self.0.lock().await.len() >= 32 {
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
                let mut map = self.0.lock().await;
                if map.len() >= 32 {
                    return Err(unavailable());
                }
                map.insert(
                    stream,
                    Arc::new(Mutex::new(Connection {
                        io,
                        next: 1,
                        last: tokio::time::Instant::now(),
                    })),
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
                // An idle application, network tunnel or viewer must not hold
                // the stream registry while waiting for socket I/O.
                let handle = self
                    .0
                    .lock()
                    .await
                    .get(&stream)
                    .cloned()
                    .ok_or_else(unavailable)?;
                let mut c = handle.lock().await;
                if c.next != sequence
                    || c.last.elapsed() >= Duration::from_secs(30)
                    || !self
                        .0
                        .lock()
                        .await
                        .get(&stream)
                        .is_some_and(|s| Arc::ptr_eq(s, &handle))
                {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "stale preview stream or sequence",
                    ));
                }
                // A partial write is never replayable. Invalidate the sequence first.
                c.next = c.next.checked_add(1).ok_or_else(unavailable)?;
                let result = timeout(Duration::from_secs(2), exchange(&mut c.io, &data)).await;
                let Ok(Ok((bytes, eof))) = result else {
                    self.0.lock().await.remove(&stream);
                    return Err(unavailable());
                };
                c.last = tokio::time::Instant::now();
                if eof {
                    self.0.lock().await.remove(&stream);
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    #[test]
    fn root_unrecognized_and_inactive_owners_are_not_preview_targets() {
        assert!(owns_listener(Some(WORKLOAD_UID), None));
        for uid in [Some(0), Some(1), Some(23000), Some(23004), None] {
            assert!(!owns_listener(uid, None));
        }
    }
}
