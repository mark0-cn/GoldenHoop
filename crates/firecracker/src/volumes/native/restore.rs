//! Import a pinned snapshot into a complete set of independent native disks.
//! A per-volume Ready record is insufficient until the whole set has a receipt.
use super::*;
use crate::{
    fileio,
    volumes::snapshot::{
        VolumeRestorePhase, VolumeRestoreRequest, VolumeRestoreStatus, VolumeSnapshotCopyPolicy,
    },
};
use goldenhoop_protocol::{ApiError, ErrorCode};
use goldenhoop_runtime::volume_snapshots::{VolumeRestoreBinding, VolumeRestoreRefusalReceipt};
use std::time::{Duration, Instant};
mod claim;
use claim::Claim;

fn mutex_name(id: Uuid) -> String {
    format!("restore-{id}.lock")
}
fn state_name(id: Uuid) -> String {
    format!("restore-{id}.json")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    format: u16,
    store: Uuid,
    request: VolumeRestoreRequest,
    origins: Vec<VolumeRestoreLineage>,
    producer: Actor,
    // Legacy private requests keep their original wire representation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding_sha256: Option<String>,
}
impl Header {
    fn id(&self) -> Uuid {
        self.request.restore
    }
    fn validate(&self, root: &Root, scope: &Scope) -> Result<()> {
        self.producer.validate()?;
        self.request.validate(root.installation())?;
        if self.format != 1
            || root.version() != 2
            || self.store != root.store()
            || !scope.contains(self.id())
            || self.origins.len() != self.request.volumes.len()
            || self.binding_sha256.as_ref().is_some_and(|hash| {
                hash.len() != 64
                    || !hash
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            })
        {
            return Err(invalid("volume restore original group differs").into());
        }
        let mut sources = std::collections::BTreeSet::new();
        for (slot, (origin, target)) in self.origins.iter().zip(&self.request.volumes).enumerate() {
            origin.validate_target(target)?;
            if origin.restore != self.id()
                || origin.snapshot != self.request.snapshot
                || origin.slot != slot
                || !sources.insert(origin.source_volume)
            {
                return Err(invalid("volume restore crosses original snapshot slots").into());
            }
        }
        Ok(())
    }

    fn require_request(&self, request: &VolumeRestoreRequest, binding: Option<&str>) -> Result<()> {
        if self.request != *request || self.binding_sha256.as_deref() != binding {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "volume restore request differs from its original claim",
            )
            .into());
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    header: Header,
    mutex: BackingIdentity,
    phase: VolumeRestorePhase,
    references: Vec<NativeVolumeReference>,
}
impl State {
    fn validate(&self, root: &Root, scope: &Scope) -> Result<()> {
        self.header.validate(root, scope)?;
        let references = self.references.len();
        if self.mutex.inode == 0
            || self.mutex.birth_nanoseconds >= 1_000_000_000
            || references != 0 && references != self.header.origins.len()
            || self.phase == VolumeRestorePhase::Reserved && references != 0
            || matches!(
                self.phase,
                VolumeRestorePhase::Publishing | VolumeRestorePhase::Ready
            ) && references == 0
        {
            return Err(invalid("volume restore group state or publication differs").into());
        }
        let mut disks = std::collections::BTreeSet::new();
        let mut inodes = std::collections::BTreeSet::new();
        for ((reference, origin), target) in self
            .references
            .iter()
            .zip(&self.header.origins)
            .zip(&self.header.request.volumes)
        {
            reference.validate_for(target)?;
            if reference.restored.as_ref() != Some(origin)
                || reference.store != self.header.store
                || !disks.insert(reference.disk)
                || !inodes.insert((reference.backing.device, reference.backing.inode))
                || self
                    .header
                    .origins
                    .iter()
                    .any(|source| source.source_backing == reference.backing)
            {
                return Err(
                    invalid("volume restore backing is not part of the original set").into(),
                );
            }
        }
        Ok(())
    }
    fn status(&self) -> VolumeRestoreStatus {
        VolumeRestoreStatus {
            restore: self.header.id(),
            phase: self.phase,
            references: if self.phase == VolumeRestorePhase::Ready {
                self.references.clone()
            } else {
                Vec::new()
            },
        }
    }
}

