//! Actual disk-only capture, isolated inspection, independent boot and physical
//! collection. Interrupted checks authorize cleanup of their original IDs only.
use super::*;
use crate::rootfs::RootfsReference;
use goldenhoop_images::rootfs::driver::RootfsInspector;

mod startup;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StartupProbe {
    resident: Uuid,
    cancelled: Uuid,
    ordinary: Uuid,
    boot_sha256: Option<String>,
    checked: bool,
    error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RootfsProbe {
    format: u32,
    id: Uuid,
    installation: Uuid,
    context_sha256: String,
    source: Sandbox,
    target: Sandbox,
    source_request: CreateSandbox,
    target_request: CreateSandbox,
    capture: Uuid,
    operation: Uuid,
    source_execution: Uuid,
    target_execution: Uuid,
    source_handle: Option<RuntimeHandle>,
    reference: Option<RootfsReference>,
    checked: bool,
    collected: bool,
    step: String,
    error: Option<String>,
    collection_errors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    startup: Option<StartupProbe>,
}

fn sha(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl RootfsProbe {
    fn supports_startup(&self, context: &str, boot: &str) -> bool {
        self.format == 2
            && self.context_sha256 == context
            && self.checked
            && self.collected
            && self.error.is_none()
            && self.startup.as_ref().is_some_and(|startup| {
                startup.checked
                    && startup.error.is_none()
                    && startup.boot_sha256.as_deref() == Some(boot)
            })
    }

    fn validate(&self, cfg: &DriverConfig, id: Uuid) -> Result<()> {
        let mut ids = vec![
            self.id,
            self.source.id,
            self.target.id,
            self.capture,
            self.operation,
            self.source_execution,
            self.target_execution,
        ];
        if let Some(startup) = &self.startup {
            ids.extend([startup.resident, startup.cancelled, startup.ordinary]);
            if startup
                .boot_sha256
                .as_ref()
                .is_some_and(|value| !sha(value))
                || startup
                    .error
                    .as_ref()
                    .is_some_and(|error| error.len() > 256)
                || startup.checked && (startup.boot_sha256.is_none() || startup.error.is_some())
            {
                return Err(invalid("native startup probe evidence differs").into());
            }
            if let Some(boot) = &startup.boot_sha256
                && boot != &cfg.rootfs_boot_contract()?.fingerprint().map_err(invalid)?
            {
                return Err(
                    invalid("native startup probe belongs to another boot contract").into(),
                );
            }
        }
        if !matches!(
            (self.format, self.startup.as_ref()),
            (1, None) | (2, Some(_))
        ) || self.id != id
            || self.installation != cfg.installation_id
            || ids.iter().any(Uuid::is_nil)
            || ids.iter().collect::<std::collections::BTreeSet<_>>().len() != ids.len()
            || !sha(&self.context_sha256)
            || self.step.len() > 64
            || self.error.as_ref().is_some_and(|error| error.len() > 512)
            || self.checked && self.error.is_some()
            || self.collection_errors.len() > 8
            || self.collection_errors.iter().any(|error| error.len() > 512)
        {
            return Err(invalid("native rootfs probe identity differs").into());
        }
        for (sandbox, request) in [
            (&self.source, &self.source_request),
            (&self.target, &self.target_request),
        ] {
            if request.profile != PROFILE
                || request.image != cfg.image
                || request.network != NetworkPolicy::default()
                || request.child_budget.is_some()
                || request.feature_limit.is_some()
                || !request.required_capabilities.is_empty()
                || request.ttl_seconds == 0
                || request.ttl_seconds > cfg.max_ttl_seconds
                || sandbox.profile != request.profile
                || sandbox.image != request.image
                || sandbox.resources != request.resources
                || sandbox.expires_at - sandbox.created_at
                    != chrono::Duration::seconds(request.ttl_seconds as i64)
                || sandbox.desired_state != DesiredState::Running
            {
                return Err(invalid("native rootfs probe frozen request differs").into());
            }
            validate_resources(&request.resources, &cfg.max_resources)?;
        }
        if let Some(handle) = &self.source_handle {
            let generation = handle
                .backend_ref
                .rsplit(':')
                .next()
                .and_then(|id| Uuid::parse_str(id).ok())
                .filter(|id| !id.is_nil())
                .ok_or_else(|| invalid("native rootfs probe source generation is absent"))?;
            if handle != &native_handle(cfg.installation_id, self.source.id, generation) {
                return Err(invalid("native rootfs probe source binding differs").into());
            }
        }
        if self.reference.as_ref().is_some_and(|reference| {
            reference.installation != cfg.installation_id
                || reference.capture != self.capture
                || !sha(&reference.manifest_sha256)
                || self.source_handle.is_none()
        }) || self.checked && (self.reference.is_none() || self.source_handle.is_none())
        {
            return Err(invalid("native rootfs probe capture binding differs").into());
        }
        Ok(())
    }
    fn path(&self, cfg: &DriverConfig) -> PathBuf {
        cfg.data_root
            .join("rootfs-probes")
            .join(format!("{}.json", self.id))
    }
    fn save(&self, cfg: &DriverConfig) -> Result<()> {
        self.validate(cfg, self.id)?;
        atomic_json(&self.path(cfg), self)
    }
    fn at(&mut self, cfg: &DriverConfig, step: &str) -> Result<()> {
        self.step = step.into();
        self.save(cfg)
    }
    fn boot_request(&self) -> Result<RootfsBootRequest> {
        Ok(RootfsBootRequest {
            sandbox: self.target.clone(),
            request: self.target_request.clone(),
            reference: self
                .reference
                .clone()
                .ok_or_else(|| invalid("rootfs probe reference is absent"))?,
            operation: self.operation,
            expected_source: Some(
                self.source_handle
                    .clone()
                    .ok_or_else(|| invalid("rootfs probe source is absent"))?,
            ),
        })
    }
}

impl NativeEngine {
    /// Read only protected, validated journals after probe_rootfs has freshly
    /// confirmed original VM/content collection. A basic/legacy proof alone
    /// never grants independent startup authority.
    pub(super) async fn template_startup_probed(&self) -> Result<bool> {
        let context = self.rootfs_probe_context().await?;
        let boot = self
            .inner
            .cfg
            .rootfs_boot_contract()?
            .fingerprint()
            .map_err(invalid)?;
        Ok(self
            .rootfs_probes()?
            .iter()
            .any(|probe| probe.supports_startup(&context, &boot)))
    }

    async fn rootfs_probe_context(&self) -> Result<String> {
        let image = self
            .inner
            .cfg
            .rootfs
            .as_ref()
            .and_then(|policy| policy.inspector_image.as_deref())
            .ok_or_else(|| invalid("rootfs probe requires a pinned inspector"))?;
        let provider = RootfsInspector::connect().await?;
        let mut digest = Sha256::new();
        digest.update(b"goldenhoop.rootfs-probe.v2\0");
        digest.update(probe_context(&self.inner.cfg)?.as_bytes());
        digest.update(provider.capability_context(image).await?.as_bytes());
        Ok(format!("{:x}", digest.finalize()))
    }

    fn rootfs_probes(&self) -> Result<Vec<RootfsProbe>> {
        let cfg = &self.inner.cfg;
        let directory = cfg.data_root.join("rootfs-probes");
        private_directory(&directory)?;
        let recovery = metadata::recover_entries(&directory, &[], true, |name, bytes| {
            let id = Uuid::parse_str(
                name.strip_suffix(".json")
                    .ok_or_else(|| invalid("rootfs probe filename differs"))?,
            )?;
            if name != format!("{id}.json") {
                return Err(invalid("rootfs probe ID is not canonical").into());
            }
            serde_json::from_slice::<RootfsProbe>(bytes)?.validate(cfg, id)
        })?;
        if !recovery.unconfirmed.is_empty() {
            return Err(invalid("rootfs probe metadata writer remains unconfirmed").into());
        }
        let mut probes = Vec::new();
        for entry in std::fs::read_dir(directory)? {
            let path = entry?.path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let id = Uuid::parse_str(
                path.file_stem()
                    .and_then(|value| value.to_str())
                    .ok_or_else(|| invalid("rootfs probe filename is absent"))?,
            )?;
            if path.file_name().and_then(|value| value.to_str())
                != Some(format!("{id}.json").as_str())
            {
                return Err(invalid("rootfs probe ID is not canonical").into());
            }
            let probe: RootfsProbe = read_json(&path)?;
            probe.validate(cfg, id)?;
            probes.push(probe);
            if probes.len() > 256 {
                return Err(invalid("native rootfs probe history limit exceeded").into());
            }
        }
        Ok(probes)
    }

    async fn collect_rootfs_probe(&self, probe: &mut RootfsProbe) -> Result<()> {
        let outcome = self.collect_rootfs_probe_owned(probe).await;
        if let Err(error) = &outcome {
            if probe.collection_errors.len() == 8 {
                probe.collection_errors.remove(0);
            }
            probe
                .collection_errors
                .push(error.to_string().chars().take(128).collect());
            probe.save(&self.inner.cfg)?;
        }
        outcome
    }

    async fn collect_rootfs_probe_owned(&self, probe: &mut RootfsProbe) -> Result<()> {
        let cfg = &self.inner.cfg;
        if cfg.record_path(probe.source.id).try_exists()? {
            let source = self.load(probe.source.id)?;
            if source.owner.request_sha256 != request_digest(&probe.source_request)?
                || source.owner.expires_at != probe.source.expires_at
                || source.restore.is_some()
                || source.rootfs_boot.is_some()
                || source.selected_image.is_some()
            {
                return Err(invalid("rootfs probe does not own the source journal").into());
            }
            let handle = native_handle(
                cfg.installation_id,
                probe.source.id,
                source.owner.generation,
            );
            if probe
                .source_handle
                .as_ref()
                .is_some_and(|expected| expected != &handle)
            {
                return Err(invalid("rootfs probe source generation changed").into());
            }
            if probe.source_handle.is_none() {
                probe.source_handle = Some(handle.clone());
                probe.save(cfg)?;
            }
            // Only the dedicated probe source is collected here. A timed-out
            // producer retains its original VM mutex until it stops I/O.
            {
                let lock = self.vm_lock(handle.sandbox_id).await;
                let _guard = lock.lock().await;
                let current = self.for_handle(&handle)?;
                self.remove_owned(&current).await?;
                let current = self.for_handle(&handle)?;
                if current.phase != "collected" || !self.physical_absence(&current)? {
                    return Err(invalid("rootfs probe source absence is unconfirmed").into());
                }
            }
            let status = match self.rootfs_read(&handle, probe.capture, false).await {
                Ok(status) => status,
                Err(error) if error.code == ErrorCode::NotFound => {
                    self.rootfs_reconcile(&handle, probe.capture).await?
                }
                Err(error) => return Err(error.into()),
            };
            if probe.reference.is_none() && !status["reference"].is_null() {
                // Adoption grants cleanup only; an interrupted check is never
                // resumed and cannot dispatch a target using this reference.
                probe.reference = Some(serde_json::from_value(status["reference"].clone())?);
                probe.save(cfg)?;
            }
            if probe.reference.is_some() {
                self.rootfs_boot_collect(&probe.boot_request()?).await?;
            } else if cfg.record_path(probe.target.id).try_exists()? {
                return Err(invalid("rootfs probe target lacks durable boot authority").into());
            }
            if !status["inspector"].is_null()
                && (status["inspector"]["phase"] != "collected"
                    || !status["inspector"]["pending"].is_null())
            {
                // Existing jobs reconcile collection only; this path never
                // authorizes inspection when its original journal is absent.
                self.rootfs_validate(&handle, probe.capture).await?;
            }
            let until = tokio::time::Instant::now() + Duration::from_secs(45);
            loop {
                match self.rootfs_read(&handle, probe.capture, true).await {
                    Ok(status)
                        if status["reserved_bytes"] == 0
                            && (status["disk_absent"] == true
                                || status["phase"] == "refused"
                                    && status["objects_absent"] == true) =>
                    {
                        break;
                    }
                    Ok(_) => return Err(invalid("rootfs probe disk absence is unconfirmed").into()),
                    Err(_) if tokio::time::Instant::now() < until => {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        } else if probe.source_handle.is_some()
            || probe.reference.is_some()
            || cfg.record_path(probe.target.id).try_exists()?
        {
            return Err(invalid("rootfs probe source ownership is missing").into());
        }
        probe.collected = true;
        probe.save(cfg)
    }

    pub(super) async fn collect_interrupted_rootfs_probes(&self) -> Result<()> {
        for mut probe in self.rootfs_probes()? {
            if !probe.collected {
                tokio::time::timeout(
                    Duration::from_secs(90),
                    self.collect_rootfs_probe(&mut probe),
                )
                .await??;
            }
        }
        Ok(())
    }

    pub(super) async fn probe_rootfs(&self) -> Result<()> {
        let cfg = &self.inner.cfg;
        self.collect_interrupted_rootfs_probes().await?;
        let context = self.rootfs_probe_context().await?;
        let mut probes = self.rootfs_probes()?;
        for probe in &mut probes {
            if probe.checked && probe.collected && probe.context_sha256 == context {
                tokio::time::timeout(Duration::from_secs(60), self.collect_rootfs_probe(probe))
                    .await??;
                return Ok(());
            }
        }
        if probes.len() >= 256 {
            return Err(invalid("native rootfs probe history is full").into());
        }
        let mut source_request = CreateSandbox::new(PROFILE, cfg.image.clone());
        source_request.resources = ResourceLimits {
            cpu_millis: cfg.max_resources.cpu_millis.min(1000),
            memory_bytes: cfg.max_resources.memory_bytes.min(256 * MIB),
            pids: cfg.max_resources.pids.min(32),
        };
        source_request.ttl_seconds = cfg.max_ttl_seconds.min(300);
        let mut target_request = source_request.clone();
        target_request.resources.pids = cfg.max_resources.pids.min(64);
        let now = Utc::now();
        let source = Sandbox {
            gpu_count: None,
            id: Uuid::new_v4(),
            profile: PROFILE.into(),
            image: cfg.image.clone(),
            state: SandboxState::Pending,
            desired_state: DesiredState::Running,
            cleanup: CleanupState::Pending,
            created_at: now,
            expires_at: now + chrono::Duration::seconds(source_request.ttl_seconds as i64),
            observed_at: None,
            resources: source_request.resources.clone(),
            metadata: Default::default(),
            reason: None,
        };
        let mut target = source.clone();
        target.id = Uuid::new_v4();
        target.resources = target_request.resources.clone();
        let mut probe = RootfsProbe {
            format: 2,
            id: Uuid::new_v4(),
            installation: cfg.installation_id,
            context_sha256: context,
            source,
            target,
            source_request,
            target_request,
            capture: Uuid::new_v4(),
            operation: Uuid::new_v4(),
            source_execution: Uuid::new_v4(),
            target_execution: Uuid::new_v4(),
            source_handle: None,
            reference: None,
            checked: false,
            collected: false,
            step: "reserved".into(),
            error: None,
            collection_errors: Vec::new(),
            startup: Some(StartupProbe {
                resident: Uuid::new_v4(),
                cancelled: Uuid::new_v4(),
                ordinary: Uuid::new_v4(),
                boot_sha256: None,
                checked: false,
                error: None,
            }),
        };
        probe.validate(cfg, probe.id)?;
        metadata::initial_json(&probe.path(cfg), &probe)?;
        let checked = tokio::time::timeout(
            Duration::from_secs(210),
            self.check_rootfs_probe(&mut probe),
        )
        .await;
        probe.checked = matches!(&checked, Ok(Ok(())));
        probe.error = match &checked {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(
                format!("{}: {error}", probe.step)
                    .chars()
                    .take(128)
                    .collect(),
            ),
            Err(_) => Some("actual rootfs probe deadline elapsed".into()),
        };
        probe.save(cfg)?;
        tokio::time::timeout(
            Duration::from_secs(90),
            self.collect_rootfs_probe(&mut probe),
        )
        .await??;
        checked??;
        Ok(())
    }

    async fn check_rootfs_probe(&self, probe: &mut RootfsProbe) -> Result<()> {
        let cfg = &self.inner.cfg;
        probe.at(cfg, "source_create")?;
        let source = self.create(&probe.source, &probe.source_request).await?;
        probe.source_handle = Some(source.clone());
        probe.at(cfg, "source_setup")?;
        let nonce = probe.id.to_string();
        self.probe_write(&source, "rootfs-probe-disk", nonce.as_bytes())
            .await?;
        let mut command = CommandSpec::new([
            "python3",
            "-c",
            "import time; print('source-running',flush=True); time.sleep(240)",
        ]);
        command.timeout_seconds = 250;
        command.max_output_bytes = 512;
        let AgentResponse::Execution(started) = self
            .rpc(
                &source,
                &AgentRequest::Start {
                    id: probe.source_execution,
                    command,
                },
            )
            .await?
        else {
            return Err(invalid("rootfs probe source execution is absent").into());
        };
        if started.id != probe.source_execution
            || !started.sandbox_id.is_nil() && started.sandbox_id != probe.source.id
        {
            return Err(invalid("rootfs probe source execution owner differs").into());
        }
        let until = tokio::time::Instant::now() + Duration::from_secs(20);
        while self.probe_stdout(&source, probe.source_execution).await? != "source-running\n" {
            if tokio::time::Instant::now() >= until {
                return Err(invalid("rootfs probe source readiness deadline").into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        probe.at(cfg, "capture_submit")?;
        self.rootfs_capture(&source, probe.capture).await?;
        probe.at(cfg, "capture_poll")?;
        let until = tokio::time::Instant::now() + Duration::from_secs(150);
        let mut inspection_submitted = false;
        loop {
            let status = self.rootfs_read(&source, probe.capture, false).await?;
            if status["source_collected"] == true
                || matches!(
                    status["phase"].as_str(),
                    Some("failed" | "refused" | "collected")
                )
                || tokio::time::Instant::now() >= until
            {
                return Err(invalid("rootfs probe capture or inspection failed").into());
            }
            if status["source_released"] == true
                && status["source_resumed"] == true
                && status["producer_settled"] == true
            {
                if status["phase"] == "ready"
                    && status["inspection_verified"] == true
                    && status["inspector"]["phase"] == "collected"
                    && status["inspector"]["result_observed"] == true
                    && status["inspector"]["pending"].is_null()
                {
                    probe.reference = Some(serde_json::from_value(status["reference"].clone())?);
                    break;
                }
                if status["inspector"]["phase"] == "collected"
                    && status["inspector"]["result_observed"] != true
                {
                    return Err(invalid("rootfs probe inspection closed without a result").into());
                }
                if status["phase"] == "captured" && !inspection_submitted {
                    match self.rootfs_validate(&source, probe.capture).await {
                        Ok(_) => inspection_submitted = true,
                        Err(error) if error.code == ErrorCode::QuotaExceeded => {}
                        Err(error) => return Err(error.into()),
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        probe.at(cfg, "target_boot")?;
        let request = probe.boot_request()?;
        let target = self.rootfs_boot(&request).await?;
        probe.at(cfg, "target_verify")?;
        let observed = self.rootfs_boot_observation(&request).await?;
        if observed["handle"] != serde_json::to_value(&target)?
            || target.sandbox_id != probe.target.id
            || target.backend_ref == source.backend_ref
            || observed["request_sha256"] != request.digest()?
            || observed["reference"] != serde_json::to_value(&request.reference)?
            || observed["operation"] != serde_json::to_value(request.operation)?
            || self.probe_read(&target, "rootfs-probe-disk").await? != nonce.as_bytes()
        {
            return Err(invalid("rootfs probe independent target binding differs").into());
        }
        // The cold boot must not retain the original agent's execution table.
        match self
            .rpc(
                &target,
                &AgentRequest::Inspect {
                    id: probe.source_execution,
                },
            )
            .await
        {
            Err(error) if error.code == ErrorCode::NotFound => {}
            _ => return Err(invalid("rootfs cold boot retained a source execution").into()),
        }
        let captured: crate::rootfs::RootfsManifest = serde_json::from_value(
            self.rootfs_read(&source, probe.capture, false).await?["manifest"].clone(),
        )?;
        probe.at(cfg, "content_collect_while_running")?;
        let status = self.rootfs_read(&source, probe.capture, true).await?;
        if status["disk_absent"] != true
            || status["reserved_bytes"] != 0
            || status["source_released"] != true
            || status["source_collected"] != false
        {
            return Err(
                invalid("rootfs probe independent content collection is unconfirmed").into(),
            );
        }
        self.probe_write(&source, "rootfs-probe-disk", b"original")
            .await?;
        self.probe_write(&target, "rootfs-probe-disk", b"independent")
            .await?;
        if self.probe_read(&source, "rootfs-probe-disk").await? != b"original"
            || self.probe_read(&target, "rootfs-probe-disk").await? != b"independent"
            || self.rootfs_boot(&request).await? != target
        {
            return Err(invalid("rootfs probe disks or exact retry are not independent").into());
        }
        let AgentResponse::Execution(original) = self
            .rpc(
                &source,
                &AgentRequest::Inspect {
                    id: probe.source_execution,
                },
            )
            .await?
        else {
            return Err(invalid("rootfs probe source execution disappeared").into());
        };
        if original.id != started.id
            || original.sandbox_id != started.sandbox_id
            || original.state != ExecutionState::Running
            || original.started_at.is_none()
        {
            return Err(invalid("rootfs probe source did not continue").into());
        }
        probe.at(cfg, "target_execution")?;
        let mut command =
            CommandSpec::new(["python3", "-c", "print('independent-boot',flush=True)"]);
        command.timeout_seconds = 20;
        command.max_output_bytes = 512;
        let AgentResponse::Execution(started) = self
            .rpc(
                &target,
                &AgentRequest::Start {
                    id: probe.target_execution,
                    command,
                },
            )
            .await?
        else {
            return Err(invalid("rootfs probe target execution is absent").into());
        };
        let until = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let AgentResponse::Execution(done) = self
                .rpc(
                    &target,
                    &AgentRequest::Inspect {
                        id: probe.target_execution,
                    },
                )
                .await?
            else {
                return Err(invalid("rootfs probe target completion is absent").into());
            };
            if done.state.is_terminal() {
                if done.id != probe.target_execution
                    || done.id != started.id
                    || done.sandbox_id != started.sandbox_id
                    || done.started_at.is_none()
                    || done.state != ExecutionState::Succeeded
                    || done.exit_code != Some(0)
                    || done.cleanup != CleanupState::Complete
                    || self.probe_stdout(&target, probe.target_execution).await?
                        != "independent-boot\n"
                {
                    return Err(invalid("rootfs probe target execution failed").into());
                }
                break;
            }
            if tokio::time::Instant::now() >= until {
                return Err(invalid("rootfs probe target completion deadline").into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let startup_result = tokio::time::timeout(
            Duration::from_secs(30),
            Box::pin(async {
                if let Some(resident) = self
                    .begin_rootfs_startup_probe(probe, &target, &captured)
                    .await?
                {
                    let ordinary = probe
                        .startup
                        .as_ref()
                        .expect("reserved startup probe")
                        .ordinary;
                    self.run_startup_ordinary_probe(&target, ordinary).await?;
                    self.finish_rootfs_startup_probe(probe, &target, &resident)
                        .await?;
                }
                Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
            }),
        )
        .await;
        let startup_error = match startup_result {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(error.to_string().chars().take(64).collect()),
            Err(_) => Some(
                "startup task probe timed out; original target collection remains required".into(),
            ),
        };
        if let Some(error) = startup_error {
            let startup = probe
                .startup
                .as_mut()
                .ok_or_else(|| invalid("startup probe intent disappeared"))?;
            startup.checked = false;
            startup.error = Some(error);
            probe.save(cfg)?;
        }
        probe.at(cfg, "verified")
    }
}
