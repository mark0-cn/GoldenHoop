//! Installation service. VM supervisors remain children of this persistent
//! process when a worker or short-lived operator client exits.
use super::recovery::{ManagerRecovery, PathIdentity};
use super::*;
use crate::{
    api::{PeerIdentity, authenticated_socket},
    volumes::{
        BoundVolumeRestoreOutcome,
        snapshot::{VolumeSnapshotPhase, VolumeSnapshotStatus},
    },
    vsock::read_frame,
};
use async_trait::async_trait;
use goldenhoop_runtime::volume_snapshots::{
    VolumeCaptureAction, VolumeCaptureArtifact, VolumeCaptureBinding, VolumeCaptureObservation,
    VolumeCaptureReady, VolumeCaptureRefusalReceipt, VolumeCaptureRequest, VolumeCaptureRuntime,
    VolumeCaptureState, VolumeRestoreAction, VolumeRestoreBinding, VolumeRestoreImported,
    VolumeRestoreObservation, VolumeRestoreRetired, VolumeRestoreSource, VolumeSnapshotReference,
};
use goldenhoop_runtime::*;
use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::{Notify, RwLock, Semaphore},
    task::JoinSet,
};

pub(super) const MANAGER_MEMORY: u64 = 768 * MIB;
pub(super) fn memory_budget(cfg: &DriverConfig) -> u64 {
    MANAGER_MEMORY
        + if cfg.checkpoints.is_some() || cfg.rootfs.is_some() {
            128 * MIB
        } else {
            0
        }
}
const FRAME_LIMIT: usize = crate::vsock::MAX_AGENT_FRAME;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManagerRecord {
    format: u32,
    installation_id: Uuid,
    epoch: Uuid,
    config_sha256: String,
    process: ProcessIdentity,
    cgroup: PathBuf,
    original_cgroup: PathBuf,
    ready: bool,
    #[serde(default)]
    socket_identity: Option<PathIdentity>,
    #[serde(default)]
    cgroup_identity: Option<PathIdentity>,
    #[serde(default)]
    recovery: Option<ManagerRecovery>,
    #[serde(default)]
    metadata_recovery: metadata::Recovery,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Call { call: Box<DriverCall> },
    CreatePrepared { create: Box<PreparedCreate> },
    Shutdown,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreparedCreate {
    sandbox: Sandbox,
    request: CreateSandbox,
    image: goldenhoop_images::ReadyImageInfo,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    attachments: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
}

/// Private wire data. Revalidate the original request at the receiver before
/// returning the non-deserializable publication evidence to the worker.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VolumePublication {
    pub(super) store: Uuid,
    pub(super) request_sha256: String,
    pub(super) reference: VolumeSnapshotReference,
    pub(super) artifacts: Vec<VolumeCaptureArtifact>,
    pub(super) runtime: VolumeCaptureRuntime,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum VolumeDriveOutcome {
    Status(VolumeSnapshotStatus),
    Refused(VolumeCaptureRefusalReceipt),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VolumeDrive {
    pub(super) store: Uuid,
    pub(super) request_sha256: String,
    pub(super) outcome: VolumeDriveOutcome,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VolumeRestoreDrive {
    pub(super) binding_sha256: String,
    pub(super) outcome: BoundVolumeRestoreOutcome,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    installation_id: Uuid,
    epoch: Uuid,
    config_sha256: String,
    operation: Operation,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    installation_id: Uuid,
    epoch: Uuid,
    config_sha256: String,
    result: std::result::Result<serde_json::Value, ApiError>,
}

pub(super) fn config_sha(cfg: &DriverConfig) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(cfg)?)))
}
fn decode_reply(frame: &[u8], owner: &ManagerRecord, pidfd: &OwnedFd) -> Result<Reply> {
    let reply: Reply = serde_json::from_slice(frame)?;
    if reply.installation_id != owner.installation_id
        || reply.epoch != owner.epoch
        || reply.config_sha256 != owner.config_sha256
        || pidfd_exited(pidfd)?
    {
        return Err(invalid("native manager response ownership mismatch").into());
    }
    Ok(reply)
}
fn manager_group(cfg: &DriverConfig, epoch: Uuid) -> PathBuf {
    Path::new("/sys/fs/cgroup").join(format!(
        "ghm-{}-{}",
        cfg.installation_id.simple(),
        epoch.simple()
    ))
}
fn validate_manager_record(cfg: &DriverConfig, owner: &ManagerRecord) -> Result<()> {
    if owner.format != 1
        || owner.epoch.is_nil()
        || owner.installation_id != cfg.installation_id
        || owner.config_sha256 != config_sha(cfg)?
        || owner.process.pid <= 1
        || owner.process.pid > i32::MAX as u32
        || owner.process.start_ticks == 0
        || owner.process.uid != 0
        || Uuid::parse_str(&owner.process.boot_id)
            .ok()
            .is_none_or(|id| id.is_nil() || id.to_string() != owner.process.boot_id)
        || owner.process.executable_sha256 != cfg.supervisor.sha256
        || owner.cgroup != manager_group(cfg, owner.epoch)
        || !owner.original_cgroup.starts_with("/sys/fs/cgroup")
        || owner.original_cgroup.components().any(|part| {
            matches!(
                part,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
    {
        return Err(invalid("native manager identity or configuration mismatch").into());
    }
    Ok(())
}
fn unavailable() -> ApiError {
    let mut error = ApiError::new(
        ErrorCode::BackendUnavailable,
        "native manager exchange is unconfirmed; reconcile the owned generation",
    );
    error.retryable = false;
    error
}
fn unconfirmed(stage: &'static str, error: impl std::fmt::Display) -> ApiError {
    let message: String = error.to_string().chars().take(1024).collect();
    eprintln!(
        "{}",
        serde_json::json!({"event":"native_manager_exchange_unconfirmed", "stage":stage, "message":message})
    );
    unavailable()
}
fn deadline(call: &DriverCall) -> Duration {
    Duration::from_secs(match call {
        DriverCall::Probe => 960,
        DriverCall::Create { .. }
        | DriverCall::CreateWithVolumes { .. }
        | DriverCall::CheckpointRestore { .. }
        | DriverCall::RootfsBoot { .. }
        | DriverCall::RootfsPin { .. } => 150,
        DriverCall::Remove { .. }
        | DriverCall::CollectFixedBoot { .. }
        | DriverCall::CheckpointRestoreCollect { .. }
        | DriverCall::RootfsBootCollect { .. }
        | DriverCall::RootfsPinClose { .. } => 45,
        DriverCall::Reap | DriverCall::ManagedVolume { .. } => 240,
        DriverCall::VolumeSnapshotRestore { .. }
        | DriverCall::VolumeSnapshotRestoreReconcile { .. }
        | DriverCall::VolumeRestoreDrive { .. } => 930,
        _ => 20,
    })
}

/// Root-only client of the independently supervised installation service.
#[derive(Clone)]
pub struct FirecrackerDriver {
    cfg: Arc<DriverConfig>,
    profile: Arc<RwLock<RuntimeProfile>>,
}
mod desktop;

impl FirecrackerDriver {
    pub(super) async fn volume_provider_rpc(
        &self,
        call: DriverCall,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(call).await
    }
    /// Root-only configured native-volume boot. Capability publication remains
    /// subject to the separate real backend gate.
    pub async fn create_with_volumes(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        attachments: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.call(DriverCall::CreateWithVolumes {
            sandbox: sandbox.clone(),
            request: request.clone(),
            attachments,
        })
        .await
    }
    /// Observe physical collection of the original, exact ordinary boot intent.
    pub async fn observe_initial_boot_closure(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        attachments: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
    ) -> std::result::Result<Option<InitialBootClosure>, ApiError> {
        self.call(DriverCall::ObserveInitialBootClosure {
            sandbox: sandbox.clone(),
            request: request.clone(),
            attachments,
        })
        .await
    }
    pub async fn fixed_boot_handle(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> std::result::Result<Option<RuntimeHandle>, ApiError> {
        self.call(DriverCall::FixedBootHandle {
            sandbox: sandbox.clone(),
            request: request.clone(),
        })
        .await
    }
    pub async fn collect_fixed_boot(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> std::result::Result<super::FixedBootClosure, ApiError> {
        self.call(DriverCall::CollectFixedBoot {
            sandbox: sandbox.clone(),
            request: request.clone(),
        })
        .await
    }
    pub async fn rootfs_reconcile(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::RootfsReconcile {
            handle: handle.clone(),
            capture,
        })
        .await
    }

    pub async fn volume_snapshot_capture(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
        allow_new: bool,
    ) -> std::result::Result<crate::volumes::snapshot::VolumeSnapshotStatus, ApiError> {
        let handle = handle.clone();
        self.call(if allow_new {
            DriverCall::VolumeSnapshotCapture { handle, capture }
        } else {
            DriverCall::VolumeSnapshotReconcile { handle, capture }
        })
        .await
    }

    pub async fn volume_snapshot_read(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
        collect: bool,
    ) -> std::result::Result<crate::volumes::snapshot::VolumeSnapshotStatus, ApiError> {
        let handle = handle.clone();
        self.call(if collect {
            DriverCall::VolumeSnapshotCollect { handle, capture }
        } else {
            DriverCall::VolumeSnapshotInspect { handle, capture }
        })
        .await
    }
    pub async fn volume_snapshot_restore(
        &self,
        source: Option<RuntimeHandle>,
        request: crate::volumes::snapshot::VolumeRestoreRequest,
    ) -> std::result::Result<crate::volumes::snapshot::VolumeRestoreStatus, ApiError> {
        self.call(match source {
            Some(handle) => DriverCall::VolumeSnapshotRestore { handle, request },
            None => DriverCall::VolumeSnapshotRestoreReconcile { request },
        })
        .await
    }
    async fn rootfs_original_observation(
        &self,
        request: &RootfsCaptureRequest,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        let value = match self.rootfs_read(&request.handle, request.id, false).await {
            Ok(value) => value,
            Err(error) if error.code == ErrorCode::NotFound => {
                return self.rootfs_reconcile(&request.handle, request.id).await;
            }
            Err(error) => return Err(error),
        };
        if value["source_released"] != true {
            self.rootfs_reconcile(&request.handle, request.id).await
        } else {
            Ok(value)
        }
    }
    pub async fn rootfs_validate(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::RootfsValidate {
            handle: handle.clone(),
            capture,
        })
        .await
    }
    pub async fn rootfs_capture(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::RootfsCapture {
            handle: handle.clone(),
            capture,
        })
        .await
    }
    pub async fn rootfs_read(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
        collect: bool,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(if collect {
            DriverCall::RootfsCollect {
                handle: handle.clone(),
                capture,
            }
        } else {
            DriverCall::RootfsInspect {
                handle: handle.clone(),
                capture,
            }
        })
        .await
    }
    pub fn connect(cfg: DriverConfig) -> Result<Self> {
        cfg.validate()?;
        if unsafe { libc::geteuid() } != 0 {
            return Err(invalid("native manager client requires root").into());
        }
        let profile = Arc::new(RwLock::new(super::driver::profile(&cfg)));
        Ok(Self {
            cfg: Arc::new(cfg),
            profile,
        })
    }

    fn manager(&self) -> Result<(ManagerRecord, OwnedFd)> {
        let cfg = &self.cfg;
        let owner: ManagerRecord = read_json(&cfg.data_root.join("manager.json"))?;
        validate_manager_record(cfg, &owner)?;
        if !owner.ready
            || !PathIdentity::verify(
                &cfg.data_root.join("manager.sock"),
                owner.socket_identity.as_ref(),
                true,
            )?
            || !PathIdentity::verify(&owner.cgroup, owner.cgroup_identity.as_ref(), false)?
        {
            return Err(invalid("native manager identity or configuration mismatch").into());
        }
        let fd = track_process(&owner.process)?;
        if pidfd_exited(&fd)? {
            return Err(invalid("native manager is not live").into());
        }
        Ok((owner, fd))
    }

    async fn exchange(
        &self,
        operation: Operation,
        duration: Duration,
        input: Option<&File>,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        let exchange = async {
            let (owner, pidfd) = self.manager()?;
            if pidfd_exited(&pidfd)? {
                return Err(invalid("native manager exited").into());
            }
            let stream = authenticated_socket(
                &self.cfg.data_root.join("manager.sock"),
                PeerIdentity {
                    pid: owner.process.pid,
                    uid: 0,
                    instance: owner.epoch,
                },
            )
            .await?;
            let mut stream = BufReader::new(stream);
            let mut bytes = serde_json::to_vec(&Request {
                installation_id: owner.installation_id,
                epoch: owner.epoch,
                config_sha256: owner.config_sha256.clone(),
                operation,
            })?;
            if bytes.len() >= FRAME_LIMIT {
                return Err(invalid("native manager request exceeds frame limit").into());
            }
            bytes.push(b'\n');
            stream.get_mut().write_all(&bytes).await?;
            if let Some(file) = input {
                let frame = read_frame(&mut stream, FRAME_LIMIT).await?;
                let ready = decode_reply(&frame, &owner, &pidfd)?;
                match ready.result {
                    Err(error) => return Ok(Err(error)),
                    Ok(value) if value == serde_json::json!({"image_input":"ready"}) => (),
                    _ => return Err(invalid("native image input acknowledgement differs").into()),
                }
                if !stream.buffer().is_empty() {
                    return Err(invalid("unexpected buffered bytes before image handoff").into());
                }
                super::descriptor::send(stream.get_ref(), file).await?;
            }
            let frame = read_frame(&mut stream, FRAME_LIMIT).await?;
            let reply = decode_reply(&frame, &owner, &pidfd)?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(reply.result)
        };
        tokio::time::timeout(duration, exchange)
            .await
            .map_err(|error| unconfirmed("deadline", error))?
            .map_err(|error| unconfirmed("exchange", error))?
    }
    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        call: DriverCall,
    ) -> std::result::Result<T, ApiError> {
        let duration = deadline(&call);
        let value = self
            .exchange(
                Operation::Call {
                    call: Box::new(call),
                },
                duration,
                None,
            )
            .await?;
        serde_json::from_value(value).map_err(|error| unconfirmed("reply_projection", error))
    }
    pub async fn profile_snapshot(&self) -> RuntimeProfile {
        self.profile.read().await.clone()
    }
    pub async fn checkpoint_restore(
        &self,
        restore: &ManagedRestoreRequest,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.call(DriverCall::CheckpointRestore {
            restore: Box::new(restore.clone()),
        })
        .await
    }
    pub async fn rootfs_boot(
        &self,
        boot: &RootfsBootRequest,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.call(DriverCall::RootfsBoot {
            boot: Box::new(boot.clone()),
        })
        .await
    }
    pub async fn rootfs_content_pin(
        &self,
        pin: &crate::rootfs::storage::RootfsContentPin,
    ) -> std::result::Result<crate::rootfs::storage::RootfsContentPinStatus, ApiError> {
        self.call(DriverCall::RootfsPin {
            pin: Box::new(pin.clone()),
        })
        .await
    }
    pub async fn rootfs_content_pin_inspect(
        &self,
        pin: &crate::rootfs::storage::RootfsContentPin,
    ) -> std::result::Result<crate::rootfs::storage::RootfsContentPinStatus, ApiError> {
        self.call(DriverCall::RootfsPinInspect {
            pin: Box::new(pin.clone()),
        })
        .await
    }
    pub async fn rootfs_content_pin_close(
        &self,
        pin: &crate::rootfs::storage::RootfsContentPin,
    ) -> std::result::Result<crate::rootfs::storage::RootfsContentPinStatus, ApiError> {
        self.call(DriverCall::RootfsPinClose {
            pin: Box::new(pin.clone()),
        })
        .await
    }
    pub fn prepared_image_policy(&self) -> Option<&PreparedImagePolicy> {
        self.cfg.prepared_images.as_ref()
    }
    pub async fn rootfs_boot_observation(
        &self,
        boot: &RootfsBootRequest,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::RootfsBootObservation {
            boot: Box::new(boot.clone()),
        })
        .await
    }
    pub async fn rootfs_boot_collect(
        &self,
        boot: &RootfsBootRequest,
    ) -> std::result::Result<(), ApiError> {
        self.call(DriverCall::RootfsBootCollect {
            boot: Box::new(boot.clone()),
        })
        .await
    }
    pub async fn checkpoint_restore_collect(
        &self,
        restore: &ManagedRestoreRequest,
    ) -> std::result::Result<(), ApiError> {
        self.call(DriverCall::CheckpointRestoreCollect {
            restore: Box::new(restore.clone()),
        })
        .await
    }
    pub async fn create_prepared(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        image: goldenhoop_images::ReadyImageInfo,
        file: File,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.create_prepared_with_volumes(sandbox, request, image, file, Vec::new())
            .await
    }

    pub(super) async fn volume_snapshot_publication(
        &self,
        request: &VolumeCaptureRequest,
        expected_store: Option<Uuid>,
    ) -> std::result::Result<VolumePublication, ApiError> {
        let request_sha256 = request.fingerprint()?;
        if request.installation != self.cfg.installation_id {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "volume capture installation differs",
            ));
        }
        let value: VolumePublication = self
            .call(DriverCall::VolumeSnapshotPublication {
                request: request.clone(),
                expected_store,
            })
            .await?;
        if value.request_sha256 != request_sha256
            || value.store.is_nil()
            || expected_store.is_some_and(|store| store != value.store)
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "native volume publication request differs",
            ));
        }
        Ok(value)
    }

    pub async fn inspect_volume_capture_ready(
        &self,
        binding: &VolumeCaptureBinding,
    ) -> std::result::Result<VolumeCaptureReady, ApiError> {
        binding.validate()?;
        let value = self
            .volume_snapshot_publication(&binding.request, Some(binding.store))
            .await?;
        VolumeCaptureReady::from_provider(binding, value.reference, value.artifacts, value.runtime)
    }

    pub async fn bind_volume_capture(
        &self,
        request: &VolumeCaptureRequest,
    ) -> std::result::Result<VolumeCaptureBinding, ApiError> {
        request.validate()?;
        let binding: VolumeCaptureBinding = self
            .call(DriverCall::VolumeSnapshotBind {
                request: request.clone(),
            })
            .await?;
        binding.validate()?;
        if binding.request != *request || request.installation != self.cfg.installation_id {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "native volume capture binding differs",
            ));
        }
        Ok(binding)
    }

    pub async fn close_unstarted_volume_capture(
        &self,
        binding: &VolumeCaptureBinding,
    ) -> std::result::Result<Option<VolumeCaptureRefusalReceipt>, ApiError> {
        binding.validate()?;
        let receipt: Option<VolumeCaptureRefusalReceipt> = self
            .call(DriverCall::VolumeSnapshotCloseUnstarted {
                binding: binding.clone(),
            })
            .await?;
        if let Some(receipt) = &receipt {
            receipt.validate_for(binding)?;
        }
        Ok(receipt)
    }

    pub(super) async fn volume_snapshot_drive(
        &self,
        binding: &VolumeCaptureBinding,
        action: VolumeCaptureAction,
    ) -> std::result::Result<VolumeDrive, ApiError> {
        binding.validate()?;
        let progress: VolumeDrive = self
            .call(DriverCall::VolumeSnapshotDrive {
                binding: binding.clone(),
                action,
            })
            .await?;
        if progress.store != binding.store
            || progress.request_sha256 != binding.request.fingerprint()?
            || binding.request.installation != self.cfg.installation_id
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "native volume progress differs from its original dispatch",
            ));
        }
        match &progress.outcome {
            VolumeDriveOutcome::Status(status) if status.capture == binding.request.capture => {}
            VolumeDriveOutcome::Refused(receipt) if action == VolumeCaptureAction::Reconcile => {
                receipt.validate_for(binding)?;
            }
            _ => {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "native volume progress differs from its original operation",
                ));
            }
        }
        Ok(progress)
    }

    pub async fn advance_volume_capture(
        &self,
        binding: &VolumeCaptureBinding,
        action: VolumeCaptureAction,
    ) -> std::result::Result<VolumeCaptureObservation, ApiError> {
        use VolumeCaptureState as State;
        use VolumeSnapshotPhase as Phase;
        let progress = self.volume_snapshot_drive(binding, action).await?;
        let state = match progress.outcome {
            VolumeDriveOutcome::Refused(receipt) => State::Refused(receipt),
            VolumeDriveOutcome::Status(status) => match status.phase {
                Phase::Ready if status.source_released && status.reference.is_some() => {
                    let ready = self.inspect_volume_capture_ready(binding).await?;
                    if status.reference.as_ref() != Some(ready.reference()) {
                        return Err(ApiError::new(
                            ErrorCode::Conflict,
                            "original volume publication changed during inspection",
                        ));
                    }
                    State::Ready(ready)
                }
                Phase::Collected if status.source_released && status.reference.is_none() => {
                    State::Collected
                }
                Phase::Ready | Phase::Collected => {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "native volume progress lacks its release or publication proof",
                    ));
                }
                Phase::Failed | Phase::Collecting => State::Failed {
                    source_released: status.source_released,
                },
                Phase::Reserved | Phase::Capturing | Phase::Publishing | Phase::Captured => {
                    State::Pending
                }
            },
        };
        VolumeCaptureObservation::from_provider(binding, state)
    }

    pub async fn bind_volume_restore(
        &self,
        capture: &VolumeCaptureBinding,
        reference: &VolumeSnapshotReference,
    ) -> std::result::Result<VolumeRestoreSource, ApiError> {
        let value: VolumeRestoreSource = self
            .call(DriverCall::VolumeRestoreBind {
                capture: capture.clone(),
                reference: reference.clone(),
            })
            .await?;
        value.validate()?;
        if value.capture != *capture
            || value.reference != *reference
            || reference.installation != self.cfg.installation_id
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "native volume restore admission differs",
            ));
        }
        Ok(value)
    }

    pub(super) async fn volume_restore_drive(
        &self,
        binding: &VolumeRestoreBinding,
        action: VolumeRestoreAction,
    ) -> std::result::Result<VolumeRestoreDrive, ApiError> {
        let hash = binding.fingerprint()?;
        let drive: VolumeRestoreDrive = self
            .call(DriverCall::VolumeRestoreDrive {
                binding: Box::new(binding.clone()),
                action,
            })
            .await?;
        if drive.binding_sha256 != hash
            || binding.source.reference.installation != self.cfg.installation_id
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "native restore observation differs from dispatch",
            ));
        }
        Ok(drive)
    }

    pub async fn advance_volume_restore(
        &self,
        binding: &VolumeRestoreBinding,
        action: VolumeRestoreAction,
    ) -> std::result::Result<VolumeRestoreObservation, ApiError> {
        use goldenhoop_runtime::volumes::{ManagedVolumeCollected, ManagedVolumeProvisioned};
        let wrong = || {
            ApiError::new(
                ErrorCode::Conflict,
                "native restore observation crosses its original group",
            )
        };
        match self.volume_restore_drive(binding, action).await?.outcome {
            BoundVolumeRestoreOutcome::Pending => Ok(VolumeRestoreObservation::Pending),
            BoundVolumeRestoreOutcome::Refused { receipt }
                if action == VolumeRestoreAction::Reconcile =>
            {
                receipt.validate_for(binding)?;
                Ok(VolumeRestoreObservation::Refused(receipt))
            }
            BoundVolumeRestoreOutcome::Imported { references } => {
                if references.len() != binding.slots.len() {
                    return Err(wrong());
                }
                let proofs = references
                    .iter()
                    .zip(&binding.slots)
                    .enumerate()
                    .map(|(index, (reference, slot))| {
                        reference.validate_for(&slot.volume)?;
                        if !reference.matches_restore(binding, index) {
                            return Err(wrong());
                        }
                        ManagedVolumeProvisioned::from_provider(&slot.volume, reference.value()?)
                    })
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                Ok(VolumeRestoreObservation::Imported(
                    VolumeRestoreImported::from_provider(binding, proofs)?,
                ))
            }
            BoundVolumeRestoreOutcome::Retired { receipts } => {
                if receipts.len() != binding.slots.len() {
                    return Err(wrong());
                }
                let proofs = receipts
                    .into_iter()
                    .zip(&binding.slots)
                    .map(|(receipt, slot)| {
                        if receipt["format"] != 1
                            || receipt["store"] != binding.source.destination.to_string()
                            || receipt["restore"] != binding.restore.to_string()
                            || receipt["volume"] != slot.volume.volume.to_string()
                            || receipt["generation"] != slot.volume.generation.to_string()
                            || receipt["backing_absent"] != true
                            || receipt["all_native_leases_closed"] != true
                        {
                            return Err(wrong());
                        }
                        ManagedVolumeCollected::from_provider(&slot.volume, receipt)
                    })
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                Ok(VolumeRestoreObservation::Retired(
                    VolumeRestoreRetired::from_provider(binding, proofs)?,
                ))
            }
            _ => Err(wrong()),
        }
    }

    pub async fn create_prepared_with_volumes(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        image: goldenhoop_images::ReadyImageInfo,
        file: File,
        attachments: Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachment>,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        let policy = self.cfg.prepared_images.as_ref().ok_or_else(|| {
            ApiError::new(
                ErrorCode::UnsupportedCapability,
                "native prepared images are not configured",
            )
        })?;
        policy.validate_info(&image).map_err(|_| {
            ApiError::new(ErrorCode::InvalidRequest, "prepared image policy differs")
        })?;
        if sandbox.image != request.image || request.image != image.reference.to_string() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "prepared image request differs",
            ));
        }
        let value = self
            .exchange(
                Operation::CreatePrepared {
                    create: Box::new(PreparedCreate {
                        sandbox: sandbox.clone(),
                        request: request.clone(),
                        image,
                        attachments,
                    }),
                },
                Duration::from_secs(150),
                Some(&file),
            )
            .await?;
        serde_json::from_value(value).map_err(|_| unavailable())
    }
    pub async fn reap_expired(&self) -> std::result::Result<Vec<Uuid>, ApiError> {
        self.call(DriverCall::Reap).await
    }
    pub async fn checkpoint_capture(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointCapture {
            handle: handle.clone(),
            capture,
        })
        .await
    }
    pub async fn checkpoint_inspect(
        &self,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointInspect { capture }).await
    }
    pub async fn checkpoint_collect(
        &self,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointCollect { capture }).await
    }
    pub async fn checkpoint_inspect_bound(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointInspectBound {
            handle: handle.clone(),
            capture,
        })
        .await
    }
    pub async fn checkpoint_capture_observed(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointCaptureObserved {
            handle: handle.clone(),
            capture,
        })
        .await
    }
    pub async fn checkpoint_reconcile_bound(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointReconcileBound {
            handle: handle.clone(),
            capture,
        })
        .await
    }
    pub async fn checkpoint_collect_bound(
        &self,
        handle: &RuntimeHandle,
        capture: Uuid,
    ) -> std::result::Result<serde_json::Value, ApiError> {
        self.call(DriverCall::CheckpointCollectBound {
            handle: handle.clone(),
            capture,
        })
        .await
    }
    /// Acknowledges the stop request only. The service parent must still wait
    /// and observe actual service/process/cgroup collection.
    pub async fn request_manager_shutdown(&self) -> std::result::Result<(), ApiError> {
        let value = self
            .exchange(Operation::Shutdown, Duration::from_secs(10), None)
            .await?;
        if value != serde_json::json!({"stop_requested":true,"cleanup":"pending"}) {
            return Err(unavailable());
        }
        Ok(())
    }
}

