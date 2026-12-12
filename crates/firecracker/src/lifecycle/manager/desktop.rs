use super::*;
use crate::{
    machine::Machine,
    vsock::{DESKTOP_PORT, DESKTOP_READY, parse_connect_ack},
};
use tokio::io::AsyncReadExt;

impl FirecrackerDriver {
    /// Attach only to the operator's fixed desktop image. No host path, guest
    /// port, IP address or image selection is accepted from the caller.
    pub async fn open_desktop(
        &self,
        handle: &RuntimeHandle,
    ) -> std::result::Result<UnixStream, ApiError> {
        self.desktop_channel(handle, b"GHD1").await
    }

    /// Open a generation-fenced reverse channel to the fixed guest proxy.
    /// The worker must authorize the destination before opening an external socket.
    pub async fn open_desktop_proxy(
        &self,
        handle: &RuntimeHandle,
    ) -> std::result::Result<UnixStream, ApiError> {
        self.desktop_channel(handle, b"GHP1").await
    }

    async fn desktop_channel(
        &self,
        handle: &RuntimeHandle,
        protocol: &[u8; 4],
    ) -> std::result::Result<UnixStream, ApiError> {
        let cfg = &self.cfg;
        let unsupported = || {
            ApiError::new(
                ErrorCode::UnsupportedCapability,
                "this installation has no matching fixed desktop image",
            )
        };
        let unavailable = || {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                "the desktop guest is not available",
            )
        };
        if cfg.desktop_rootfs_sha256.as_deref() != Some(&cfg.artifacts.rootfs.sha256)
            || cfg.checkpoints.is_none()
            || handle.profile != PROFILE
        {
            return Err(unsupported());
        }
        let open = async {
            if self.inspect(handle).await?.state != ObservedState::Running {
                return Err(ApiError::new(
                    ErrorCode::InvalidState,
                    "the desktop guest is not running",
                ));
            }
            let load = || -> Result<VmJournal> {
                let record: VmJournal = read_json(&cfg.record_path(handle.sandbox_id))?;
                record.validate(cfg, handle.sandbox_id)?;
                if &super::super::driver::native_handle(
                    cfg.installation_id,
                    handle.sandbox_id,
                    record.owner.generation,
                ) != handle
                    || record.expired()?
                    || !record.ever_ready
                    || record.phase != "running"
                    || record.root_collection_started
                    || record.capture_hold.is_some()
                    || record.rootfs_hold.is_some()
                    || record.volume_snapshot_hold.is_some()
                {
                    return Err(invalid("stale or fenced desktop generation").into());
                }
                if record.selected_image.is_some()
                    || record.rootfs_boot.is_some()
                    || record.volume_boot.is_some()
                    || !matches!(
                        cfg.memory_source_origin(&record)?,
                        crate::rootfs::RootfsOrigin::Configured { .. }
                    )
                {
                    return Err(invalid(
                        "desktop requires a fixed-image boot or its memory continuation",
                    )
                    .into());
                }
                Ok(record)
            };
            let record = load().map_err(|_| unavailable())?;
            let instance = record.owner.generation;
            let jail = cfg.paths(instance).map_err(|_| unavailable())?.jail;
            let machine = Machine::recover(cfg, record).map_err(|_| unavailable())?;
            let api = machine.api().map_err(|_| unavailable())?;
            if api.instance_info().await.map_err(|e| e.error)?.state
                != crate::models::InstanceState::Running
            {
                return Err(unavailable());
            }
            let stream = authenticated_socket(&jail.join("vsock.sock"), api.peer_identity())
                .await
                .map_err(|e| e.error)?;
            let stream = desktop_handshake(stream, instance, protocol)
                .await
                .map_err(|_| unavailable())?;
            load().map_err(|_| unavailable())?;
            Ok(stream)
        };
        tokio::time::timeout(Duration::from_secs(6), open)
            .await
            .map_err(|_| unavailable())?
    }
}

// A capacity-one reader consumes only the acknowledgement (Firecracker's OK
// contains its assigned host port). The following RFB banner belongs to noVNC.
async fn desktop_handshake<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    stream: S,
    generation: Uuid,
    protocol: &[u8; 4],
) -> io::Result<S> {
    let mut stream = BufReader::with_capacity(1, stream);
    stream
        .get_mut()
        .write_all(format!("CONNECT {DESKTOP_PORT}\n").as_bytes())
        .await?;
    parse_connect_ack(&read_frame(&mut stream, 32).await?)?;
    let mut stream = stream.into_inner();
    stream.write_all(protocol).await?;
    stream.write_all(generation.as_bytes()).await?;
    let mut ack = [0; DESKTOP_READY.len()];
    stream.read_exact(&mut ack).await?;
    if &ack[..4] != protocol || ack[4..] != DESKTOP_READY[4..] {
        return Err(invalid("desktop guest did not accept the generation"));
    }
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn fixed_peer_handshake_preserves_coalesced_rfb_bytes() {
        let (host, mut guest) = tokio::io::duplex(256);
        let id = Uuid::new_v4();
        let task = tokio::spawn(async move {
            let mut connect = [0; 11];
            guest.read_exact(&mut connect).await.unwrap();
            assert_eq!(&connect, b"CONNECT 54\n");
            guest.write_all(b"OK 42345\n").await.unwrap();
            let mut hello = [0; 20];
            guest.read_exact(&mut hello).await.unwrap();
            assert_eq!(&hello[..4], b"GHD1");
            assert_eq!(&hello[4..], id.as_bytes());
            guest.write_all(b"GHD1 OK\nRFB 003.008\n").await.unwrap();
        });
        let mut stream = desktop_handshake(host, id, b"GHD1").await.unwrap();
        let mut banner = [0; 12];
        stream.read_exact(&mut banner).await.unwrap();
        assert_eq!(&banner, b"RFB 003.008\n");
        task.await.unwrap();
    }
}
