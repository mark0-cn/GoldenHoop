//! Native inode ownership and formatter orchestration. Only this local store
//! can mint a fresh provider ACK; saved records are never such an observation.
use super::*;
use crate::lifecycle::{self, ProcessIdentity, Result, invalid, metadata};
use goldenhoop_image_builder::{
    BuilderRuntime,
    volume::{FormattedVolume, VolumeFormatInventory},
};
use goldenhoop_images::volume::{
    FormatIntent, FormatPhase, FormatState, VerifiedVolumeDisk, VolumeFormatter,
};
use goldenhoop_runtime::volumes::{ManagedVolumeCollected, ManagedVolumeProvisioned};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};
mod aliases;
mod boot;
mod files;
mod leases;
mod prepared;
mod restore;
mod snapshot_store;
mod upgrade;
pub(crate) use aliases::{NativeNamedVolumeBoot, VolumeBootBinding, volume_probe_mount_identity};
pub use boot::{NativePreparedVolumeBoot, NativeVolumeBootPreparationObservation};
pub use prepared::{NativeMountPreparationObservation, NativePreparedAttachment};
pub(crate) use restore::BoundVolumeRestoreOutcome;
pub use snapshot_store::{
    VolumeSnapshotCapture, VolumeSnapshotPhase, VolumeSnapshotReadLease, VolumeSnapshotStatus,
    VolumeSnapshotStore, VolumeSnapshotStorePolicy, VolumeSnapshotVmControl,
};
#[cfg(test)]
mod tests;
use files::{Root, Scope, lease_mutex, lease_record, volume_disk, volume_mutex, volume_record};

