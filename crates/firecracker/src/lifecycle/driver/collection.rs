//! Confirm supervisor death and resource absence before marking a generation collected.
use super::*;

impl NativeEngine {
    pub(super) fn supervisor_alive(&self, record: &VmJournal) -> Result<bool> {
        let Some(expected) = &record.supervisor else {
            return Ok(false);
        };
        if expected.uid != 0
            || expected.executable_sha256 != self.inner.cfg.supervisor.sha256
            || record.supervisor_artifact != self.inner.cfg.supervisor
        {
            return Err(invalid("native supervisor artifact or root identity differs").into());
        }
        match crate::lifecycle::reaper::recorded(expected)? {
            Some(target) => target.authenticated_live(expected),
            None => Ok(false),
        }
    }

    pub(super) fn retain_dead_supervisor_diagnostics(
        &self,
        record: &mut VmJournal,
        error: &str,
    ) -> Result<()> {
        if self.supervisor_alive(record)? {
            return Err(invalid("live supervisor retains exclusive journal writes").into());
        }
        let group = self
            .inner
            .cfg
            .paths(record.owner.generation)?
            .supervisor_cgroup;
        for name in [
            "memory.current",
            "memory.peak",
            "memory.events.local",
            "memory.stat",
            "io.stat",
            "pids.events",
            "cpu.stat",
        ] {
            match File::open(group.join(name)) {
                Ok(file) => {
                    let mut text = String::new();
                    file.take(8193).read_to_string(&mut text)?;
                    if text.len() > 8192 {
                        return Err(
                            invalid("supervisor resource event observation exceeds limit").into(),
                        );
                    }
                    record.supervisor_cgroup_events.insert(name.into(), text);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound && !group.try_exists()? => (),
                Err(e) => return Err(e.into()),
            }
        }
        let path = self
            .inner
            .cfg
            .data_root
            .join("records")
            .join(format!("{}.supervisor.log", record.owner.sandbox_id));
        match trusted_file(&path) {
            Ok(mut file) => {
                use std::io::{Seek, SeekFrom};
                let length = file.metadata()?.len();
                file.seek(SeekFrom::Start(length.saturating_sub(16384)))?;
                let mut bytes = Vec::new();
                file.take(16384).read_to_end(&mut bytes)?;
                record.supervisor_stderr_tail = String::from_utf8_lossy(&bytes).into();
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        if record.error.is_none() {
            record.error = Some(error.chars().take(2048).collect());
        }
        atomic_json(&self.inner.cfg.record_path(record.owner.sandbox_id), record)
    }

    pub(super) fn physical_absence(&self, record: &VmJournal) -> Result<bool> {
        if matches!(
            self.child_state(record.owner.sandbox_id, record.supervisor.as_ref())?,
            ChildState::Running
        ) {
            return Ok(false);
        }
        physical_absence(&self.inner.cfg, record)
    }

    pub(super) async fn settle_collected(&self, record: &VmJournal) -> Result<()> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if matches!(
                self.child_state(record.owner.sandbox_id, record.supervisor.as_ref())?,
                ChildState::NotOwned
            ) && !supervisor_gone(record)?
                && let Some(identity) = &record.supervisor
                && let Some(target) = crate::lifecycle::reaper::recorded(identity)?
            {
                let _ = target.collected()?;
            }
            // After an acknowledged stop, wait for the original identity's
            // actual absence. Its /proc/exe can disappear before exit/reaping;
            // this read-only wait must not reauthenticate a running service.
            if supervisor_gone(record)? {
                supervisor::collect_supervisor_cgroup(&self.inner.cfg, record)?;
                if self.physical_absence(record)? {
                    self.close_collected_restore(record).await?;
                    let mut updated = self.load(record.owner.sandbox_id)?;
                    if updated.owner != record.owner {
                        return Err(invalid("native generation changed during collection").into());
                    }
                    updated.phase = "collected".into();
                    atomic_json(
                        &self.inner.cfg.record_path(record.owner.sandbox_id),
                        &updated,
                    )?;
                    self.close_collected_volume_snapshot(&updated)?;
                    self.close_collected_rootfs_boot(&updated).await?;
                    self.inner
                        .children
                        .lock()
                        .map_err(|_| invalid("native child registry poisoned"))?
                        .remove(&record.owner.sandbox_id);
                    return Ok(());
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(
                    invalid("native supervisor/process/filesystem collection unconfirmed").into(),
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub(super) async fn collect_dead(&self, record: &VmJournal) -> Result<()> {
        if matches!(
            self.child_state(record.owner.sandbox_id, record.supervisor.as_ref())?,
            ChildState::Running
        ) {
            return Err(invalid(
                "owned supervisor is still preparing; refresh its durable identity before recovery",
            )
            .into());
        }
        if self.supervisor_alive(record)? {
            return Err(invalid("live native supervisor must own collection").into());
        }
        if let Some(identity) = &record.supervisor {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            loop {
                // Refresh the owned child wait first, then use a descriptor-bound
                // nonchild observation. An exited but unreaped writer is live
                // authority for neither journal mutation nor root collection.
                self.child_state(record.owner.sandbox_id, Some(identity))?;
                if let Some(target) = crate::lifecycle::reaper::recorded(identity)? {
                    let _ = target.collected()?;
                }
                if crate::lifecycle::reaper::process_absent(identity)? {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(invalid("original supervisor reaping unconfirmed").into());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        let mut machine = Machine::recover_for_collection(&self.inner.cfg, record.clone())?;
        let mut report = GuestReport::empty(record.owner.generation);
        machine.collect(&mut report).await?;
        self.settle_collected(record).await
    }

    pub(super) async fn remove_owned(&self, record: &VmJournal) -> Result<()> {
        if record.phase == "vm_collected" && self.physical_absence(record)? {
            return self.settle_collected(record).await;
        }
        if self.physical_absence(record)? {
            return self.settle_collected(record).await;
        }
        if self.supervisor_alive(record)? {
            if ["reserved", "preparing", "launch_intent", "tracked"]
                .contains(&record.phase.as_str())
            {
                if matches!(
                    self.child_state(record.owner.sandbox_id, record.supervisor.as_ref())?,
                    ChildState::NotOwned
                ) {
                    return Err(invalid("unacknowledged adopted supervisor must settle its original effect before stop").into());
                }
                let identity = record
                    .supervisor
                    .as_ref()
                    .ok_or_else(|| invalid("native supervisor identity missing"))?;
                let fd = track_process(identity)?;
                let group = self
                    .inner
                    .cfg
                    .paths(record.owner.generation)?
                    .supervisor_cgroup;
                let _group = crate::lifecycle::cgroup::recorded(
                    &group,
                    record.supervisor_cgroup_identity.as_ref(),
                    &record.owner,
                )?
                .ok_or_else(|| invalid("supervisor cgroup missing"))?;
                let _membership =
                    crate::lifecycle::reaper::group_child(identity.pid, Some(&group), false)?
                        .ok_or_else(|| invalid("owned supervisor generation group is absent"))?;
                // SAFETY: the authenticated pidfd stays open and a null siginfo requests default metadata.
                let result = unsafe {
                    libc::syscall(
                        libc::SYS_pidfd_send_signal,
                        fd.as_raw_fd(),
                        libc::SIGTERM,
                        std::ptr::null::<libc::siginfo_t>(),
                        0,
                    )
                };
                if result < 0 && io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
                    return Err(io::Error::last_os_error().into());
                }
                return self.settle_collected(record).await;
            }
            let result = self
                .supervisor_call(record, SupervisorOperation::Stop)
                .await;
            if result.is_err() && self.supervisor_alive(record)? {
                return Err(
                    invalid("native stop response is uncertain; supervisor retained").into(),
                );
            }
            self.settle_collected(record).await
        } else {
            self.collect_dead(record).await
        }
    }

    pub async fn reap_expired(&self) -> std::result::Result<Vec<Uuid>, ApiError> {
        let mut collected = Vec::new();
        let mut errors = false;
        for record in self.records().map_err(unavailable)? {
            if record.phase != "collected" && record.expired().map_err(unavailable)? {
                let lock = self.vm_lock(record.owner.sandbox_id).await;
                let _guard = lock.lock().await;
                match self.remove_owned(&record).await {
                    Ok(()) => collected.push(record.owner.sandbox_id),
                    Err(_) => errors = true,
                }
            }
        }
        if errors {
            return Err(unavailable(
                "some expired native generations remain unconfirmed",
            ));
        }
        Ok(collected)
    }
}
