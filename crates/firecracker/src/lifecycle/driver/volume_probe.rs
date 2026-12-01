//! Actual local volume capability proof and collection of interrupted probes.
use super::*;
use crate::volumes::{NativeVolumePhase, NativeVolumeStore, volume_probe_mount_identity};
use goldenhoop_runtime::volumes::{
    MIN_MANAGED_VOLUME_BYTES, ManagedVolumeAction, ManagedVolumeAttachment, ManagedVolumeRequest,
    ManagedVolumeSpec,
};
use managed_volumes::VolumeReply;

const MOUNT: &str = "probe";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Closure {
    backing: serde_json::Value,
    lease: Option<serde_json::Value>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    format: u16,
    id: Uuid,
    context: String,
    store: Uuid,
    volume: ManagedVolumeRequest,
    attachment: Uuid,
    sandbox: Sandbox,
    request: CreateSandbox,
    original_mount: Option<ManagedVolumeAttachment>,
    handle: Option<RuntimeHandle>,
    checked: bool,
    closure: Option<Closure>,
}

impl Probe {
    fn path(&self, cfg: &DriverConfig) -> PathBuf {
        cfg.data_root
            .join("volume-probes")
            .join(format!("{}.json", self.id))
    }

    fn validate(&self, cfg: &DriverConfig, id: Uuid) -> Result<()> {
        self.volume.validate()?;
        goldenhoop_protocol::validate_volume_mounts(&self.request.volumes)?;
        let ids = [
            self.id,
            self.store,
            self.volume.installation,
            self.volume.volume,
            self.volume.creation,
            self.volume.generation,
            self.attachment,
            self.sandbox.id,
        ];
        if self.format != 1
            || self.id != id
            || self.context.len() != 64
            || !self
                .context
                .bytes()
                .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
            || ids.iter().any(Uuid::is_nil)
            || ids
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != ids.len()
            || self.volume.installation != cfg.installation_id
            || self.volume.spec.capacity_bytes != MIN_MANAGED_VOLUME_BYTES
            || self.volume.spec.profile != PROFILE
            || self.sandbox.profile != PROFILE
            || self.sandbox.state != SandboxState::Pending
            || self.sandbox.desired_state != DesiredState::Running
            || self.sandbox.image != self.request.image
            || self.sandbox.resources != self.request.resources
            || self.request.profile != PROFILE
            || !(1..=300).contains(&self.request.ttl_seconds)
            || self.sandbox.expires_at - self.sandbox.created_at
                != chrono::Duration::seconds(self.request.ttl_seconds as i64)
            || self.request.volumes
                != [VolumeMount {
                    volume_id: self.volume.volume,
                    mount_name: MOUNT.into(),
                    read_only: false,
                }]
            || self.handle.is_some() && self.original_mount.is_none()
            || self.checked && self.handle.is_none()
        {
            return Err(invalid("managed volume probe original identity differs").into());
        }
        if let Some(mount) = &self.original_mount {
            mount.validate()?;
            if mount.attachment != self.attachment
                || mount.volume != self.volume
                || mount.target != self.sandbox.id
                || mount.mount_name != MOUNT
                || mount.read_only
            {
                return Err(invalid("managed volume probe mount identity differs").into());
            }
        }
        if let Some(handle) = &self.handle
            && (handle.sandbox_id != self.sandbox.id || handle.profile != PROFILE)
        {
            return Err(invalid("managed volume probe handle differs").into());
        }
        if let Some(closure) = &self.closure
            && (closure.backing["volume"] != self.volume.volume.to_string()
                || closure.backing["generation"] != self.volume.generation.to_string()
                || closure.backing["backing_absent"] != true
                || closure.backing["all_native_leases_closed"] != true
                || closure.lease.is_some() != self.original_mount.is_some()
                || closure.lease.as_ref().is_some_and(|lease| {
                    lease["closed"] != true || lease["attachment"] != self.attachment.to_string()
                }))
        {
            return Err(invalid("managed volume probe collection receipt differs").into());
        }
        Ok(())
    }

    fn save(&self, cfg: &DriverConfig) -> Result<()> {
        self.validate(cfg, self.id)?;
        atomic_json(&self.path(cfg), self)
    }
}

