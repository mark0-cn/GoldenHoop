//! Installed capability evidence for the actual native capture and cold import.
use super::super::manager::VolumeDriveOutcome;
use super::*;
use crate::volumes::{
    BoundVolumeRestoreOutcome, NativeVolumePhase, NativeVolumeReference, NativeVolumeStore,
    snapshot::{VolumeSnapshotPhase, VolumeSnapshotStore},
    volume_probe_mount_identity,
};
use goldenhoop_runtime::{
    volume_snapshots::{
        VolumeCaptureAction, VolumeCaptureBinding, VolumeCaptureRefusalReceipt,
        VolumeCaptureRequest, VolumeRestoreAction, VolumeRestoreBinding,
        VolumeRestoreRefusalReceipt, VolumeRestoreSlot,
    },
    volumes::{
        MIN_MANAGED_VOLUME_BYTES, ManagedVolumeAction, ManagedVolumeAttachment,
        ManagedVolumeRequest, ManagedVolumeSpec,
    },
};
use managed_volumes::VolumeReply;

const MOUNT: &str = "snapshot-probe";
const HISTORY: usize = 256;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    volume: ManagedVolumeRequest,
    lease: Uuid,
    sandbox: Sandbox,
    request: CreateSandbox,
    mount: Option<ManagedVolumeAttachment>,
    handle: Option<RuntimeHandle>,
}

impl Endpoint {
    fn new(cfg: &DriverConfig) -> Self {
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
        Self {
            volume,
            lease: Uuid::new_v4(),
            sandbox,
            request,
            mount: None,
            handle: None,
        }
    }

    fn ids(&self) -> [Uuid; 5] {
        [
            self.volume.volume,
            self.volume.generation,
            self.volume.creation,
            self.lease,
            self.sandbox.id,
        ]
    }

    fn planned_mount(&self, reference: &serde_json::Value) -> Result<ManagedVolumeAttachment> {
        Ok(ManagedVolumeAttachment {
            attachment: self.lease,
            volume: self.volume.clone(),
            reference_sha256: ManagedVolumeAttachment::reference_fingerprint(reference)?,
            target: self.sandbox.id,
            mount_name: MOUNT.into(),
            read_only: false,
        })
    }

