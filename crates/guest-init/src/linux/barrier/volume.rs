//! Only PID1 may freeze the original mounted data filesystems. A failed ioctl
//! response is uncertain; neither a retry nor a different ID owns that mount.
use super::*;
use crate::linux::volumes::MountedVolumes;
use goldenhoop_firecracker::control::{
    GuestFilesystemState::{self, Frozen, NotDispatched, Thawed, Unknown},
    GuestVolumeBarrierInfo, GuestVolumeBarrierOperation,
    volume_boot::GuestVolumeMountReport,
};

pub(super) struct Active {
    info: GuestVolumeBarrierInfo,
    writable: Vec<Option<File>>,
}

impl Active {
    fn new(id: Uuid, original: GuestVolumeMountReport, writable: Vec<Option<File>>) -> Self {
        Self {
            info: GuestVolumeBarrierInfo {
                protocol: GUEST_CONTROL_VERSION,
                format: 1,
                generation: original.plan.generation,
                barrier: id,
                phase: GuestBarrierPhase::Quiescing,
                workload_frozen: false,
                thaw_started: false,
                filesystems: vec![NotDispatched; original.mounts.len()],
                volumes: original,
            },
            writable,
        }
    }

    pub(super) fn blocks(&self) -> bool {
        self.info.phase != GuestBarrierPhase::Resumed
    }

    fn observe(&mut self, barrier: &Barrier, mounted: &MountedVolumes) -> io::Result<()> {
        let observation = (|| {
            barrier.membership()?;
            if mounted.observe()? != self.info.volumes {
                return Err(invalid("original volume barrier mounts changed"));
            }
            frozen()
        })();
        let frozen = match observation {
            Ok(value) => value,
            Err(error) => {
                self.info.phase = GuestBarrierPhase::Unknown;
                barrier.admission.close();
                return Err(error);
            }
        };
        self.info.workload_frozen = frozen;
        if matches!(
            (self.info.phase, frozen),
            (GuestBarrierPhase::Quiesced, false) | (GuestBarrierPhase::Resumed, true)
        ) {
            self.info.phase = GuestBarrierPhase::Unknown;
            barrier.admission.close();
        }
        Ok(())
    }

    fn confirm(&mut self, phase: GuestBarrierPhase) -> io::Result<GuestVolumeBarrierInfo> {
        let mut reply = self.info.clone();
        reply.phase = phase;
        reply
            .validate(&self.info.volumes, self.info.barrier)
            .map_err(invalid)?;
        self.info.phase = phase;
        Ok(reply)
    }

    fn change_filesystems(&mut self, freeze: bool) -> io::Result<()> {
        let mounts = &self.info.volumes.mounts;
        let writable = &self.writable;
        change_slots(
            &mut self.info.filesystems,
            |slot| mounts[slot].device.read_only,
            freeze,
            |slot, freeze| {
                let file = writable
                    .get(slot)
                    .and_then(Option::as_ref)
                    .ok_or_else(|| invalid("owned writable volume descriptor is absent"))?;
                change_filesystem_freeze(file, freeze)
            },
        )
    }

    async fn quiesce(
        &mut self,
        barrier: &Barrier,
        mounted: &MountedVolumes,
    ) -> io::Result<GuestVolumeBarrierInfo> {
        if self.info.phase == GuestBarrierPhase::Quiesced && !self.info.thaw_started {
            self.observe(barrier, mounted)?;
            if self.info.phase == GuestBarrierPhase::Quiesced {
                return self.confirm(GuestBarrierPhase::Quiesced);
            }
        }
        if self.info.phase != GuestBarrierPhase::Quiescing || self.info.thaw_started {
            return Err(invalid("original volume capture is spent or uncertain"));
        }
        barrier.admission.close();
        // Any cancelled await leaves a fenced original operation. Only the
        // complete original observation below can replace this phase.
        self.info.phase = GuestBarrierPhase::Unknown;
        let _drained = barrier.admission.drain().await?;
        barrier.membership()?;
        set_frozen(true).await?;
        self.observe(barrier, mounted)?;
        if !self.info.workload_frozen {
            return Err(invalid("volume capture workloads are not frozen"));
        }
        self.change_filesystems(true)?;
        self.observe(barrier, mounted)?;
        self.confirm(GuestBarrierPhase::Quiesced)
    }

    async fn thaw(
        &mut self,
        barrier: &Barrier,
        mounted: &MountedVolumes,
    ) -> io::Result<GuestVolumeBarrierInfo> {
        if self.info.phase == GuestBarrierPhase::Resumed {
            self.observe(barrier, mounted)?;
            if self.info.phase != GuestBarrierPhase::Resumed {
                return Err(invalid("resumed volume operation no longer observed"));
            }
            return self.confirm(GuestBarrierPhase::Resumed);
        }
        barrier.admission.close();
        self.info.thaw_started = true;
        self.info.phase = GuestBarrierPhase::Unknown;
        let _drained = barrier.admission.drain().await?;
        self.observe(barrier, mounted)?;
        self.change_filesystems(false)?;
        // No workload resumes until every owned filesystem has thawed. A
        // cancelled cgroup thaw may be observed on this same already-spent ID.
        set_frozen(false).await?;
        self.observe(barrier, mounted)?;
        let reply = self.confirm(GuestBarrierPhase::Resumed)?;
        self.writable.clear();
        barrier.admission.open.store(true, Ordering::SeqCst);
        Ok(reply)
    }
}

