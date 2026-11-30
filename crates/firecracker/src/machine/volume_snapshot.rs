//! Guest/VMM effects for a trusted data snapshot session and its exact VM hold.
use super::*;
use crate::{
    checkpoint::CaptureIdentity,
    control::GuestVolumeBarrierOperation::{Quiesce, Status, Thaw},
    lifecycle::{VmJournal, VolumeSnapshotHold},
    volumes::{
        NativeVolumeReference,
        snapshot::{
            MAX_VOLUME_SNAPSHOT_BYTES, VolumeSnapshotCapture, VolumeSnapshotCopyPolicy,
            VolumeSnapshotIntent, VolumeSnapshotSlot, VolumeSnapshotStatus,
        },
    },
};
use chrono::Utc;

async fn await_stop_volume_observation(mut read: impl FnMut() -> Result<()>) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    loop {
        match read() {
            Err(error)
                if crate::volumes::retryable_metadata_error(error.as_ref()).is_some()
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            observed => return observed,
        }
    }
}

impl VmJournal {
    pub(crate) fn bind_volume_snapshot(&self, intent: &VolumeSnapshotIntent) -> Result<()> {
        let original = self
            .volume_boot
            .as_ref()
            .ok_or_else(|| invalid("original VM has no named volume set"))?;
        let owner = &self.owner;
        let source = &intent.source;
        if source.installation != owner.installation_id
            || source.sandbox != owner.sandbox_id
            || source.source_generation != owner.generation
            || source.request_sha256 != owner.request_sha256
            || intent.source_store != original.store
            || original.guest.as_ref() != Some(&intent.original.plan)
            || !intent
                .slots
                .iter()
                .map(|slot| &slot.attachment)
                .eq(&original.requests)
        {
            return Err(invalid(
                "volume snapshot differs from the original VM and volume boot binding",
            )
            .into());
        }
        intent.validate(MAX_VOLUME_SNAPSHOT_BYTES)?;
        Ok(())
    }
}

impl Machine {
    pub(crate) fn hold_volume_snapshot(&mut self, hold: VolumeSnapshotHold) -> Result<()> {
        if hold.capture.is_nil()
            || hold.store.is_nil()
            || self.record().capture_hold.is_some()
            || self.record().rootfs_hold.is_some()
            || self
                .record()
                .volume_snapshot_hold
                .is_some_and(|old| old != hold)
        {
            return Err(invalid("volume snapshot hold differs from its original operation").into());
        }
        let (_, record) = self.persistent.as_mut().expect("persistent machine");
        record.volume_snapshot_hold = Some(hold);
        let phase = record.phase.clone();
        self.set_phase(&phase)
    }

    pub(crate) fn release_volume_snapshot(&mut self, hold: VolumeSnapshotHold) -> Result<()> {
        if self.record().volume_snapshot_hold != Some(hold) {
            return Err(
                invalid("volume snapshot release differs from its original VM hold").into(),
            );
        }
        let (_, record) = self.persistent.as_mut().expect("persistent machine");
        record.volume_snapshot_hold = None;
        let phase = record.phase.clone();
        self.set_phase(&phase)
    }

    fn original_volume_inputs(&self) -> Result<Vec<(NativeVolumeReference, File)>> {
        let record = self.record();
        let binding = record
            .volume_boot
            .as_ref()
            .ok_or_else(|| invalid("original data volume boot binding absent"))?;
        let target = self
            .root_handle
            .as_ref()
            .ok_or_else(|| invalid("original volume VM root absent"))?
            .volume_target(&record.owner)?;
        let (installation, config) = self
            .volume_store
            .as_ref()
            .ok_or_else(|| invalid("original native volume store configuration absent"))?;
        config
            .open(*installation)?
            .snapshot_sources(&target, binding)
    }

    fn volume_snapshot_agent(&self, api: ApiClient) -> Result<AgentClient> {
        Ok(AgentClient::new(
            api,
            self.jail.join("vsock.sock"),
            52,
            Duration::from_secs(20),
        )?)
    }