struct Member {
    scope: Scope,
    _guard: File,
    record: Record,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum BoundVolumeRestoreOutcome {
    Pending,
    Imported {
        references: Vec<crate::volumes::NativeVolumeReference>,
    },
    Refused {
        receipt: VolumeRestoreRefusalReceipt,
    },
    Retired {
        receipts: Vec<serde_json::Value>,
    },
}

impl NativeVolumeStore {
    pub(super) fn validate_restore_pending(
        &self,
        scope: &Scope,
        name: &str,
        bytes: &[u8],
    ) -> Result<()> {
        if name.ends_with(".lock") {
            let claim: Claim = serde_json::from_slice(bytes)?;
            claim.validate(self, scope, claim.id())?;
            if mutex_name(claim.id()) != name {
                return Err(invalid("volume restore permanent claim filename differs").into());
            }
        } else {
            let state: State = serde_json::from_slice(bytes)?;
            state.validate(&self.root, scope)?;
            if state_name(state.header.id()) != name {
                return Err(invalid("volume restore state filename differs").into());
            }
            self.check_restore_claim(scope, &state)?;
        }
        Ok(())
    }

    pub(super) fn restore_history(&self) -> Result<Vec<ManagedVolumeRequest>> {
        let mut targets = Vec::new();
        for scope in self.root.scopes()? {
            for id in scope.names("restore-", ".lock")? {
                let volumes = match self.restore_claim(&scope, id)? {
                    Some(Claim::Import(header)) => {
                        self.load_restore(&scope, &header)?;
                        header.request.volumes
                    }
                    Some(Claim::Closed(closed)) => closed.into_volumes(),
                    None => return Err(invalid("original restore history disappeared").into()),
                };
                if targets.len() + volumes.len() > MAX_VOLUMES {
                    return Err(invalid("native restore history exceeds bound").into());
                }
                targets.extend(volumes);
            }
        }
        Ok(targets)
    }

    fn restore_header(&self, scope: &Scope, id: Uuid) -> Result<Header> {
        match self.restore_claim(scope, id)? {
            Some(Claim::Import(header)) => Ok(*header),
            Some(Claim::Closed(_)) => Err(ApiError::new(
                ErrorCode::InvalidState,
                "original volume restore was closed before import",
            )
            .into()),
            None => Err(invalid("original volume restore claim absent").into()),
        }
    }

    fn check_restore_claim(&self, scope: &Scope, state: &State) -> Result<()> {
        let id = state.header.id();
        if self.restore_header(scope, id)? != state.header
            || scope.identity(&mutex_name(id))? != state.mutex
        {
            return Err(invalid("volume restore state crossed its original claim or inode").into());
        }
        Ok(())
    }

    fn load_restore(&self, scope: &Scope, header: &Header) -> Result<Option<State>> {
        let state: Option<State> = scope.read(&state_name(header.id()))?;
        if let Some(value) = &state {
            value.validate(&self.root, scope)?;
            self.check_restore_claim(scope, value)?;
            if value.header != *header {
                return Err(
                    invalid("volume restore original producer or target set changed").into(),
                );
            }
        }
        Ok(state)
    }

    fn save_restore(&self, scope: &Scope, value: &State, replace: bool) -> Result<()> {
        self.root.current()?;
        value.validate(&self.root, scope)?;
        self.check_restore_claim(scope, value)?;
        scope.write(&state_name(value.header.id()), value, replace)
    }

    pub(super) fn require_committed_restore(&self, record: &Record) -> Result<()> {
        let Some(origin) = record.intent.origin() else {
            return Ok(());
        };
        let group = self.root.scope(origin.restore)?;
        let header = self.restore_header(&group, origin.restore)?;
        let state = self
            .load_restore(&group, &header)?
            .ok_or_else(|| invalid("volume restore publication remains unconfirmed"))?;
        if state.phase != VolumeRestorePhase::Ready
            || header.request.volumes.get(origin.slot) != Some(record.request())
            || header.origins.get(origin.slot) != Some(origin)
            || state.references.get(origin.slot) != record.reference.as_ref()
        {
            return Err(
                invalid("volume restore is not a member of a committed complete set").into(),
            );
        }
        Ok(())
    }