#[async_trait]
impl ManagedVolumeOps for FirecrackerDriver {
    async fn managed_volume_limits(
        &self,
    ) -> std::result::Result<goldenhoop_runtime::volumes::ManagedVolumeLimits, ApiError> {
        self.call(DriverCall::ManagedVolumeLimits).await
    }
    async fn managed_volume(
        &self,
        request: &goldenhoop_runtime::volumes::ManagedVolumeRequest,
        action: goldenhoop_runtime::volumes::ManagedVolumeAction,
    ) -> std::result::Result<goldenhoop_runtime::volumes::ManagedVolumeObservation, ApiError> {
        use super::driver::managed_volumes::VolumeReply as R;
        use goldenhoop_runtime::volumes::{
            ManagedVolumeAction as A, ManagedVolumeCollected, ManagedVolumeObservation as O,
            ManagedVolumeProvisioned,
        };
        request.validate()?;
        let reply: R = self
            .call(DriverCall::ManagedVolume {
                request: request.clone(),
                action,
            })
            .await?;
        match (action, reply) {
            (A::Reconcile, R::Pending) => Ok(O::Pending),
            (A::Provision | A::Reconcile, R::Ready { reference }) => {
                let native: crate::volumes::NativeVolumeReference =
                    serde_json::from_value(reference.clone())
                        .map_err(|error| unconfirmed("managed_volume_reference", error))?;
                native.validate_for(request)?;
                Ok(O::Ready(ManagedVolumeProvisioned::from_provider(
                    request, reference,
                )?))
            }
            (A::Collect, R::Collected { receipt })
                if receipt["volume"] == request.volume.to_string()
                    && receipt["generation"] == request.generation.to_string()
                    && receipt["backing_absent"] == true
                    && receipt["all_native_leases_closed"] == true =>
            {
                Ok(O::Collected(ManagedVolumeCollected::from_provider(
                    request, receipt,
                )?))
            }
            _ => Err(unavailable()),
        }
    }
    async fn observe_volume_mounts(
        &self,
        handle: &RuntimeHandle,
        attachments: &[goldenhoop_runtime::volumes::ManagedVolumeAttachment],
    ) -> std::result::Result<
        Vec<goldenhoop_runtime::volumes::ManagedVolumeAttachmentObservation>,
        ApiError,
    > {
        use goldenhoop_runtime::volumes::ManagedVolumeAttachmentObservation;
        let receipts: Vec<serde_json::Value> = self
            .call(DriverCall::ObserveVolumeMounts {
                handle: handle.clone(),
                attachments: attachments.to_vec(),
            })
            .await?;
        if receipts.len() != attachments.len() {
            return Err(unavailable());
        }
        attachments
            .iter()
            .zip(receipts)
            .map(|(attachment, receipt)| {
                if receipt["attachment"] != attachment.attachment.to_string()
                    || receipt["sandbox"] != handle.sandbox_id.to_string()
                    || receipt["request_sha256"] != attachment.fingerprint()?
                    || receipt["present"] != true
                {
                    return Err(unavailable());
                }
                ManagedVolumeAttachmentObservation::from_provider(attachment, false, receipt)
            })
            .collect()
    }
    async fn collect_volume_mount(
        &self,
        attachment: &goldenhoop_runtime::volumes::ManagedVolumeAttachment,
    ) -> std::result::Result<
        goldenhoop_runtime::volumes::ManagedVolumeAttachmentObservation,
        ApiError,
    > {
        let receipt: serde_json::Value = self
            .call(DriverCall::CollectVolumeMount {
                attachment: attachment.clone(),
            })
            .await?;
        if receipt["attachment"] != attachment.attachment.to_string()
            || receipt["sandbox"] != attachment.target.to_string()
            || receipt["request_sha256"] != attachment.fingerprint()?
            || receipt["closed"] != true
        {
            return Err(unavailable());
        }
        goldenhoop_runtime::volumes::ManagedVolumeAttachmentObservation::from_provider(
            attachment, true, receipt,
        )
    }
}