    fn validate(&self, cfg: &DriverConfig) -> Result<()> {
        self.volume.validate()?;
        if self.volume.installation != cfg.installation_id
            || self.volume.spec.profile != PROFILE
            || self.volume.spec.capacity_bytes != MIN_MANAGED_VOLUME_BYTES
            || self.sandbox.profile != PROFILE
            || self.request.profile != PROFILE
            || self.sandbox.image != self.request.image
            || self.sandbox.resources != self.request.resources
            || self.sandbox.state != SandboxState::Pending
            || self.sandbox.desired_state != DesiredState::Running
            || !(1..=300).contains(&self.request.ttl_seconds)
            || self.sandbox.expires_at - self.sandbox.created_at
                != chrono::Duration::seconds(self.request.ttl_seconds as i64)
            || self.request.volumes
                != [VolumeMount {
                    volume_id: self.volume.volume,
                    mount_name: MOUNT.into(),
                    read_only: false,
                }]
            || self.handle.is_some() && self.mount.is_none()
        {
            return Err(invalid("volume snapshot probe endpoint intent differs").into());
        }
        if let Some(mount) = &self.mount {
            mount.validate()?;
            if mount.attachment != self.lease
                || mount.volume != self.volume
                || mount.target != self.sandbox.id
                || mount.mount_name != MOUNT
                || mount.read_only
            {
                return Err(invalid("volume snapshot probe mount differs").into());
            }
        }
        if let Some(handle) = &self.handle
            && (handle.sandbox_id != self.sandbox.id || handle.profile != PROFILE)
        {
            return Err(invalid("volume snapshot probe handle differs").into());
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum CaptureClosure {
    Collected {
        capture: Uuid,
    },
    Refused {
        receipt: VolumeCaptureRefusalReceipt,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RestoreClosure {
    Imported {
        backing: serde_json::Value,
    },
    Refused {
        receipt: VolumeRestoreRefusalReceipt,
    },
    Retired {
        backing: serde_json::Value,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Closure {
    source_backing: serde_json::Value,
    source_lease: Option<serde_json::Value>,
    target_lease: Option<serde_json::Value>,
    capture: Option<CaptureClosure>,
    restore: Option<RestoreClosure>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    format: u16,
    id: Uuid,
    context: String,
    data_store: Uuid,
    snapshot_store: Uuid,
    source: Endpoint,
    target: Endpoint,
    capture: Uuid,
    restore: Uuid,
    capture_binding: Option<VolumeCaptureBinding>,
    restore_binding: Option<VolumeRestoreBinding>,
    imported: Option<NativeVolumeReference>,
    checked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_unchanged_sha256: Option<String>,
    failure: Option<String>,
    closure: Option<Closure>,
}

fn valid_backing(value: &serde_json::Value, store: Uuid, endpoint: &Endpoint) -> bool {
    value["format"] == 1
        && value["store"] == store.to_string()
        && value["volume"] == endpoint.volume.volume.to_string()
        && value["generation"] == endpoint.volume.generation.to_string()
        && value["backing_absent"] == true
        && value["all_native_leases_closed"] == true
}

fn valid_lease(proof: &Option<serde_json::Value>, store: Uuid, endpoint: &Endpoint) -> bool {
    proof.is_some() == endpoint.mount.is_some()
        && proof.as_ref().is_none_or(|value| {
            value["store"] == store.to_string()
                && value["attachment"] == endpoint.lease.to_string()
                && value["closed"] == true
        })
}

impl Probe {
    fn directory(cfg: &DriverConfig) -> PathBuf {
        cfg.data_root.join("volume-snapshot-probes")
    }
    fn path(&self, cfg: &DriverConfig) -> PathBuf {
        Self::directory(cfg).join(format!("{}.json", self.id))
    }
    fn validate(&self, cfg: &DriverConfig, id: Uuid) -> Result<()> {
        self.source.validate(cfg)?;
        self.target.validate(cfg)?;
        let mut ids = std::collections::BTreeSet::from([Uuid::nil(), cfg.installation_id]);
        if self.format != 1
            || self.id != id
            || self
                .failure
                .as_ref()
                .is_some_and(|failure| failure.len() > 2048)
            || self.context.len() != 64
            || !self
                .context
                .bytes()
                .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
            || ![
                self.id,
                self.snapshot_store,
                self.data_store,
                self.capture,
                self.restore,
            ]
            .into_iter()
            .chain(self.source.ids())
            .chain(self.target.ids())
            .all(|key| ids.insert(key))
        {
            return Err(invalid("volume snapshot probe identity differs").into());
        }
        if let Some(capture) = &self.capture_binding {
            capture.validate()?;
            let source_mount = self
                .source
                .mount
                .as_ref()
                .ok_or_else(|| invalid("probe capture lacks original mount"))?;
            if capture.store != self.snapshot_store
                || capture.request.capture != self.capture
                || capture.request.installation != cfg.installation_id
                || Some(&capture.request.source) != self.source.handle.as_ref()
                || capture.request.attachments.as_slice() != std::slice::from_ref(source_mount)
            {
                return Err(invalid("probe capture differs from the original source").into());
            }
        }
        if let Some(restore) = &self.restore_binding {
            restore.validate()?;
            if Some(&restore.source.capture) != self.capture_binding.as_ref()
                || restore.source.destination != self.data_store
                || restore.restore != self.restore
                || restore.target != self.target.sandbox.id
                || restore.slots.as_slice()
                    != [VolumeRestoreSlot {
                        volume: self.target.volume.clone(),
                        attachment: self.target.lease,
                    }]
            {
                return Err(invalid("probe import differs from its original target").into());
            }
        }
        if let Some(imported) = &self.imported {
            imported.validate_for(&self.target.volume)?;
            if !self
                .restore_binding
                .as_ref()
                .is_some_and(|restore| imported.matches_restore(restore, 0))
                || self.target.mount.as_ref().is_some_and(|mount| {
                    imported.fingerprint().ok().as_ref() != Some(&mount.reference_sha256)
                })
            {
                return Err(
                    invalid("probe import receipt differs from its original backing").into(),
                );
            }
        }
        if self.target.mount.is_some() && self.imported.is_none()
            || self.checked
                && (self.source.handle.is_none()
                    || self.target.handle.is_none()
                    || self.imported.is_none())
            || self.source_unchanged_sha256.as_ref().is_some_and(|sha| {
                !self.checked
                    || sha.len() != 64
                    || !sha
                        .bytes()
                        .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
            })
        {
            return Err(
                invalid("volume snapshot probe has incomplete positive observations").into(),
            );
        }
        if let Some(closure) = &self.closure {
            if !valid_backing(&closure.source_backing, self.data_store, &self.source)
                || !valid_lease(&closure.source_lease, self.data_store, &self.source)
                || !valid_lease(&closure.target_lease, self.data_store, &self.target)
            {
                return Err(invalid("probe cleanup does not cover both original endpoints").into());
            }
            match (&closure.capture, &self.capture_binding) {
                (None, None) => {}
                (Some(CaptureClosure::Collected { capture }), Some(_))
                    if *capture == self.capture => {}
                (Some(CaptureClosure::Refused { receipt }), Some(binding)) if !self.checked => {
                    receipt.validate_for(binding)?
                }
                _ => return Err(invalid("probe capture cleanup crosses original identity").into()),
            }
            match (&closure.restore, &self.restore_binding, &self.imported) {
                (None, None, None) => {}
                (Some(RestoreClosure::Imported { backing }), Some(_), Some(_))
                    if valid_backing(backing, self.data_store, &self.target) => {}
                (Some(RestoreClosure::Refused { receipt }), Some(binding), None) => {
                    receipt.validate_for(binding)?
                }
                (Some(RestoreClosure::Retired { backing }), Some(_), None)
                    if valid_backing(backing, self.data_store, &self.target)
                        && backing["restore"] == self.restore.to_string() => {}
                _ => return Err(invalid("probe restore cleanup crosses original identity").into()),
            }
        }
        Ok(())
    }
    fn save(&self, cfg: &DriverConfig) -> Result<()> {
        self.validate(cfg, self.id)?;
        atomic_json(&self.path(cfg), self)
    }

    fn endpoint_mut(&mut self, restored: bool) -> &mut Endpoint {
        if restored {
            &mut self.target
        } else {
            &mut self.source
        }
    }
}

fn probe_filename(name: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(
        name.strip_suffix(".json")
            .ok_or_else(|| invalid("volume snapshot probe filename differs"))?,
    )?;
    if name != format!("{id}.json") {
        return Err(invalid("volume snapshot probe filename is not canonical").into());
    }
    Ok(id)
}

impl NativeEngine {
    fn snapshot_probe_context(
        &self,
        data: &NativeVolumeStore,
        snapshots: &VolumeSnapshotStore,
    ) -> Result<String> {
        let cfg = &self.inner.cfg;
        let input = (
            probe_context(cfg)?,
            data.store_id(),
            snapshots.store_id(),
            volume_probe_mount_identity(&cfg.data_root)?,
        );
        let mut sha = Sha256::new();
        sha.update(b"goldenhoop.volume-snapshot-probe.v1\0");
        sha.update(serde_json::to_vec(&input)?);
        Ok(format!("{:x}", sha.finalize()))
    }

    fn snapshot_probes(&self) -> Result<Vec<Probe>> {
        let cfg = &self.inner.cfg;
        let directory = Probe::directory(cfg);
        private_directory(&directory)?;
        let recovery = metadata::recover_entries(&directory, &[], true, |name, bytes| {
            serde_json::from_slice::<Probe>(bytes)?.validate(cfg, probe_filename(name)?)
        })?;
        if !recovery.unconfirmed.is_empty() {
            return Err(invalid("volume snapshot probe metadata is unconfirmed").into());
        }
        let mut probes = Vec::new();
        for entry in std::fs::read_dir(directory)? {
            let path = entry?.path();
            if path.extension().is_some_and(|value| value == "json") {
                let id = probe_filename(
                    path.file_name()
                        .and_then(|v| v.to_str())
                        .ok_or_else(|| invalid("volume snapshot probe filename is missing"))?,
                )?;
                let probe: Probe = read_json(&path)?;
                probe.validate(cfg, id)?;
                probes.push(probe);
                if probes.len() > HISTORY {
                    return Err(invalid("volume snapshot probe history exceeds bound").into());
                }
            }
        }
        Ok(probes)
    }

    async fn boot_snapshot_probe(
        &self,
        probe: &mut Probe,
        restored: bool,
        reference: &serde_json::Value,
    ) -> Result<RuntimeHandle> {
        let cfg = &self.inner.cfg;
        let endpoint = probe.endpoint_mut(restored);
        let mount = endpoint.planned_mount(reference)?;
        endpoint.mount = Some(mount.clone());
        probe.save(cfg)?;
        let endpoint = probe.endpoint_mut(restored);
        let handle = self
            .create_with_volumes(&endpoint.sandbox, &endpoint.request, vec![mount.clone()])
            .await?;
        endpoint.handle = Some(handle.clone());
        probe.save(cfg)?;
        let proof = self
            .observe_volume_mounts(&handle, std::slice::from_ref(&mount))
            .await?;
        if proof.len() != 1
            || proof[0]["attachment"] != mount.attachment.to_string()
            || proof[0]["present"] != true
            || proof[0]["store"] != probe.data_store.to_string()
        {
            return Err(invalid("volume snapshot probe mount observation differs").into());
        }
        Ok(handle)
    }

    async fn snapshot_probe_command(
        &self,
        handle: &RuntimeHandle,
        script: &str,
        expected: &str,
    ) -> Result<()> {
        let mut command = CommandSpec::new(["python3", "-c", script]);
        command.timeout_seconds = 10;
        command.max_output_bytes = 4096;
        let id = Uuid::new_v4();
        self.rpc(handle, &AgentRequest::Start { id, command })
            .await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let AgentResponse::Execution(observed) =
                self.rpc(handle, &AgentRequest::Inspect { id }).await?
            else {
                return Err(
                    invalid("volume snapshot probe returned the wrong guest response").into(),
                );
            };
            if observed.state.is_terminal() {
                if observed.state != ExecutionState::Succeeded
                    || observed.exit_code != Some(0)
                    || observed.cleanup != CleanupState::Complete
                {
                    return Err(invalid("volume snapshot probe read/write command failed").into());
                }
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(invalid("volume snapshot probe command deadline exceeded").into());
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        if self.probe_stdout(handle, id).await? != format!("{expected}\n") {
            return Err(invalid("volume snapshot probe data roundtrip differs").into());
        }
        Ok(())
    }

    async fn check_snapshot_probe(&self, probe: &mut Probe) -> Result<()> {
        let cfg = &self.inner.cfg;
        let VolumeReply::Ready { reference } = self
            .managed_volume(&probe.source.volume, ManagedVolumeAction::Provision)
            .await?
        else {
            return Err(invalid("volume snapshot probe source backing was not ready").into());
        };
        let source = self.boot_snapshot_probe(probe, false, &reference).await?;
        let file = format!("/workspace/volumes/{MOUNT}/proof");
        let nonce = probe.id.to_string();
        let before = format!("source-{nonce}");
        let after = format!("restored-{nonce}");
        let write = format!(
            "import os\np={file:?}\nv={before:?}.encode()\nwith open(p,'xb') as f:\n f.write(v); f.flush(); os.fsync(f.fileno())\nwith open(p,'rb') as f: print(f.read().decode(),flush=True)"
        );
        self.snapshot_probe_command(&source, &write, &before)
            .await?;
        let capture = self.bind_volume_capture(&VolumeCaptureRequest {
            installation: cfg.installation_id,
            capture: probe.capture,
            source: source.clone(),
            attachments: vec![
                probe
                    .source
                    .mount
                    .as_ref()
                    .ok_or_else(|| invalid("probe requires an original source mount"))?
                    .clone(),
            ],
        })?;
        probe.capture_binding = Some(capture.clone());
        probe.save(cfg)?;
        self.volume_snapshot_drive(&capture, VolumeCaptureAction::Start)
            .await?;
        let reference = loop {
            let authority = self
                .volume_snapshot_drive(&capture, VolumeCaptureAction::Reconcile)
                .await?;
            let VolumeDriveOutcome::Status(status) = authority.outcome else {
                return Err(invalid("volume snapshot probe capture was refused").into());
            };
            match status.phase {
                VolumeSnapshotPhase::Ready if status.source_released => {
                    let publication = self
                        .volume_snapshot_publication(&capture.request, Some(capture.store))
                        .await?;
                    if Some(&publication.reference) != status.reference.as_ref() {
                        return Err(invalid(
                            "volume snapshot probe did not observe its original publication",
                        )
                        .into());
                    }
                    break publication.reference;
                }
                VolumeSnapshotPhase::Reserved
                | VolumeSnapshotPhase::Capturing
                | VolumeSnapshotPhase::Publishing
                | VolumeSnapshotPhase::Captured => {}
                _ => return Err(invalid("volume snapshot probe capture did not finish").into()),
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        };
        // Capture is durable. Retain only the original detached disk while
        // the restored generation boots, so this probe fits one VM slot.
        self.close_snapshot_probe_vm(&probe.source, probe.data_store, false)
            .await?;
        let data = self.managed_store()?;
        if data.store_id() != probe.data_store {
            return Err(invalid("snapshot probe source store differs").into());
        }
        let original_mount = capture
            .request
            .attachments
            .first()
            .ok_or_else(|| invalid("snapshot probe source mount absent"))?;
        let source_before = data.detached_probe_digest(original_mount)?;
        let restore = VolumeRestoreBinding {
            source: self.bind_volume_restore(&capture, &reference).await?,
            restore: probe.restore,
            target: probe.target.sandbox.id,
            slots: vec![VolumeRestoreSlot {
                volume: probe.target.volume.clone(),
                attachment: probe.target.lease,
            }],
        };
        probe.restore_binding = Some(restore.clone());
        probe.save(cfg)?;
        let imported = self
            .volume_restore_drive(restore, VolumeRestoreAction::Start)
            .await?;
        let BoundVolumeRestoreOutcome::Imported { references } = imported.outcome else {
            return Err(invalid("volume snapshot probe original restore did not import").into());
        };
        let [reference] = references.as_slice() else {
            return Err(invalid("volume snapshot probe expected one restored backing").into());
        };
        probe.imported = Some(reference.clone());
        probe.save(cfg)?;
        let target = self
            .boot_snapshot_probe(probe, true, &reference.value()?)
            .await?;
        let update = format!(
            "import os\np={file:?}\nwith open(p,'rb') as f: assert f.read().decode()=={before:?}\nwith open(p,'wb') as f:\n f.write({after:?}.encode()); f.flush(); os.fsync(f.fileno())\nwith open(p,'rb') as f: print(f.read().decode(),flush=True)"
        );
        self.snapshot_probe_command(&target, &update, &after)
            .await?;
        let source_after = data.detached_probe_digest(original_mount)?;
        if source_after != source_before {
            return Err(invalid("restored write changed the original snapshot probe disk").into());
        }
        probe.source_unchanged_sha256 = Some(source_after);
        probe.checked = true;
        probe.save(cfg)
    }

    async fn close_snapshot_probe_vm(
        &self,
        endpoint: &Endpoint,
        store: Uuid,
        already_closed: bool,
    ) -> Result<Option<serde_json::Value>> {
        let cfg = &self.inner.cfg;
        if cfg.record_path(endpoint.sandbox.id).try_exists()? {
            let record = self.load(endpoint.sandbox.id)?;
            let mount = endpoint
                .mount
                .as_ref()
                .ok_or_else(|| invalid("probe VM has no original reserved mount"))?;
            let binding = record
                .volume_boot
                .as_ref()
                .ok_or_else(|| invalid("probe VM is missing its original mount group"))?;
            let handle = self.handle(&record);
            if binding.store != store
                || binding.requests.as_slice() != std::slice::from_ref(mount)
                || record.owner.expires_at != endpoint.sandbox.expires_at
                || record.owner.request_sha256
                    != binding.digest(&request_digest(&endpoint.request)?)?
                || endpoint
                    .handle
                    .as_ref()
                    .is_some_and(|expected| expected != &handle)
                || record.restore.is_some()
                || record.rootfs_boot.is_some()
                || record.selected_image.is_some()
            {
                return Err(invalid("volume snapshot probe does not own this VM").into());
            }
            if record.phase != "collected" {
                if already_closed {
                    return Err(invalid(
                        "previously collected volume snapshot probe VM reappeared",
                    )
                    .into());
                }
                self.remove(&handle).await?;
            }
            let settled = self.for_handle(&handle)?;
            if settled.phase != "collected" || !self.physical_absence(&settled)? {
                return Err(
                    invalid("volume snapshot probe original VM or aliases remain present").into(),
                );
            }
        } else if endpoint.handle.is_some() {
            return Err(invalid("volume snapshot probe original VM journal disappeared").into());
        }
        endpoint
            .mount
            .as_ref()
            .map(|mount| self.collect_volume_mount(mount).map_err(Into::into))
            .transpose()
    }

    async fn collect_snapshot_probe_backing(
        &self,
        data: &NativeVolumeStore,
        endpoint: &Endpoint,
        already_closed: bool,
    ) -> Result<serde_json::Value> {
        if already_closed && data.inspect(&endpoint.volume)?.phase != NativeVolumePhase::Collected {
            return Err(invalid("previously collected snapshot probe backing reappeared").into());
        }
        let VolumeReply::Collected { receipt } = self
            .managed_volume(&endpoint.volume, ManagedVolumeAction::Collect)
            .await?
        else {
            return Err(invalid("volume snapshot probe backing removal is unconfirmed").into());
        };
        if !valid_backing(&receipt, data.store_id(), endpoint) {
            return Err(invalid("volume snapshot probe received foreign backing cleanup").into());
        }
        Ok(receipt)
    }

    async fn collect_snapshot_probe(
        &self,
        data: &NativeVolumeStore,
        snapshots: &VolumeSnapshotStore,
        probe: &mut Probe,
    ) -> Result<()> {
        let cfg = &self.inner.cfg;
        if data.store_id() != probe.data_store || snapshots.store_id() != probe.snapshot_store {
            return Err(
                invalid("volume snapshot probe requires its original protected stores").into(),
            );
        }
        let already_closed = probe.closure.is_some();
        let target_lease = self
            .close_snapshot_probe_vm(&probe.target, probe.data_store, already_closed)
            .await?;
        let source_lease = self
            .close_snapshot_probe_vm(&probe.source, probe.data_store, already_closed)
            .await?;
        let restore = if let Some(binding) = probe.restore_binding.clone() {
            if probe.imported.is_none() {
                let observed = self
                    .volume_restore_drive(binding, VolumeRestoreAction::Reconcile)
                    .await?;
                match observed.outcome {
                    BoundVolumeRestoreOutcome::Imported { mut references }
                        if references.len() == 1 =>
                    {
                        probe.imported = references.pop();
                        // Bind the positive original import before unlinking any member.
                        probe.save(cfg)?;
                        Some(RestoreClosure::Imported {
                            backing: self
                                .collect_snapshot_probe_backing(data, &probe.target, already_closed)
                                .await?,
                        })
                    }
                    BoundVolumeRestoreOutcome::Refused { receipt } => {
                        Some(RestoreClosure::Refused { receipt })
                    }
                    BoundVolumeRestoreOutcome::Retired { mut receipts } if receipts.len() == 1 => {
                        Some(RestoreClosure::Retired {
                            backing: receipts.pop().expect("one verified member"),
                        })
                    }
                    _ => {
                        return Err(invalid(
                            "volume snapshot probe original import is unconfirmed",
                        )
                        .into());
                    }
                }
            } else {
                Some(RestoreClosure::Imported {
                    backing: self
                        .collect_snapshot_probe_backing(data, &probe.target, already_closed)
                        .await?,
                })
            }
        } else {
            None
        };
        let capture = if let Some(binding) = &probe.capture_binding {
            let observed = self
                .volume_snapshot_drive(binding, VolumeCaptureAction::Reconcile)
                .await?;
            match observed.outcome {
                VolumeDriveOutcome::Refused(receipt) => Some(CaptureClosure::Refused { receipt }),
                VolumeDriveOutcome::Status(_) => {
                    let collected = self
                        .volume_snapshot_drive(binding, VolumeCaptureAction::Collect)
                        .await?;
                    let VolumeDriveOutcome::Status(status) = collected.outcome else {
                        return Err(
                            invalid("volume snapshot probe capture collection differs").into()
                        );
                    };
                    if status.phase != VolumeSnapshotPhase::Collected
                        || !status.source_released
                        || status.capture != probe.capture
                        || status.reserved_bytes != 0
                    {
                        return Err(invalid(
                            "volume snapshot probe artifact removal is unconfirmed",
                        )
                        .into());
                    }
                    Some(CaptureClosure::Collected {
                        capture: status.capture,
                    })
                }
            }
        } else {
            None
        };
        let source_backing = self
            .collect_snapshot_probe_backing(data, &probe.source, already_closed)
            .await?;
        let closure = Closure {
            source_backing,
            source_lease,
            target_lease,
            capture,
            restore,
        };
        if let Some(old) = &probe.closure {
            if old != &closure {
                return Err(invalid(
                    "volume snapshot probe replay observed a different original closure",
                )
                .into());
            }
            return Ok(());
        }
        probe.closure = Some(closure);
        probe.save(cfg)
    }

    pub(super) async fn probe_volume_snapshots(&self) -> Result<()> {
        let cfg = &self.inner.cfg;
        let data = self.managed_store()?;
        let mut probes = self.snapshot_probes()?;
        let snapshots = cfg.volume_snapshot_store(probes.is_empty())?;
        for probe in &mut probes {
            if probe.closure.is_none() {
                tokio::time::timeout(
                    Duration::from_secs(120),
                    self.collect_snapshot_probe(&data, &snapshots, probe),
                )
                .await??;
            }
        }
        let context = self.snapshot_probe_context(&data, &snapshots)?;
        if let Some(old) = probes.iter_mut().find(|probe| {
            probe.checked
                && probe.closure.is_some()
                && probe.failure.is_none()
                && probe.context == context
        }) {
            tokio::time::timeout(
                Duration::from_secs(45),
                self.collect_snapshot_probe(&data, &snapshots, old),
            )
            .await??;
        } else {
            if probes.len() >= HISTORY {
                return Err(invalid("volume snapshot probe history is full").into());
            }
            let mut probe = Probe {
                format: 1,
                id: Uuid::new_v4(),
                context: context.clone(),
                data_store: data.store_id(),
                snapshot_store: snapshots.store_id(),
                source: Endpoint::new(cfg),
                target: Endpoint::new(cfg),
                capture: Uuid::new_v4(),
                restore: Uuid::new_v4(),
                capture_binding: None,
                restore_binding: None,
                imported: None,
                checked: false,
                source_unchanged_sha256: None,
                failure: None,
                closure: None,
            };
            probe.validate(cfg, probe.id)?;
            metadata::initial_json(&probe.path(cfg), &probe)?;
            let checked = tokio::time::timeout(
                Duration::from_secs(240),
                self.check_snapshot_probe(&mut probe),
            )
            .await;
            let failure = match &checked {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error.to_string()),
                Err(error) => Some(format!("volume snapshot probe: {error}")),
            };
            let journal_error = if let Some(failure) = failure {
                let mut end = failure.len().min(2048);
                while !failure.is_char_boundary(end) {
                    end -= 1;
                }
                probe.failure = Some(failure[..end].to_owned());
                probe.save(cfg)
            } else {
                Ok(())
            };
            tokio::time::timeout(
                Duration::from_secs(120),
                self.collect_snapshot_probe(&data, &snapshots, &mut probe),
            )
            .await??;
            journal_error?;
            checked??;
        }
        if self
            .snapshot_probe_context(&self.managed_store()?, &cfg.volume_snapshot_store(false)?)?
            != context
        {
            return Err(invalid("volume snapshot probe mount or store context changed").into());
        }
        Ok(())
    }
}
