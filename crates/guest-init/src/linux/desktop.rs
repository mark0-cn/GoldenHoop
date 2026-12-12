//! Root PID1 accepts only host CID2. Guest sockets stay on loopback.
use super::{barrier::Barrier, invalid};
use goldenhoop_firecracker::vsock::{
    DESKTOP_PORT, DESKTOP_READY, GuestControlListener, SocketStream,
};
use std::{io, os::unix::fs::MetadataExt, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Mutex, Semaphore},
    task::JoinHandle,
};
use uuid::Uuid;

type ProxyListener = Arc<Mutex<std::sync::Weak<TcpListener>>>;

pub(super) fn installed() -> io::Result<bool> {
    let marker = match std::fs::symlink_metadata("/usr/local/bin/goldenhoop-desktop") {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if !marker.is_file()
        || marker.uid() != 0
        || marker.mode() & 0o022 != 0
        || marker.mode() & 0o111 == 0
    {
        return Err(invalid("untrusted desktop launcher"));
    }
    Ok(true)
}

pub(super) fn start_if_installed(barrier: Arc<Barrier>) -> io::Result<Option<JoinHandle<()>>> {
    if !installed()? {
        return Ok(None);
    }
    let listener = GuestControlListener::bind(DESKTOP_PORT)?;
    // A disconnected grant must drop its backlog before a later generation
    // can open a fresh listener. Offline desktops never bind the proxy port.
    let proxy = ProxyListener::default();
    Ok(Some(tokio::spawn(async move {
        let permits = Arc::new(Semaphore::new(16));
        while let Ok(stream) = listener.accept_host().await {
            if let Ok(permit) = permits.clone().try_acquire_owned() {
                let barrier = barrier.clone();
                let proxy = proxy.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let _ = serve(stream, barrier, proxy).await;
                });
            }
        }
    })))
}

async fn serve(
    mut host: SocketStream,
    barrier: Arc<Barrier>,
    proxy: ProxyListener,
) -> io::Result<()> {
    const SETUP: Duration = Duration::from_secs(3);
    let mut preface = [0u8; 20];
    tokio::time::timeout(SETUP, host.read_exact(&mut preface)).await??;
    if !matches!(&preface[..4], b"GHD1" | b"GHP1") {
        return Err(invalid("unsupported desktop protocol"));
    }
    let generation = Uuid::from_slice(&preface[4..]).map_err(|_| invalid("invalid generation"))?;
    // Subscribe before admission: the barrier cannot freeze the guest until
    // both old-generation endpoints are dropped and the read guard is released.
    let mut fence = barrier.admission.desktop_fences();
    let _admitted = barrier.admission.enter(generation).await?;
    tokio::select! {
        biased;
        _ = fence.changed() => Ok(()),
        result = async {
            if &preface[..4] == b"GHP1" {
                let listener = {
                    let mut slot = proxy.lock().await;
                    if let Some(listener) = slot.upgrade() {
                        listener
                    } else {
                        let listener = Arc::new(TcpListener::bind(("127.0.0.1",1080)).await?);
                        *slot = Arc::downgrade(&listener);
                        listener
                    }
                };
                host.write_all(b"GHP1 OK\n").await?;
                // A pending accept must release its admission guard on disconnect.
                let (mut client, _) = tokio::select! {
                    peer = listener.accept() => peer?,
                    _ = host.read_u8() => return Ok(()),
                };
                tokio::io::copy_bidirectional(&mut host, &mut client).await?;
                return Ok(());
            }
            let mut rfb = tokio::time::timeout(SETUP, async {
                let mut rfb = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, 5900)).await?;
                let mut banner = [0u8; 12];
                rfb.read_exact(&mut banner).await?;
                if &banner != b"RFB 003.008\n" {
                    return Err(invalid("invalid local RFB banner"));
                }
                host.write_all(DESKTOP_READY).await?;
                host.write_all(&banner).await?;
                Ok::<_, io::Error>(rfb)
            }).await??;
            tokio::io::copy_bidirectional(&mut host, &mut rfb).await?;
            Ok(())
        } => result
    }
}
