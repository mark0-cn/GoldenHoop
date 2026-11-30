//! Journal invariants for the original source fence and grouped publication.
use super::*;
use crate::control::{GuestBarrierPhase, GuestFilesystemState};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeSnapshotPhase {
    Reserved,
    Capturing,
    Publishing,
    Captured,
    Ready,
    Failed,
    Collecting,
    Collected,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeSnapshotVmControl {
    pub freeze_dispatched: bool,
    pub pause_dispatched: bool,
    pub pause_observed: bool,
    pub resume_started: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeSnapshotStatus {
    pub capture: Uuid,
    pub phase: VolumeSnapshotPhase,
    pub reserved_bytes: u64,
    pub source_released: bool,
    pub control: VolumeSnapshotVmControl,
    pub reference: Option<VolumeSnapshotReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    #[serde(default)]
    pub source_collected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Header {
    pub(super) format: u16,
    pub(super) store: Uuid,
    pub(super) intent: VolumeSnapshotIntent,
    pub(super) producer: Actor,
}
impl Header {
    pub(super) fn id(&self) -> Uuid {
        self.intent.source.capture
    }
    pub(super) fn validate(&self, root: &Root) -> Result<u64> {
        self.producer.validate()?;
        if self.format != 1
            || self.store != root.store()
            || self.intent.source_store == self.store
            || self.intent.source.installation != root.installation()
        {
            return Err(invalid("volume snapshot original store or installation differs").into());
        }
        Ok(self.intent.validate(MAX_VOLUME_SNAPSHOT_BYTES)?)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub(super) format: u16,
    pub(super) header: Header,
    pub(super) guard: BackingIdentity,
    pub(super) phase: VolumeSnapshotPhase,
    pub(super) control: VolumeSnapshotVmControl,
    pub(super) frozen: Option<GuestVolumeBarrierInfo>,
    pub(super) publication: Option<Publication>,
    pub(super) thawed: Option<GuestVolumeBarrierInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) failure: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) collected_source: Option<crate::checkpoint::CaptureIdentity>,
}

impl Record {
    pub(super) fn new(header: Header, guard: BackingIdentity) -> Self {
        Self {
            format: 1,
            header,
            guard,
            phase: VolumeSnapshotPhase::Reserved,
            control: VolumeSnapshotVmControl::default(),
            frozen: None,
            publication: None,
            thawed: None,
            failure: None,
            collected_source: None,
        }
    }

    pub(super) fn source_released(&self) -> bool {
        self.thawed.is_some()
            || self.collected_source.is_some()
            || !self.control.freeze_dispatched
                && matches!(
                    self.phase,
                    VolumeSnapshotPhase::Failed
                        | VolumeSnapshotPhase::Collecting
                        | VolumeSnapshotPhase::Collected
                )
    }

    pub(super) fn validate_frozen(&self, frozen: &GuestVolumeBarrierInfo) -> Result<()> {
        let intent = &self.header.intent;
        frozen
            .validate(&intent.original, intent.barrier)
            .map_err(invalid)?;
        if frozen.phase != GuestBarrierPhase::Quiesced {
            return Err(invalid("volume snapshot original guest freeze is unconfirmed").into());
        }
        Ok(())
    }

    pub(super) fn validate_thawed(&self, thawed: &GuestVolumeBarrierInfo) -> Result<()> {
        let intent = &self.header.intent;
        thawed
            .validate(&intent.original, intent.barrier)
            .map_err(invalid)?;
        if thawed.phase != GuestBarrierPhase::Resumed
            || self.frozen.is_some()
                && thawed
                    .filesystems
                    .iter()
                    .zip(&intent.original.mounts)
                    .any(|(state, mount)| {
                        !mount.device.read_only && *state != GuestFilesystemState::Thawed
                    })
        {
            return Err(invalid(
                "volume snapshot original thaw lacks a complete release observation",
            )
            .into());
        }
        Ok(())
    }

    pub(super) fn validate(&self, root: &Root) -> Result<()> {
        use VolumeSnapshotPhase::*;
        self.header.validate(root)?;
        let control = self.control;
        if self.format != 1
            || self.guard.inode == 0
            || self.guard.birth_nanoseconds >= 1_000_000_000
            || self.frozen.is_some() != control.pause_dispatched
            || control.pause_dispatched && !control.freeze_dispatched
            || control.pause_observed && !control.pause_dispatched
            || self.publication.is_some() && !control.pause_observed
            || control.resume_started
                && (!control.freeze_dispatched
                    || matches!(self.phase, Reserved | Capturing | Publishing))
            || self.thawed.is_some() && !control.resume_started
            || self.failure.as_ref().is_some_and(|reason| {
                reason.is_empty()
                    || reason.len() > 2048
                    || !matches!(self.phase, Failed | Collecting | Collected)
            })
            || self.collected_source.as_ref().is_some_and(|source| {
                source != &self.header.intent.source
                    || !matches!(self.phase, Failed | Ready | Collecting | Collected)
            })
            || match self.phase {
                Reserved => control.freeze_dispatched || self.publication.is_some(),
                Capturing => !control.freeze_dispatched || self.publication.is_some(),
                Publishing | Captured => self.publication.is_none() || self.thawed.is_some(),
                Ready => self.publication.is_none() || self.thawed.is_none(),
                Failed => false,
                Collecting | Collected => !self.source_released(),
            }
        {
            return Err(invalid(
                "volume snapshot journal phase, source fence or publication differs",
            )
            .into());
        }
        if let Some(frozen) = &self.frozen {
            self.validate_frozen(frozen)?;
        }
        if let Some(thawed) = &self.thawed {
            self.validate_thawed(thawed)?;
        }
        if let Some(publication) = &self.publication {
            publication.validate(root, &self.header.intent)?;
            if Some(&publication.manifest.frozen) != self.frozen.as_ref() {
                return Err(invalid("volume snapshot manifest lacks its original freeze").into());
            }
        }
        Ok(())
    }

    pub(super) fn status(&self) -> Result<VolumeSnapshotStatus> {
        let reserved_bytes = if self.phase == VolumeSnapshotPhase::Collected {
            0
        } else {
            self.header.intent.validate(MAX_VOLUME_SNAPSHOT_BYTES)?
        };
        let reference = if self.phase == VolumeSnapshotPhase::Ready {
            Some(
                self.publication
                    .as_ref()
                    .ok_or_else(|| invalid("ready volume snapshot reference absent"))?
                    .reference
                    .clone(),
            )
        } else {
            None
        };
        Ok(VolumeSnapshotStatus {
            capture: self.header.id(),
            phase: self.phase,
            reserved_bytes,
            source_released: self.source_released(),
            control: self.control,
            reference,
            failure: self.failure.clone(),
            source_collected: self.collected_source.is_some(),
        })
    }
}
