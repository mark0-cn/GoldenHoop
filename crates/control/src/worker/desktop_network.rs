//! Opt-in desktop egress. The guest can only name a configured service.
//! Policy lives outside the VM and authority ends with its exact generation.
use super::*;
use crate::desktop_relay::DesktopIo;
use serde::Deserialize;
use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{TlsConnector, rustls};

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Grant {
    workspace: Uuid,
    generation: u64,
    destinations: Vec<Destination>,
    #[serde(default)]
    proxy: Option<Proxy>,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Destination {
    host: String,
    address: SocketAddrV4,
    #[serde(default)]
    private: bool,
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Proxy {
    address: SocketAddrV4,
    // A server name selects HTTPS with certificate verification.
    tls_name: Option<String>,
}

fn permitted_address(address: SocketAddrV4, private: bool) -> bool {
    let ip = address.ip();
    let [a, b, c, _] = ip.octets();
    address.port() != 0
        && private == ip.is_private()
        && !matches!(
            (a, b, c),
            (0 | 127 | 224..=255, _, _)
                | (169, 254, _)
                | (100, 64..=127, _)
                | (192, 0, 0 | 2)
                | (192, 88, 99)
                | (198, 18 | 19, _)
                | (198, 51, 100)
                | (203, 0, 113)
        )
        && *ip != Ipv4Addr::new(168, 63, 129, 16)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

async fn policies(path: &Path) -> Option<Vec<Grant>> {
    let meta = tokio::fs::symlink_metadata(path).await.ok()?;
    if !meta.is_file() || meta.len() > 65536 {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return None;
        }
    }
    let bytes = tokio::fs::read(path).await.ok()?;
    let grants: Vec<Grant> = serde_json::from_slice(&bytes).ok()?;
    let mut seen = std::collections::HashSet::new();
    if grants.len() > 64
        || !grants.iter().all(|g| {
            seen.insert(g.workspace)
                && !g.workspace.is_nil()
                && g.generation > 0
                && !g.destinations.is_empty()
                && g.destinations.len() <= 128
                && g.destinations
                    .iter()
                    .all(|d| valid_name(&d.host) && permitted_address(d.address, d.private))
                && g.proxy.as_ref().is_none_or(|p| {
                    permitted_address(p.address, p.address.ip().is_private())
                        && p.tls_name.as_deref().is_none_or(valid_name)
                })
        })
    {
        return None;
    }
    Some(grants)
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "desktop destination denied",
    )
}

async fn request(socket: &mut (impl DesktopIo + ?Sized)) -> io::Result<(String, u16)> {
    if socket.read_u8().await? != 5 {
        return Err(invalid());
    }
    let mut methods = vec![0; socket.read_u8().await? as usize];
    socket.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        return Err(invalid());
    }
    socket.write_all(&[5, 0]).await?;
    let mut header = [0u8; 4];
    socket.read_exact(&mut header).await?;
    let name = match header {
        [5, 1, 0, 3] => {
            let mut buf = vec![0; socket.read_u8().await? as usize];
            socket.read_exact(&mut buf).await?;
            String::from_utf8(buf)
                .map_err(|_| invalid())?
                .to_ascii_lowercase()
        }
        [5, 1, 0, 1] => Ipv4Addr::from(socket.read_u32().await?).to_string(),
        _ => return Err(invalid()),
    };
    if !valid_name(&name) {
        return Err(invalid());
    }
    Ok((name, socket.read_u16().await?))
}

async fn dial(dest: SocketAddrV4, proxy: Option<&Proxy>) -> io::Result<Box<dyn DesktopIo>> {
    let Some(proxy) = proxy else {
        return Ok(Box::new(TcpStream::connect(dest).await?));
    };
    let stream = TcpStream::connect(proxy.address).await?;
    let mut connection: Box<dyn DesktopIo> = if let Some(name) = &proxy.tls_name {
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|_| invalid())?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let name = rustls::pki_types::ServerName::try_from(name.clone()).map_err(|_| invalid())?;
        Box::new(
            TlsConnector::from(Arc::new(config))
                .connect(name, stream)
                .await?,
        )
    } else {
        Box::new(stream)
    };
    // The proxy must use the operator-pinned endpoint, never guest-supplied DNS.
    connection
        .write_all(format!("CONNECT {dest} HTTP/1.1\r\nHost: {dest}\r\n\r\n").as_bytes())
        .await?;
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        if headers.len() >= 8192 {
            return Err(invalid());
        }
        headers.push(connection.read_u8().await?);
    }
    if !headers.starts_with(b"HTTP/1.1 200 ") && !headers.starts_with(b"HTTP/1.0 200 ") {
        return Err(invalid());
    }
    Ok(connection)
}

async fn relay(mut socket: Box<dyn DesktopIo>, grant: &Grant) -> io::Result<()> {
    let (name, port) = timeout(Duration::from_secs(65), request(&mut *socket)).await??;
    let dest = grant
        .destinations
        .iter()
        .find(|d| d.host.eq_ignore_ascii_case(&name) && d.address.port() == port);
    let upstream = match dest {
        Some(d) => {
            timeout(
                Duration::from_secs(8),
                dial(d.address, grant.proxy.as_ref()),
            )
            .await?
        }
        None => Err(invalid()),
    };
    println!(
        "{}",
        serde_json::json!({"event":"desktop_egress","workspace":grant.workspace,
        "generation":grant.generation,"host":name,"port":port,"connected":upstream.is_ok()})
    );
    socket
        .write_all(&[
            5,
            if upstream.is_ok() { 0 } else { 2 },
            0,
            1,
            0,
            0,
            0,
            0,
            0,
            0,
        ])
        .await?;
    tokio::io::copy_bidirectional(&mut socket, &mut upstream?).await?;
    Ok(())
}