#[async_trait]
impl RootfsPinOps for FirecrackerDriver {
    fn validate_rootfs_pin(&self, request: &RootfsPinRequest) -> std::result::Result<(), ApiError> {
        super::rootfs_pins::validate_defaults(&self.cfg, request)
    }
    async fn pin_rootfs(
        &self,
        request: &RootfsPinRequest,
    ) -> std::result::Result<RootfsPinObservation, ApiError> {
        self.validate_rootfs_pin(request)?;
        let pin = super::rootfs_pins::native_pin(&self.cfg, request)?;
        let value = self
            .call(DriverCall::RootfsPin { pin: Box::new(pin) })
            .await?;
        super::rootfs_pins::project(
            &self.cfg,
            request,
            super::rootfs_pins::Action::Verify,
            value,
        )
    }
    async fn inspect_rootfs_pin(
        &self,
        request: &RootfsPinRequest,
    ) -> std::result::Result<RootfsPinObservation, ApiError> {
        let pin = super::rootfs_pins::native_pin(&self.cfg, request)?;
        let value = self
            .call(DriverCall::RootfsPinInspect { pin: Box::new(pin) })
            .await?;
        super::rootfs_pins::project(
            &self.cfg,
            request,
            super::rootfs_pins::Action::Inspect,
            value,
        )
    }
    async fn close_rootfs_pin(
        &self,
        request: &RootfsPinRequest,
    ) -> std::result::Result<RootfsPinObservation, ApiError> {
        let pin = super::rootfs_pins::native_pin(&self.cfg, request)?;
        let value = self
            .call(DriverCall::RootfsPinClose { pin: Box::new(pin) })
            .await?;
        super::rootfs_pins::project(&self.cfg, request, super::rootfs_pins::Action::Close, value)
    }
}