    /// A requested stop can leave the original ext4 volumes clean for a
    /// subsequent read-only consumer. Do this after durable collection intent
    /// and never thaw or resume the workload afterwards.
    pub(crate) async fn quiesce_volumes_for_stop(&self) -> Result<()> {
        let record = self.record();
        if record.volume_boot.as_ref().is_none_or(|binding| {
            !binding
                .requests
                .iter()
                .any(|attachment| !attachment.read_only)
        }) || !record.ever_ready
            || record.capture_hold.is_some()
            || record.rootfs_hold.is_some()
            || record.volume_snapshot_hold.is_some()
        {
            return Ok(());
        }
        if record.phase != "collecting" {
            return Err(invalid("volume shutdown requires durable collection intent").into());
        }
        let api = self.api()?;
        if api.instance_info().await?.state != InstanceState::Running {
            return Err(
                invalid("original volume VM cannot be quiesced without being resumed").into(),
            );
        }
        let agent = self.volume_snapshot_agent(api)?;
        let info = agent.control_info().await?;
        // Retry only the mount read. Once PID1 receives Quiesce, an uncertain
        // reply must not cause a second guest operation.
        await_stop_volume_observation(|| self.validate_volume_guest(&info)).await?;
        if info.pids != record.resources.pids {
            return Err(invalid("volume shutdown guest task budget changed").into());
        }
        let original = info
            .volumes
            .ok_or_else(|| invalid("volume shutdown has no observed mounts"))?;
        agent
            .volume_barrier(&original, Uuid::new_v4(), Quiesce)
            .await?;
        Ok(())
    }

    pub(crate) async fn volume_snapshot_intent(
        &self,
        capture: Uuid,
    ) -> Result<VolumeSnapshotIntent> {
        self.check_expiry()?;
        let record = self.record();
        if record.capture_hold.is_some()
            || record.rootfs_hold.is_some()
            || record.volume_snapshot_hold.is_some()
            || !record.ever_ready
            || record.phase != "running"
        {
            return Err(invalid("volume snapshot requires an unfenced original running VM").into());
        }
        let api = self.api()?;
        if api.instance_info().await?.state != InstanceState::Running {
            return Err(invalid("volume snapshot original VMM is not running").into());
        }
        let info = self.volume_snapshot_agent(api)?.control_info().await?;
        self.validate_volume_guest(&info)?;
        if info.pids != record.resources.pids {
            return Err(invalid("volume snapshot guest task budget changed").into());
        }
        let original = info
            .volumes
            .ok_or_else(|| invalid("volume snapshot needs original mounted volumes"))?;
        let binding = record
            .volume_boot
            .as_ref()
            .ok_or_else(|| invalid("original volume binding absent"))?;
        let input = self.original_volume_inputs()?;
        let slots = binding
            .requests
            .iter()
            .cloned()
            .zip(input)
            .map(|(attachment, (backing, _))| VolumeSnapshotSlot {
                attachment,
                backing,
                artifact: Uuid::new_v4(),
            })
            .collect();
        let owner = &record.owner;
        let intent = VolumeSnapshotIntent {
            source: CaptureIdentity {
                installation: owner.installation_id,
                sandbox: owner.sandbox_id,
                source_generation: owner.generation,
                capture,
                request_sha256: owner.request_sha256.clone(),
            },
            source_store: binding.store,
            barrier: Uuid::new_v4(),
            original,
            slots,
        };
        record.bind_volume_snapshot(&intent)?;
        Ok(intent)
    }

    fn volume_snapshot_owner(
        &self,
        hold: VolumeSnapshotHold,
        session: &VolumeSnapshotCapture,
    ) -> Result<()> {
        self.record().bind_volume_snapshot(session.intent())?;
        if self.record().volume_snapshot_hold != Some(hold)
            || hold.capture != session.intent().source.capture
        {
            return Err(
                invalid("volume snapshot effects require the durable original VM hold").into(),
            );
        }
        self.check_expiry()
    }

