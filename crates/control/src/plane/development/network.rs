//! HTTP(S) access for developer processes, without opening the cluster network.
//! Each dial is checked against the project policy and pinned to a public address.
//! TLS passes through only after verifying the requested server name.
use super::*;
use goldenhoop_control::interactive::{Backend, relay_bytes};
use goldenhoop_egress::ProtectedDestinations;
use std::{
    io,
    net::{IpAddr, SocketAddr},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    sync::{oneshot, watch},
    time::sleep,
};
use tokio_rustls::rustls::server::Acceptor;
const RUNNER: &str = include_str!("workloads/launcher.py");
use super::policy::Policy;
impl Hub {
    pub(super) fn disconnect(&self, id: Uuid) {
        if let Ok(mut active) = self.relays.lock() {
            active.remove(&id);
        }
    }
    fn start_relay(
        &self,
        sid: Uuid,
        member: super::super::live::LiveMember,
        mode: Network,
        policy: Arc<Policy>,
        owner: Uuid,
    ) -> Result<(), Fault> {
        let mut active = self.relays.lock().map_err(|_| internal())?;
        active.retain(|_, c| !c.is_closed());
        if active.contains_key(&sid) {
            return Ok(());
        }
        if active.len() >= 32 {
            return Err(Fault::conflict("Too many active connections"));
        }
        let (cancel, stop) = watch::channel(());
        active.insert(sid, cancel);
        let bridge = Arc::new(Relay {
            backend: Arc::new(member),
            adapter: self.adapter(owner, sid),
            mode,
            policy,
            connections: self.connections.clone(),
            floor: self.floor.clone(),
        });
        tokio::spawn(bridge.watch(stop));
        Ok(())
    }
}

impl Unified {
    pub(in crate::plane) async fn dev_command(
        &self,
        hub: &Hub,
        id: Uuid,
        req: Request<Body>,
        action: &str,
    ) -> Result<Request<Body>, Fault> {
        let Some(w) = hub.attached(id).await? else {
            return Ok(req);
        };
        if !w.ready {
            return Err(Fault::conflict("Workspace is not ready"));
        }
        let (mut head, body) = req.into_parts();
        let mut data: Value = serde_json::from_slice(
            &axum::body::to_bytes(body, 1024 * 1024)
                .await
                .map_err(|_| invalid())?,
        )
        .map_err(|_| invalid())?;
        let command = if matches!(action, "jobs" | "sessions") {
            data.get_mut("command").ok_or_else(invalid)?
        } else {
            &mut data
        };
        let mut spec: CommandSpec =
            serde_json::from_value(command.clone()).map_err(|_| invalid())?;
        goldenhoop_core::validate_command(&spec).map_err(|_| invalid())?;
        self.configure_command(hub, &w, id, &mut spec, action)?;
        *command = serde_json::to_value(&spec).map_err(|_| invalid())?;
        head.headers.remove(header::CONTENT_LENGTH);
        head.headers.remove(header::TRANSFER_ENCODING);
        Ok(Request::from_parts(head, Body::from(data.to_string())))
    }

