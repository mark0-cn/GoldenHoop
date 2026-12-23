//! Transparent, name-based web access for display-only VMIs. An isolated
//! launcher can reach only this Service. Resolve the viewer by its real Pod
//! address and immutable workload identity, never by an HTTP header.
use super::*;
use goldenhoop_control::qemu::{WEB_DNS_PORT, WEB_HTTP_PORT, WEB_HTTPS_PORT};
use goldenhoop_protocol::{CleanupState, DesiredState, SandboxState, qemu};
use std::{io, net::IpAddr, sync::Weak};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UdpSocket},
};
mod dns;
mod settings;
const CHECK_HOST: &str = "network.goldenhoop.test";

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

impl Hub {
    pub(super) async fn guest_web_ready(&self) -> bool {
        let (Some(reg), Some(active)) = (&self.qemu, self.guest_web.get()) else {
            return false;
        };
        matches!(timeout(Duration::from_secs(5),reg.web_gateway()).await,Ok(Ok(Some(ip))) if ip==*active)
    }
}

/// Bind the dedicated high ports only in the shared API and only after
/// validating the explicitly enabled provider. A deployment with a missing
/// egress boundary must fail its rollout before it advertises connectivity.
pub(in crate::plane) async fn start_vm_web(config: &Arc<Config>) -> Result<(), Error> {
    let Some(hub) = &config.dev else {
        return Ok(());
    };
    let Some(reg) = &hub.qemu else { return Ok(()) };
    let Some(ip) = reg.web_gateway().await? else {
        return Ok(());
    };
    let mut streams = vec![];
    for port in [WEB_DNS_PORT, WEB_HTTP_PORT, WEB_HTTPS_PORT] {
        streams.push((
            port,
            TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await?,
        ));
    }
    let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, WEB_DNS_PORT)).await?;
    hub.guest_web
        .set(ip)
        .map_err(|_| "Desktop web already active")?;
    let limiter = Arc::new(Semaphore::new(128));
    for (port, listener) in streams {
        tokio::spawn(serve(
            Arc::downgrade(config),
            listener,
            limiter.clone(),
            port,
            ip,
        ));
    }
    tokio::spawn(dns::serve(udp, ip, Arc::downgrade(config)));
    Ok(())
}

async fn serve(
    config: Weak<Config>,
    listener: TcpListener,
    limiter: Arc<Semaphore>,
    port: u16,
    gateway: Ipv4Addr,
) {
    loop {
        let Ok((mut socket, peer)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let IpAddr::V4(ip) = peer.ip() else { continue };
        let Some(cfg) = config.upgrade() else { return };
        let Ok(slot) = limiter.clone().try_acquire_owned() else {
            continue;
        };
        tokio::spawn(async move {
            let _hold = slot;
            if port == WEB_DNS_PORT {
                let _ = timeout(Duration::from_secs(6), dns::tcp(&mut socket, gateway)).await;
            } else if let Some(hub) = &cfg.dev {
                let _ = timeout(
                    Duration::from_secs(600),
                    handle(hub, ip, &mut socket, port == WEB_HTTPS_PORT),
                )
                .await;
            }
        });
    }
}

#[derive(PartialEq, Eq)]
struct Session {
    sid: Uuid,
    workspace: Uuid,
    generation: u64,
    intent: Uuid,
    mode: Network,
}

async fn authorize(hub: &Hub, ip: Ipv4Addr) -> io::Result<(Session, Arc<policy::Policy>)> {
    let registry = hub.qemu.as_ref().ok_or_else(denied)?;
    let store = hub.registry.as_ref().ok_or_else(denied)?;
    let (sid, workspace, intent) = registry.web_peer(ip).await.map_err(|_| denied())?;
    let (w, row) = tokio::join!(hub.attached(sid), store.sandbox(sid));
    let w = w.map_err(|_| denied())?.ok_or_else(denied)?;
    if w.owner != store.installation_id() {
        let allowed = accounts::vm_web_limit(store, w.owner)
            .await
            .map_err(|_| denied())?;
        if !accounts::permits(allowed, w.settings.network) {
            return Err(denied());
        }
    }
    let row = row.map_err(|_| denied())?;
    let s = &row.sandbox;
    let handle = row.handle.as_ref().ok_or_else(denied)?;
    if w.id != workspace
        || !w.ready
        || w.sandbox != Some(sid)
        || w.generation == 0
        || w.settings.network == Network::Offline
        || s.id != sid
        || s.profile != qemu::CONSOLE
        || s.state != SandboxState::Running
        || s.desired_state != DesiredState::Running
        || s.cleanup != CleanupState::Pending
        || s.expires_at <= chrono::Utc::now()
        || handle.sandbox_id != sid
        || handle.profile != s.profile
        || handle.backend_ref != intent.to_string()
        || row.request.metadata.get(qemu::WEB_WORKSPACE) != Some(&workspace.to_string())
    {
        return Err(denied());
    }
    let image = registry
        .selected(&w.settings.environment, true)
        .map_err(|_| denied())?;
    if image.spec.managed || image.reference().map_err(|_| denied())? != s.image {
        return Err(denied());
    }
    if image.admin_only
        && w.owner != store.installation_id()
        && store
            .project_disk_grant(
                w.space,
                image.id,
                image.sha256.as_deref().ok_or_else(denied)?,
                w.owner,
            )
            .await
            .map_err(|_| denied())?
            .is_none()
    {
        return Err(denied());
    }
    let policy = hub.policy(&w).map_err(|_| denied())?;
    Ok((
        Session {
            sid,
            workspace,
            generation: w.generation,
            intent,
            mode: w.settings.network,
        },
        policy,
    ))
}

async fn invalidated(hub: &Hub, ip: Ipv4Addr, first: &Session) {
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        if !matches!(timeout(Duration::from_secs(5),authorize(hub,ip)).await,Ok(Ok((session,_))) if session==*first)
        {
            return;
        }
    }
}