#[async_trait]
impl RootfsCaptureOps for FirecrackerDriver {
    fn validate_rootfs_capture(
        &self,
        request: &RootfsCaptureRequest,
    ) -> std::result::Result<(), ApiError> {
        super::rootfs_snapshots::validate(&self.cfg, request)
    }
    async fn capture_rootfs(
        &self,
        request: &RootfsCaptureRequest,
    ) -> std::result::Result<RootfsCaptureObservation, ApiError> {
        self.validate_rootfs_capture(request)?;
        let value = self.rootfs_capture(&request.handle, request.id).await?;
        super::rootfs_snapshots::project(&self.cfg, request, value)
    }
    async fn inspect_rootfs_capture(
        &self,
        request: &RootfsCaptureRequest,
    ) -> std::result::Result<RootfsCaptureObservation, ApiError> {
        request.validate_identity()?;
        let value = self.rootfs_original_observation(request).await?;
        let mut observation = super::rootfs_snapshots::project(&self.cfg, request, value.clone())?;
        if value["phase"] == "captured"
            && observation.source_released
            && value["producer_settled"] == true
            && !matches!(observation.state, RootfsCaptureState::Failed(_))
        {
            if let Err(error) = self.rootfs_validate(&request.handle, request.id).await {
                let reason = ApiError::new(
                    error.code,
                    "original rootfs inspection is unconfirmed; retain its operation and content",
                );
                observation.state = if matches!(
                    error.code,
                    ErrorCode::Conflict
                        | ErrorCode::InvalidState
                        | ErrorCode::UnsupportedCapability
                        | ErrorCode::Forbidden
                ) {
                    RootfsCaptureState::Failed(reason)
                } else {
                    RootfsCaptureState::Unknown(reason)
                };
                return Ok(observation);
            }
            let value = self.rootfs_read(&request.handle, request.id, false).await?;
            return super::rootfs_snapshots::project(&self.cfg, request, value);
        }
        Ok(observation)
    }
    async fn collect_rootfs_capture(
        &self,
        request: &RootfsCaptureRequest,
    ) -> std::result::Result<RootfsCaptureObservation, ApiError> {
        request.validate_identity()?;
        let value = self.rootfs_original_observation(request).await?;
        let mut observation = super::rootfs_snapshots::project(&self.cfg, request, value.clone())?;
        if !observation.source_released {
            return Ok(observation);
        }
        // Collect only an existing inspector job; deleting uninspected content
        // never grants authority to start a new inspection.
        if value
            .get("inspector")
            .is_some_and(|i| !i.is_null() && i["phase"] != "collected")
            && let Err(error) = self.rootfs_validate(&request.handle, request.id).await
        {
            observation.state = RootfsCaptureState::Unknown(ApiError::new(
                error.code,
                "original rootfs inspector collection remains unconfirmed",
            ));
            return Ok(observation);
        }
        match self.rootfs_read(&request.handle, request.id, true).await {
            Ok(value) => super::rootfs_snapshots::project(&self.cfg, request, value),
            Err(error) => {
                observation.state = RootfsCaptureState::Unknown(ApiError::new(
                    error.code,
                    "original rootfs content or reference collection remains unconfirmed",
                ));
                Ok(observation)
            }
        }
    }
}