impl Worker {
    /// Supervise only operator-approved active workspaces. Invalidating the file
    /// drops pending accepts and connected streams together on the next poll.
    pub async fn serve_desktop_network(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        let Some(path) = std::env::var_os("GOLDENHOOP_DESKTOP_NETWORK") else {
            return;
        };
        if !self.drivers.contains_key("local-firecracker") {
            return;
        }
        let mut live = HashMap::new();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        while !*shutdown.borrow() {
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = tick.tick() => {}
            }
            let grants = policies(Path::new(&path)).await.unwrap_or_default();
            live.retain(|_, (policy, tasks): &mut (Grant, JoinSet<()>)| {
                while tasks.try_join_next().is_some() {}
                grants.contains(policy) && !tasks.is_empty()
            });
            for grant in grants {
                if live.contains_key(&grant.workspace) {
                    continue;
                }
                let Ok(binding) = self.store.desktop_binding(grant.workspace).await else {
                    continue;
                };
                if binding.generation.get() != grant.generation {
                    continue;
                }
                let Ok(sandbox) = self.store.sandbox(binding.sandbox_id).await else {
                    continue;
                };
                let Some(handle) = sandbox.handle else {
                    continue;
                };
                let mut tasks = JoinSet::new();
                for _ in 0..6 {
                    let worker = self.clone();
                    let policy = grant.clone();
                    let target = handle.clone();
                    tasks.spawn(async move {
                        let Some(backend) = worker.drivers.get("local-firecracker").and_then(|d|d.desktop_backend()) else {return;};
                        while desktop::current(&worker,binding,&target).await {
                            let Ok(socket) = backend.connect_proxy(&target).await else {return;};
                            let transfer = relay(socket, &policy);
                            tokio::pin!(transfer);
                            loop {
                                tokio::select! {
                                    result = &mut transfer => {
                                        if result.is_err() {tokio::time::sleep(Duration::from_millis(100)).await;}
                                        break;
                                    },
                                    _ = tokio::time::sleep(Duration::from_secs(1)) => {
                                        if !desktop::current(&worker,binding,&target).await {return;}
                                    }
                                }
                            }
                        }
                    });
                }
                live.insert(grant.workspace, (grant, tasks));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_floor_and_private_opt_in() {
        for ip in [
            "169.254.169.254:80",
            "127.0.0.1:80",
            "0.0.0.0:53",
            "100.64.1.2:90",
            "10.0.0.1:443",
        ] {
            assert!(!permitted_address(ip.parse().unwrap(), false));
        }
        assert!(permitted_address("10.0.0.1:443".parse().unwrap(), true));
        assert!(permitted_address("1.1.1.1:443".parse().unwrap(), false));
    }

    #[tokio::test]
    async fn allowed_name_uses_the_pinned_address_and_carries_bidirectional_bytes() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let std::net::SocketAddr::V4(address) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        // Construct the post-admission policy here so this test can use a
        // private loopback fixture. The file parser refuses loopback addresses.
        let grant = Grant {
            workspace: Uuid::new_v4(),
            generation: 1,
            proxy: None,
            destinations: vec![Destination {
                host: "test.invalid".into(),
                address,
                private: false,
            }],
        };
        let (mut peer, server) = tokio::io::duplex(256);
        let task = tokio::spawn(async move { relay(Box::new(server), &grant).await });
        peer.write_all(b"\x05\x01\x00\x05\x01\x00\x03\x0ctest.invalid")
            .await
            .unwrap();
        peer.write_u16(address.port()).await.unwrap();
        let (mut upstream, _) = timeout(Duration::from_secs(2), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut reply = [0; 12];
        peer.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply[..4], &[5, 0, 5, 0]);
        peer.write_u8(11).await.unwrap();
        assert_eq!(upstream.read_u8().await.unwrap(), 11);
        upstream.write_u8(22).await.unwrap();
        assert_eq!(peer.read_u8().await.unwrap(), 22);
        drop(peer);
        drop(upstream);
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn socks_request_must_match_the_exact_port() {
        let (mut peer, server) = tokio::io::duplex(256);
        let policy = Grant {
            workspace: Uuid::new_v4(),
            generation: 1,
            proxy: None,
            destinations: vec![Destination {
                host: "example.org".into(),
                address: "1.1.1.1:443".parse().unwrap(),
                private: false,
            }],
        };
        peer.write_all(b"\x05\x01\x00\x05\x01\x00\x03\x0bexample.org\x00\x50")
            .await
            .unwrap();
        assert!(relay(Box::new(server), &policy).await.is_err());
        let mut reply = Vec::new();
        peer.read_to_end(&mut reply).await.unwrap();
        assert_eq!(&reply[..4], &[5, 0, 5, 2]);
    }
}