    pub(crate) async fn capture_volume_snapshot(
        &self,
        hold: VolumeSnapshotHold,
        session: &mut VolumeSnapshotCapture,
        timeout: Duration,
    ) -> Result<()> {
        self.volume_snapshot_owner(hold, session)?;
        let intent = session.intent().clone();
        let api = self.api()?;
        if api.instance_info().await?.state != InstanceState::Running {
            return Err(
                invalid("volume snapshot original VMM is not running before freeze").into(),
            );
        }
        let agent = self.volume_snapshot_agent(api.clone())?;
        session.begin()?;
        let frozen = agent
            .volume_barrier(&intent.original, intent.barrier, Quiesce)
            .await?;
        session.pause_dispatched(frozen)?;
        api.pause().await?;
        if api.instance_info().await?.state != InstanceState::Paused {
            return Err(invalid("volume snapshot original VMM pause is unconfirmed").into());
        }
        session.pause_observed()?;
        let files = self
            .original_volume_inputs()?
            .into_iter()
            .zip(&intent.slots)
            .map(|((backing, file), slot)| {
                if backing != slot.backing {
                    return Err(invalid(
                        "volume snapshot original alias backing changed before copy",
                    )
                    .into());
                }
                Ok(file)
            })
            .collect::<Result<Vec<_>>>()?;
        let remaining = self
            .record()
            .owner
            .expires_at
            .signed_duration_since(Utc::now())
            .to_std()?;
        session.capture(
            &files,
            VolumeSnapshotCopyPolicy {
                max_bytes: intent.validate(MAX_VOLUME_SNAPSHOT_BYTES)?,
                timeout: timeout.min(remaining),
            },
        )?;
        self.check_expiry()?;
        self.verify_volume_mounts()?;
        if self.api()?.instance_info().await?.state != InstanceState::Paused {
            return Err(invalid("volume snapshot original VMM pause changed during copy").into());
        }
        Ok(())
    }

    pub(crate) async fn recover_volume_snapshot_source(
        &self,
        hold: VolumeSnapshotHold,
        session: &mut VolumeSnapshotCapture,
    ) -> Result<VolumeSnapshotStatus> {
        self.volume_snapshot_owner(hold, session)?;
        let status = session.status()?;
        if status.source_released {
            return Ok(status);
        }
        let intent = session.intent().clone();
        let api = self.api()?;
        match api.instance_info().await?.state {
            InstanceState::Paused => {
                if !status.control.pause_dispatched || status.control.resume_started {
                    return Err(invalid(
                        "original volume snapshot pause ownership or prior resume is unconfirmed",
                    )
                    .into());
                }
                session.resume_started()?;
                api.resume().await?;
            }
            InstanceState::Running => {
                if status.control.pause_dispatched && !status.control.resume_started {
                    return Err(invalid("running VMM does not settle a possibly delayed original volume snapshot pause").into());
                }
                if !status.control.resume_started {
                    session.resume_started()?;
                }
            }
            _ => {
                return Err(
                    invalid("original volume snapshot source state cannot be recovered").into(),
                );
            }
        }
        if api.instance_info().await?.state != InstanceState::Running {
            return Err(invalid("volume snapshot original VMM resume is unconfirmed").into());
        }
        let agent = self.volume_snapshot_agent(api)?;
        let thawed = agent
            .volume_barrier(&intent.original, intent.barrier, Thaw)
            .await?;
        if agent
            .volume_barrier(&intent.original, intent.barrier, Status)
            .await?
            != thawed
        {
            return Err(invalid("volume snapshot original thaw receipt changed").into());
        }
        let info = agent.control_info().await?;
        self.validate_volume_guest(&info)?;
        if info.pids != self.record().resources.pids
            || !matches!(
                rpc(&agent, AgentRequest::Ping).await?,
                AgentResponse::Pong { .. }
            )
        {
            return Err(invalid("volume snapshot recovered source agent or limits differ").into());
        }
        self.check_expiry()?;
        if self.api()?.instance_info().await?.state != InstanceState::Running {
            return Err(invalid("volume snapshot recovered source stopped running").into());
        }
        session.confirm_source_thawed(thawed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goldenhoop_protocol::{ApiError, ErrorCode};

    #[tokio::test]
    async fn requested_stop_retries_busy_mount_read_but_refuses_changed_identity() {
        let mut tries = 0;
        await_stop_volume_observation(|| {
            tries += 1;
            if tries < 3 {
                let busy = ApiError::new(
                    ErrorCode::BackendUnavailable,
                    crate::volumes::VOLUME_METADATA_BUSY,
                );
                Err(busy.into())
            } else {
                Ok(())
            }
        })
        .await
        .unwrap();
        assert_eq!(tries, 3);
        let mut tries = 0;
        let error = await_stop_volume_observation(|| {
            tries += 1;
            Err(ApiError::new(ErrorCode::BackendUnavailable, "unrelated backend failure").into())
        })
        .await
        .unwrap_err();
        assert_eq!(tries, 1);
        assert_eq!(
            error.downcast_ref::<ApiError>().unwrap().message,
            "unrelated backend failure"
        );
        let mut tries = 0;
        let error = await_stop_volume_observation(|| {
            tries += 1;
            Err(invalid("original mount identity differs").into())
        })
        .await
        .unwrap_err();
        assert_eq!(tries, 1);
        assert_eq!(error.to_string(), "original mount identity differs");
    }
}