    fn lock_members(&self, header: &Header, create: bool) -> Result<Vec<Member>> {
        let mut members = Vec::with_capacity(header.origins.len());
        for (volume, origin) in header.request.volumes.iter().zip(&header.origins) {
            let scope = self.root.scope(volume.volume)?;
            let lock = volume_mutex(volume.volume);
            let name = volume_record(volume.volume);
            self.recover(&scope, &[&lock, &name])?;
            let old = self.load(&scope, volume)?;
            let (guard, record) = match old {
                Some(old) => self.locked_record(&scope, volume, old)?,
                None if create => {
                    if scope.exists(&volume_disk(volume.volume))? {
                        return Err(invalid("unacknowledged target backing is preserved").into());
                    }
                    let (guard, mutex) =
                        scope.mutex(&lock, &self.header(volume, Some(header.id())), None)?;
                    let record = Record {
                        format: 2,
                        store: self.root.store(),
                        intent: VolumeIntent::Restore(Box::new(RestoreVolumeIntent {
                            volume: volume.clone(),
                            origin: origin.clone(),
                        })),
                        producer: header.producer.clone(),
                        producer_settled: false,
                        mutex,
                        disk_id: Uuid::new_v4(),
                        disk: None,
                        formatter: None,
                        manifest: None,
                        reference: None,
                        phase: NativeVolumePhase::Reserved,
                        closed: false,
                        reserved: true,
                        error: None,
                    };
                    record.validate(&self.root)?;
                    scope.write(&name, &record, false)?;
                    (guard, record)
                }
                None => return Err(invalid("original restore member record is absent").into()),
            };
            if record.intent.origin() != Some(origin) || record.producer != header.producer {
                return Err(
                    invalid("restore member crossed another original producer or source").into(),
                );
            }
            members.push(Member {
                scope,
                _guard: guard,
                record,
            });
        }
        Ok(members)
    }

    fn abort_restore(
        &self,
        group: &Scope,
        state: &mut State,
        members: &mut [Member],
    ) -> Result<()> {
        if state.phase == VolumeRestorePhase::Ready {
            return Err(invalid("committed volume restore cannot be aborted").into());
        }
        state.phase = VolumeRestorePhase::Aborting;
        self.save_restore(group, state, true)?;
        // Prove ownership for every surviving target before removing any of it.
        for member in &*members {
            let record = &member.record;
            let id = record.request().volume;
            if !self.open_leases(id)?.is_empty() {
                return Err(invalid("original restore member has live attachment claims").into());
            }
            if member.scope.exists(&volume_disk(id))? {
                let receipt = record
                    .disk
                    .as_ref()
                    .ok_or_else(|| invalid("foreign restore member backing is preserved"))?;
                if member.scope.owned(receipt, false)?.is_none() {
                    return Err(invalid(
                        "original restore member backing changed before collection",
                    )
                    .into());
                }
            }
        }
        for member in members {
            let record = &mut member.record;
            member
                .scope
                .unlink(record.request().volume, record.disk.as_ref())?;
            record.closed = true;
            record.reserved = false;
            record.producer_settled = true;
            record.phase = NativeVolumePhase::Collected;
            self.save(record)?;
        }
        state.phase = VolumeRestorePhase::Failed;
        self.save_restore(group, state, true)
    }

