//! Stage the jail and disks, authenticate the VMM, then start the guest.
use super::*;

impl Machine {
    fn prepare(&mut self, input: &BootInput) -> Result<()> {
        self.prepare_with_disk(input, None)
    }
    pub(super) fn prepare_with_disk(
        &mut self,
        input: &BootInput,
        restored_disk: Option<File>,
    ) -> Result<()> {
        let managed_restore = self
            .persistent
            .as_ref()
            .is_some_and(|(_, record)| record.restore.is_some());
        if restored_disk.is_some()
            && (self.rootfs_input.is_some() || self.persistent.is_some() && !managed_restore)
            || managed_restore && restored_disk.is_none()
        {
            return Err(
                invalid("restore disk requires its exact separate allocation contract").into(),
            );
        }
        self.check_expiry()?;
        let selected = self.persistent.as_ref().is_some_and(|(_, record)| {
            record.selected_image.is_some() || record.rootfs_boot.is_some()
        });
        if selected != self.rootfs_input.is_some() || managed_restore && selected {
            return Err(invalid("fresh selected disk requires exactly its inherited input").into());
        }
        // SAFETY: geteuid takes no arguments and only reads process credentials.
        if unsafe { libc::geteuid() } != 0 || !cfg!(target_arch = "x86_64") {
            return Err(invalid("jailed hardware boot requires Linux x86_64 root").into());
        }
        if probe_kvm().state != KvmState::Ready {
            return Err(invalid("actual KVM prerequisite is unavailable").into());
        }
        let run = std::fs::symlink_metadata("/var/lib")?;
        if !run.is_dir() || run.uid() != 0 || run.mode() & 0o022 != 0 {
            return Err(invalid("untrusted runtime parent").into());
        }
        // Process-local: collect the VMM orphaned when --new-pid-ns jailer exits.
        // SAFETY: this prctl command accepts a scalar flag and three unused zero arguments.
        if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.root_handle = Some(crate::lifecycle::root::Root::create(
            &self.root,
            self.generation,
        )?);
        if let Some((_, record)) = &mut self.persistent {
            record.vm_root = self.root_handle.as_ref().map(|root| root.receipt());
        }
        self.journal(input, "preparing")?;
        if let Some((_, record)) = &self.persistent {
            atomic_json(
                &self.root.join("intent.json"),
                &serde_json::json!({"generation":self.generation,"owner":record.owner}),
            )?;
        }
        std::fs::create_dir_all(&self.jail)?;
        std::fs::create_dir(self.root.join("bin"))?;
        copy_artifact(
            &input.firecracker,
            &self.root.join("bin/firecracker"),
            0o500,
        )?;
        copy_artifact(&input.jailer, &self.root.join("bin/jailer"), 0o500)?;
        copy_artifact(&input.kernel, &self.jail.join("kernel"), 0o444)?;
        if let Some(source) = self.rootfs_input.take().or(restored_disk) {
            crate::fileio::copy(
                source,
                &self.jail.join("rootfs.ext4"),
                &input.rootfs.sha256,
                input.rootfs.size,
                0o600,
            )?;
        } else {
            copy_artifact(&input.rootfs, &self.jail.join("rootfs.ext4"), 0o600)?;
        }
        if let Some((store, lease)) = self.rootfs_boot_lease.take() {
            let binding = self
                .record()
                .rootfs_boot
                .as_ref()
                .expect("bound rootfs input");
            store.confirm_boot_materialized(
                &binding.target,
                &lease,
                self.root_handle.as_ref().expect("acknowledged target root"),
            )?;
        }
        self.check_expiry()?;
        let rootfs = File::open(self.jail.join("rootfs.ext4"))?;
        // SAFETY: rootfs owns this open descriptor for the duration of fchown.
        if unsafe { libc::fchown(rootfs.as_raw_fd(), VMM_UID, VMM_UID) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        std::fs::create_dir(&self.cgroup)?;
        self.cgroup_handle = Some(crate::lifecycle::cgroup::Group::capture(&self.cgroup)?);
        if let Some((_, record)) = &mut self.persistent {
            record.vm_cgroup_identity = self.cgroup_handle.as_ref().map(|group| group.identity());
            // Acknowledge this object before limits, membership or VMM launch.
            self.journal(input, "preparing")?;
        }
        let group = self
            .cgroup_handle
            .as_ref()
            .ok_or_else(|| invalid("VM group unacknowledged"))?;
        let controllers = group.read("cgroup.controllers")?;
        for required in ["cpu", "memory", "pids"] {
            if !controllers
                .split_whitespace()
                .any(|value| value == required)
            {
                return Err(invalid(format!("missing delegated {required} controller")).into());
            }
        }
        for (file, value) in [
            (
                "cpu.max",
                format!("{} 100000", u64::from(self.resources.cpu_millis) * 100),
            ),
            (
                "memory.max",
                self.resources
                    .memory_bytes
                    .checked_add(128 * MIB)
                    .ok_or_else(|| invalid("VMM memory envelope overflow"))?
                    .to_string(),
            ),
            ("memory.swap.max", "0".into()),
            ("pids.max", "64".into()),
        ] {
            group.write(file, value.as_bytes())?;
            if group.read(file)?.trim() != value {
                return Err(invalid("VMM resource limit readback mismatch").into());
            }
        }
        self.journal(input, "launch_intent")?;
        Ok(())
    }

    pub(super) async fn launch(&mut self, input: &BootInput) -> Result<ApiClient> {
        self.check_expiry()?;
        let file_size_limit = self
            .persistent
            .as_ref()
            .and_then(|(_, record)| record.volume_boot.as_ref())
            .and_then(|binding| {
                binding
                    .requests
                    .iter()
                    .map(|request| request.volume.spec.capacity_bytes)
                    .max()
            })
            .unwrap_or(0)
            .max(17179869184);
        let file_size_argument = format!("fsize={file_size_limit}");
        let tasks = self
            .cgroup_handle
            .as_ref()
            .ok_or_else(|| invalid("VM group unacknowledged"))?
            .file("cgroup.procs", true)?;
        let tasks_fd = tasks.as_raw_fd();
        let mut command = tokio::process::Command::new(self.root.join("bin/jailer"));
        command
            .args(["--id", &self.generation.to_string(), "--exec-file"])
            .arg(self.root.join("bin/firecracker"))
            .args([
                "--uid",
                "10000",
                "--gid",
                "10000",
                "--cgroup-version",
                "2",
                "--parent-cgroup",
            ])
            .arg(
                self.cgroup
                    .file_name()
                    .ok_or_else(|| invalid("missing cgroup name"))?,
            )
            .arg("--chroot-base-dir")
            .arg(self.root.join("j"))
            .args([
                "--new-pid-ns",
                "--resource-limit",
                "no-file=256",
                "--resource-limit",
                &file_size_argument,
                "--",
                "--api-sock",
                "/api.sock",
            ])
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .env("LANG", "C.UTF-8")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // SAFETY: this Linux syscall changes only the pre-exec child and does
        // not allocate or mutate the multithreaded parent's namespaces.
        unsafe {
            command.pre_exec(move || {
                if libc::write(tasks_fd, b"0".as_ptr().cast(), 1) != 1 {
                    return Err(io::Error::last_os_error());
                }
                if libc::unshare(libc::CLONE_NEWNET) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn()?;
        self.launcher_pid = child.id();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| invalid("missing VMM console"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| invalid("missing jailer diagnostics"))?;
        self.console = Some(tokio::spawn(async move {
            async fn collect(
                mut input: impl tokio::io::AsyncRead + Unpin,
            ) -> io::Result<(Vec<u8>, bool)> {
                let mut bytes = Vec::new();
                let mut truncated = false;
                let mut buffer = [0; 4096];
                loop {
                    let read = input.read(&mut buffer).await?;
                    if read == 0 {
                        break;
                    }
                    let retain = read.min(MAX_LOG.saturating_sub(bytes.len()));
                    bytes.extend_from_slice(&buffer[..retain]);
                    truncated |= retain < read;
                }
                Ok((bytes, truncated))
            }
            let (a, b) = tokio::try_join!(collect(stdout), collect(stderr))?;
            let mut bytes = a.0;
            bytes.extend_from_slice(&b.0);
            Ok((bytes, a.1 || b.1))
        }));
        self.launcher = Some(child);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            self.check_expiry()?;
            if tokio::time::Instant::now() >= deadline {
                return Err(invalid("jailed VMM identity/readiness deadline").into());
            }
            if let Some(child) = self.launcher.as_mut()
                && let Some(status) = child.try_wait()?
                && !status.success()
            {
                return Err(invalid(format!("jailer exited {status}")).into());
            }
            if self.pidfd.is_none() && self.jail.join("firecracker.pid").try_exists()? {
                let file = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                    .open(self.jail.join("firecracker.pid"))?;
                let metadata = file.metadata()?;
                if !metadata.is_file() || metadata.len() > 16 {
                    return Err(invalid("invalid jailed PID file").into());
                }
                let mut text = String::new();
                file.take(17).read_to_string(&mut text)?;
                if text.is_empty() {
                    // create_new precedes the jailer's write of its child PID.
                    // An empty observation grants no authority and no new budget.
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    continue;
                }
                let pid: u32 = text.parse()?;
                if pid <= 1 || pid > i32::MAX as u32 {
                    return Err(invalid("invalid VMM PID").into());
                }
                self.candidate_pid = Some(pid);
                // SAFETY: pidfd_open accepts a numeric process ID and zero flags.
                let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
                if fd < 0 {
                    return Err(io::Error::last_os_error().into());
                }
                // SAFETY: a successful pidfd_open returned a unique descriptor.
                let descriptor = unsafe { OwnedFd::from_raw_fd(fd as i32) };
                // PID-file creation precedes the child's credential drop/exec.
                // Never acquire signaling authority from an unauthenticated PID.
                if let Ok(observation) = self.observe(pid, &input.firecracker.sha256) {
                    self.pidfd = Some(descriptor);
                    self.process = Some(observation);
                    self.journal(input, "tracked")?;
                }
            }
            if let Some(process) = &self.process {
                let api = ApiClient::new(
                    self.jail.join("api.sock"),
                    PeerIdentity {
                        pid: process.pid,
                        uid: VMM_UID,
                        instance: self.generation,
                    },
                    Duration::from_secs(3),
                )?;
                if let Ok(info) = api.instance_info().await {
                    if info.state != InstanceState::NotStarted {
                        return Err(invalid("VMM started before configuration").into());
                    }
                    return Ok(api);
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(invalid("jailed VMM identity/readiness deadline").into());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub(super) fn observe(&self, pid: u32, expected_digest: &str) -> Result<ProcessObservation> {
        let prefix = Path::new("/proc").join(pid.to_string());
        let stat = std::fs::read_to_string(prefix.join("stat"))?;
        let (_, fields) = stat
            .rsplit_once(')')
            .ok_or_else(|| invalid("invalid process stat"))?;
        let fields: Vec<_> = fields.split_whitespace().collect();
        let start_ticks = fields
            .get(19)
            .ok_or_else(|| invalid("missing process start time"))?
            .parse()?;
        let parent: u32 = fields
            .get(1)
            .ok_or_else(|| invalid("missing process parent"))?
            .parse()?;
        if !self.recovered && parent != std::process::id() && Some(parent) != self.launcher_pid {
            return Err(invalid("foreign VMM parent").into());
        }
        let executable_sha256 = digest(File::open(prefix.join("exe"))?)?.0;
        if executable_sha256 != expected_digest {
            return Err(invalid("VMM executable digest mismatch").into());
        }
        let status = std::fs::read_to_string(prefix.join("status"))?;
        let field = |name: &str| -> Result<&str> {
            status
                .lines()
                .find_map(|line| line.strip_prefix(name))
                .map(str::trim)
                .ok_or_else(|| invalid("missing process status field").into())
        };
        let uids: Vec<_> = field("Uid:")?.split_whitespace().collect();
        if uids != ["10000", "10000", "10000", "10000"] {
            return Err(invalid("VMM did not drop all host UIDs").into());
        }
        let namespace_pid = field("NSpid:")?
            .split_whitespace()
            .last()
            .ok_or_else(|| invalid("missing namespace PID"))?
            .parse()?;
        let namespace_isolated =
            std::fs::read_link(prefix.join("ns/pid"))? != std::fs::read_link("/proc/self/ns/pid")?;
        if namespace_pid != 1 || !namespace_isolated {
            return Err(invalid("VMM lacks its own PID1 namespace").into());
        }
        let network_namespace_isolated =
            std::fs::read_link(prefix.join("ns/net"))? != std::fs::read_link("/proc/self/ns/net")?;
        if !network_namespace_isolated {
            return Err(invalid("VMM lacks a private network namespace").into());
        }
        let command = std::fs::read(prefix.join("cmdline"))?;
        let args: Vec<_> = command.split(|b| *b == 0).collect();
        let id = self.generation.to_string();
        if !args
            .windows(2)
            .any(|pair| pair[0] == b"--id" && pair[1] == id.as_bytes())
        {
            return Err(invalid("VMM process generation mismatch").into());
        }
        let cgroup = std::fs::read_to_string(prefix.join("cgroup"))?;
        let expected = format!(
            "0::/{}",
            self.cgroup
                .file_name()
                .ok_or_else(|| invalid("missing cgroup"))?
                .to_string_lossy()
        );
        if !cgroup.lines().any(|line| line == expected) {
            return Err(invalid("VMM escaped its owned cgroup").into());
        }
        let result = ProcessObservation {
            pid,
            start_ticks,
            boot_id: std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?
                .trim()
                .to_owned(),
            executable_sha256,
            uid: VMM_UID,
            namespace_pid,
            namespace_isolated,
            network_namespace_isolated,
            no_new_privileges: field("NoNewPrivs:")? == "1",
            effective_capabilities: field("CapEff:")?.to_owned(),
            seccomp_mode: field("Seccomp:")?.parse()?,
        };
        if let Some((_, journal)) = &self.persistent {
            if result.boot_id != journal.owner.host_boot_id {
                return Err(invalid("VMM host boot identity mismatch").into());
            }
            if let Some(expected) = &journal.process
                && (expected.pid != result.pid
                    || expected.start_ticks != result.start_ticks
                    || expected.executable_sha256 != result.executable_sha256)
            {
                return Err(invalid("VMM durable process identity mismatch").into());
            }
        }
        let after = std::fs::read_to_string(prefix.join("stat"))?;
        if after
            .rsplit_once(')')
            .and_then(|(_, v)| v.split_whitespace().nth(19))
            .and_then(|v| v.parse::<u64>().ok())
            != Some(start_ticks)
        {
            return Err(invalid("VMM process changed during authentication").into());
        }
        Ok(result)
    }

    pub(crate) async fn start(&mut self, input: &BootInput) -> Result<AgentClient> {
        self.prepare(input)?;
        self.prepare_volume_mounts()?;
        let api = self.launch(input).await?;
        api.configure_machine(&MachineConfiguration::new(
            self.resources.cpu_millis.div_ceil(1000) as u8,
            self.resources.memory_bytes / MIB,
        )?)
        .await?;
        let mut args = format!(
            "{BOOT_ARGS} goldenhoop.pids={} goldenhoop.generation={}",
            self.resources.pids, self.generation
        );
        if self.browser_sandbox && self.volume_mounts.is_none() {
            args.push(' ');
            args.push_str(crate::control::DESKTOP_BROWSER_ARG);
        }
        if let Some(mounted) = &self.volume_mounts {
            let target = self
                .root_handle
                .as_ref()
                .expect("original VM root")
                .volume_target(&self.record().owner)?;
            mounted.verify(&target)?;
            args.push_str(" goldenhoop.volumes=");
            args.push_str(&mounted.guest().encode(self.generation).map_err(invalid)?);
            // The pinned VMM appends root arguments and up to ten virtio MMIO
            // device arguments (root drive, eight data drives, and vsock).
            if args.len() + 512 >= X86_KERNEL_CMDLINE_SIZE {
                return Err(
                    invalid("native volume command line leaves no room for VMM arguments").into(),
                );
            }
        }
        api.configure_boot(&BootSource::new("/kernel".into(), args)?)
            .await?;
        api.configure_root(&RootDrive::new("/rootfs.ext4".into(), false)?)
            .await?;
        if let Some(mounted) = &self.volume_mounts {
            for drive in mounted.drives()? {
                api.configure_data(&drive).await?;
            }
        }
        api.configure_vsock(&Vsock::new(3, "/vsock.sock".into())?)
            .await?;
        api.start().await?;
        let agent = AgentClient::new(
            api.clone(),
            self.jail.join("vsock.sock"),
            52,
            Duration::from_secs(3),
        )?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            self.check_expiry()?;
            if let Ok(reply) = agent.rpc_reply(&AgentRequest::Ping).await {
                if matches!(reply.into_result()?, AgentResponse::Pong{version} if version==goldenhoop_protocol::AGENT_WIRE_ID)
                    && agent.control_info().await.is_ok_and(|info| {
                        info.pids == self.resources.pids
                            && self.validate_volume_guest(&info).is_ok()
                    })
                {
                    break;
                }
                return Err(invalid("guest version or control identity mismatch").into());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(invalid("actual guest agent boot deadline").into());
            }
            if self.exited()? {
                return Err(invalid("VMM exited before guest readiness").into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let pid = self
            .process
            .as_ref()
            .ok_or_else(|| invalid("missing tracked process"))?
            .pid;
        let observation = self.observe(pid, &input.firecracker.sha256)?;
        if !observation.no_new_privileges
            || observation.effective_capabilities != "0000000000000000"
            || observation.seccomp_mode != 2
        {
            return Err(invalid("VMM host privilege/seccomp constraints are absent").into());
        }
        self.process = Some(observation);
        self.journal(
            input,
            if self.persistent.is_some() {
                "running"
            } else {
                "guest_ready"
            },
        )?;
        Ok(agent)
    }
}