#[async_trait]
impl RootfsRestoreOps for FirecrackerDriver {
    fn validate_rootfs_restore(
        &self,
        request: &RootfsRestoreRequest,
    ) -> std::result::Result<(), ApiError> {
        super::rootfs_snapshots::restore_request(&self.cfg, request).map(|_| ())
    }
    async fn restore_rootfs(
        &self,
        request: &RootfsRestoreRequest,
    ) -> std::result::Result<RootfsRestoreObservation, ApiError> {
        let boot = super::rootfs_snapshots::restore_request(&self.cfg, request)?;
        let handle: RuntimeHandle = self
            .call(DriverCall::RootfsBoot {
                boot: Box::new(boot.clone()),
            })
            .await?;
        let value = self
            .call(DriverCall::RootfsBootObservation {
                boot: Box::new(boot),
            })
            .await?;
        super::rootfs_snapshots::project_restore(&self.cfg, request, &handle, value)
    }
    async fn collect_rootfs_restore(
        &self,
        request: &RootfsRestoreRequest,
    ) -> std::result::Result<(), ApiError> {
        let boot = super::rootfs_snapshots::restore_request(&self.cfg, request)?;
        self.call(DriverCall::RootfsBootCollect {
            boot: Box::new(boot),
        })
        .await
    }
}

#[async_trait]
impl MemoryCaptureOps for FirecrackerDriver {
    fn validate_memory_capture(
        &self,
        request: &MemoryCaptureRequest,
    ) -> std::result::Result<(), ApiError> {
        super::snapshots::validate(&self.cfg, request)
    }
    async fn capture_memory(
        &self,
        request: &MemoryCaptureRequest,
    ) -> std::result::Result<MemoryCaptureObservation, ApiError> {
        self.validate_memory_capture(request)?;
        let value = self
            .checkpoint_capture_observed(&request.handle, request.id)
            .await?;
        super::snapshots::project(&self.cfg, request, value)
    }
    async fn inspect_memory_capture(
        &self,
        request: &MemoryCaptureRequest,
    ) -> std::result::Result<MemoryCaptureObservation, ApiError> {
        let value = match self
            .checkpoint_inspect_bound(&request.handle, request.id)
            .await
        {
            Ok(value) => value,
            Err(error) if error.code == ErrorCode::NotFound => {
                self.checkpoint_reconcile_bound(&request.handle, request.id)
                    .await?
            }
            Err(error) => return Err(error),
        };
        super::snapshots::project(&self.cfg, request, value)
    }
    async fn collect_memory_capture(
        &self,
        request: &MemoryCaptureRequest,
    ) -> std::result::Result<MemoryCaptureObservation, ApiError> {
        request.validate_identity()?;
        let value = match self
            .checkpoint_collect_bound(&request.handle, request.id)
            .await
        {
            Ok(value) => value,
            Err(error) if error.code == ErrorCode::NotFound => {
                self.checkpoint_reconcile_bound(&request.handle, request.id)
                    .await?
            }
            Err(error) => return Err(error),
        };
        super::snapshots::project(&self.cfg, request, value)
    }
}

#[async_trait]
impl MemoryRestoreOps for FirecrackerDriver {
    fn validate_memory_restore(
        &self,
        request: &MemoryRestoreRequest,
    ) -> std::result::Result<(), ApiError> {
        super::snapshots::restore_request(&self.cfg, request).map(|_| ())
    }
    async fn restore_memory(
        &self,
        request: &MemoryRestoreRequest,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.checkpoint_restore(&super::snapshots::restore_request(&self.cfg, request)?)
            .await
    }
    async fn collect_memory_restore(
        &self,
        request: &MemoryRestoreRequest,
    ) -> std::result::Result<(), ApiError> {
        self.checkpoint_restore_collect(&super::snapshots::restore_request(&self.cfg, request)?)
            .await
    }
}