const MAX_VOLUMES: usize = 65536;
const MAX_LEASES: usize = 65536;
const VMM_GROUP: u32 = 10000;
fn admit_history(request: &ManagedVolumeRequest, requests: &[ManagedVolumeRequest]) -> Result<()> {
    let same = requests.iter().find(|r| r.volume == request.volume);
    if same.is_some_and(|old| old != request) {
        return Err(invalid("native volume identity was already bound to another request").into());
    }
    if requests.iter().any(|r| {
        r.volume != request.volume
            && (r.generation == request.generation || r.creation == request.creation)
    }) {
        return Err(invalid("native volume identity was already spent").into());
    }
    if same.is_none() && requests.len() >= MAX_VOLUMES {
        return Err(invalid("native volume history is full; no new identity admitted").into());
    }
    Ok(())
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeVolumePolicy {
    pub profile: String,
    pub max_volumes: u32,
    pub max_bytes: u64,
    pub builder_image: String,
    pub inventory: VolumeFormatInventory,
    pub runtime: BuilderRuntime,
    #[serde(default)]
    pub allow_runc_development: bool,
}
impl NativeVolumePolicy {
    fn validate(&self) -> Result<()> {
        goldenhoop_runtime::volumes::ManagedVolumeSpec {
            profile: self.profile.clone(),
            capacity_bytes: 4 * 1024 * 1024,
        }
        .validate()?;
        self.inventory.validate()?;
        if !(1..=128).contains(&self.max_volumes)
            || self.max_bytes < 4 * 1024 * 1024
            || self.max_bytes > 1024 * 1024 * 1024 * 1024
            || !self.max_bytes.is_multiple_of(4096)
            || !self.builder_image.strip_prefix("sha256:").is_some_and(sha)
            || self.runtime == BuilderRuntime::RuncDevelopment && !self.allow_runc_development
        {
            return Err(
                invalid("native volume policy or explicit runtime authorization differs").into(),
            );
        }
        Ok(())
    }
    fn intent(&self, request: &ManagedVolumeRequest) -> Result<FormatIntent> {
        let intent = FormatIntent {
            volume: request.clone(),
            image: self.builder_image.clone(),
            runtime: self.runtime,
            inventory: self.inventory.clone(),
        };
        intent.request()?;
        Ok(intent)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Actor {
    process: ProcessIdentity,
    namespace_device: u64,
    namespace_inode: u64,
}
impl Actor {
    fn current() -> Result<Self> {
        let ns = std::fs::metadata("/proc/self/ns/pid")?;
        Ok(Self {
            process: lifecycle::process_identity(std::process::id())?,
            namespace_device: ns.dev(),
            namespace_inode: ns.ino(),
        })
    }
    fn validate(&self) -> Result<()> {
        if self.process.uid != 0
            || self.process.pid <= 1
            || self.process.pid > i32::MAX as u32
            || self.process.start_ticks == 0
            || Uuid::parse_str(&self.process.boot_id)?.is_nil()
            || !sha(&self.process.executable_sha256)
            || self.namespace_inode == 0
        {
            return Err(invalid("native volume original producer identity differs").into());
        }
        Ok(())
    }
    fn stopped_or_current(&self) -> Result<bool> {
        self.validate()?;
        let current = Self::current()?;
        if *self == current {
            return Ok(true);
        }
        if self.process.boot_id != current.process.boot_id
            || self.namespace_device != current.namespace_device
            || self.namespace_inode != current.namespace_inode
        {
            return Err(invalid(
                "native volume original producer context changed; absence unconfirmed",
            )
            .into());
        }
        if !lifecycle::reaper::process_absent(&self.process)? {
            return Err(invalid("native volume original producer is still present").into());
        }
        Ok(false)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct VolumeHeader {
    format: u16,
    store: Uuid,
    request: ManagedVolumeRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restore: Option<Uuid>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LeaseHeader {
    format: u16,
    store: Uuid,
    request: ManagedVolumeAttachment,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskReceipt {
    format: u16,
    store: Uuid,
    volume: Uuid,
    disk: Uuid,
    request_sha256: String,
    identity: BackingIdentity,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum VolumeIntent {
    Format(Box<FormatIntent>),
    Restore(Box<RestoreVolumeIntent>),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreVolumeIntent {
    volume: ManagedVolumeRequest,
    origin: VolumeRestoreLineage,
}

impl VolumeIntent {
    fn request(&self) -> &ManagedVolumeRequest {
        match self {
            Self::Format(intent) => &intent.volume,
            Self::Restore(intent) => &intent.volume,
        }
    }

    fn format(&self) -> Result<&FormatIntent> {
        match self {
            Self::Format(intent) => Ok(intent),
            Self::Restore(_) => Err(invalid("restored volumes cannot invoke the formatter").into()),
        }
    }

    fn origin(&self) -> Option<&VolumeRestoreLineage> {
        match self {
            Self::Restore(intent) => Some(&intent.origin),
            Self::Format(_) => None,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    format: u16,
    store: Uuid,
    intent: VolumeIntent,
    producer: Actor,
    producer_settled: bool,
    mutex: BackingIdentity,
    disk_id: Uuid,
    disk: Option<DiskReceipt>,
    formatter: Option<FormatState>,
    manifest: Option<FormattedVolume>,
    reference: Option<NativeVolumeReference>,
    phase: NativeVolumePhase,
    closed: bool,
    reserved: bool,
    error: Option<String>,
}
impl Record {
    fn request(&self) -> &ManagedVolumeRequest {
        self.intent.request()
    }

    fn validate(&self, root: &Root) -> Result<()> {
        let request = self.request();
        request.validate()?;
        let origin = self.intent.origin();
        self.producer.validate()?;
        if self.format != if origin.is_some() { 2 } else { 1 }
            || self.store != root.store()
            || request.installation != root.installation()
            || self.disk_id.is_nil()
            || self.reserved == (self.phase == NativeVolumePhase::Collected)
            || self.phase == NativeVolumePhase::Collected
                && (!self.closed || !self.producer_settled)
            || self.phase == NativeVolumePhase::Ready
                && (self.closed
                    || !self.producer_settled
                    || self.reference.is_none()
                    || origin.is_none() && self.manifest.is_none())
            || origin.is_none() && self.reference.is_some() != self.manifest.is_some()
            || origin.is_some()
                && (root.version() != 2
                    || self.manifest.is_some()
                    || self.formatter.is_some()
                    || self.phase == NativeVolumePhase::Formatting
                    || self.phase == NativeVolumePhase::Publishing && self.reference.is_none())
            || self
                .error
                .as_ref()
                .is_some_and(|v| v.is_empty() || v.len() > 2048)
            || serde_json::to_vec(self)?.len() > 65536
        {
            return Err(invalid("native volume original record differs").into());
        }
        if let Some(origin) = origin {
            origin.validate_target(request)?;
        } else {
            self.intent.format()?.request()?;
        }
        if let Some(disk) = &self.disk
            && (disk.format != 1
                || disk.store != self.store
                || disk.volume != request.volume
                || disk.disk != self.disk_id
                || disk.request_sha256 != request.fingerprint()?)
        {
            return Err(invalid("native volume original backing receipt differs").into());
        }
        if let Some(child) = &self.formatter {
            let intent = self.intent.format()?;
            if child.intent.fingerprint()? != intent.fingerprint()? || self.disk.is_none() {
                return Err(invalid("native volume formatter intent differs").into());
            }
            child.validate(intent, &child.engine_id, child.host_boot_id)?;
            if self.producer_settled && child.phase != FormatPhase::Collected {
                return Err(invalid("native formatter collection remains unconfirmed").into());
            }
        }
        if let Some(manifest) = &self.manifest {
            manifest.validate_for(&self.intent.format()?.request()?)?;
            let original = self
                .formatter
                .as_ref()
                .ok_or_else(|| invalid("native format lineage has no original parent"))?
                .ready_result()?;
            if serde_json::to_vec(original)? != serde_json::to_vec(manifest)? {
                return Err(
                    invalid("native format lineage differs from its collected parent").into(),
                );
            }
        }
        if let Some(reference) = &self.reference {
            reference.validate_for(request)?;
            let disk = self
                .disk
                .as_ref()
                .ok_or_else(|| invalid("native ready backing receipt absent"))?;
            if reference.store != self.store
                || reference.disk != self.disk_id
                || reference.backing != disk.identity
                || reference.restored.as_ref() != origin
                || if let Some(manifest) = &self.manifest {
                    reference.initial_format_sha256
                        != format!("{:x}", Sha256::digest(serde_json::to_vec(manifest)?))
                } else {
                    origin.is_none()
                }
            {
                return Err(
                    invalid("native volume ready reference differs from original backing").into(),
                );
            }
        }
        Ok(())
    }
    fn status(&self) -> NativeVolumeStatus {
        NativeVolumeStatus {
            request: self.request().clone(),
            phase: self.phase,
            closed: self.closed,
            reserved: self.reserved,
            producer_settled: self.producer_settled,
            reference: self.reference.clone(),
            error: self.error.clone(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LeaseRecord {
    format: u16,
    store: Uuid,
    request: ManagedVolumeAttachment,
    mutex: BackingIdentity,
    closed: bool,
    dispatched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alias: Option<Uuid>,
}
impl LeaseRecord {
    fn validate(&self, root: &Root) -> Result<()> {
        self.request.validate()?;
        if self.format != 1
            || self.store != root.store()
            || self.request.volume.installation != root.installation()
            || self
                .alias
                .is_some_and(|id| id.is_nil() || root.version() != 2)
            || self.dispatched && self.alias.is_none()
        {
            return Err(invalid("native volume lease format or dispatch differs").into());
        }
        Ok(())
    }
    fn status(&self) -> NativeVolumeLeaseStatus {
        NativeVolumeLeaseStatus {
            request: self.request.clone(),
            closed: self.closed,
            dispatched: self.dispatched,
        }
    }
}

pub struct NativeVolumeStore {
    root: Root,
    policy: NativeVolumePolicy,
}
impl NativeVolumeStoreConfig {
    pub(crate) fn validate(&self) -> Result<()> {
        self.policy.validate()?;
        if !self.path.is_absolute()
            || self.path.components().any(|part| {
                matches!(
                    part,
                    std::path::Component::ParentDir | std::path::Component::CurDir
                )
            })
        {
            return Err(invalid("native volume store must use its protected absolute path").into());
        }
        Ok(())
    }
    pub(crate) fn open(&self, installation: Uuid) -> Result<NativeVolumeStore> {
        self.validate()?;
        NativeVolumeStore::open(&self.path, installation, self.policy.clone())
    }
}
impl NativeVolumeStore {
    pub fn store_id(&self) -> Uuid {
        self.root.store()
    }
    pub fn initialize(path: &Path, installation: Uuid, policy: NativeVolumePolicy) -> Result<Self> {
        policy.validate()?;
        Ok(Self {
            root: Root::initialize(path, installation)?,
            policy,
        })
    }
    pub fn open(path: &Path, installation: Uuid, policy: NativeVolumePolicy) -> Result<Self> {
        policy.validate()?;
        Ok(Self {
            root: Root::open(path, installation)?,
            policy,
        })
    }
    fn request(&self, request: &ManagedVolumeRequest) -> Result<()> {
        request.validate()?;
        self.root.current()?;
        if request.installation != self.root.installation() {
            return Err(invalid("native volume belongs to another installation").into());
        }
        Ok(())
    }
    fn recover(&self, scope: &Scope, names: &[&str]) -> Result<()> {
        scope.recover(names, |name, bytes| {
            self.validate_pending(scope, name, bytes)
        })
    }
    fn validate_pending(&self, scope: &Scope, name: &str, bytes: &[u8]) -> Result<()> {
        if name.starts_with("volume-") && name.ends_with(".lock") {
            let header: VolumeHeader = serde_json::from_slice(bytes)?;
            self.validate_volume_header(scope, name, &header)?;
        } else if name.starts_with("lease-") && name.ends_with(".lock") {
            let header: LeaseHeader = serde_json::from_slice(bytes)?;
            self.validate_lease_header(scope, name, &header)?;
        } else if name.starts_with("volume-") && name.ends_with(".json") {
            let record: Record = serde_json::from_slice(bytes)?;
            record.validate(&self.root)?;
            if volume_record(record.request().volume) != name
                || !scope.contains(record.request().volume)
            {
                return Err(invalid("pending native volume filename differs").into());
            }
        } else if name.starts_with("lease-") && name.ends_with(".json") {
            let record: LeaseRecord = serde_json::from_slice(bytes)?;
            record.validate(&self.root)?;
            if lease_record(record.request.attachment) != name
                || !scope.contains(record.request.attachment)
            {
                return Err(invalid("pending native lease filename differs").into());
            }
        } else if name.starts_with("alias-") && (name.ends_with(".json") || name.ends_with(".lock"))
        {
            self.validate_alias_pending(scope, name, bytes)?;
        } else if name.starts_with("restore-")
            && (name.ends_with(".json") || name.ends_with(".lock"))
        {
            self.validate_restore_pending(scope, name, bytes)?;
        } else {
            return Err(invalid("unexpected native volume metadata publication").into());
        }
        Ok(())
    }
    fn validate_volume_header(
        &self,
        scope: &Scope,
        name: &str,
        header: &VolumeHeader,
    ) -> Result<()> {
        header.request.validate()?;
        if match header.restore {
            Some(id) => header.format != 2 || self.root.version() != 2 || id.is_nil(),
            None => header.format != 1,
        } || header.store != self.root.store()
            || header.request.installation != self.root.installation()
            || volume_mutex(header.request.volume) != name
            || !scope.contains(header.request.volume)
        {
            return Err(invalid("native volume permanent header differs").into());
        }
        Ok(())
    }
    fn validate_lease_header(&self, scope: &Scope, name: &str, header: &LeaseHeader) -> Result<()> {
        header.request.validate()?;
        if header.format != 1
            || header.store != self.root.store()
            || header.request.volume.installation != self.root.installation()
            || lease_mutex(header.request.attachment) != name
            || !scope.contains(header.request.attachment)
        {
            return Err(invalid("native lease permanent header differs").into());
        }
        Ok(())
    }
    fn save(&self, record: &Record) -> Result<()> {
        record.validate(&self.root)?;
        self.root.current()?;
        self.root.scope(record.request().volume)?.write(
            &volume_record(record.request().volume),
            record,
            true,
        )
    }
    fn load(&self, scope: &Scope, request: &ManagedVolumeRequest) -> Result<Option<Record>> {
        let record: Option<Record> = scope.read(&volume_record(request.volume))?;
        if let Some(record) = &record {
            record.validate(&self.root)?;
            if record.request() != request {
                return Err(invalid("native volume original request conflicts").into());
            }
        }
        Ok(record)
    }
    fn header(&self, request: &ManagedVolumeRequest, restore: Option<Uuid>) -> VolumeHeader {
        VolumeHeader {
            format: if restore.is_some() { 2 } else { 1 },
            store: self.root.store(),
            request: request.clone(),
            restore,
        }
    }
    fn lock_volume(
        &self,
        scope: &Scope,
        request: &ManagedVolumeRequest,
        record: Option<&Record>,
    ) -> Result<(File, BackingIdentity)> {
        scope.mutex(
            &volume_mutex(request.volume),
            &self.header(
                request,
                record
                    .and_then(|r| r.intent.origin())
                    .map(|origin| origin.restore),
            ),
            record.map(|r| &r.mutex),
        )
    }
    fn locked_record(
        &self,
        scope: &Scope,
        request: &ManagedVolumeRequest,
        old: Record,
    ) -> Result<(File, Record)> {
        let (lease, identity) = self.lock_volume(scope, request, Some(&old))?;
        // Loading before flock only identifies the permanent mutex. A producer
        // may have completed or closed the record before that flock was acquired.
        let current = self
            .load(scope, request)?
            .ok_or_else(|| invalid("native volume record disappeared under its original lease"))?;
        if current.mutex != identity {
            return Err(invalid("native volume mutex changed during admission").into());
        }
        Ok((lease, current))
    }
    fn inventory(&self) -> Result<(u32, u64, Vec<ManagedVolumeRequest>)> {
        let (mut active, mut bytes) = (0u32, 0u64);
        let mut requests = Vec::new();
        for scope in self.root.scopes()? {
            scope.recover_headers(|name, value| self.validate_pending(&scope, name, value))?;
            for id in scope.names("volume-", ".lock")? {
                if requests.len() >= MAX_VOLUMES {
                    return Err(invalid("native volume history exceeds bound").into());
                }
                let header: VolumeHeader = scope
                    .read(&volume_mutex(id))?
                    .ok_or_else(|| invalid("volume header disappeared"))?;
                self.validate_volume_header(&scope, &volume_mutex(id), &header)?;
                let record = self.load(&scope, &header.request)?;
                if record.as_ref().is_some_and(|r| {
                    scope.identity(&volume_mutex(id)).as_ref().ok() != Some(&r.mutex)
                        || r.intent.origin().map(|origin| origin.restore) != header.restore
                }) {
                    return Err(invalid("native volume permanent mutex identity differs").into());
                }
                if record.as_ref().is_none_or(|r| r.reserved) {
                    active = active
                        .checked_add(1)
                        .ok_or_else(|| invalid("native volume count overflow"))?;
                    bytes = bytes
                        .checked_add(header.request.spec.capacity_bytes)
                        .ok_or_else(|| invalid("native volume reservation overflow"))?;
                }
                requests.push(header.request);
            }
            for id in scope.names("volume-", ".disk")? {
                let record: Record = scope
                    .read(&volume_record(id))?
                    .ok_or_else(|| invalid("unacknowledged native disk is preserved"))?;
                record.validate(&self.root)?;
                let receipt = record
                    .disk
                    .as_ref()
                    .ok_or_else(|| invalid("native disk has no original receipt"))?;
                let file = scope
                    .owned(receipt, false)?
                    .ok_or_else(|| invalid("native disk disappeared"))?;
                if !record.reserved || file.metadata()?.len() > record.request().spec.capacity_bytes
                {
                    return Err(invalid("native backing reservation or extent differs").into());
                }
            }
        }
        requests.extend(self.restore_history()?);
        let mut history = std::collections::BTreeMap::new();
        for request in requests.into_iter().chain(
            self.lease_headers()?
                .into_iter()
                .map(|(h, _)| h.request.volume),
        ) {
            if history
                .insert(request.volume, request.clone())
                .is_some_and(|old| old != request)
            {
                return Err(invalid(
                    "native original volume request conflicts across permanent history",
                )
                .into());
            }
        }
        let requests: Vec<_> = history.into_values().collect();
        let mut generations = std::collections::BTreeSet::new();
        let mut creations = std::collections::BTreeSet::new();
        if requests
            .iter()
            .any(|r| !generations.insert(r.generation) || !creations.insert(r.creation))
        {
            return Err(
                invalid("native volume generation or creation identity is duplicated").into(),
            );
        }
        Ok((active, bytes, requests))
    }
    fn reserve(
        &self,
        request: &ManagedVolumeRequest,
        closed: bool,
    ) -> Result<(Scope, File, Record, bool)> {
        self.request(request)?;
        let _quota = self.root.quota(true)?;
        self.recover_all_headers()?;
        let scope = self.root.scope(request.volume)?;
        self.recover(
            &scope,
            &[
                &volume_record(request.volume),
                &volume_mutex(request.volume),
            ],
        )?;
        let old = self.load(&scope, request)?;
        let existing_header = scope.exists(&volume_mutex(request.volume))?;
        if let Some(record) = old {
            let (lease, record) = self.locked_record(&scope, request, record)?;
            return Ok((scope, lease, record, false));
        }
        let (active, bytes, requests) = self.inventory()?;
        admit_history(request, &requests)?;
        if self
            .restore_history()?
            .iter()
            .any(|v| v.volume == request.volume)
        {
            return Err(invalid("volume is reserved by its original restore group").into());
        }
        if !closed {
            if existing_header {
                return Err(
                    invalid("original native reservation is unconfirmed; no new creation").into(),
                );
            }
            if request.spec.profile != self.policy.profile {
                return Err(invalid("native volume profile is not configured").into());
            }
            if active >= self.policy.max_volumes
                || bytes
                    .checked_add(request.spec.capacity_bytes)
                    .is_none_or(|n| n > self.policy.max_bytes)
            {
                return Err(goldenhoop_protocol::ApiError::new(
                    goldenhoop_protocol::ErrorCode::QuotaExceeded,
                    "native volume reservation exceeds configured quota",
                )
                .into());
            }
        }
        if scope.exists(&volume_disk(request.volume))? {
            return Err(invalid("unacknowledged original backing is preserved").into());
        }
        let (lease, mutex) = self.lock_volume(&scope, request, None)?;
        let record = Record {
            format: 1,
            store: self.root.store(),
            intent: VolumeIntent::Format(Box::new(self.policy.intent(request)?)),
            producer: Actor::current()?,
            producer_settled: closed,
            mutex,
            disk_id: Uuid::new_v4(),
            disk: None,
            formatter: None,
            manifest: None,
            reference: None,
            phase: if closed {
                NativeVolumePhase::Collected
            } else {
                NativeVolumePhase::Reserved
            },
            closed,
            reserved: !closed,
            error: None,
        };
        record.validate(&self.root)?;
        scope.write(&volume_record(request.volume), &record, false)?;
        Ok((scope, lease, record, true))
    }
    fn ready(&self, scope: &Scope, record: &Record) -> Result<ManagedVolumeProvisioned> {
        if record.phase != NativeVolumePhase::Ready || record.closed || !record.producer_settled {
            return Err(invalid("native volume provisioning remains unconfirmed").into());
        }
        self.require_committed_restore(record)?;
        let receipt = record
            .disk
            .as_ref()
            .ok_or_else(|| invalid("native backing receipt absent"))?;
        let file = scope
            .owned(receipt, false)?
            .ok_or_else(|| invalid("native backing absent"))?;
        let m = file.metadata()?;
        if m.gid() != VMM_GROUP
            || m.mode() & 0o7777 != 0o660
            || m.len() != record.request().spec.capacity_bytes
        {
            return Err(invalid("native backing owner, geometry or extent differs").into());
        }
        ManagedVolumeProvisioned::from_provider(
            record.request(),
            record
                .reference
                .as_ref()
                .ok_or_else(|| invalid("native ready reference absent"))?
                .value()?,
        )
        .map_err(Into::into)
    }
    pub fn inspect(&self, request: &ManagedVolumeRequest) -> Result<NativeVolumeStatus> {
        self.request(request)?;
        let scope = self.root.scope(request.volume)?;
        self.recover(
            &scope,
            &[
                &volume_record(request.volume),
                &volume_mutex(request.volume),
            ],
        )?;
        let record = self
            .load(&scope, request)?
            .ok_or_else(|| invalid("native volume intent absent"))?;
        let (_lease, record) = self.locked_record(&scope, request, record)?;
        if record.phase == NativeVolumePhase::Ready {
            self.ready(&scope, &record)?;
        }
        if record.phase == NativeVolumePhase::Collected
            && scope.exists(&volume_disk(request.volume))?
        {
            return Err(invalid("collected native backing reappeared").into());
        }
        Ok(record.status())
    }
    pub fn observe_ready(
        &self,
        request: &ManagedVolumeRequest,
    ) -> Result<ManagedVolumeProvisioned> {
        self.request(request)?;
        let scope = self.root.scope(request.volume)?;
        self.recover(
            &scope,
            &[
                &volume_record(request.volume),
                &volume_mutex(request.volume),
            ],
        )?;
        let record = self
            .load(&scope, request)?
            .ok_or_else(|| invalid("native volume intent absent"))?;
        let (_lease, record) = self.locked_record(&scope, request, record)?;
        self.ready(&scope, &record)
    }

    /// Read the original small, detached probe disk under store admission and
    /// backing locks. Refuse to hash a live filesystem or a replacement inode.
    pub(crate) fn detached_probe_digest(
        &self,
        original: &ManagedVolumeAttachment,
    ) -> Result<String> {
        original.validate()?;
        let request = &original.volume;
        self.request(request)?;
        let bytes = goldenhoop_runtime::volumes::MIN_MANAGED_VOLUME_BYTES;
        if request.spec.capacity_bytes != bytes {
            return Err(invalid("snapshot probe backing exceeds its fixed size").into());
        }
        let _quota = self.root.quota(false)?;
        let scope = self.root.scope(request.volume)?;
        let record = self
            .load(&scope, request)?
            .ok_or_else(|| invalid("snapshot probe backing intent absent"))?;
        let (_lease, record) = self.locked_record(&scope, request, record)?;
        let ready = self.ready(&scope, &record)?;
        if ManagedVolumeAttachment::reference_fingerprint(ready.reference())?
            != original.reference_sha256
            || !self.open_leases(request.volume)?.is_empty()
        {
            return Err(invalid("original snapshot probe backing is not detached").into());
        }
        let receipt = record
            .disk
            .as_ref()
            .ok_or_else(|| invalid("probe backing receipt absent"))?;
        let file = scope
            .owned(receipt, false)?
            .ok_or_else(|| invalid("original snapshot probe backing absent"))?;
        Ok(crate::fileio::digest_exact(file, bytes)?.0)
    }
    pub async fn provision(
        &self,
        request: &ManagedVolumeRequest,
    ) -> Result<ManagedVolumeProvisioned> {
        let (scope, _lease, mut record, created) = self.reserve(request, false)?;
        if !created {
            return self.ready(&scope, &record);
        }
        let outcome = self.format_original(&scope, &mut record).await;
        if let Err(error) = outcome {
            record.error = Some(error.to_string().chars().take(512).collect());
            if record
                .formatter
                .as_ref()
                .is_some_and(|s| s.phase == FormatPhase::Collected)
                && record.manifest.is_none()
            {
                record.phase = NativeVolumePhase::Failed;
                record.producer_settled = true;
            }
            self.save(&record)?;
            return Err(error);
        }
        self.ready(&scope, &record)
    }
    async fn format_original(&self, scope: &Scope, record: &mut Record) -> Result<()> {
        let file = scope.anonymous()?;
        let receipt = scope.stamp(&file, record.request(), record.disk_id)?;
        record.disk = Some(receipt.clone());
        self.save(record)?;
        // The original inode receipt is durable before it acquires a name.
        scope.publish(&file, &receipt)?;
        let formatter = VolumeFormatter::connect(self.policy.allow_runc_development).await?;
        let mut child = formatter.reserve(record.intent.format()?.clone(), &file)?;
        record.phase = NativeVolumePhase::Formatting;
        self.save_child(record, &child)?;
        let result = formatter
            .run(&mut child, file, |state| self.save_child(record, state))
            .await;
        if let Err(error) = &result {
            self.save_child(record, &child)?;
            return Err(io::Error::other(error.to_string()).into());
        }
        let output = result?;
        self.publish_ready(scope, record, output)
    }
    fn save_child(&self, record: &mut Record, state: &FormatState) -> io::Result<()> {
        let result = (|| -> Result<()> {
            if let Some(old) = &record.formatter {
                state.same_operation(old)?;
            }
            record.formatter = Some(serde_json::from_slice(&serde_json::to_vec(state)?)?);
            self.save(record)
        })();
        result.map_err(|e| io::Error::other(e.to_string()))
    }
    fn publish_ready(
        &self,
        scope: &Scope,
        record: &mut Record,
        output: VerifiedVolumeDisk,
    ) -> Result<()> {
        let (intent, manifest, file) = output.into_parts();
        if intent.fingerprint()? != record.intent.format()?.fingerprint()? {
            return Err(invalid("native volume verified formatter output differs").into());
        }
        record.manifest = Some(manifest);
        record.reference = Some(self.reference(record)?);
        record.phase = NativeVolumePhase::Publishing;
        self.save(record)?;
        self.finish_publication(scope, record, file)
    }
    fn reference(&self, record: &Record) -> Result<NativeVolumeReference> {
        let request = record.request();
        let origin = record.intent.origin();
        let initial_format_sha256 = if let Some(origin) = origin {
            origin.fingerprint()?
        } else {
            let manifest = record
                .manifest
                .as_ref()
                .ok_or_else(|| invalid("native format manifest absent"))?;
            format!("{:x}", Sha256::digest(serde_json::to_vec(manifest)?))
        };
        let value = NativeVolumeReference {
            format: record.format,
            store: self.root.store(),
            disk: record.disk_id,
            installation: request.installation,
            volume: request.volume,
            generation: request.generation,
            creation: request.creation,
            request_sha256: request.fingerprint()?,
            filesystem_uuid: origin.map_or(request.generation, |origin| origin.filesystem_uuid),
            capacity_bytes: request.spec.capacity_bytes,
            backing: record
                .disk
                .as_ref()
                .ok_or_else(|| invalid("native backing receipt absent"))?
                .identity
                .clone(),
            initial_format_sha256,
            restored: origin.cloned(),
        };
        value.validate_for(request)?;
        Ok(value)
    }
    fn finish_publication(&self, scope: &Scope, record: &mut Record, mut file: File) -> Result<()> {
        if record.closed || record.phase != NativeVolumePhase::Publishing {
            return Err(invalid("native volume publication is closed or differs").into());
        }
        let receipt = record.disk.as_ref().expect("publishing receipt");
        let current = scope
            .owned(receipt, false)?
            .ok_or_else(|| invalid("original native backing absent before publication"))?;
        if BackingIdentity::of(&file)? != BackingIdentity::of(&current)? {
            return Err(invalid("native publication descriptor differs").into());
        }
        let disk = &record.manifest.as_ref().expect("publishing manifest").disk;
        file.rewind()?;
        if crate::fileio::digest_exact(file.try_clone()?, disk.size_bytes)?
            != (disk.sha256.clone(), disk.size_bytes)
        {
            return Err(invalid("native initial backing content differs").into());
        }
        file.rewind()?;
        if unsafe { libc::fchown(file.as_raw_fd(), 0, VMM_GROUP) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        file.set_permissions(std::fs::Permissions::from_mode(0o660))?;
        file.sync_all()?;
        record.phase = NativeVolumePhase::Ready;
        record.producer_settled = true;
        record.error = None;
        self.save(record)?;
        Ok(())
    }
    async fn settle_formatter(
        &self,
        scope: &Scope,
        record: &mut Record,
    ) -> Result<Option<VerifiedVolumeDisk>> {
        if record.producer_settled {
            return Ok(None);
        }
        let current = record.producer.stopped_or_current()?;
        let Some(mut child) = record.formatter.take() else {
            record.phase = NativeVolumePhase::Failed;
            record.producer_settled = true;
            record.error =
                Some("original native producer stopped before format dispatch; no replay".into());
            self.save(record)?;
            return Ok(None);
        };
        let formatter = VolumeFormatter::connect(self.policy.allow_runc_development).await?;
        let settled = if current {
            formatter
                .abort(&mut child, |s| self.save_child(record, s))
                .await
        } else {
            formatter
                .reconcile(&mut child, |s| self.save_child(record, s))
                .await
        };
        self.save_child(record, &child)?;
        settled?;
        if child.ready_result().is_ok() && !record.closed {
            let file = scope
                .owned(record.disk.as_ref().expect("formatter receipt"), false)?
                .ok_or_else(|| invalid("native formatter output absent"))?;
            return Ok(Some(formatter.verified_output(&child, file).await?));
        }
        record.producer_settled = true;
        record.phase = if record.closed {
            NativeVolumePhase::Collecting
        } else {
            NativeVolumePhase::Failed
        };
        self.save(record)?;
        Ok(None)
    }
    pub async fn reconcile(&self, request: &ManagedVolumeRequest) -> Result<NativeVolumeStatus> {
        self.request(request)?;
        let scope = self.root.scope(request.volume)?;
        self.recover(
            &scope,
            &[
                &volume_record(request.volume),
                &volume_mutex(request.volume),
            ],
        )?;
        let record = self
            .load(&scope, request)?
            .ok_or_else(|| invalid("native volume intent absent"))?;
        let (_lease, mut record) = self.locked_record(&scope, request, record)?;
        if record.closed {
            return Err(invalid(
                "native volume admission is permanently closed; collect original resources",
            )
            .into());
        }
        if record.phase == NativeVolumePhase::Ready {
            self.ready(&scope, &record)?;
            return Ok(record.status());
        }
        if record.intent.origin().is_some() {
            return Err(invalid("volume import must reconcile its original complete group").into());
        }
        if record.phase == NativeVolumePhase::Publishing {
            record.producer.stopped_or_current()?;
            let file = scope
                .owned(record.disk.as_ref().expect("publishing receipt"), true)?
                .ok_or_else(|| invalid("native publishing backing absent"))?;
            self.finish_publication(&scope, &mut record, file)?;
        } else if let Some(output) = self.settle_formatter(&scope, &mut record).await? {
            self.publish_ready(&scope, &mut record, output)?;
        }
        Ok(record.status())
    }
    pub async fn collect(&self, request: &ManagedVolumeRequest) -> Result<ManagedVolumeCollected> {
        let (scope, _lease, mut record, _) = self.reserve(request, true)?;
        if record.phase != NativeVolumePhase::Collected {
            self.require_committed_restore(&record)?;
        }
        if !record.closed {
            record.closed = true;
            record.phase = NativeVolumePhase::Collecting;
            self.save(&record)?;
        }
        if !self.open_leases(request.volume)?.is_empty() {
            return Err(invalid("native volume still has original open attachment leases").into());
        }
        if record.phase == NativeVolumePhase::Collected {
            if scope.exists(&volume_disk(request.volume))? {
                return Err(invalid(
                    "collected native backing reappeared; preserved without unlink",
                )
                .into());
            }
        } else {
            self.settle_formatter(&scope, &mut record).await?;
            scope.unlink(request.volume, record.disk.as_ref())?;
        }
        let _quota = self.root.quota(true)?;
        record.closed = true;
        record.phase = NativeVolumePhase::Collected;
        record.reserved = false;
        record.producer_settled = true;
        self.save(&record)?;
        ManagedVolumeCollected::from_provider(request,serde_json::json!({"format":1,"store":self.root.store(),"volume":request.volume,"generation":request.generation,"disk":record.disk_id,"backing_absent":true,"all_native_leases_closed":true})).map_err(Into::into)
    }
}
