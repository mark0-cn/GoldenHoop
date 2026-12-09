//! Root PID1 accepts only host CID2 and connects only to the guest-local VNC service.
use super::{barrier::Barrier, invalid};
use goldenhoop_firecracker::vsock::{
    DESKTOP_PORT, DESKTOP_READY, GuestControlListener, SocketStream,
};
use std::{io, os::unix::fs::MetadataExt, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::Semaphore,
    task::JoinHandle,
};
use uuid::Uuid;

pub(super) fn start_if_installed(barrier: Arc<Barrier>) -> io::Result<Option<JoinHandle<()>>> {
    let marker = match std::fs::symlink_metadata("/usr/local/bin/goldenhoop-desktop") {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !marker.is_file()
        || marker.uid() != 0
        || marker.mode() & 0o022 != 0
        || marker.mode() & 0o111 == 0
    {
        return Err(invalid("untrusted desktop launcher"));
    }
    let listener = GuestControlListener::bind(DESKTOP_PORT)?;
    Ok(Some(tokio::spawn(async move {
        let permits = Arc::new(Semaphore::new(4));
        while let Ok(stream) = listener.accept_host().await {
            if let Ok(permit) = permits.clone().try_acquire_owned() {
                let barrier = barrier.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let _ = serve(stream, barrier).await;
                });
            }
        }
    })))
}

async fn serve(mut host: SocketStream, barrier: Arc<Barrier>) -> io::Result<()> {
    const SETUP: Duration = Duration::from_secs(3);
    let mut preface = [0u8; 20];
    tokio::time::timeout(SETUP, host.read_exact(&mut preface)).await??;
    if &preface[..4] != b"GHD1" {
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