    fn ready_restore(
        &self,
        group: &Scope,
        state: &mut State,
        members: &mut [Member],
        deadline: Option<Instant>,
    ) -> Result<bool> {
        let same = state.phase == VolumeRestorePhase::Publishing
            && state.references.len() == members.len()
            && members
                .iter()
                .zip(&state.references)
                .all(|(member, reference)| {
                    !member.record.closed
                        && matches!(
                            member.record.phase,
                            NativeVolumePhase::Publishing | NativeVolumePhase::Ready
                        )
                        && member.record.reference.as_ref() == Some(reference)
                });
        if !same {
            return Err(invalid("volume restore publication receipts differ").into());
        }
        for (member, origin) in members.iter().zip(&state.header.origins) {
            let receipt = member
                .record
                .disk
                .as_ref()
                .ok_or_else(|| invalid("volume restore backing receipt is absent"))?;
            let Some(file) = member.scope.owned(receipt, false)? else {
                return Ok(false);
            };
            let m = file.metadata()?;
            if m.gid() != VMM_GROUP
                || m.mode() & 0o7777 != 0o660
                || m.len() != origin.artifact.size_bytes
            {
                return Ok(false);
            }
            if let Some(deadline) = deadline
                && fileio::digest_exact_guarded(file, origin.artifact.size_bytes, || {
                    if Instant::now() >= deadline {
                        Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "volume restore recovery deadline",
                        ))
                    } else {
                        Ok(())
                    }
                })?
                .0 != origin.artifact.sha256
            {
                return Ok(false);
            }
        }
        for member in members {
            member.record.phase = NativeVolumePhase::Ready;
            member.record.producer_settled = true;
            self.save(&member.record)?;
        }
        state.phase = VolumeRestorePhase::Ready;
        self.save_restore(group, state, true)?;
        Ok(true)
    }

    /// Import only from an existing verified shared read pin. Neither a caller
    /// path nor a new format run can supply target bytes.
    pub fn restore_snapshot_set(
        &self,
        request: &VolumeRestoreRequest,
        source: &VolumeSnapshotReadLease,
        policy: VolumeSnapshotCopyPolicy,
    ) -> Result<VolumeRestoreStatus> {
        self.restore_snapshot_set_inner(request, source, policy, None)
    }

    fn restore_snapshot_set_inner(
        &self,
        request: &VolumeRestoreRequest,
        source: &VolumeSnapshotReadLease,
        policy: VolumeSnapshotCopyPolicy,
        binding_sha256: Option<String>,
    ) -> Result<VolumeRestoreStatus> {
        let bytes = request.validate(self.root.installation())?;
        let manifest = source.manifest();
        manifest.admit(&request.snapshot, policy.max_bytes)?;
        if manifest.artifacts.len() != request.volumes.len() {
            return Err(invalid("volume restore requires each original snapshot slot").into());
        }
        let origins = (0..request.volumes.len())
            .map(|slot| {
                VolumeRestoreLineage::from_manifest(
                    manifest,
                    &request.snapshot,
                    request.restore,
                    slot,
                )
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let header = Header {
            format: 1,
            store: self.root.store(),
            request: request.clone(),
            origins,
            producer: Actor::current()?,
            binding_sha256,
        };
        let group = self.root.scope(header.id())?;
        header.validate(&self.root, &group)?;
        let (mut state, mut members, _guard) = {
            let _quota = self.root.quota(true)?;
            self.recover_all_headers()?;
            if group.exists(&mutex_name(header.id()))? || group.exists(&state_name(header.id()))? {
                return Err(invalid(
                    "original volume restore is spent; reconcile its durable receipt",
                )
                .into());
            }
            let (active, total, history) = self.inventory()?;
            if history.len() + request.volumes.len() > MAX_VOLUMES
                || active
                    .checked_add(request.volumes.len() as u32)
                    .is_none_or(|n| n > self.policy.max_volumes)
                || total
                    .checked_add(bytes)
                    .is_none_or(|n| n > self.policy.max_bytes)
            {
                return Err(ApiError::new(
                    ErrorCode::QuotaExceeded,
                    "volume restore exceeds native target quota",
                )
                .into());
            }
            for target in &request.volumes {
                self.request(target)?;
                admit_history(target, &history)?;
                let scope = self.root.scope(target.volume)?;
                if target.spec.profile != self.policy.profile
                    || history.iter().any(|item| item.volume == target.volume)
                    || scope.exists(&volume_mutex(target.volume))?
                    || scope.exists(&volume_record(target.volume))?
                    || scope.exists(&volume_disk(target.volume))?
                {
                    return Err(invalid(
                        "volume restore target was already claimed or differs from its profile",
                    )
                    .into());
                }
            }
            let (guard, mutex) = group.mutex(&mutex_name(header.id()), &header, None)?;
            let state = State {
                header,
                mutex,
                phase: VolumeRestorePhase::Reserved,
                references: Vec::new(),
            };
            self.save_restore(&group, &state, false)?;
            let members = self.lock_members(&state.header, true)?;
            (state, members, guard)
        };
        let result = (|| -> Result<()> {
            let (original, files) = source.materialize(group.descriptor(), policy)?.into_parts();
            if original != request.snapshot || files.len() != members.len() {
                return Err(invalid("volume restore copied another original set").into());
            }
            let mut references = Vec::with_capacity(members.len());
            for (member, file) in members.iter_mut().zip(&files) {
                let record = &mut member.record;
                record.disk = Some(member.scope.stamp_import(
                    file,
                    record.request(),
                    record.disk_id,
                )?);
                if unsafe { libc::fchown(file.as_raw_fd(), 0, VMM_GROUP) } != 0 {
                    return Err(io::Error::last_os_error().into());
                }
                file.set_permissions(std::fs::Permissions::from_mode(0o660))?;
                file.sync_all()?;
                let reference = self.reference(record)?;
                record.reference = Some(reference.clone());
                record.phase = NativeVolumePhase::Publishing;
                self.save(record)?;
                references.push(reference);
            }
            state.references = references;
            state.phase = VolumeRestorePhase::Publishing;
            self.save_restore(&group, &state, true)?;
            for (member, file) in members.iter().zip(files) {
                self.root.current()?;
                member.scope.publish(
                    &file,
                    member
                        .record
                        .disk
                        .as_ref()
                        .expect("original restore receipt"),
                )?;
            }
            if !self.ready_restore(&group, &mut state, &mut members, None)? {
                return Err(
                    invalid("complete original restore files could not be observed").into(),
                );
            }
            Ok(())
        })();
        if let Err(error) = result {
            // Reload before cleanup: even a failed write may have made the
            // complete receipt durable. Never abort after possible Ready.
            if let Some(mut durable) = self.load_restore(&group, &state.header)?
                && durable.phase != VolumeRestorePhase::Ready
            {
                self.recover(&group, &[&state_name(durable.header.id())])?;
                durable = self
                    .load_restore(&group, &state.header)?
                    .ok_or_else(|| invalid("original restore state disappeared"))?;
                if durable.phase != VolumeRestorePhase::Ready {
                    self.abort_restore(&group, &mut durable, &mut members)?;
                }
            }
            return Err(error);
        }
        Ok(state.status())
    }

    /// Adopt exact original receipts after interruption without recopying any
    /// bytes. A finite deadline also applies to verification of recovered files.
    pub fn reconcile_snapshot_restore(
        &self,
        request: &VolumeRestoreRequest,
        timeout: Duration,
    ) -> Result<VolumeRestoreStatus> {
        self.reconcile_snapshot_restore_inner(request, timeout, None)
    }

    fn reconcile_snapshot_restore_inner(
        &self,
        request: &VolumeRestoreRequest,
        timeout: Duration,
        binding_sha256: Option<&str>,
    ) -> Result<VolumeRestoreStatus> {
        request.validate(self.root.installation())?;
        if timeout.is_zero() || timeout > Duration::from_secs(900) {
            return Err(invalid("volume restore recovery timeout exceeds bounds").into());
        }
        let group = self.root.scope(request.restore)?;
        let (mut state, mut members, _guard) = {
            let _quota = self.root.quota(true)?;
            self.recover_all_headers()?;
            self.recover(&group, &[&state_name(request.restore)])?;
            let header = self.restore_header(&group, request.restore)?;
            header.require_request(request, binding_sha256)?;
            let before = self.load_restore(&group, &header)?;
            let (guard, mutex) = group.mutex(
                &mutex_name(header.id()),
                &header,
                before.as_ref().map(|s| &s.mutex),
            )?;
            header.producer.stopped_or_current()?;
            let state = match self.load_restore(&group, &header)? {
                Some(state) => state,
                None => {
                    let state = State {
                        header,
                        mutex,
                        phase: VolumeRestorePhase::Reserved,
                        references: Vec::new(),
                    };
                    self.save_restore(&group, &state, false)?;
                    state
                }
            };
            if matches!(
                state.phase,
                VolumeRestorePhase::Ready | VolumeRestorePhase::Failed
            ) {
                return Ok(state.status());
            }
            let members =
                self.lock_members(&state.header, state.phase != VolumeRestorePhase::Publishing)?;
            (state, members, guard)
        };
        if state.phase != VolumeRestorePhase::Publishing
            || !self.ready_restore(
                &group,
                &mut state,
                &mut members,
                Some(Instant::now() + timeout),
            )?
        {
            self.abort_restore(&group, &mut state, &mut members)?;
        }
        Ok(state.status())
    }

    fn original_bound_request(
        &self,
        binding: &VolumeRestoreBinding,
    ) -> Result<VolumeRestoreRequest> {
        binding.validate()?;
        if binding.source.destination != self.root.store()
            || binding.source.reference.installation != self.root.installation()
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "original restore destination store differs",
            )
            .into());
        }
        Ok(VolumeRestoreRequest {
            restore: binding.restore,
            snapshot: binding.source.reference.clone(),
            volumes: binding
                .slots
                .iter()
                .map(|slot| slot.volume.clone())
                .collect(),
        })
    }

    fn bound_restore_outcome(
        &self,
        binding: &VolumeRestoreBinding,
        request: &VolumeRestoreRequest,
        status: VolumeRestoreStatus,
    ) -> Result<BoundVolumeRestoreOutcome> {
        if status.restore != binding.restore {
            return Err(invalid("native restore status belongs to another group").into());
        }
        match status.phase {
            VolumeRestorePhase::Ready => {
                if status.references.len() != request.volumes.len() {
                    return Err(
                        invalid("original restore publication has incomplete references").into(),
                    );
                }
                for (volume, reference) in request.volumes.iter().zip(&status.references) {
                    let proof = self.observe_ready(volume)?;
                    if proof.reference() != &reference.value()? {
                        return Err(invalid(
                            "native restored backing no longer matches its publication",
                        )
                        .into());
                    }
                }
                Ok(BoundVolumeRestoreOutcome::Imported {
                    references: status.references,
                })
            }
            VolumeRestorePhase::Failed => {
                let _quota = self.root.quota(false)?;
                let group = self.root.scope(binding.restore)?;
                let header = self.restore_header(&group, binding.restore)?;
                header.require_request(request, Some(&binding.fingerprint()?))?;
                let state = self
                    .load_restore(&group, &header)?
                    .ok_or_else(|| invalid("original restore failure is unconfirmed"))?;
                if state.phase != VolumeRestorePhase::Failed {
                    return Err(invalid("original restore failure changed").into());
                }
                let members = self.lock_members(&header, false)?;
                let mut receipts = Vec::with_capacity(members.len());
                for member in members {
                    let record = &member.record;
                    let request = record.request();
                    if record.phase != NativeVolumePhase::Collected
                        || !record.closed
                        || record.reserved
                        || !record.producer_settled
                        || member.scope.exists(&volume_disk(request.volume))?
                        || !self.open_leases(request.volume)?.is_empty()
                    {
                        return Err(invalid(
                            "original failed restore member collection is unconfirmed",
                        )
                        .into());
                    }
                    receipts.push(serde_json::json!({
                        "format": 1, "store": self.root.store(), "restore": binding.restore,
                        "volume": request.volume, "generation": request.generation, "disk": record.disk_id,
                        "backing_absent": true, "all_native_leases_closed": true,
                    }));
                }
                Ok(BoundVolumeRestoreOutcome::Retired { receipts })
            }
            _ => Ok(BoundVolumeRestoreOutcome::Pending),
        }
    }

    pub(crate) fn start_bound_restore(
        &self,
        binding: &VolumeRestoreBinding,
        source: &VolumeSnapshotReadLease,
        policy: VolumeSnapshotCopyPolicy,
    ) -> Result<BoundVolumeRestoreOutcome> {
        let request = self.original_bound_request(binding)?;
        let original = &binding.source.capture.request;
        let identity = &source.manifest().intent.source;
        if source.store_id() != binding.source.capture.store
            || identity.sandbox != original.source.sandbox_id
            || identity.installation != original.installation
            || identity.capture != original.capture
            || original.source.backend_ref
                != format!(
                    "fc1:{}:{}",
                    identity.installation, identity.source_generation
                )
            || !source
                .manifest()
                .intent
                .slots
                .iter()
                .map(|slot| &slot.attachment)
                .eq(&original.attachments)
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "original restore source store or mounts differ",
            )
            .into());
        }
        let status = self.restore_snapshot_set_inner(
            &request,
            source,
            policy,
            Some(binding.fingerprint()?),
        )?;
        self.bound_restore_outcome(binding, &request, status)
    }

    pub(crate) fn reconcile_bound_restore(
        &self,
        binding: &VolumeRestoreBinding,
        timeout: Duration,
    ) -> Result<BoundVolumeRestoreOutcome> {
        let request = self.original_bound_request(binding)?;
        if let Some(receipt) = self.close_unstarted_restore(binding, &request)? {
            return Ok(BoundVolumeRestoreOutcome::Refused { receipt });
        }
        let status = self.reconcile_snapshot_restore_inner(
            &request,
            timeout,
            Some(&binding.fingerprint()?),
        )?;
        self.bound_restore_outcome(binding, &request, status)
    }
}
