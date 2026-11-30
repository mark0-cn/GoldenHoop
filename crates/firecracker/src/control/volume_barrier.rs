//! A private PID1 receipt for the original ordered set of mounted data volumes.
use super::{
    GUEST_CONTROL_VERSION, GuestBarrierPhase, GuestFilesystemState,
    volume_boot::GuestVolumeMountReport,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuestVolumeBarrierOperation {
    Quiesce,
    Status,
    Thaw,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuestVolumeBarrierInfo {
    pub protocol: u16,
    pub format: u16,
    pub generation: Uuid,
    pub barrier: Uuid,
    pub phase: GuestBarrierPhase,
    pub workload_frozen: bool,
    pub thaw_started: bool,
    pub volumes: GuestVolumeMountReport,
    /// One state per exact boot slot. Read-only mounts are never frozen or thawed.
    pub filesystems: Vec<GuestFilesystemState>,
}

impl GuestVolumeBarrierInfo {
    pub fn validate(
        &self,
        original: &GuestVolumeMountReport,
        barrier: Uuid,
    ) -> Result<(), &'static str> {
        use GuestFilesystemState::{Frozen, NotDispatched, Thawed, Unknown};

        original.validate(&original.plan)?;
        if self.protocol != GUEST_CONTROL_VERSION
            || self.format != 1
            || self.generation != original.plan.generation
            || barrier.is_nil()
            || self.barrier != barrier
            || &self.volumes != original
            || self.filesystems.len() != original.mounts.len()
        {
            return Err("guest volume barrier differs from the original mounts or operation");
        }
        if self
            .filesystems
            .iter()
            .zip(&original.mounts)
            .any(|(&state, mount)| {
                if mount.device.read_only {
                    state != NotDispatched
                } else {
                    match self.phase {
                        GuestBarrierPhase::Quiesced => state != Frozen,
                        GuestBarrierPhase::Resumed => !matches!(state, Thawed | NotDispatched),
                        GuestBarrierPhase::Quiescing => matches!(state, Thawed | Unknown),
                        GuestBarrierPhase::Unknown => false,
                    }
                }
            })
            || match self.phase {
                GuestBarrierPhase::Quiesced => !self.workload_frozen || self.thaw_started,
                GuestBarrierPhase::Resumed => self.workload_frozen || !self.thaw_started,
                GuestBarrierPhase::Quiescing => self.thaw_started,
                GuestBarrierPhase::Unknown => false,
            }
        {
            return Err("guest volume barrier lacks the required per-mount and workload state");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{
        GuestControlRequest,
        volume_boot::{GuestVolumeBoot, GuestVolumeDevice, GuestVolumeMount},
    };

    #[test]
    fn volume_barrier_binds_all_original_mounts_and_never_claims_a_partial_freeze() {
        let generation = Uuid::new_v4();
        let devices = [false, true, false]
            .into_iter()
            .enumerate()
            .map(|(i, read_only)| GuestVolumeDevice {
                mount_name: format!("data-{i}"),
                serial: format!("1{i}"),
                filesystem_uuid: Uuid::new_v4(),
                capacity_bytes: 16 * 1024 * 1024,
                read_only,
            })
            .collect::<Vec<_>>();
        let original = GuestVolumeMountReport {
            plan: GuestVolumeBoot {
                format: 1,
                generation,
                root_serial: "99".into(),
                devices: devices.clone(),
            },
            anchor_mount_id: 30,
            anchor_read_only: true,
            anchor_no_suid: true,
            anchor_no_device: true,
            anchor_no_exec: true,
            mounts: devices
                .into_iter()
                .zip(0..)
                .map(|(device, slot)| GuestVolumeMount {
                    block_read_only: device.read_only,
                    device,
                    major: 254,
                    minor: slot,
                    mount_id: 31 + u64::from(slot),
                    no_suid: true,
                    no_device: true,
                })
                .collect(),
        };
        let id = Uuid::new_v4();
        use GuestFilesystemState::{Frozen, NotDispatched, Thawed, Unknown};
        let mut info = GuestVolumeBarrierInfo {
            protocol: GUEST_CONTROL_VERSION,
            format: 1,
            generation,
            barrier: id,
            phase: GuestBarrierPhase::Quiesced,
            workload_frozen: true,
            thaw_started: false,
            volumes: original.clone(),
            filesystems: vec![Frozen, NotDispatched, Frozen],
        };
        info.validate(&original, id).unwrap();
        assert!(info.validate(&original, Uuid::new_v4()).is_err());
        let mut foreign = original.clone();
        foreign.mounts[0].mount_id = 40;
        assert!(info.validate(&foreign, id).is_err());
        info.filesystems[1] = Frozen;
        assert!(info.validate(&original, id).is_err());
        info.filesystems[1] = NotDispatched;
        info.filesystems[2] = Unknown;
        assert!(info.validate(&original, id).is_err());
        info.phase = GuestBarrierPhase::Unknown;
        info.validate(&original, id).unwrap();
        info.phase = GuestBarrierPhase::Resumed;
        info.workload_frozen = false;
        info.thaw_started = true;
        assert!(info.validate(&original, id).is_err());
        info.filesystems = vec![Thawed, NotDispatched, Thawed];
        info.validate(&original, id).unwrap();
        info.filesystems.pop();
        assert!(info.validate(&original, id).is_err());
    }

    #[test]
    fn volume_barrier_frames_cannot_supply_mounts_or_unknown_operations() {
        let frame = serde_json::json!({
            "guest_control": "volume_barrier", "operation": "quiesce",
            "generation": Uuid::new_v4(), "barrier": Uuid::new_v4()
        });
        assert!(matches!(
            serde_json::from_value(frame.clone()).unwrap(),
            GuestControlRequest::VolumeBarrier {
                operation: GuestVolumeBarrierOperation::Quiesce,
                ..
            }
        ));
        let mut bad = frame.clone();
        bad["mounts"] = serde_json::json!(["data"]);
        assert!(serde_json::from_value::<GuestControlRequest>(bad).is_err());
        let mut bad = frame;
        bad["operation"] = serde_json::json!("replace");
        assert!(serde_json::from_value::<GuestControlRequest>(bad).is_err());
    }
}