#[async_trait]
impl RuntimeDriver for FirecrackerDriver {
    fn operations(&self) -> RuntimeOperations<'_> {
        let rootfs = self
            .cfg
            .rootfs
            .as_ref()
            .is_some_and(|config| config.inspector_image.is_some());
        RuntimeOperations {
            managed_volumes: self.cfg.native_volumes.is_some().then_some(self),
            rootfs_pins: rootfs.then_some(self),
            rootfs_capture: rootfs.then_some(self),
            rootfs_restore: rootfs.then_some(self),
            memory_capture: self.cfg.checkpoints.is_some().then_some(self),
            memory_restore: self.cfg.checkpoints.is_some().then_some(self),
        }
    }

    async fn probe(&self) -> RuntimeProfile {
        let result: std::result::Result<RuntimeProfile, ApiError> =
            self.call(DriverCall::Probe).await;
        let profile = result.unwrap_or_else(|_| {
            let mut value = super::driver::profile(&self.cfg);
            value.availability = Availability::Unavailable;
            value.reason = Some("native manager or actual lifecycle probe is unavailable".into());
            value
        });
        *self.profile.write().await = profile.clone();
        profile
    }
    async fn create(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.call(DriverCall::Create {
            sandbox: sandbox.clone(),
            request: request.clone(),
        })
        .await
    }
    async fn inspect(
        &self,
        handle: &RuntimeHandle,
    ) -> std::result::Result<RuntimeObservation, ApiError> {
        self.call(DriverCall::Inspect {
            handle: handle.clone(),
        })
        .await
    }
    async fn remove(&self, handle: &RuntimeHandle) -> std::result::Result<(), ApiError> {
        self.call(DriverCall::Remove {
            handle: handle.clone(),
        })
        .await
    }
    async fn discover(&self) -> std::result::Result<Vec<RuntimeHandle>, ApiError> {
        self.call(DriverCall::Discover).await
    }
    async fn pause(&self, handle: &RuntimeHandle) -> std::result::Result<(), ApiError> {
        self.call(DriverCall::Pause {
            handle: handle.clone(),
        })
        .await
    }
    async fn resume(&self, handle: &RuntimeHandle) -> std::result::Result<(), ApiError> {
        self.call(DriverCall::Resume {
            handle: handle.clone(),
        })
        .await
    }
}
#[async_trait]
impl AgentTransport for FirecrackerDriver {
    async fn rpc(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> std::result::Result<AgentResponse, ApiError> {
        self.rpc_reply(handle, request).await?.into_result()
    }
    async fn rpc_reply(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> std::result::Result<AgentReply, ApiError> {
        self.call(DriverCall::Rpc {
            handle: handle.clone(),
            request: request.clone(),
        })
        .await
    }
}

async fn dispatch(
    engine: &super::driver::NativeEngine,
    call: DriverCall,
) -> std::result::Result<serde_json::Value, ApiError> {
    let data = match call {
        DriverCall::Probe => serde_json::to_value(engine.probe().await),
        DriverCall::Create { sandbox, request } => {
            serde_json::to_value(engine.create(&sandbox, &request).await?)
        }
        DriverCall::CreateWithVolumes {
            sandbox,
            request,
            attachments,
        } => serde_json::to_value(
            engine
                .create_with_volumes(&sandbox, &request, attachments)
                .await?,
        ),
        DriverCall::ObserveInitialBootClosure {
            sandbox,
            request,
            attachments,
        } => serde_json::to_value(
            engine
                .observe_initial_boot_closure(&sandbox, &request, attachments)
                .await?,
        ),
        DriverCall::FixedBootHandle { sandbox, request } => {
            serde_json::to_value(engine.fixed_boot_handle(&sandbox, &request).await?)
        }
        DriverCall::CollectFixedBoot { sandbox, request } => {
            serde_json::to_value(engine.collect_fixed_boot(&sandbox, &request).await?)
        }
        DriverCall::Inspect { handle } => serde_json::to_value(engine.inspect(&handle).await?),
        DriverCall::Remove { handle } => {
            engine.remove(&handle).await?;
            Ok(serde_json::Value::Null)
        }
        DriverCall::Discover => serde_json::to_value(engine.discover().await?),
        DriverCall::Pause { handle } => {
            engine.pause(&handle).await?;
            Ok(serde_json::Value::Null)
        }
        DriverCall::Resume { handle } => {
            engine.resume(&handle).await?;
            Ok(serde_json::Value::Null)
        }
        DriverCall::Rpc { handle, request } => {
            serde_json::to_value(engine.rpc_reply(&handle, &request).await?)
        }
        DriverCall::Reap => serde_json::to_value(engine.reap_expired().await?),
        DriverCall::VolumeSnapshotCapture { handle, capture } => serde_json::to_value(
            engine
                .volume_snapshot_capture(&handle, capture, true)
                .await?,
        ),
        DriverCall::VolumeSnapshotReconcile { handle, capture } => serde_json::to_value(
            engine
                .volume_snapshot_capture(&handle, capture, false)
                .await?,
        ),
        DriverCall::VolumeSnapshotInspect { handle, capture } => {
            serde_json::to_value(engine.volume_snapshot_read(&handle, capture, false).await?)
        }
        DriverCall::VolumeSnapshotPublication {
            request,
            expected_store,
        } => serde_json::to_value(
            engine
                .volume_snapshot_publication(&request, expected_store)
                .await?,
        ),
        DriverCall::VolumeSnapshotBind { request } => {
            serde_json::to_value(engine.bind_volume_capture(&request)?)
        }
        DriverCall::VolumeSnapshotCloseUnstarted { binding } => {
            serde_json::to_value(engine.close_unstarted_volume_capture(binding).await?)
        }
        DriverCall::VolumeSnapshotDrive { binding, action } => {
            serde_json::to_value(engine.volume_snapshot_drive(&binding, action).await?)
        }
        DriverCall::VolumeSnapshotCollect { handle, capture } => {
            serde_json::to_value(engine.volume_snapshot_read(&handle, capture, true).await?)
        }
        DriverCall::ManagedVolumeLimits => serde_json::to_value(engine.managed_volume_limits()?),
        DriverCall::ManagedVolume { request, action } => {
            serde_json::to_value(engine.managed_volume(&request, action).await?)
        }
        DriverCall::ObserveVolumeMounts {
            handle,
            attachments,
        } => serde_json::to_value(engine.observe_volume_mounts(&handle, &attachments).await?),
        DriverCall::CollectVolumeMount { attachment } => {
            serde_json::to_value(engine.collect_volume_mount(&attachment)?)
        }
        DriverCall::VolumeSnapshotRestore { handle, request } => serde_json::to_value(
            engine
                .volume_snapshot_restore(Some(&handle), request)
                .await?,
        ),
        DriverCall::VolumeSnapshotRestoreReconcile { request } => {
            serde_json::to_value(engine.volume_snapshot_restore(None, request).await?)
        }
        DriverCall::VolumeRestoreBind { capture, reference } => {
            serde_json::to_value(engine.bind_volume_restore(&capture, &reference).await?)
        }
        DriverCall::VolumeRestoreDrive { binding, action } => {
            serde_json::to_value(engine.volume_restore_drive(*binding, action).await?)
        }
        DriverCall::RootfsCapture { handle, capture } => {
            Ok(engine.rootfs_capture(&handle, capture).await?)
        }
        DriverCall::RootfsInspect { handle, capture } => {
            Ok(engine.rootfs_read(&handle, capture, false).await?)
        }
        DriverCall::RootfsReconcile { handle, capture } => {
            Ok(engine.rootfs_reconcile(&handle, capture).await?)
        }
        DriverCall::RootfsValidate { handle, capture } => {
            Ok(engine.rootfs_validate(&handle, capture).await?)
        }
        DriverCall::RootfsCollect { handle, capture } => {
            Ok(engine.rootfs_read(&handle, capture, true).await?)
        }
        DriverCall::RootfsBoot { boot } => serde_json::to_value(engine.rootfs_boot(&boot).await?),
        DriverCall::RootfsBootObservation { boot } => {
            Ok(engine.rootfs_boot_observation(&boot).await?)
        }
        DriverCall::RootfsBootCollect { boot } => {
            engine.rootfs_boot_collect(&boot).await?;
            Ok(serde_json::Value::Null)
        }
        DriverCall::RootfsPin { pin } => {
            serde_json::to_value(engine.rootfs_content_pin(&pin).await?)
        }
        DriverCall::RootfsPinInspect { pin } => {
            serde_json::to_value(engine.rootfs_content_pin_inspect(&pin)?)
        }
        DriverCall::RootfsPinClose { pin } => {
            serde_json::to_value(engine.rootfs_content_pin_close(&pin)?)
        }
        DriverCall::CheckpointCapture { handle, capture } => {
            Ok(engine.checkpoint_capture(&handle, capture).await?)
        }
        DriverCall::CheckpointCaptureObserved { handle, capture } => {
            Ok(engine.checkpoint_capture_observed(&handle, capture).await?)
        }
        DriverCall::CheckpointReconcileBound { handle, capture } => {
            Ok(engine.checkpoint_reconcile_bound(&handle, capture).await?)
        }
        DriverCall::CheckpointInspect { capture } => {
            Ok(engine.checkpoint_read(capture, false).await?)
        }
        DriverCall::CheckpointInspectBound { handle, capture } => Ok(engine
            .checkpoint_read_bound(&handle, capture, false)
            .await?),
        DriverCall::CheckpointCollect { capture } => {
            Ok(engine.checkpoint_read(capture, true).await?)
        }
        DriverCall::CheckpointCollectBound { handle, capture } => {
            Ok(engine.checkpoint_read_bound(&handle, capture, true).await?)
        }
        DriverCall::CheckpointRestore { restore } => {
            serde_json::to_value(engine.checkpoint_restore(&restore).await?)
        }
        DriverCall::CheckpointRestoreCollect { restore } => {
            engine.checkpoint_restore_collect(&restore).await?;
            Ok(serde_json::Value::Null)
        }
    };
    data.map_err(|_| ApiError::new(ErrorCode::Internal, "cannot encode native manager result"))
}

async fn serve(
    stream: UnixStream,
    owner: ManagerRecord,
    engine: super::driver::NativeEngine,
    shutdown: Arc<Notify>,
    rpc_permits: Arc<Semaphore>,
) -> Result<()> {
    if stream.peer_cred()?.uid() != 0 {
        return Err(invalid("native manager peer is not root").into());
    }
    let mut stream = BufReader::new(stream);
    let frame = tokio::time::timeout(
        Duration::from_secs(10),
        read_frame(&mut stream, FRAME_LIMIT),
    )
    .await??;
    let request: Request = serde_json::from_slice(&frame)?;
    drop(frame);
    if request.installation_id != owner.installation_id
        || request.epoch != owner.epoch
        || request.config_sha256 != owner.config_sha256
    {
        return Err(invalid("native manager request ownership mismatch").into());
    }
    let stop = matches!(request.operation, Operation::Shutdown);
    let _rpc_permit = if matches!(&request.operation,Operation::Call{call} if matches!(call.as_ref(),DriverCall::Rpc{..}))
    {
        Some(
            rpc_permits
                .acquire_owned()
                .await
                .map_err(|_| invalid("native RPC admission stopped"))?,
        )
    } else {
        None
    };
    let result = match request.operation {
        Operation::Shutdown => Ok(serde_json::json!({"stop_requested":true,"cleanup":"pending"})),
        Operation::Call { call } => dispatch(&engine, *call).await,
        Operation::CreatePrepared { create } => {
            let check =
                engine.validate_prepared_info(&create.sandbox, &create.request, &create.image);
            if let Err(error) = check {
                Err(error
                    .downcast_ref::<ApiError>()
                    .cloned()
                    .unwrap_or_else(unavailable))
            } else {
                if !stream.buffer().is_empty() {
                    return Err(
                        invalid("unexpected buffered bytes before private image input").into(),
                    );
                }
                let mut ready = serde_json::to_vec(&Reply {
                    installation_id: owner.installation_id,
                    epoch: owner.epoch,
                    config_sha256: owner.config_sha256.clone(),
                    result: Ok(serde_json::json!({"image_input":"ready"})),
                })?;
                ready.push(b'\n');
                tokio::time::timeout(Duration::from_secs(10), stream.get_mut().write_all(&ready))
                    .await??;
                let file = tokio::time::timeout(
                    Duration::from_secs(10),
                    super::descriptor::receive(stream.get_ref()),
                )
                .await??;
                engine
                    .create_prepared(
                        &create.sandbox,
                        &create.request,
                        create.image,
                        file,
                        create.attachments,
                    )
                    .await
                    .and_then(|handle| {
                        serde_json::to_value(handle).map_err(|_| {
                            ApiError::new(ErrorCode::Internal, "cannot encode native result")
                        })
                    })
            }
        }
    };
    let mut bytes = serde_json::to_vec(&Reply {
        installation_id: owner.installation_id,
        epoch: owner.epoch,
        config_sha256: owner.config_sha256,
        result,
    })?;
    if bytes.len() >= FRAME_LIMIT {
        return Err(invalid("native manager reply exceeds frame limit").into());
    }
    bytes.push(b'\n');
    let sent =
        tokio::time::timeout(Duration::from_secs(10), stream.get_mut().write_all(&bytes)).await;
    if stop {
        shutdown.notify_one();
    }
    sent??;
    stream.get_mut().shutdown().await?;
    Ok(())
}

fn check_manager_group(record: &ManagerRecord) -> Result<bool> {
    if PathIdentity::verify(&record.cgroup, record.cgroup_identity.as_ref(), false)? {
        if record.process.boot_id != boot_id()? || !supervisor::cgroup_empty(&record.cgroup)? {
            return Err(invalid("native manager cgroup collection unconfirmed").into());
        }
        return Ok(true);
    }
    Ok(false)
}
fn remove_manager_group(record: &ManagerRecord) -> Result<()> {
    if check_manager_group(record)? {
        std::fs::remove_dir(&record.cgroup)?;
    }
    if !super::recovery::absent(&record.cgroup)? {
        return Err(invalid("native manager cgroup remains").into());
    }
    Ok(())
}
fn remove_socket(path: &Path, recorded: Option<&PathIdentity>) -> Result<()> {
    if PathIdentity::verify(path, recorded, true)? {
        std::fs::remove_file(path)?;
    }
    if !super::recovery::absent(path)? {
        return Err(invalid("native manager socket remains").into());
    }
    File::open(
        path.parent()
            .ok_or_else(|| invalid("native manager socket has no parent"))?,
    )?
    .sync_all()?;
    Ok(())
}

/// Foreground installation service. Its service supervisor owns this process;
/// it retains and reaps all per-VM supervisors across worker/client failures.
pub async fn run_manager(config: PathBuf) -> Result<()> {
    run_manager_inner(DriverConfig::read(&config)?, None).await
}

/// The synchronous installation entry must prove its reissued namespace
/// before creating the Tokio runtime. Consume its original native lock.
pub async fn run_installed_manager(
    cfg: DriverConfig,
    namespace: installation::InstalledMountNamespace,
) -> Result<()> {
    run_manager_inner(cfg, Some(namespace)).await
}

async fn run_manager_inner(
    cfg: DriverConfig,
    namespace: Option<installation::InstalledMountNamespace>,
) -> Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(invalid("native manager requires root").into());
    }
    let process = process_identity(std::process::id())?;
    if process.executable_sha256 != cfg.supervisor.sha256 {
        return Err(invalid("native manager executable mismatch").into());
    }
    let (lease, installed) = if let Some(namespace) = namespace {
        let (lease, scope) = namespace.into_native_scope(&cfg)?;
        (lease, Some(scope))
    } else {
        let lock = metadata::claim_installation(&cfg.data_root, cfg.installation_id)?;
        installation::require_manual_scope(&cfg.data_root, cfg.installation_id)?;
        (lock, None)
    };
    let mut metadata_recovery = metadata::recover_entries(
        &cfg.data_root,
        &["config.json", "manager.json"],
        false,
        |name, bytes| {
            if name == "config.json" {
                let stored: DriverConfig = serde_json::from_slice(bytes)?;
                if config_sha(&stored)? != config_sha(&cfg)? {
                    return Err(invalid("pending native configuration differs").into());
                }
                stored.validate()
            } else {
                let stored: ManagerRecord = serde_json::from_slice(bytes)?;
                validate_manager_record(&cfg, &stored)
            }
        },
    )?;
    let marker = cfg.data_root.join("manager.json");
    let socket = cfg.data_root.join("manager.sock");
    let old = if !super::recovery::absent(&marker)? {
        let old: ManagerRecord = read_json(&marker)?;
        validate_manager_record(&cfg, &old)?;
        let persisted: DriverConfig = read_json(&cfg.data_root.join("config.json"))?;
        if config_sha(&persisted)? != old.config_sha256 {
            return Err(invalid("native persisted configuration differs before recovery").into());
        }
        if !super::reaper::process_absent(&old.process)? {
            return Err(invalid("previous native manager process absence is unconfirmed").into());
        }
        check_manager_group(&old)?;
        PathIdentity::verify(&socket, old.socket_identity.as_ref(), true)?;
        Some(old)
    } else {
        if !super::recovery::absent(&socket)? {
            return Err(invalid("unowned native manager socket exists").into());
        }
        None
    };
    let engine = super::driver::NativeEngine::connect(cfg.clone(), lease)?;
    let records = engine.metadata_recovery();
    metadata_recovery.completed.extend(
        records
            .completed
            .into_iter()
            .map(|name| format!("records/{name}")),
    );
    metadata_recovery.unconfirmed.extend(
        records
            .unconfirmed
            .into_iter()
            .map(|name| format!("records/{name}")),
    );
    if engine.recovered_count() > 0
        && old
            .as_ref()
            .is_none_or(|owner| owner.process.boot_id != process.boot_id)
    {
        return Err(invalid("native generations have no same-boot manager recovery fence").into());
    }
    let recovery = if let Some(previous) = &old {
        Some(ManagerRecovery {
            previous_epoch: previous.epoch,
            previous_process: previous.process.clone(),
            observed_at: Utc::now(),
            generations: engine.observe_recovery().await?,
        })
    } else {
        None
    };
    if let Some(previous) = &old {
        remove_manager_group(previous)?;
        remove_socket(&socket, previous.socket_identity.as_ref())?;
        let current: ManagerRecord = read_json(&marker)?;
        if serde_json::to_value(current)? != serde_json::to_value(previous)? {
            return Err(
                invalid("native manager marker changed before recovery publication").into(),
            );
        }
    }
    atomic_json(&cfg.data_root.join("config.json"), &cfg)?;
    let epoch = Uuid::new_v4();
    let mut owner = ManagerRecord {
        format: 1,
        installation_id: cfg.installation_id,
        epoch,
        config_sha256: config_sha(&cfg)?,
        process,
        cgroup: manager_group(&cfg, epoch),
        original_cgroup: supervisor::original_cgroup()?,
        ready: false,
        socket_identity: None,
        cgroup_identity: None,
        recovery,
        metadata_recovery,
    };
    // Retain the old epoch until its replacement is durable. A crash cannot
    // erase the only manager fence while live generation journals remain.
    if old.is_some() {
        atomic_json(&marker, &owner)?;
    } else {
        metadata::initial_json(&marker, &owner)?;
    }
    let mut owns_group = false;
    let mut owns_socket = false;
    let result=async {
        std::fs::create_dir(&owner.cgroup)?;owns_group=true;
        owner.cgroup_identity=Some(PathIdentity::capture(&owner.cgroup,false)?);
        atomic_json(&marker,&owner)?;
        for (name,value) in [("cpu.max","100000 100000".to_owned()),("memory.max",memory_budget(&cfg).to_string()),("memory.swap.max","0".into()),("pids.max","32".into())]{
            std::fs::write(owner.cgroup.join(name),&value)?;
            if std::fs::read_to_string(owner.cgroup.join(name))?.trim()!=value{return Err(invalid("native manager resource readback mismatch").into());}
        }
        std::fs::write(owner.cgroup.join("cgroup.procs"),b"0")?;
        if unsafe{libc::prctl(libc::PR_SET_NO_NEW_PRIVS,1,0,0,0)}!=0 || unsafe{libc::prctl(libc::PR_SET_CHILD_SUBREAPER,1,0,0,0)}!=0{return Err(io::Error::last_os_error().into());}
        let listener=UnixListener::bind(&socket)?;owns_socket=true;
        std::fs::set_permissions(&socket,std::fs::Permissions::from_mode(0o600))?;
        owner.socket_identity=Some(PathIdentity::capture(&socket,true)?);
        owner.ready=true;atomic_json(&marker,&owner)?;
        let shutdown=Arc::new(Notify::new());
        let permits=Arc::new(Semaphore::new(8));
        let rpc_permits=Arc::new(Semaphore::new(2));
        let reap_permits=Arc::new(Semaphore::new(1));
        let mut tasks=JoinSet::new();
        let mut term=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let mut interrupt=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
        let mut tick=tokio::time::interval(Duration::from_secs(1));
        loop{
            tokio::select!{
                _=shutdown.notified()=>break,
                _=term.recv()=>break,
                _=interrupt.recv()=>break,
                _=tick.tick()=>{let _=engine.reap_children();engine.reap_capture_tasks();if let Ok(permit)=reap_permits.clone().try_acquire_owned(){let actor=engine.clone();tasks.spawn(async move{let _permit=permit;let _=actor.reap_expired().await;});}},
                Some(_)=tasks.join_next()=>(),
                incoming=listener.accept()=>{
                    let (stream,_)=match incoming{Ok(value)=>value,Err(_)=>{tokio::time::sleep(Duration::from_millis(100)).await;continue;}};
                    if let Ok(permit)=permits.clone().try_acquire_owned(){
                        let actor=engine.clone();let owner=owner.clone();let stop=shutdown.clone();let rpc=rpc_permits.clone();
                        tasks.spawn(async move{let _permit=permit;let _=serve(stream,owner,actor,stop,rpc).await;});
                    }
                }
            }
        }
        drop(listener);
        owner.ready=false;let _=atomic_json(&marker,&owner);
        // Installed cleanup needs all accepted operations to settle. Aborting
        // an RPC future can leave its blocking producer alive behind the drain.
        if installed.is_none() { tasks.abort_all(); }
        while let Some(task) = tasks.join_next().await {
            if installed.is_some() { task?; }
        }
        engine.drain_capture_tasks().await?;
        // Keep the reaping parent alive until every owned generation is
        // actually collected. An acknowledgement never substitutes for this.
        loop{
            let handles=match engine.discover().await{Ok(value)=>value,Err(_)=>{tokio::time::sleep(Duration::from_millis(100)).await;continue;}};
            if handles.is_empty() && engine.children_collected().unwrap_or(false){break;}
            for handle in handles{let _=engine.remove(&handle).await;}
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok::<_,Box<dyn std::error::Error+Send+Sync>>(())
    }.await;
    if owns_socket {
        remove_socket(&socket, owner.socket_identity.as_ref())?;
    }
    if owns_group {
        if std::fs::write(owner.original_cgroup.join("cgroup.procs"), b"0").is_err() {
            std::fs::write("/sys/fs/cgroup/cgroup.procs", b"0")?;
        }
        remove_manager_group(&owner)?;
    }
    let actual: ManagerRecord = read_json(&marker)?;
    if serde_json::to_value(actual)? != serde_json::to_value(&owner)? {
        return Err(invalid("native manager marker changed during collection").into());
    }
    std::fs::remove_file(&marker)?;
    File::open(&cfg.data_root)?.sync_all()?;
    if marker.try_exists()? || socket.try_exists()? {
        return Err(invalid("native manager metadata collection incomplete").into());
    }
    result?;
    if let Some(scope) = installed {
        if !owner.metadata_recovery.unconfirmed.is_empty() {
            return Err(
                invalid("native metadata writers remain unconfirmed at installed drain").into(),
            );
        }
        scope.record_drain(&cfg, engine.prove_namespace_drained()?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    #[test]
    fn recovery_record_requires_exact_configuration_epoch_executable_and_scope() {
        // Shape validation is not process/socket authentication or KVM proof.
        let artifact = Artifact {
            path: "/operator/artifact".into(),
            sha256: "a".repeat(64),
            size: 1,
        };
        let cfg = DriverConfig {
            desktop_rootfs_sha256: None,
            native_volumes: None,
            volume_snapshots: None,
            installation_id: Uuid::new_v4(),
            data_root: "/var/lib/gm".into(),
            artifacts: BootInput {
                firecracker: artifact.clone(),
                jailer: artifact.clone(),
                kernel: artifact.clone(),
                rootfs: artifact.clone(),
            },
            supervisor: artifact,
            image: format!("sha256:{}", "a".repeat(64)),
            checkpoints: None,
            prepared_images: None,
            rootfs: None,
            max_resources: ResourceLimits {
                cpu_millis: 1000,
                memory_bytes: 256 * MIB,
                pids: 32,
            },
            capacity: HostCapacity::default(),
            max_ttl_seconds: 300,
        };
        cfg.validate().unwrap();
        let epoch = Uuid::new_v4();
        let mut record = ManagerRecord {
            format: 1,
            installation_id: cfg.installation_id,
            epoch,
            config_sha256: config_sha(&cfg).unwrap(),
            process: ProcessIdentity {
                pid: 42,
                start_ticks: 1,
                boot_id: boot_id().unwrap(),
                executable_sha256: cfg.supervisor.sha256.clone(),
                uid: 0,
            },
            cgroup: manager_group(&cfg, epoch),
            original_cgroup: "/sys/fs/cgroup".into(),
            ready: false,
            socket_identity: None,
            cgroup_identity: None,
            recovery: None,
            metadata_recovery: Default::default(),
        };
        validate_manager_record(&cfg, &record).unwrap();
        let mut changed = cfg.clone();
        changed.capacity.cpu_millis += 1;
        assert!(validate_manager_record(&changed, &record).is_err());
        changed = cfg.clone();
        changed.installation_id = Uuid::new_v4();
        assert!(validate_manager_record(&changed, &record).is_err());
        record.process.executable_sha256 = "b".repeat(64);
        assert!(validate_manager_record(&cfg, &record).is_err());
        record.process.executable_sha256 = cfg.supervisor.sha256.clone();
        record.epoch = Uuid::nil();
        assert!(validate_manager_record(&cfg, &record).is_err());
        record.epoch = epoch;
        record.cgroup = "/sys/fs/cgroup/foreign".into();
        assert!(validate_manager_record(&cfg, &record).is_err());
        record.cgroup = manager_group(&cfg, epoch);
        record.process.boot_id = Uuid::nil().to_string();
        assert!(validate_manager_record(&cfg, &record).is_err());
    }

    #[test]
    fn actual_socket_receipt_preserves_replacement_symlink_and_unrecorded_endpoint() {
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        use std::os::unix::{fs::symlink, net::UnixListener as Listener};
        let directory = tempfile::Builder::new()
            .prefix("ghm-receipt-")
            .tempdir_in("/var/lib")
            .unwrap();
        let socket = directory.path().join("manager.sock");
        let old = Listener::bind(&socket).unwrap();
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).unwrap();
        let receipt = PathIdentity::capture(&socket, true).unwrap();
        assert!(remove_socket(&socket, None).is_err());
        let saved = directory.path().join("saved.sock");
        std::fs::rename(&socket, &saved).unwrap();
        let replacement = Listener::bind(&socket).unwrap();
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).unwrap();
        let replacement_receipt = PathIdentity::capture(&socket, true).unwrap();
        assert!(remove_socket(&socket, Some(&receipt)).is_err());
        assert!(PathIdentity::verify(&socket, Some(&replacement_receipt), true).unwrap());
        let link = directory.path().join("link.sock");
        symlink(&saved, &link).unwrap();
        assert!(remove_socket(&link, Some(&receipt)).is_err());
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        drop(replacement);
        remove_socket(&socket, Some(&replacement_receipt)).unwrap();
        remove_socket(&socket, Some(&replacement_receipt)).unwrap();
        drop(old);
        remove_socket(&saved, Some(&receipt)).unwrap();
        let first = directory.path().join("group");
        std::fs::create_dir(&first).unwrap();
        let group_receipt = PathIdentity::capture(&first, false).unwrap();
        std::fs::rename(&first, directory.path().join("saved-group")).unwrap();
        std::fs::create_dir(&first).unwrap();
        assert!(PathIdentity::verify(&first, Some(&group_receipt), false).is_err());
        let path = directory.path().to_owned();
        directory.close().unwrap();
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn manager_envelopes_cross_real_sockets_with_the_shared_frame_ceiling() {
        // Framing integration only. This fixture does not establish a usable
        // runtime, manager service or hardware capability.
        let installation_id = Uuid::new_v4();
        let epoch = Uuid::new_v4();
        let config_sha256 = "a".repeat(64);
        let encoded = base64::engine::general_purpose::STANDARD.encode(vec![0u8; 16 * 1024 * 1024]);
        for operation in [
            Operation::Shutdown,
            Operation::Call {
                call: Box::new(DriverCall::Rpc {
                    handle: RuntimeHandle {
                        sandbox_id: Uuid::new_v4(),
                        profile: PROFILE.into(),
                        backend_ref: format!("fc1:{installation_id}:{}", Uuid::new_v4()),
                    },
                    request: AgentRequest::WriteFile {
                        path: "frame-boundary".into(),
                        data_base64: encoded.clone(),
                    },
                }),
            },
        ] {
            let (client, server) = UnixStream::pair().unwrap();
            let digest = config_sha256.clone();
            let responder = tokio::spawn(async move {
                let mut server = BufReader::new(server);
                let frame = read_frame(&mut server, FRAME_LIMIT).await.unwrap();
                let request: Request = serde_json::from_slice(&frame).unwrap();
                assert_eq!(request.installation_id, installation_id);
                assert_eq!(request.epoch, epoch);
                assert_eq!(request.config_sha256, digest);
                match request.operation {
                    Operation::Shutdown => (),
                    Operation::CreatePrepared { .. } => {
                        panic!("unexpected private image method in ordinary frame contract")
                    }
                    Operation::Call { call } => match *call {
                        DriverCall::Rpc {
                            request: AgentRequest::WriteFile { path, data_base64 },
                            ..
                        } => {
                            assert_eq!(path, "frame-boundary");
                            assert_eq!(
                                base64::engine::general_purpose::STANDARD
                                    .decode(data_base64)
                                    .unwrap()
                                    .len(),
                                16 * 1024 * 1024
                            );
                        }
                        _ => panic!("unexpected manager request"),
                    },
                }
                let mut reply = serde_json::to_vec(&Reply {
                    installation_id,
                    epoch,
                    config_sha256: digest,
                    result: Ok(serde_json::Value::Null),
                })
                .unwrap();
                reply.push(b'\n');
                server.get_mut().write_all(&reply).await.unwrap();
                server.get_mut().shutdown().await.unwrap();
            });
            let mut client = BufReader::new(client);
            let mut bytes = serde_json::to_vec(&Request {
                installation_id,
                epoch,
                config_sha256: config_sha256.clone(),
                operation,
            })
            .unwrap();
            assert!(bytes.len() < FRAME_LIMIT);
            bytes.push(b'\n');
            client.get_mut().write_all(&bytes).await.unwrap();
            let frame = read_frame(&mut client, FRAME_LIMIT).await.unwrap();
            let reply: Reply = serde_json::from_slice(&frame).unwrap();
            assert_eq!(reply.installation_id, installation_id);
            assert_eq!(reply.epoch, epoch);
            assert_eq!(reply.config_sha256, config_sha256);
            assert_eq!(reply.result.unwrap(), serde_json::Value::Null);
            responder.await.unwrap();
        }
        assert!(
            !unavailable().retryable,
            "an uncertain native transport must not request replay"
        );
    }
}