    pub(super) fn configure_command(
        &self,
        hub: &Hub,
        w: &Workspace,
        id: Uuid,
        spec: &mut CommandSpec,
        action: &str,
    ) -> Result<(), Fault> {
        if spec.cwd == "/workspace" {
            spec.cwd = w.settings.working_directory.clone()
        }
        if action == "jobs" {
            goldenhoop_core::variables::validate(&spec.env, 32).map_err(|_| invalid())?;
        }
        let policy = hub.policy(w)?;
        for (k, v) in w
            .settings
            .variables
            .iter()
            .chain(&w.settings.template_variables)
        {
            spec.env.entry(k.clone()).or_insert_with(|| v.clone());
        }
        if w.settings.memory || (w.settings.vm() && w.settings.network == Network::Offline) {
            goldenhoop_core::validate_command(spec).map_err(|_| invalid())?;
            return Ok(());
        }
        if !w.settings.vm() {
            if w.settings.display.is_some() && w.display_execution.is_some() {
                spec.env
                    .entry("DISPLAY".to_owned())
                    .or_insert_with(|| ":1".to_owned());
                spec.env
                    .entry("XAUTHORITY".to_owned())
                    .or_insert_with(|| "/tmp/goldenhoop-desktop/Xauthority".to_owned());
            }
            for (k, v) in [
                ("CARGO_HOME", "/workspace/.dev-cache/cargo"),
                ("CARGO_TARGET_DIR", "/workspace/.dev-cache/target"),
                ("PIP_CACHE_DIR", "/workspace/.dev-cache/pip"),
                ("UV_CACHE_DIR", "/workspace/.dev-cache/uv"),
                ("npm_config_cache", "/workspace/.dev-cache/npm"),
                ("npm_config_store_dir", "/workspace/.dev-cache/pnpm"),
                ("GRADLE_USER_HOME", "/workspace/.dev-cache/gradle"),
                (
                    "MAVEN_OPTS",
                    "-Dmaven.repo.local=/workspace/.dev-cache/maven",
                ),
                ("XDG_CACHE_HOME", "/workspace/.dev-cache/xdg"),
                ("GOMODCACHE", "/workspace/.dev-cache/gomod"),
            ] {
                spec.env.entry(k.to_owned()).or_insert_with(|| v.to_owned());
            }
        }
        if w.settings.network != Network::Offline {
            if w.owner == self.dev_actor() {
                self.dev_permit(true, w.settings.network)?;
            } else if !self.caller.as_ref().is_some_and(|k| {
                matches!(&k.resources,KeyResources::Sandboxes(ids) if ids.contains(&id))
                    && [
                        KeyPermission::Read,
                        KeyPermission::Execute,
                        KeyPermission::Network,
                    ]
                    .iter()
                    .all(|p| k.permissions.contains(p))
            }) {
                return Err(Fault(
                    FORBIDDEN,
                    "Online execution requires explicit network access to this run",
                ));
            }
            let member = self.dev_member()?;
            let backend = super::super::live::LiveMember {
                lease: Default::default(),
                member: member.clone(),
                sandbox: id,
                registry: self.routing.clone(),
                key: self.caller.clone(),
            };
            for (name, connection) in &w.settings.connections {
                if spec
                    .env
                    .insert(name.clone(), connections::local_url(connection))
                    .is_some()
                {
                    return Err(Fault(
                        StatusCode::BAD_REQUEST,
                        "Cannot override a service connection in a task",
                    ));
                }
            }
            hub.start_relay(id, backend, w.settings.network, policy, w.owner)?;
            // Proxy variables are installed by the guest launcher. They must
            // never be accepted as caller-supplied scheduled environment data.
            if w.settings.vm() {
                for name in ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"] {
                    spec.env
                        .insert(name.into(), "http://127.0.0.1:31808".into());
                }
            } else {
                spec.argv.splice(
                    ..0,
                    ["/usr/bin/python3", "-I", "-S", "-c", RUNNER].map(str::to_owned),
                );
            }
        }
        goldenhoop_core::validate_command(spec).map_err(|_| invalid())?;
        Ok(())
    }
}
struct Relay {
    adapter: Option<connections::Adapter>,
    backend: Arc<dyn Backend>,
    mode: Network,
    policy: Arc<Policy>,
    floor: Arc<ProtectedDestinations>,
    connections: Arc<Semaphore>,
}
impl Relay {
    async fn watch(self: Arc<Self>, mut stop: watch::Receiver<()>) {
        let (guard, token) = watch::channel(());
        let authorize = async {
            loop {
                sleep(Duration::from_secs(3)).await;
                if !matches!(
                    timeout(Duration::from_secs(5), self.backend.valid()).await,
                    Ok(true)
                ) {
                    return;
                }
            }
        };
        let connect = async {
            let slots = Arc::new(Semaphore::new(10));
            let mut failures = 0;
            loop {
                let Ok(slot) = slots.clone().acquire_owned().await else {
                    break;
                };
                let Ok(global) = self.connections.clone().acquire_owned().await else {
                    break;
                };
                let Ok(PreviewResponse::Opened { stream }) =
                    self.backend.rpc(PreviewRequest::Open { port: 31809 }).await
                else {
                    failures += 1;
                    if failures >= 24 {
                        break;
                    }
                    sleep(Duration::from_millis(450)).await;
                    continue;
                };
                failures = 0;
                let (send, accepted) = oneshot::channel();
                let mut closed = token.clone();
                let this = self.clone();
                tokio::spawn(async move {
                    let (_local, _global) = (slot, global);
                    let (local, peer) = tokio::io::duplex(131072);
                    let mut job = std::pin::pin!(relay_bytes(&*this.backend, stream, peer));
                    let mut conn = std::pin::pin!(this.proxy(local, send));
                    tokio::select! {biased;_=closed.changed()=>{},_=&mut job=>{},_=&mut conn=>{
                    // Allow the peer to consume the final response before closing the agent stream.
                    let _=timeout(Duration::from_secs(2),&mut job).await;
                    }}
                    let _ = timeout(
                        Duration::from_secs(4),
                        this.backend.rpc(PreviewRequest::Close { stream }),
                    )
                    .await;
                });
                let _ = accepted.await;
            }
        };
        tokio::select! {biased;_=stop.changed()=>{},_=authorize=>{},_=connect=>{}}
        drop(guard);
    }
    async fn proxy(&self, mut io: DuplexStream, accepted: oneshot::Sender<()>) -> io::Result<()> {
        let first = io.read_u8().await?;
        let _ = accepted.send(());
        let mut head = vec![first];
        timeout(Duration::from_secs(12), async {
            while !head.ends_with(b"\r\n\r\n") {
                if head.len() >= 16384 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                head.push(io.read_u8().await?);
            }
            io::Result::Ok(())
        })
        .await??;
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        let text = std::str::from_utf8(&head).map_err(|_| denied())?;
        let mut first = text
            .lines()
            .next()
            .ok_or_else(denied)?
            .split_ascii_whitespace();
        let method = first.next().ok_or_else(denied)?;
        let uri = first.next().ok_or_else(denied)?;
        let secure = method == "CONNECT";
        let service = uri.parse::<axum::http::Uri>().ok().is_some_and(|u| {
            u.host()
                .is_some_and(|h| h.to_ascii_lowercase().ends_with(connections::SUFFIX))
        });
        if service {
            let result = if let Some(adapter) = &self.adapter {
                timeout(
                    Duration::from_secs(65),
                    adapter.forward(
                        &mut io,
                        text,
                        self.backend.clone(),
                        self.policy.clone(),
                        self.mode,
                        &self.floor,
                    ),
                )
                .await
                .ok()
                .and_then(Result::ok)
            } else {
                None
            };
            if result.is_none() {
                io.write_all(
                    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await?;
            }
            return Ok(());
        }
        let target = if secure {
            uri.strip_suffix(":443")
                .filter(|h| self.policy.allowed(self.mode, h))
                .map(|s| (s.to_ascii_lowercase(), String::new()))
        } else if self.mode == Network::Public && matches!(method, "GET" | "HEAD") {
            reqwest::Url::parse(uri)
                .ok()
                .filter(|u| {
                    u.scheme() == "http"
                        && u.port_or_known_default() == Some(80)
                        && u.username().is_empty()
                        && u.password().is_none()
                })
                .and_then(|u| {
                    let name = u.host_str()?;
                    if !self.policy.allowed(self.mode, name) {
                        return None;
                    }
                    let mut path = u.path().to_owned();
                    if let Some(q) = u.query() {
                        path.push('?');
                        path.push_str(q)
                    }
                    Some((name.to_owned(), path))
                })
        } else {
            None
        };
        let Some((name, path)) = target else {
            io.write_all(
                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await?;
            return Ok(());
        };
        let port = if secure { 443 } else { 80 };
        let mut upstream =
            timeout(Duration::from_secs(10), dial(&self.floor, &name, port)).await??;
        if secure {
            io.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await?;
            let hello = timeout(Duration::from_secs(10), client_hello(&mut io, &name)).await??;
            tokio::select! {
               biased;
               _=self.policy.revoked(self.mode,&name)=>{},
               result=timeout(Duration::from_secs(600),async{
                   upstream.write_all(&hello).await?;
                   tokio::io::copy_bidirectional(&mut io,&mut upstream).await
               })=>{result??;}
            }
        } else {
            // Plain HTTP is a single, reconstructed public GET or HEAD. Never forward proxy credentials.
            let line =
                format!("{method} {path} HTTP/1.1\r\nHost: {name}\r\nConnection: close\r\n\r\n");
            upstream.write_all(line.as_bytes()).await?;
            timeout(
                Duration::from_secs(120),
                tokio::io::copy(&mut upstream, &mut io),
            )
            .await??;
        }
        Ok(())
    }
}
pub(super) async fn dial(
    floor: &ProtectedDestinations,
    name: &str,
    port: u16,
) -> io::Result<TcpStream> {
    let addrs = tokio::net::lookup_host((name, port))
        .await?
        .filter(|ip| ip.is_ipv4())
        .collect::<Vec<_>>();
    if addrs.is_empty() || addrs.iter().any(|s| !public(floor, *s)) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // Use the checked address directly, never resolve the name a second time.
    TcpStream::connect(addrs.as_slice()).await
}
pub(super) fn valid_name(name: &str) -> bool {
    name.len() <= 253
        && name.contains('.')
        && name.split('.').all(|s| {
            !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
pub(super) fn public(floor: &ProtectedDestinations, addr: SocketAddr) -> bool {
    let IpAddr::V4(ip) = addr.ip() else {
        return false;
    };
    let [a, b, c, _] = ip.octets();
    !floor.classify(addr.ip()).blocked()
        && a != 0
        && a < 224
        && !matches!(
            (a, b, c),
            (192, 0, 0 | 2) | (192, 88, 99) | (198, 18 | 19, _) | (198, 51, 100) | (203, 0, 113)
        )
}
async fn client_hello(io: &mut DuplexStream, name: &str) -> io::Result<Vec<u8>> {
    let (server, buf) = read_hello(io).await?;
    if server
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case(name))
        || (server.is_none() && name.parse::<Ipv4Addr>().is_ok())
    {
        Ok(buf)
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}

/// Read a bounded TLS ClientHello without terminating the guest's TLS session.
pub(super) async fn read_hello(
    io: &mut (impl tokio::io::AsyncRead + Unpin),
) -> io::Result<(Option<String>, Vec<u8>)> {
    let mut tls = Acceptor::default();
    let mut buf = Vec::new();
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    loop {
        let mut header = [0u8; 5];
        io.read_exact(&mut header).await?;
        let n = u16::from_be_bytes([header[3], header[4]]) as usize;
        if header[0] != 22 || n == 0 || buf.len() + n + 5 > 65536 {
            return Err(invalid());
        }
        let start = buf.len();
        buf.extend_from_slice(&header);
        buf.resize(start + n + 5, 0);
        io.read_exact(&mut buf[start + 5..]).await?;
        let mut data = &buf[start..];
        while !data.is_empty() {
            if tls.read_tls(&mut data)? == 0 {
                return Err(invalid());
            }
        }
        if let Some(accepted) = tls.accept().map_err(|_| invalid())? {
            let server = accepted.client_hello();
            return Ok((server.server_name().map(str::to_owned), buf));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_online_modes_reject_cluster_host_and_metadata_addresses() {
        let floor = ProtectedDestinations::new(goldenhoop_egress::DestinationScope {
            host_addresses: vec!["9.9.9.9".parse().unwrap()],
            ..Default::default()
        })
        .unwrap();
        for blocked in [
            "127.0.0.1:443",
            "10.43.0.1:443",
            "172.30.0.1:443",
            "192.168.1.4:443",
            "169.254.169.254:80",
            "100.100.100.200:80",
            "9.9.9.9:443",
            "198.18.0.2:443",
            "[::1]:443",
            "[::ffff:127.0.0.1]:443",
        ] {
            assert!(!public(&floor, blocked.parse().unwrap()), "{blocked}");
        }
    }
}