// Do not forward opaque HTTP requests, cookies, proxy credentials or extra
// pipelined requests. Only the public mode admits single plain GET and HEAD.
fn plain(head: &[u8]) -> io::Result<(String, Vec<u8>)> {
    let mut lines = std::str::from_utf8(head)
        .map_err(|_| denied())?
        .split("\r\n");
    let mut parts = lines.next().ok_or_else(denied)?.split(' ');
    let method = parts.next().ok_or_else(denied)?;
    let path = parts.next().ok_or_else(denied)?;
    if !matches!(method, "GET" | "HEAD")
        || !matches!(parts.next(), Some("HTTP/1.0" | "HTTP/1.1"))
        || parts.next().is_some()
        || !path.starts_with('/')
        || path.starts_with("//")
        || !path.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(denied());
    }
    let mut host = None;
    for line in lines {
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').ok_or_else(denied)?;
        if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(denied());
        }
        if name.eq_ignore_ascii_case("host") {
            let value = value.trim();
            if host
                .replace(value.strip_suffix(":80").unwrap_or(value))
                .is_some()
            {
                return Err(denied());
            }
        }
    }
    let host = host.ok_or_else(denied)?.to_ascii_lowercase();
    if host != CHECK_HOST {
        policy::domain(&host).map_err(|_| denied())?;
    }
    Ok((
        host.clone(),
        format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
            .into_bytes(),
    ))
}

async fn request(socket: &mut TcpStream, tls: bool) -> io::Result<(String, Vec<u8>)> {
    if tls {
        let (name, raw) = network::read_hello(socket).await?;
        let name = policy::domain(&name.ok_or_else(denied)?).map_err(|_| denied())?;
        Ok((name, raw))
    } else {
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 2048];
        while bytes.len() < 16384 {
            let count = socket.read(&mut chunk).await?;
            if count == 0 {
                return Err(denied());
            }
            bytes.extend_from_slice(&chunk[..count]);
            if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                return plain(&bytes[..end + 4]);
            }
        }
        Err(denied())
    }
}

async fn handle(hub: &Hub, ip: Ipv4Addr, io: &mut TcpStream, tls: bool) -> io::Result<()> {
    let (name, first) = timeout(Duration::from_secs(10), request(io, tls)).await??;
    let (session, policy) = timeout(Duration::from_secs(6), authorize(hub, ip)).await??;
    if !tls && name == CHECK_HOST {
        let mode = match session.mode {
            Network::Allowlist => "默认白名单 / Allowlist",
            Network::Public => "开放公网 / Public web",
            Network::Offline => return Err(denied()),
        };
        let msg = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nGoldenHoop · {mode}\r\n桌面已连接内部网关。本次检查没有访问外部网站。\r\nDesktop connected to the private gateway. This check does not contact any external site.\r\n"
        );
        return io.write_all(msg.as_bytes()).await;
    }
    if !policy.allowed(session.mode, &name) || (!tls && session.mode != Network::Public) {
        if !tls {
            io.write_all(
                b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
            )
            .await?;
        }
        return Err(denied());
    }
    tokio::select! {
        biased;
        _=policy.mode_changed(session.mode)=>Err(denied()),
        _=policy.revoked(session.mode,&name)=>Err(denied()),
        _=invalidated(hub,ip,&session)=>Err(denied()),
        result=async{
            let mut up=timeout(Duration::from_secs(10),network::dial(&hub.floor,&name,if tls{443}else{80})).await??;
            up.write_all(&first).await?;
            if tls {tokio::io::copy_bidirectional(io,&mut up).await?;}
            else {timeout(Duration::from_secs(120),tokio::io::copy(&mut up,io)).await??;}
            Ok(())
        }=>result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn http_never_forwards_credentials_or_additional_requests() {
        let (name,payload)=plain(b"GET /i?a=1 HTTP/1.1\r\nHost: Example.org:80\r\nCookie: t\r\n\r\nGET /more HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!(name, "example.org");
        assert_eq!(
            payload,
            b"GET /i?a=1 HTTP/1.1\r\nHost: example.org\r\nConnection: close\r\n\r\n"
        );
        for req in [
            "GET //a HTTP/1.1\r\nHost: x.org",
            "GET / HTTP/1.1\r\nHost: localhost",
            "GET / HTTP/1.1\r\nHost: a.org\r\nHost: b.org",
            "CONNECT a.org:443 HTTP/1.1\r\nHost: a.org",
            "GET / HTTP/1.1\r\nHost: 127.0.0.1",
            "GET / HTTP/1.1\r\nHost: a.org:443",
        ] {
            assert!(plain(req.as_bytes()).is_err());
        }
    }
}
