//! Prepare, validate and reclaim the storage bindings owned by this VM.
use super::*;

impl Machine {
    pub(super) fn prepare_volume_mounts(&mut self) -> Result<()> {
        let Some(binding) = self
            .persistent
            .as_ref()
            .and_then(|(_, record)| record.volume_boot.clone())
        else {
            return Ok(());
        };
        let (installation, config) = self
            .volume_store
            .clone()
            .ok_or_else(|| invalid("native VM volume store is not configured"))?;
        let store = config.open(installation)?;
        let target = self
            .root_handle
            .as_ref()
            .ok_or_else(|| invalid("native volume VM root absent"))?
            .prepare_volume_target(&self.record().owner)?;
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.jail.join("rootfs.ext4"))?;
        let metadata = root.metadata()?;
        if !metadata.is_file() || metadata.uid() != VMM_UID || metadata.nlink() != 1 {
            return Err(invalid("native original volume VM rootfs file differs").into());
        }
        let serial = crate::control::volume_boot::firecracker_file_serial(
            metadata.dev(),
            metadata.rdev(),
            metadata.ino(),
        );
        let mounted = store.publish_aliases(&target, &binding, serial, |guest| {
            let (_, record) = self.persistent.as_mut().expect("bound persistent machine");
            record
                .volume_boot
                .as_mut()
                .expect("original volume binding")
                .guest = Some(guest.clone());
            let phase = record.phase.clone();
            self.set_phase(&phase)
        })?;
        mounted.verify(&target)?;
        self.volume_mounts = Some(mounted);
        Ok(())
    }
    pub(crate) fn verify_volume_mounts(&self) -> Result<()> {
        let Some(binding) = self
            .persistent
            .as_ref()
            .and_then(|(_, record)| record.volume_boot.as_ref())
        else {
            return Ok(());
        };
        let target = self
            .root_handle
            .as_ref()
            .ok_or_else(|| invalid("original volume VM root absent"))?
            .volume_target(&self.record().owner)?;
        let (installation, config) = self
            .volume_store
            .as_ref()
            .ok_or_else(|| invalid("original volume VM store configuration absent"))?;
        config.open(*installation)?.verify_aliases(&target, binding)
    }
    pub(crate) fn validate_volume_guest(
        &self,
        info: &crate::control::GuestControlInfo,
    ) -> Result<()> {
        self.verify_volume_mounts()?;
        let wanted = self
            .persistent
            .as_ref()
            .and_then(|(_, record)| record.volume_boot.as_ref())
            .map(|binding| {
                binding
                    .guest
                    .as_ref()
                    .ok_or_else(|| invalid("native volume VM guest plan remains unconfirmed"))
            })
            .transpose()?;
        match (wanted, &info.volumes) {
            (None, None) => Ok(()),
            (Some(plan), Some(report)) => report
                .validate(plan)
                .map_err(|message| invalid(message).into()),
            _ => Err(invalid("guest volume inventory differs from native VM boot").into()),
        }
    }
    pub(super) fn collect_volume_mounts(&mut self, report: &GuestReport) -> Result<()> {
        let Some(binding) = self
            .persistent
            .as_ref()
            .and_then(|(_, record)| record.volume_boot.clone())
        else {
            return Ok(());
        };
        if !report.vmm_reaped || self.record().phase != "collecting" {
            return Err(invalid("native alias collection lacks original VM closure").into());
        }
        let gone = VolumeVmGone {
            owner: self.record().owner.clone(),
            root: self.record().vm_root.clone(),
            process: self
                .process
                .as_ref()
                .or(self.record().process.as_ref())
                .map(|process| crate::lifecycle::ProcessIdentity {
                    pid: process.pid,
                    start_ticks: process.start_ticks,
                    boot_id: process.boot_id.clone(),
                    executable_sha256: process.executable_sha256.clone(),
                    uid: process.uid,
                }),
            cgroup: self.cgroup.clone(),
        };
        gone.verify()?;
        let (installation, config) = self
            .volume_store
            .as_ref()
            .ok_or_else(|| invalid("original VM volume store configuration absent"))?;
        let store = config.open(*installation)?;
        if !store.has_alias_header(gone.owner().generation)? {
            return store.collect_aliases(&gone, None, self.volume_mounts.take(), &binding);
        }
        let target = match self
            .root_handle
            .as_ref()
            .map(|root| root.volume_target(gone.owner()))
            .transpose()
        {
            Ok(value) => value,
            Err(error)
                if error
                    .downcast_ref::<io::Error>()
                    .is_some_and(|error| error.kind() == io::ErrorKind::NotFound) =>
            {
                None
            }
            Err(error) => return Err(error),
        };
        store.collect_aliases(&gone, target.as_ref(), self.volume_mounts.take(), &binding)
    }
}
