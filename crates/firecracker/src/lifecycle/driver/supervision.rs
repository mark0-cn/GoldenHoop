//! Start and authenticate a VM supervisor and wait for its readiness receipt.
use super::*;

impl NativeEngine {
    pub(super) fn prepare_supervisor_group(&self, record: &mut VmJournal) -> Result<()> {
        let group = self
            .inner
            .cfg
            .paths(record.owner.generation)?
            .supervisor_cgroup;
        std::fs::create_dir(&group)?;
        let group = crate::lifecycle::cgroup::Group::capture(&group)?;
        record.supervisor_cgroup_identity = Some(group.identity());
        atomic_json(&self.inner.cfg.record_path(record.owner.sandbox_id), record)?;
        // Persist the actual object before limits, membership or child launch.
        for (file, value) in [
            ("cpu.max", "100000 100000"),
            ("memory.max", "134217728"),
            ("memory.swap.max", "0"),
            ("pids.max", "8"),
        ] {
            group.write(file, value.as_bytes())?;
            if group.read(file)?.trim() != value {
                return Err(invalid("supervisor cgroup budget readback mismatch").into());
            }
        }
        Ok(())
    }

    pub(super) fn spawn_supervisor(
        &self,
        record: &VmJournal,
        input: Option<File>,
    ) -> Result<tokio::process::Child> {
        if let Some(binding) = &record.rootfs_boot {
            self.inner
                .cfg
                .rootfs_store()?
                .dispatch_boot(&binding.target)?;
        }
        let group = self
            .inner
            .cfg
            .paths(record.owner.generation)?
            .supervisor_cgroup;
        let group = crate::lifecycle::cgroup::recorded(
            &group,
            record.supervisor_cgroup_identity.as_ref(),
            &record.owner,
        )?
        .ok_or_else(|| invalid("supervisor cgroup missing"))?;
        let tasks = group.file("cgroup.procs", true)?;
        let descriptor = tasks.as_raw_fd();
        let lock = self.inner._installation_lock.as_raw_fd();
        let stderr = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(
                self.inner
                    .cfg
                    .data_root
                    .join("records")
                    .join(format!("{}.supervisor.log", record.owner.sandbox_id)),
            )?;
        let metadata = stderr.metadata()?;
        if !metadata.is_file() || metadata.uid() != 0 || metadata.mode() & 0o077 != 0 {
            return Err(invalid("native supervisor diagnostic file ownership mismatch").into());
        }
        let mut command = tokio::process::Command::new(&record.supervisor_artifact.path);
        let inherited = input
            .as_ref()
            .map(|file| {
                // SAFETY: file remains borrowed and this command takes an integer minimum descriptor.
                let fd = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
                if fd < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    // SAFETY: a successful duplicate returns a fresh descriptor owned here.
                    Ok(unsafe { File::from_raw_fd(fd) })
                }
            })
            .transpose()?;
        let input_descriptor = inherited.as_ref().map(AsRawFd::as_raw_fd);
        command
            .arg("supervise")
            .arg("--config")
            .arg(self.inner.cfg.data_root.join("config.json"))
            .arg("--sandbox")
            .arg(record.owner.sandbox_id.to_string())
            .arg("--generation")
            .arg(record.owner.generation.to_string())
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .env("LANG", "C.UTF-8")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(stderr);
        if let Some(fd) = input_descriptor {
            command.arg("--image-fd").arg(fd.to_string());
        }
        // SAFETY: only async-signal-safe Linux syscalls execute after fork. The
        // inherited CLOEXEC installation lease fences restart until cgroup join.
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(lock, libc::F_GETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::write(descriptor, b"0".as_ptr().cast(), 1) != 1 {
                    return Err(io::Error::last_os_error());
                }
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if let Some(fd) = input_descriptor
                    && libc::fcntl(fd, libc::F_SETFD, 0) != 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(command.spawn()?)
    }

    pub(super) async fn supervisor_call(
        &self,
        record: &VmJournal,
        operation: SupervisorOperation,
    ) -> Result<ObservedState> {
        let expected = record
            .supervisor
            .as_ref()
            .ok_or_else(|| invalid("native supervisor identity is not recorded"))?;
        let fd = track_process(expected)?;
        if expected.uid != 0
            || expected.executable_sha256 != self.inner.cfg.supervisor.sha256
            || record.supervisor_artifact != self.inner.cfg.supervisor
            || pidfd_exited(&fd)?
        {
            return Err(invalid("native supervisor is not live and authenticated").into());
        }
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
        let _membership = crate::lifecycle::reaper::group_child(expected.pid, Some(&group), false)?
            .ok_or_else(|| invalid("native supervisor generation group is absent"))?;
        let path = self
            .inner
            .cfg
            .paths(record.owner.generation)?
            .root
            .join("control.sock");
        tokio::time::timeout(Duration::from_secs(10), async {
            let stream = authenticated_socket(
                &path,
                PeerIdentity {
                    pid: expected.pid,
                    uid: 0,
                    instance: record.owner.generation,
                },
            )
            .await?;
            let mut stream = BufReader::new(stream);
            let mut bytes = serde_json::to_vec(&SupervisorCall {
                owner: record.owner.clone(),
                operation,
            })?;
            bytes.push(b'\n');
            stream.get_mut().write_all(&bytes).await?;
            let frame = read_frame(&mut stream, 65536).await?;
            let reply: SupervisorReply = serde_json::from_slice(&frame)?;
            if reply.generation != record.owner.generation {
                return Err(invalid("native supervisor response generation mismatch").into());
            }
            if let Some(error) = reply.error {
                return Err(error.into());
            }
            Ok(reply.state)
        })
        .await
        .map_err(|_| invalid("native supervisor exchange is uncertain"))?
    }

    pub(super) async fn wait_ready(
        &self,
        initial: &VmJournal,
        child: Option<tokio::process::Child>,
    ) -> Result<RuntimeHandle> {
        let id = initial.owner.sandbox_id;
        if let Some(child) = child {
            let pid = child
                .id()
                .ok_or_else(|| invalid("native child PID missing"))?;
            let mut children = self
                .inner
                .children
                .lock()
                .map_err(|_| invalid("native child registry poisoned"))?;
            if children.contains_key(&id) {
                return Err(invalid("native child already tracked").into());
            }
            children.insert(
                id,
                OwnedChild {
                    pid,
                    child,
                    status: None,
                },
            );
        }
        // Restores additionally verify the sealed checkpoint before preparing
        // a new disk. The original absolute sandbox expiry still takes priority.
        let wait = if initial.restore.is_some() {
            Duration::from_secs(240)
        } else {
            Duration::from_secs(120)
        };
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let record = self.load(id)?;
            if record.expired()? {
                return Err(invalid("native sandbox expired during creation").into());
            }
            if ["vm_collected", "collected", "unknown"].contains(&record.phase.as_str()) {
                return Err(invalid(
                    record
                        .error
                        .unwrap_or_else(|| "native creation did not complete".into()),
                )
                .into());
            }
            if record.phase == "running"
                && self
                    .supervisor_call(&record, SupervisorOperation::Status)
                    .await
                    .is_ok_and(|state| state == ObservedState::Running)
            {
                return Ok(self.handle(&record));
            }
            if let ChildState::Exited(status) = self.child_state(id, record.supervisor.as_ref())? {
                return Err(invalid(format!(
                    "native supervisor exited during creation: {status}"
                ))
                .into());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(invalid(
                    "native creation deadline; generation retained for reconciliation",
                )
                .into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}
