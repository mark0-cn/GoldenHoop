//! Bind a verified image, storage and restore intent to a newly owned VM generation.
use super::*;

impl NativeEngine {
    pub(in crate::lifecycle) async fn create_with_volumes(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        attachments: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        let binding = self
            .volume_boot_binding(sandbox.id, attachments)
            .map_err(managed_volumes::provider_error)?;
        self.create_with_input(sandbox, request, None, None, None, Some(binding))
            .await
    }

    fn volume_boot_binding(
        &self,
        sandbox: Uuid,
        mut attachments: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
    ) -> Result<crate::volumes::VolumeBootBinding> {
        let store = self.managed_store()?;
        attachments.sort_by(|a, b| a.mount_name.cmp(&b.mount_name));
        let mut binding = crate::volumes::VolumeBootBinding {
            store: store.store_id(),
            requests: attachments,
            guest: None,
            restored_references: None,
        };
        binding.validate(self.inner.cfg.installation_id, sandbox)?;
        let mut originals = Vec::with_capacity(binding.requests.len());
        for attachment in &binding.requests {
            let ready = store.observe_ready(&attachment.volume)?;
            let reference: crate::volumes::NativeVolumeReference =
                serde_json::from_value(ready.reference().clone())?;
            if reference.fingerprint()? != attachment.reference_sha256 {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "native original volume reference differs",
                )
                .into());
            }
            originals.push(reference);
        }
        if originals
            .iter()
            .any(crate::volumes::NativeVolumeReference::is_restored)
        {
            binding.restored_references = Some(originals);
            binding.validate(self.inner.cfg.installation_id, sandbox)?;
        }
        Ok(binding)
    }
    async fn check_input(&self, input: &image::Input) -> Result<()> {
        let policy = self
            .inner
            .cfg
            .prepared_images
            .clone()
            .ok_or_else(|| invalid("prepared images are disabled"))?;
        let info = input.info.clone();
        let file = input.file.try_clone()?;
        let permit = self.inner.image_validation.clone().acquire_owned().await?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            policy.validate_input(&info, &file)
        })
        .await??;
        Ok(())
    }
    pub(in crate::lifecycle) fn validate_prepared_info(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        info: &goldenhoop_images::ReadyImageInfo,
    ) -> Result<()> {
        if request.profile != PROFILE
            || sandbox.profile != PROFILE
            || sandbox.id.is_nil()
            || sandbox.image != request.image
            || request.image != info.reference.to_string()
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "prepared image request scope differs",
            )
            .into());
        }
        self.inner
            .cfg
            .prepared_images
            .as_ref()
            .ok_or_else(|| invalid("prepared images are not configured"))?
            .validate_info(info)
    }
    pub(in crate::lifecycle) async fn create_prepared(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        info: goldenhoop_images::ReadyImageInfo,
        file: File,
        volumes: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.validate_prepared_info(sandbox, request, &info)
            .map_err(|error| {
                error
                    .downcast_ref::<ApiError>()
                    .cloned()
                    .unwrap_or_else(|| unavailable(error))
            })?;
        let volumes = if volumes.is_empty() {
            None
        } else {
            Some(
                self.volume_boot_binding(sandbox.id, volumes)
                    .map_err(managed_volumes::provider_error)?,
            )
        };
        self.create_with_input(
            sandbox,
            request,
            Some(image::Input { info, file }),
            None,
            None,
            volumes,
        )
        .await
    }
    pub(super) async fn create_with_input(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        input: Option<image::Input>,
        restore_request: Option<&ManagedRestoreRequest>,
        rootfs_request: Option<&RootfsBootRequest>,
        volumes: Option<crate::volumes::VolumeBootBinding>,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.create_with_input_observed(
            sandbox,
            request,
            input,
            restore_request,
            rootfs_request,
            volumes,
        )
        .await
        .map_err(|error| {
            error
                .downcast_ref::<ApiError>()
                .cloned()
                .unwrap_or_else(|| unavailable(error))
        })
    }
    pub(super) async fn create_with_input_observed(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        input: Option<image::Input>,
        restore_request: Option<&ManagedRestoreRequest>,
        rootfs_request: Option<&RootfsBootRequest>,
        volumes: Option<crate::volumes::VolumeBootBinding>,
    ) -> Result<RuntimeHandle> {
        if request.gpu_count.is_some() || sandbox.gpu_count.is_some() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "native Firecracker does not allocate GPU devices",
            )
            .into());
        }
        let lock = self.vm_lock(sandbox.id).await;
        let _guard = lock.lock().await;
        let result = async {
            self.require_restore_target_open(sandbox.id)?;
            if volumes.is_some() && (restore_request.is_some() || rootfs_request.is_some()) {
                return Err(
                    invalid("native data volumes require an independent fresh VM boot").into(),
                );
            }
            let restore = match restore_request {
                Some(request) => Some(self.restore_binding(request).await?),
                None => None,
            };
            if rootfs_request.is_some() && (restore.is_some() || input.is_some()) {
                return Err(invalid(
                    "native rootfs boot cannot mix image inputs or memory restoration",
                )
                .into());
            }
            let rootfs = rootfs_request
                .map(|request| self.rootfs_boot_binding(request))
                .transpose()?;
            self.create_owned(sandbox, request, input, restore, rootfs, volumes.clone())
                .await
        }
        .await;
        let digest = match restore_request {
            Some(request) => request.digest(),
            None => match rootfs_request {
                Some(request) => request.digest(),
                None => request_digest(request),
            },
        }
        .and_then(|base| match &volumes {
            Some(binding) => binding.digest(&base),
            None => Ok(base),
        });
        if result.is_err()
            && let Ok(mut record) = self.load(sandbox.id)
            && !record.ever_ready
            && digest.is_ok_and(|digest| digest == record.owner.request_sha256)
        {
            if let Err(error) = &result
                && !self.supervisor_alive(&record).unwrap_or(true)
            {
                let _ = self.retain_dead_supervisor_diagnostics(&mut record, &error.to_string());
            }
            let _ = self.remove_owned(&record).await;
        }
        result
    }

    pub(super) async fn create_owned(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        mut input: Option<image::Input>,
        restore: Option<RestoreBinding>,
        rootfs_boot: Option<RootfsBootBinding>,
        volume_boot: Option<crate::volumes::VolumeBootBinding>,
    ) -> Result<RuntimeHandle> {
        let cfg = &self.inner.cfg;
        let original_restore = (restore.is_some() || rootfs_boot.is_some())
            && cfg.record_path(sandbox.id).try_exists()?;
        if request.profile != PROFILE
            || sandbox.profile != PROFILE
            || request.image != sandbox.image
            || sandbox.id.is_nil()
            || sandbox.resources != request.resources
            || request.network != NetworkPolicy::default()
            || request.child_budget.is_some()
            || request.feature_limit.is_some()
            || request.ttl_seconds == 0
            || request.ttl_seconds > cfg.max_ttl_seconds
            || !original_restore && sandbox.expires_at <= Utc::now()
            || sandbox.created_at > Utc::now()
            || sandbox.desired_state != DesiredState::Running
            || sandbox.expires_at - sandbox.created_at
                != chrono::Duration::seconds(request.ttl_seconds as i64)
            || sandbox.expires_at - sandbox.created_at
                > chrono::Duration::seconds(cfg.max_ttl_seconds as i64)
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "native sandbox request does not match the configured image, limits or lifetime",
            )
            .into());
        }
        let mut supported = std::collections::BTreeSet::from([
            Capability::Commands,
            Capability::Files,
            Capability::Pause,
            Capability::NetworkIsolation,
        ]);
        let observed = self.inner.profile.read().await;
        for capability in [
            Capability::MemorySnapshot,
            Capability::RootfsSnapshot,
            Capability::TemplateStartup,
        ] {
            if volume_boot.is_none() && observed.capabilities.contains(&capability) {
                supported.insert(capability);
            }
        }
        if volume_boot.is_some()
            && !request.volumes.is_empty()
            && observed.capabilities.contains(&Capability::VolumeSnapshot)
        {
            supported.insert(Capability::VolumeSnapshot);
        }
        drop(observed);
        if let Some(binding) = &volume_boot {
            supported.insert(Capability::ManagedVolumes);
            if !request.volumes.is_empty() {
                goldenhoop_protocol::validate_volume_mounts(&request.volumes)?;
                if binding.requests.len() != request.volumes.len()
                    || !request.volumes.iter().all(|mount| {
                        binding.requests.iter().any(|original| {
                            mount.volume_id == original.volume.volume
                                && mount.mount_name == original.mount_name
                                && mount.read_only == original.read_only
                        })
                    })
                {
                    return Err(ApiError::new(
                        ErrorCode::InvalidRequest,
                        "native volume mounts differ from the original request",
                    )
                    .into());
                }
            }
        } else if !request.volumes.is_empty() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "native boot has no original volume bindings",
            )
            .into());
        }
        if request
            .required_capabilities
            .iter()
            .any(|capability| !supported.contains(capability))
        {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "native requested capability has no implemented driver path",
            )
            .into());
        }
        validate_resources(&request.resources, &cfg.max_resources).map_err(|_| {
            ApiError::new(
                ErrorCode::InvalidRequest,
                "native resource bounds or memory granularity are invalid",
            )
        })?;
        let digest = match &restore {
            Some(restore) => ManagedRestoreRequest {
                sandbox: sandbox.clone(),
                request: request.clone(),
                reference: restore.intent.reference.clone(),
                restoration: restore.intent.restoration,
                expected_source: restore.expected_source.clone(),
            }
            .digest()?,
            None => match &rootfs_boot {
                Some(binding) => binding.target.request_sha256.clone(),
                None => request_digest(request)?,
            },
        };
        let digest = match &volume_boot {
            Some(binding) => {
                binding.validate(cfg.installation_id, sandbox.id)?;
                if restore.is_some() || rootfs_boot.is_some() || binding.guest.is_some() {
                    return Err(invalid("native initial volume boot intent differs").into());
                }
                binding.digest(&digest)?
            }
            None => digest,
        };
        let path = cfg.record_path(sandbox.id);
        if path.try_exists()? {
            let mut record = self.load(sandbox.id)?;
            if record.volume_boot.is_some() != volume_boot.is_some()
                || record
                    .volume_boot
                    .as_ref()
                    .zip(volume_boot.as_ref())
                    .is_some_and(|(a, b)| !a.same_intent(b))
            {
                return Err(
                    ApiError::new(ErrorCode::Conflict, "native VM volume intent differs").into(),
                );
            }
            if record.rootfs_boot.is_some() != rootfs_boot.is_some()
                || record
                    .rootfs_boot
                    .as_ref()
                    .zip(rootfs_boot.as_ref())
                    .is_some_and(|(a, b)| !a.same(b).unwrap_or(false))
            {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "native rootfs target boot intent differs",
                )
                .into());
            }
            if record.restore.is_some() != restore.is_some()
                || record
                    .restore
                    .as_ref()
                    .zip(restore.as_ref())
                    .is_some_and(|(a, b)| a != b)
            {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "native target boot/restore intent differs",
                )
                .into());
            }
            let expected_image = if let Some(binding) = &record.rootfs_boot {
                cfg.rootfs_image_name(&binding.manifest.intent.origin)?
            } else if let Some(binding) = &record.restore {
                cfg.memory_image_name(binding.intent.rootfs_origin.as_ref())?
            } else {
                record
                    .selected_image
                    .as_ref()
                    .map(|image| image.reference.to_string())
                    .unwrap_or_else(|| cfg.image.clone())
            };
            if record.owner.request_sha256 != digest
                || record.owner.expires_at != sandbox.expires_at
                || request.image != expected_image
                || input.as_ref().is_some_and(|input| {
                    record
                        .selected_image
                        .as_ref()
                        .is_none_or(|selected| selected.reference != input.info.reference)
                })
            {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "native sandbox identity already has a different intent",
                )
                .into());
            }
            if record.phase == "collected" || record.phase == "vm_collected" {
                if rootfs_boot.is_some() && !record.ever_ready {
                    return Err(ApiError::new(ErrorCode::InvalidState,
                        "rootfs target closed without acknowledged readiness; its identity remains spent").into());
                }
                if restore.is_some() || rootfs_boot.is_some() {
                    return Ok(self.handle(&record));
                }
                return Err(ApiError::new(
                    ErrorCode::InvalidState,
                    "collected native generations cannot be recreated",
                )
                .into());
            }
            if restore.is_none()
                && record.supervisor.is_none()
                && record.phase == "reserved"
                && !self.inner.recovered.contains(&sandbox.id)
                && (record.selected_image.is_none() || input.is_some())
            {
                if let Some(input) = &input {
                    self.check_input(input).await?;
                }
                let paths = cfg.paths(record.owner.generation)?;
                if !paths.root.try_exists()?
                    && !paths.vm_cgroup.try_exists()?
                    && supervisor::cgroup_empty(&paths.supervisor_cgroup)?
                {
                    if paths.supervisor_cgroup.try_exists()? {
                        supervisor::collect_supervisor_cgroup(cfg, &record)?;
                    }
                    self.prepare_supervisor_group(&mut record)?;
                    let descriptor = if let Some(binding) = &rootfs_boot {
                        Some(self.rootfs_supervisor_input(binding).await?)
                    } else {
                        input.take().map(|input| input.file)
                    };
                    let child = self.spawn_supervisor(&record, descriptor)?;
                    return self.wait_ready(&record, Some(child)).await;
                }
            }
            return self.wait_ready(&record, None).await;
        }
        if let Some(input) = &input {
            if request.image != input.info.reference.to_string() {
                return Err(ApiError::new(
                    ErrorCode::InvalidRequest,
                    "prepared image reference differs from request",
                )
                .into());
            }
            self.check_input(input).await?;
        } else if request.image != cfg.image && rootfs_boot.is_none() && restore.is_none() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "native new image requires a verified private input",
            )
            .into());
        }
        if rootfs_boot.is_some() && (restore.is_some() || input.is_some()) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "rootfs boot cannot mix prepared input or memory restoration",
            )
            .into());
        }
        if let Some(binding) = &restore
            && (input.is_some()
                || request.image != cfg.memory_image_name(binding.intent.rootfs_origin.as_ref())?)
        {
            return Err(invalid(
                "memory restoration cannot mix an ordinary prepared input or another image",
            )
            .into());
        }
        let restored_artifacts = restore
            .as_ref()
            .map(|binding| cfg.memory_restore_artifacts(binding))
            .transpose()?;
        if probe_kvm().state != KvmState::Ready {
            return Err(invalid("actual KVM is unavailable").into());
        }
        let admission = self.inner.operations.lock().await;
        if let Some(binding) = &restore {
            // Admission serializes native reservations. An earlier immutable
            // journal consumes an ordinary continuation even before its supervisor starts.
            // A fork must have a new immutable branch ID and a new VM generation.
            if self.records()?.iter().any(|record| {
                record.restore.as_ref().is_some_and(|original| {
                    original.intent.reference.capture == binding.intent.reference.capture
                        && (!original.intent.fork
                            || original.intent.restoration == binding.intent.restoration
                            || original.intent.sandbox == binding.intent.sandbox)
                })
            }) {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "checkpoint already belongs to an original native target",
                )
                .into());
            }
            crate::checkpoint::storage::CheckpointStore::open_or_initialize(
                &cfg.checkpoint_config(binding.intent.reference.capture)?,
            )?
            .require_fresh_native_target(&binding.intent.reference)?;
        }
        let disk_bytes = input
            .as_ref()
            .map(|input| input.info.manifest.disk.size_bytes)
            .or_else(|| {
                rootfs_boot
                    .as_ref()
                    .map(|binding| binding.manifest.disk.size_bytes)
            })
            .or_else(|| {
                restored_artifacts
                    .as_ref()
                    .map(|artifacts| artifacts.rootfs.size)
            })
            .unwrap_or(cfg.artifacts.rootfs.size);
        self.admit(&request.resources, disk_bytes)?;
        let generation = restore
            .as_ref()
            .map(|r| r.intent.generation)
            .or_else(|| {
                rootfs_boot
                    .as_ref()
                    .map(|binding| binding.target.generation)
            })
            .unwrap_or_else(Uuid::new_v4);
        let paths = cfg.paths(generation)?;
        if paths.root.try_exists()?
            || paths.vm_cgroup.try_exists()?
            || paths.supervisor_cgroup.try_exists()?
        {
            return Err(invalid("native generation path already exists").into());
        }
        let remaining = (sandbox.expires_at - Utc::now()).to_std()?;
        let deadline = boottime_ns()?
            .checked_add(u64::try_from(remaining.as_nanos())?)
            .ok_or_else(|| invalid("native absolute deadline overflow"))?;
        let mut record = VmJournal {
            format: 1,
            owner: VmOwner {
                installation_id: cfg.installation_id,
                sandbox_id: sandbox.id,
                generation,
                request_sha256: digest,
                expires_at: sandbox.expires_at,
                host_boot_id: boot_id()?,
                boot_deadline_ns: deadline,
            },
            artifacts: match &input {
                Some(input) => cfg.selected_artifacts(generation, &input.info)?,
                None => match &rootfs_boot {
                    Some(binding) => cfg.rootfs_boot_artifacts(binding)?,
                    None => restored_artifacts
                        .clone()
                        .unwrap_or_else(|| cfg.artifacts.clone()),
                },
            },
            selected_image: input.as_ref().map(|input| input.info.clone()),
            rootfs_boot,
            volume_boot,
            capture_hold: None,
            rootfs_hold: None,
            volume_snapshot_hold: None,
            restore,
            profile_probe_context_sha256: None,
            resources: request.resources.clone(),
            supervisor: None,
            supervisor_cgroup_identity: None,
            vm_cgroup_identity: None,
            vm_root: None,
            root_collection_started: false,
            supervisor_artifact: cfg.supervisor.clone(),
            original_cgroup: supervisor::original_cgroup()?,
            process: None,
            phase: "reserved".into(),
            ever_ready: false,
            error: None,
            console_tail: String::new(),
            supervisor_stderr_tail: String::new(),
            supervisor_cgroup_events: Default::default(),
        };
        record.validate(cfg, sandbox.id)?;
        atomic_json(&path, &record)?;
        let launch = async {
            let descriptor = if let Some(binding) = &record.rootfs_boot {
                Some(self.rootfs_supervisor_input(binding).await?)
            } else {
                input.take().map(|input| input.file)
            };
            self.prepare_supervisor_group(&mut record)?;
            self.spawn_supervisor(&record, descriptor)
        }
        .await;
        drop(admission);
        match launch {
            Ok(child) => self.wait_ready(&record, Some(child)).await,
            Err(error) => {
                let _ = self.collect_dead(&record).await;
                Err(error)
            }
        }
    }
}
