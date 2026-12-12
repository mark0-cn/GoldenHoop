//! Collect the VMM and its owned resources, with best-effort drop fencing.
use super::*;

impl Machine {
    pub(crate) fn exited(&self) -> io::Result<bool> {
        let Some(fd) = &self.pidfd else {
            return Ok(false);
        };
        let mut descriptor = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: descriptor points to one initialized pollfd and its pidfd remains open.
        let result = unsafe { libc::poll(&mut descriptor, 1, 0) };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(result > 0 && descriptor.revents & libc::POLLIN != 0)
    }

    pub(crate) async fn collect(&mut self, report: &mut GuestReport) -> Result<()> {
        if let Some(root) = &self.root_handle {
            root.verify()?;
            root.fence_producer()?;
            self.check_root_marker(self.recovered)?;
        }
        // Refuse a replaced/unacknowledged group before any direct PID signal.
        if let Some(group) = &self.cgroup_handle {
            group.verify()?;
        }
        if let Some((_, record)) = &mut self.persistent {
            // This is collection intent, not a claim of process absence. Every
            // resumption below still positively collects runtime identities.
            record.root_collection_started |= self.root_handle.is_some();
            self.set_phase("collecting")?;
        }
        let mut pids = BTreeSet::new();
        // Capture descriptor-bound owned identities before termination. A
        // private live bootstrap owns only this generation's host children;
        // a recovered manager must use recorded identity or actual cgroup proof.
        if let Some(pid) = self.candidate_pid {
            pids.insert(pid as i32);
        }
        if let Some(process) = &self.process {
            pids.insert(process.pid as i32);
        }
        if let Some(group) = &self.cgroup_handle {
            for pid in group.read("cgroup.procs")?.split_whitespace() {
                pids.insert(pid.parse::<i32>()?);
            }
        }
        let mut targets = Vec::new();
        for pid in pids {
            let target = if let Some(process) = &self.process
                && process.pid == pid as u32
            {
                crate::lifecycle::reaper::recorded(&crate::lifecycle::ProcessIdentity {
                    pid: process.pid,
                    start_ticks: process.start_ticks,
                    boot_id: process.boot_id.clone(),
                    executable_sha256: process.executable_sha256.clone(),
                    uid: process.uid,
                })?
            } else {
                crate::lifecycle::reaper::group_child(
                    pid as u32,
                    self.cgroup_handle.as_ref().map(|_| self.cgroup.as_path()),
                    !self.recovered,
                )?
            };
            if let Some(target) = target {
                targets.push(target);
            }
        }
        if let Some(group) = &self.cgroup_handle {
            group.write("cgroup.kill", b"1")?;
        }
        if let Some(fd) = &self.pidfd {
            // SAFETY: the owned pidfd is live and a null siginfo requests default metadata.
            let result = unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    fd.as_raw_fd(),
                    libc::SIGKILL,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                )
            };
            if result < 0 && io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
                return Err(io::Error::last_os_error().into());
            }
        }
        if let Some(child) = self.launcher.as_mut() {
            if child.try_wait()?.is_none() {
                child.start_kill()?;
            }
            tokio::time::timeout(Duration::from_secs(10), child.wait()).await??;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let mut pending = Vec::new();
            for target in targets {
                if !target.collected()? {
                    pending.push(target);
                }
            }
            targets = pending;
            let empty = if let Some(group) = &self.cgroup_handle {
                group.empty()?
            } else {
                true
            };
            if targets.is_empty() && empty && (self.pidfd.is_none() || self.exited()?) {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(invalid("owned VMM/cgroup collection could not be confirmed").into());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        report.vmm_reaped = true;
        if let Some(console) = self.console.take() {
            let (bytes, truncated) =
                tokio::time::timeout(Duration::from_secs(5), console).await???;
            report.console = String::from_utf8_lossy(&bytes).into_owned();
            report.console_truncated = truncated;
        }
        if let Some(group) = &self.cgroup_handle {
            group.remove_empty()?;
            self.cgroup_handle = None;
        }
        self.collect_volume_mounts(report)?;
        if self.root_handle.is_some() {
            // Runtime identities have just been collected. Collection intent
            // was durable before the first destructive effect above.
            self.root_handle
                .as_ref()
                .ok_or_else(|| invalid("VM root handle lost"))?
                .remove_all()?;
            self.root_handle = None;
        }
        report.root_absent = crate::lifecycle::recovery::absent(&self.root)?;
        report.cgroup_absent = crate::lifecycle::recovery::absent(&self.cgroup)?;
        if !report.root_absent || !report.cgroup_absent {
            return Err(invalid("owned filesystem collection unconfirmed").into());
        }
        if self.persistent.is_some() {
            self.set_phase("vm_collected")?;
        }
        Ok(())
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        // Best effort fencing is not evidence of collection. Explicit collect
        // above alone may set CleanupState::Complete.
        if self
            .root_handle
            .as_ref()
            .is_some_and(|root| root.verify().is_err() || root.fence_producer().is_err())
        {
            return;
        }
        if (self.persistent.is_none() || !self.recovered)
            && let Some(group) = &self.cgroup_handle
        {
            let _ = group.write("cgroup.kill", b"1");
        }
    }
}