fn change_slots(
    states: &mut [GuestFilesystemState],
    read_only: impl Fn(usize) -> bool,
    freeze: bool,
    mut change: impl FnMut(usize, bool) -> io::Result<()>,
) -> io::Result<()> {
    // Refuse before a new effect if any original ioctl ownership is unknown.
    if states.iter().enumerate().any(|(slot, state)| {
        *state == Unknown
            || read_only(slot) && *state != NotDispatched
            || freeze && *state != NotDispatched
    }) {
        return Err(invalid(
            "volume filesystem transition is uncertain or already spent",
        ));
    }
    for pos in 0..states.len() {
        let slot = if freeze { pos } else { states.len() - 1 - pos };
        if read_only(slot) || !freeze && states[slot] != Frozen {
            continue;
        }
        states[slot] = Unknown;
        change(slot, freeze)?;
        states[slot] = if freeze { Frozen } else { Thawed };
    }
    Ok(())
}

pub(super) async fn request(
    barrier: &Barrier,
    request: GuestControlRequest,
    mounted: &MountedVolumes,
) -> io::Result<GuestVolumeBarrierInfo> {
    use GuestVolumeBarrierOperation::{Quiesce, Status, Thaw};

    let GuestControlRequest::VolumeBarrier {
        generation,
        barrier: id,
        operation,
    } = request
    else {
        return Err(invalid("not a guest volume barrier request"));
    };
    let mut state = barrier.state.lock().await;
    if id.is_nil() || generation.is_nil() || barrier.generation().await != Some(generation) {
        return Err(invalid("volume barrier generation or operation differs"));
    }
    if state.memory_barrier_active() || state.rootfs.as_ref().is_some_and(rootfs::Active::blocks) {
        return Err(invalid(
            "volume request is fenced by an active memory or rootfs barrier",
        ));
    }
    let exact = state
        .volume
        .as_ref()
        .is_some_and(|active| active.info.barrier == id && active.info.generation == generation);
    if !exact {
        if operation == Status
            || state.volume.as_ref().is_some_and(Active::blocks)
            || state.seen.contains(&id)
            || state.seen.len() >= 128
        {
            return Err(invalid(
                "volume barrier is active, spent, foreign or exhausted",
            ));
        }
        barrier.membership()?;
        if frozen()?
            || !barrier.admission.open.load(Ordering::SeqCst)
            || barrier.admission.uncertain.load(Ordering::SeqCst)
        {
            return Err(invalid(
                "volume barrier cannot adopt a pre-existing workload fence",
            ));
        }
        let original = mounted.observe()?;
        if original.plan.generation != generation {
            return Err(invalid(
                "mounted volumes belong to another guest generation",
            ));
        }
        let descriptors = if operation == Quiesce {
            mounted.writable_snapshot_mounts(&original)?
        } else {
            Vec::new()
        };
        let mut active = Active::new(id, original, descriptors);
        if operation == Thaw {
            // Close a never-dispatched capture without sending a thaw. This
            // prevents a delayed request from acquiring the released ID.
            active.info.thaw_started = true;
            let reply = active.confirm(GuestBarrierPhase::Resumed)?;
            state.seen.insert(id);
            state.volume = Some(active);
            return Ok(reply);
        }
        state.seen.insert(id);
        state.volume = Some(active);
    }
    let active = state.volume.as_mut().expect("original volume barrier");
    match operation {
        Quiesce => active.quiesce(barrier, mounted).await,
        Status => {
            active.observe(barrier, mounted)?;
            active.confirm(active.info.phase)
        }
        Thaw => active.thaw(barrier, mounted).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_freeze_cannot_be_recaptured_or_treated_as_safe_to_thaw() {
        let mut states = [NotDispatched; 4];
        let mut dispatched = Vec::new();
        let read_only = |slot| slot == 1;
        assert!(
            change_slots(&mut states, read_only, true, |slot, _| {
                dispatched.push(slot);
                if slot == 2 {
                    return Err(io::Error::from_raw_os_error(libc::EBUSY));
                }
                Ok(())
            })
            .is_err()
        );
        assert_eq!(dispatched, [0, 2]);
        assert_eq!(states, [Frozen, NotDispatched, Unknown, NotDispatched]);
        for freeze in [true, false] {
            assert!(
                change_slots(&mut states, read_only, freeze, |_, _| {
                    panic!("uncertain original volume dispatch must remain fenced")
                })
                .is_err()
            );
        }
    }

    #[test]
    fn recovery_thaws_original_writable_mounts_in_reverse_and_does_not_touch_ro() {
        let mut states = [Frozen, NotDispatched, Frozen, Thawed];
        let mut dispatched = Vec::new();
        change_slots(
            &mut states,
            |slot| slot == 1,
            false,
            |slot, freeze| {
                assert!(!freeze);
                dispatched.push(slot);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(dispatched, [2, 0]);
        assert_eq!(states, [Thawed, NotDispatched, Thawed, Thawed]);
        change_slots(
            &mut states,
            |slot| slot == 1,
            false,
            |_, _| panic!("a repeated thaw must not replay a completed ioctl"),
        )
        .unwrap();
    }
}