impl NativeEngine {
    fn volume_probe_context(&self, store: &NativeVolumeStore) -> Result<String> {
        let cfg = &self.inner.cfg;
        let binding = (
            probe_context(cfg)?,
            store.store_id(),
            volume_probe_mount_identity(&cfg.data_root)?,
        );
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&binding)?)
        ))
    }

    fn volume_probes(&self) -> Result<Vec<Probe>> {
        let cfg = &self.inner.cfg;
        let directory = cfg.data_root.join("volume-probes");
        private_directory(&directory)?;
        fn original_name(name: &str) -> Result<Uuid> {
            let id = Uuid::parse_str(
                name.strip_suffix(".json")
                    .ok_or_else(|| invalid("managed volume probe filename differs"))?,
            )?;
            if name != format!("{id}.json") {
                return Err(invalid("managed volume probe filename is not canonical").into());
            }
            Ok(id)
        }
        let recovery = metadata::recover_entries(&directory, &[], true, |name, bytes| {
            serde_json::from_slice::<Probe>(bytes)?.validate(cfg, original_name(name)?)
        })?;
        if !recovery.unconfirmed.is_empty() {
            return Err(invalid("managed volume probe metadata is unconfirmed").into());
        }
        let mut probes = Vec::new();
        for entry in std::fs::read_dir(directory)? {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                let id = original_name(
                    path.file_name()
                        .and_then(|v| v.to_str())
                        .ok_or_else(|| invalid("managed volume probe filename is missing"))?,
                )?;
                let probe: Probe = read_json(&path)?;
                probe.validate(cfg, id)?;
                probes.push(probe);
                if probes.len() > 256 {
                    return Err(invalid("managed volume probe history exceeds bound").into());
                }
            }
        }
        Ok(probes)
    }

    async fn collect_volume_probe(
        &self,
        store: &NativeVolumeStore,
        probe: &mut Probe,
    ) -> Result<()> {
        let cfg = &self.inner.cfg;
        if probe.store != store.store_id() {
            return Err(invalid("managed volume probe requires its original store").into());
        }
        if cfg.record_path(probe.sandbox.id).try_exists()? {
            let original = self.load(probe.sandbox.id)?;
            let binding = original
                .volume_boot
                .as_ref()
                .ok_or_else(|| invalid("managed volume probe VM has no original mount"))?;
            let mount = probe
                .original_mount
                .as_ref()
                .ok_or_else(|| invalid("managed volume probe mount was not reserved"))?;
            if binding.store != probe.store
                || binding.requests.as_slice() != std::slice::from_ref(mount)
                || original.owner.expires_at != probe.sandbox.expires_at
                || original.owner.request_sha256
                    != binding.digest(&request_digest(&probe.request)?)?
                || original.restore.is_some()
            {
                return Err(invalid("managed volume probe does not own this VM").into());
            }
            let handle = native_handle(
                cfg.installation_id,
                probe.sandbox.id,
                original.owner.generation,
            );
            if probe
                .handle
                .as_ref()
                .is_some_and(|expected| expected != &handle)
            {
                return Err(invalid("managed volume probe generation differs").into());
            }
            if probe.handle.is_none() {
                probe.handle = Some(handle.clone());
                probe.save(cfg)?;
            }
            if original.phase != "collected" {
                if probe.closure.is_some() {
                    return Err(invalid("collected managed volume probe VM reappeared").into());
                }
                self.remove(&handle).await?;
            }
            let settled = self.for_handle(&handle)?;
            if settled.phase != "collected" || !self.physical_absence(&settled)? {
                return Err(
                    invalid("managed volume probe VM, mounts or leases are not absent").into(),
                );
            }
        } else if probe.handle.is_some() {
            return Err(invalid("managed volume probe VM journal is missing").into());
        }
        let lease = probe
            .original_mount
            .as_ref()
            .map(|mount| self.collect_volume_mount(mount))
            .transpose()?;
        if probe.closure.is_some()
            && store.inspect(&probe.volume)?.phase != NativeVolumePhase::Collected
        {
            return Err(invalid("collected managed volume probe backing reappeared").into());
        }
        let VolumeReply::Collected { receipt: backing } = self
            .managed_volume(&probe.volume, ManagedVolumeAction::Collect)
            .await?
        else {
            return Err(invalid("managed volume probe backing collection is unconfirmed").into());
        };
        let closure = Closure { backing, lease };
        if let Some(previous) = &probe.closure {
            if previous != &closure {
                return Err(invalid("managed volume probe original closure changed").into());
            }
            return Ok(());
        }
        probe.closure = Some(closure);
        probe.save(cfg)
    }

    async fn check_volume_probe(&self, probe: &mut Probe) -> Result<()> {
        let cfg = &self.inner.cfg;
        let VolumeReply::Ready { reference } = self
            .managed_volume(&probe.volume, ManagedVolumeAction::Provision)
            .await?
        else {
            return Err(invalid("managed volume probe did not obtain the original backing").into());
        };
        let mount = ManagedVolumeAttachment {
            attachment: probe.attachment,
            reference_sha256: ManagedVolumeAttachment::reference_fingerprint(&reference)?,
            volume: probe.volume.clone(),
            target: probe.sandbox.id,
            mount_name: MOUNT.into(),
            read_only: false,
        };
        probe.original_mount = Some(mount.clone());
        probe.save(cfg)?;
        let handle = self
            .create_with_volumes(&probe.sandbox, &probe.request, vec![mount.clone()])
            .await?;
        probe.handle = Some(handle.clone());
        probe.save(cfg)?;
        let proof = self.observe_volume_mounts(&handle, &[mount]).await?;
        if proof.len() != 1
            || proof[0]["attachment"] != probe.attachment.to_string()
            || proof[0]["store"] != probe.store.to_string()
            || proof[0]["present"] != true
        {
            return Err(
                invalid("managed volume probe could not observe its original mount").into(),
            );
        }
        let nonce = probe.id.to_string();
        let script = format!(
            "import os\np='/workspace/volumes/{MOUNT}/proof'\nv={nonce:?}.encode()\nwith open(p,'xb') as f:\n f.write(v); f.flush(); os.fsync(f.fileno())\nwith open(p,'rb') as f: assert f.read()==v\nprint({nonce:?},flush=True)"
        );
        let mut command = CommandSpec::new(["python3", "-c", &script]);
        command.timeout_seconds = 10;
        command.max_output_bytes = 4096;
        let id = Uuid::new_v4();
        self.rpc(&handle, &AgentRequest::Start { id, command })
            .await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let AgentResponse::Execution(actual) =
                self.rpc(&handle, &AgentRequest::Inspect { id }).await?
            else {
                return Err(invalid("managed volume probe command result differs").into());
            };
            if actual.state.is_terminal() {
                if actual.state != ExecutionState::Succeeded
                    || actual.exit_code != Some(0)
                    || actual.cleanup != CleanupState::Complete
                {
                    return Err(invalid("managed volume probe command did not complete").into());
                }
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(invalid("managed volume probe command deadline elapsed").into());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if self.probe_stdout(&handle, id).await? != format!("{nonce}\n") {
            return Err(invalid("managed volume probe data roundtrip differs").into());
        }
        probe.checked = true;
        probe.save(cfg)
    }

    pub(super) async fn probe_managed_volumes(&self) -> Result<()> {
        let cfg = &self.inner.cfg;
        let store = self.managed_store()?;
        let mut probes = self.volume_probes()?;
        for probe in &mut probes {
            if probe.closure.is_none() {
                tokio::time::timeout(
                    Duration::from_secs(75),
                    self.collect_volume_probe(&store, probe),
                )
                .await??;
            }
        }
        let context = self.volume_probe_context(&store)?;
        if let Some(probe) = probes
            .iter_mut()
            .find(|probe| probe.checked && probe.context == context)
        {
            tokio::time::timeout(
                Duration::from_secs(45),
                self.collect_volume_probe(&store, probe),
            )
            .await??;
            if self.volume_probe_context(&store)? != context {
                return Err(invalid(
                    "managed volume probe mount context changed during observation",
                )
                .into());
            }
            return Ok(());
        }
        if probes.len() >= 256 {
            return Err(invalid("managed volume probe history is full").into());
        }
        let volume = ManagedVolumeRequest {
            installation: cfg.installation_id,
            volume: Uuid::new_v4(),
            generation: Uuid::new_v4(),
            creation: Uuid::new_v4(),
            spec: ManagedVolumeSpec {
                profile: PROFILE.into(),
                capacity_bytes: MIN_MANAGED_VOLUME_BYTES,
            },
        };
        let mut request = CreateSandbox::new(PROFILE, cfg.image.clone());
        request.resources = ResourceLimits {
            cpu_millis: cfg.max_resources.cpu_millis.min(1000),
            memory_bytes: cfg.max_resources.memory_bytes.min(256 * MIB),
            pids: cfg.max_resources.pids.min(32),
        };
        request.ttl_seconds = cfg.max_ttl_seconds.min(300);
        request.volumes = vec![VolumeMount {
            volume_id: volume.volume,
            mount_name: MOUNT.into(),
            read_only: false,
        }];
        let now = Utc::now();
        let sandbox = Sandbox {
            gpu_count: None,
            id: Uuid::new_v4(),
            profile: PROFILE.into(),
            image: request.image.clone(),
            state: SandboxState::Pending,
            desired_state: DesiredState::Running,
            cleanup: CleanupState::Pending,
            created_at: now,
            expires_at: now + chrono::Duration::seconds(request.ttl_seconds as i64),
            observed_at: None,
            resources: request.resources.clone(),
            metadata: Default::default(),
            reason: None,
        };
        let mut probe = Probe {
            format: 1,
            id: Uuid::new_v4(),
            context,
            store: store.store_id(),
            volume,
            attachment: Uuid::new_v4(),
            sandbox,
            request,
            original_mount: None,
            handle: None,
            checked: false,
            closure: None,
        };
        probe.validate(cfg, probe.id)?;
        metadata::initial_json(&probe.path(cfg), &probe)?;
        let checked = tokio::time::timeout(
            Duration::from_secs(160),
            self.check_volume_probe(&mut probe),
        )
        .await;
        tokio::time::timeout(
            Duration::from_secs(75),
            self.collect_volume_probe(&store, &mut probe),
        )
        .await??;
        checked??;
        if self.volume_probe_context(&store)? != probe.context {
            return Err(invalid("managed volume probe mount environment changed").into());
        }
        Ok(())
    }
}
