//! Separate immutable snapshot storage. The owning VM supervisor retains its
//! original source lease and authenticates the guest/VMM observations supplied
//! here. A capture session has no implicit resume or thaw effect.
use super::*;
use crate::{
    control::GuestVolumeBarrierInfo,
    volumes::snapshot::{
        MAX_VOLUME_SNAPSHOT_BYTES, VolumeSnapshotCopyPolicy, VolumeSnapshotDraft,
        VolumeSnapshotIntent, VolumeSnapshotManifest, VolumeSnapshotReference,
        VolumeSnapshotRestoreDraft,
    },
};
use goldenhoop_runtime::volumes::MIN_MANAGED_VOLUME_BYTES;
use std::sync::Arc;

mod claim;
mod objects;
mod record;
use claim::Claim;
use objects::{Publication, object_name};
use record::{Header, Record};
pub use record::{VolumeSnapshotPhase, VolumeSnapshotStatus, VolumeSnapshotVmControl};

const MAX_HISTORY: usize = 8192;

fn header_name(id: Uuid) -> String {
    format!("snapshot-{id}.lock")
}
fn record_name(id: Uuid) -> String {
    format!("snapshot-{id}.json")
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeSnapshotStorePolicy {
    pub max_captures: u32,
    pub max_bytes: u64,
}
impl VolumeSnapshotStorePolicy {
    pub(crate) fn validate(self) -> Result<()> {
        if !(1..=1024).contains(&self.max_captures)
            || !(MIN_MANAGED_VOLUME_BYTES..=1024 * 1024 * 1024 * 1024).contains(&self.max_bytes)
            || !self.max_bytes.is_multiple_of(4096)
        {
            return Err(invalid("volume snapshot store policy exceeds bounds").into());
        }
        Ok(())
    }
}

pub struct VolumeSnapshotStore {
    root: Arc<Root>,
    policy: VolumeSnapshotStorePolicy,
}

pub struct VolumeSnapshotCapture {
    root: Arc<Root>,
    guard: crate::file_lock::ProcessLock,
    record: Record,
}

pub struct VolumeSnapshotReadLease {
    root: Arc<Root>,
    _guard: crate::file_lock::ProcessLock,
    publication: Publication,
    disks: Vec<File>,
}

impl VolumeSnapshotReadLease {
    pub(crate) fn store_id(&self) -> Uuid {
        self.root.store()
    }

    pub fn manifest(&self) -> &VolumeSnapshotManifest {
        &self.publication.manifest
    }

    /// Hold the original immutable files and the shared GC pin through the
    /// digest check and independent output copy. No reader sees a partial set.
    pub fn materialize(
        &self,
        destination: &File,
        policy: VolumeSnapshotCopyPolicy,
    ) -> Result<VolumeSnapshotRestoreDraft> {
        self.root.current()?;
        let restored = VolumeSnapshotRestoreDraft::materialize(
            &self.publication.manifest,
            &self.publication.reference,
            &self.disks,
            destination,
            policy,
        )?;
        self.root.current()?;
        Ok(restored)
    }
}

fn bound_header(root: &Root, scope: &Scope, id: Uuid, header: &Header) -> Result<u64> {
    if !scope.contains(id) || header.id() != id {
        return Err(invalid("volume snapshot header is outside its original scope").into());
    }
    header.validate(root)
}

fn load(root: &Root, scope: &Scope, header: &Header) -> Result<Option<Record>> {
    let state: Option<Record> = scope.read(&record_name(header.id()))?;
    if let Some(state) = &state {
        state.validate(root)?;
        if state.header != *header || scope.identity(&header_name(header.id()))? != state.guard {
            return Err(invalid("volume snapshot record differs from its original mutex").into());
        }
    }
    Ok(state)
}

impl VolumeSnapshotStore {
    pub fn store_id(&self) -> Uuid {
        self.root.store()
    }

    pub fn initialize(
        path: &Path,
        installation: Uuid,
        policy: VolumeSnapshotStorePolicy,
    ) -> Result<Self> {
        policy.validate()?;
        Ok(Self {
            root: Arc::new(Root::initialize_snapshots(path, installation)?),
            policy,
        })
    }

    pub fn open(
        path: &Path,
        installation: Uuid,
        policy: VolumeSnapshotStorePolicy,
    ) -> Result<Self> {
        policy.validate()?;
        Ok(Self {
            root: Arc::new(Root::open_snapshots(path, installation)?),
            policy,
        })
    }

    fn recover_headers(&self, scope: &Scope) -> Result<()> {
        scope.recover_headers(|name, bytes| {
            let claim: Claim = serde_json::from_slice(bytes)?;
            if header_name(claim.id()) != name {
                return Err(invalid("volume snapshot pending claim filename differs").into());
            }
            claim.validate(&self.root, scope, claim.id())
        })
    }

    fn claim(&self, scope: &Scope, id: Uuid) -> Result<Option<Claim>> {
        let claim: Option<Claim> = scope.read(&header_name(id))?;
        if let Some(claim) = &claim {
            claim.validate(&self.root, scope, id)?;
        }
        Ok(claim)
    }

    fn header(&self, scope: &Scope, id: Uuid) -> Result<Header> {
        match self.claim(scope, id)? {
            Some(Claim::Capture(header)) => Ok(*header),
            Some(Claim::Closed(_)) => Err(ApiError::new(
                ErrorCode::InvalidState,
                "volume snapshot capture was closed before reservation",
            )
            .into()),
            None => Err(invalid("original volume snapshot header is absent").into()),
        }
    }

    fn recover_record(&self, scope: &Scope, header: &Header) -> Result<()> {
        let id = header.id();
        let expected = record_name(id);
        scope.recover(&[&expected], |name, bytes| {
            let record: Record = serde_json::from_slice(bytes)?;
            record.validate(&self.root)?;
            if name != expected
                || record.header != *header
                || scope.identity(&header_name(id))? != record.guard
            {
                return Err(
                    invalid("pending volume snapshot record crosses its original claim").into(),
                );
            }
            Ok(())
        })
    }

    fn inventory(&self) -> Result<(u32, u64, usize)> {
        let (mut active, mut total, mut history) = (0u32, 0u64, 0usize);
        for scope in self.root.scopes()? {
            self.recover_headers(&scope)?;
            let ids = scope
                .names("snapshot-", ".lock")?
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>();
            if scope
                .names("snapshot-", ".json")?
                .iter()
                .any(|id| !ids.contains(id))
            {
                return Err(invalid("volume snapshot record has no original claim").into());
            }
            for id in ids {
                history = history
                    .checked_add(1)
                    .filter(|n| *n <= MAX_HISTORY)
                    .ok_or_else(|| invalid("volume snapshot history exceeds its bound"))?;
                let claim = self
                    .claim(&scope, id)?
                    .ok_or_else(|| invalid("original volume snapshot claim disappeared"))?;
                let Claim::Capture(header) = claim else {
                    continue;
                };
                if load(&self.root, &scope, &header)?
                    .is_some_and(|r| r.phase == VolumeSnapshotPhase::Collected)
                {
                    continue;
                }
                active += 1;
                total = total
                    .checked_add(header.validate(&self.root)?)
                    .ok_or_else(|| invalid("volume snapshot quota totals overflowed"))?;
            }
        }
        Ok((active, total, history))
    }

    /// Reserve the original operation and its entire logical byte budget before
    /// sending a guest freeze. Original IDs (including tombstones) never replay.
    pub fn reserve(&self, intent: VolumeSnapshotIntent) -> Result<VolumeSnapshotCapture> {
        let header = Header {
            format: 1,
            store: self.root.store(),
            intent,
            producer: Actor::current()?,
        };
        let bytes = header.validate(&self.root)?;
        let _quota = self.root.quota(true)?;
        let (active, total, history) = self.inventory()?;
        let id = header.id();
        let scope = self.root.scope(id)?;
        if scope.exists(&header_name(id))? {
            return Err(invalid(
                "volume snapshot capture was already claimed; inspect the original",
            )
            .into());
        }
        claim::require_empty(&scope, id)?;
        if history >= MAX_HISTORY
            || active >= self.policy.max_captures
            || total
                .checked_add(bytes)
                .is_none_or(|next| next > self.policy.max_bytes)
        {
            return Err(invalid("volume snapshot store quota exceeded").into());
        }
        let (guard, identity) = scope.mutex(&header_name(id), &header, None)?;
        let guard = crate::file_lock::ProcessLock::held(guard);
        let record = Record::new(header, identity);
        record.validate(&self.root)?;
        scope.write(&record_name(id), &record, false)?;
        Ok(VolumeSnapshotCapture {
            root: self.root.clone(),
            guard,
            record,
        })
    }

    pub fn inspect(&self, capture: Uuid) -> Result<VolumeSnapshotStatus> {
        let _quota = self.root.quota(false)?;
        let scope = self.root.scope(capture)?;
        let header = self.header(&scope, capture)?;
        if let Some(state) = load(&self.root, &scope, &header)? {
            return state.status();
        }
        // A committed mutex without its state is still an original reservation.
        Record::new(header, scope.identity(&header_name(capture))?).status()
    }

    pub fn intent(&self, capture: Uuid) -> Result<Option<VolumeSnapshotIntent>> {
        let _quota = self.root.quota(false)?;
        let scope = self.root.scope(capture)?;
        match self.claim(&scope, capture)? {
            Some(Claim::Capture(header)) => Ok(Some(header.intent)),
            Some(Claim::Closed(_)) => Err(ApiError::new(
                ErrorCode::InvalidState,
                "volume snapshot capture was closed before reservation",
            )
            .into()),
            None => Ok(None),
        }
    }

    /// Adopt the original journal only after its mutex can be acquired and its
    /// producer is either this exact process or positively stopped. A lost copy
    /// cannot be repeated because the original disk point is no longer known.
    pub fn reopen_capture(&self, capture: Uuid) -> Result<VolumeSnapshotCapture> {
        let _quota = self.root.quota(true)?;
        let scope = self.root.scope(capture)?;
        self.recover_headers(&scope)?;
        let header = self.header(&scope, capture)?;
        self.recover_record(&scope, &header)?;
        let old = load(&self.root, &scope, &header)?;
        let identity = scope.identity(&header_name(capture))?;
        let (guard, identity) = scope.mutex(&header_name(capture), &header, Some(&identity))?;
        let guard = crate::file_lock::ProcessLock::held(guard);
        header.producer.stopped_or_current()?;
        let state = load(&self.root, &scope, &header)?;
        if old != state {
            return Err(
                invalid("volume snapshot original journal changed during reconciliation").into(),
            );
        }
        let record = if let Some(state) = state {
            state
        } else {
            // No freeze can have been dispatched without its durable record.
            let mut closed = Record::new(header, identity);
            closed.phase = VolumeSnapshotPhase::Failed;
            closed.validate(&self.root)?;
            scope.write(&record_name(capture), &closed, false)?;
            closed
        };
        drop(_quota);
        let mut session = VolumeSnapshotCapture {
            root: self.root.clone(),
            guard,
            record,
        };
        match session.record.phase {
            VolumeSnapshotPhase::Capturing => session.abandon()?,
            VolumeSnapshotPhase::Publishing => {
                let mut settled = session.record.clone();
                let publication = settled
                    .publication
                    .as_ref()
                    .ok_or_else(|| invalid("original publishing volume snapshot lacks receipts"))?;
                settled.phase = if publication.recovered_complete(&scope)? {
                    VolumeSnapshotPhase::Captured
                } else {
                    VolumeSnapshotPhase::Failed
                };
                session.save(settled)?;
            }
            _ => {}
        }
        Ok(session)
    }

    pub fn read(&self, expected: &VolumeSnapshotReference) -> Result<VolumeSnapshotReadLease> {
        if expected.installation != self.root.installation()
            || expected.capture.is_nil()
            || !sha(&expected.manifest_sha256)
        {
            return Err(
                invalid("volume snapshot read reference differs from its installation").into(),
            );
        }
        let _quota = self.root.quota(true)?;
        let scope = self.root.scope(expected.capture)?;
        let header = self.header(&scope, expected.capture)?;
        self.recover_record(&scope, &header)?;
        let state = load(&self.root, &scope, &header)?
            .ok_or_else(|| invalid("volume snapshot publication is unconfirmed"))?;
        if state.phase != VolumeSnapshotPhase::Ready {
            return Err(invalid("volume snapshot is not ready for restore").into());
        }
        let guard = scope.shared_mutex(&header_name(expected.capture), &header, &state.guard)?;
        let guard = crate::file_lock::ProcessLock::held(guard);
        if load(&self.root, &scope, &header)?.as_ref() != Some(&state) {
            return Err(invalid("volume snapshot record changed while pinning restore").into());
        }
        let publication = state
            .publication
            .ok_or_else(|| invalid("volume snapshot ready receipt absent"))?;
        if &publication.reference != expected {
            return Err(invalid(
                "volume snapshot read manifest differs from its original reference",
            )
            .into());
        }
        let disks = publication
            .all_files(&scope)?
            .ok_or_else(|| invalid("volume snapshot ready file set is incomplete"))?;
        Ok(VolumeSnapshotReadLease {
            root: self.root.clone(),
            _guard: guard,
            publication,
            disks,
        })
    }

    pub fn collect(&self, capture: Uuid) -> Result<VolumeSnapshotStatus> {
        self.reopen_capture(capture)?.collect()
    }
}

impl VolumeSnapshotCapture {
    pub fn intent(&self) -> &VolumeSnapshotIntent {
        &self.record.header.intent
    }

    pub fn status(&self) -> Result<VolumeSnapshotStatus> {
        self.record.status()
    }

    fn original_scope(&self) -> Result<Scope> {
        let scope = self.root.scope(self.record.header.id())?;
        if BackingIdentity::of(self.guard.file())? != self.record.guard
            || load(&self.root, &scope, &self.record.header)?.as_ref() != Some(&self.record)
        {
            return Err(invalid("volume snapshot original session is no longer current").into());
        }
        Ok(scope)
    }

    fn save(&mut self, next: Record) -> Result<()> {
        next.validate(&self.root)?;
        if next.header != self.record.header || next.guard != self.record.guard {
            return Err(invalid("volume snapshot record owner changed during transition").into());
        }
        self.original_scope()?
            .write(&record_name(next.header.id()), &next, true)?;
        self.record = next;
        Ok(())
    }

    /// Persist the original guest freeze dispatch boundary before sending it.
    pub fn begin(&mut self) -> Result<()> {
        if self.record.phase != VolumeSnapshotPhase::Reserved {
            return Err(invalid("volume snapshot freeze cannot be dispatched twice").into());
        }
        let mut next = self.record.clone();
        next.phase = VolumeSnapshotPhase::Capturing;
        next.control.freeze_dispatched = true;
        self.save(next)
    }

    pub fn pause_dispatched(&mut self, frozen: GuestVolumeBarrierInfo) -> Result<()> {
        if self.record.phase != VolumeSnapshotPhase::Capturing
            || self.record.control.pause_dispatched
        {
            return Err(invalid(
                "volume snapshot pause dispatch differs from the original attempt",
            )
            .into());
        }
        self.record.validate_frozen(&frozen)?;
        let mut next = self.record.clone();
        next.control.pause_dispatched = true;
        next.frozen = Some(frozen);
        self.save(next)
    }

    /// The caller must independently observe the exact VMM in Paused state.
    pub fn pause_observed(&mut self) -> Result<()> {
        if self.record.phase != VolumeSnapshotPhase::Capturing
            || !self.record.control.pause_dispatched
            || self.record.control.pause_observed
        {
            return Err(
                invalid("volume snapshot original pause observation is out of order").into(),
            );
        }
        let mut next = self.record.clone();
        next.control.pause_observed = true;
        self.save(next)
    }

    pub fn capture(&mut self, sources: &[File], policy: VolumeSnapshotCopyPolicy) -> Result<()> {
        self.capture_observed(sources, policy, |_| {})
    }

    fn capture_observed(
        &mut self,
        sources: &[File],
        policy: VolumeSnapshotCopyPolicy,
        after_link: impl FnMut(usize),
    ) -> Result<()> {
        if self.record.phase != VolumeSnapshotPhase::Capturing
            || !self.record.control.pause_observed
        {
            return Err(invalid(
                "volume snapshot copy requires the original confirmed paused source",
            )
            .into());
        }
        let scope = self.original_scope()?;
        let frozen = self
            .record
            .frozen
            .clone()
            .ok_or_else(|| invalid("volume snapshot original freeze absent"))?;
        let draft = VolumeSnapshotDraft::capture(
            self.record.header.intent.clone(),
            frozen,
            sources,
            scope.descriptor(),
            policy,
        )?;
        let (publication, files) = Publication::stamp(&self.root, &scope, draft)?;
        let mut next = self.record.clone();
        next.phase = VolumeSnapshotPhase::Publishing;
        next.publication = Some(publication);
        // Every exact object receipt is durable before the first name exists.
        self.save(next)?;
        let scope = self.original_scope()?;
        self.record
            .publication
            .as_ref()
            .expect("durable candidate receipt")
            .link(&scope, &files, after_link)?;
        let mut next = self.record.clone();
        next.phase = VolumeSnapshotPhase::Captured;
        self.save(next)
    }

    /// Close publication before any source recovery. Partial links remain
    /// owned by the journal and continue to reserve quota until collection.
    pub fn abandon(&mut self) -> Result<()> {
        self.abandon_after("original volume snapshot production stopped before completion".into())
    }

    pub(crate) fn abandon_after(&mut self, error: String) -> Result<()> {
        if !matches!(
            self.record.phase,
            VolumeSnapshotPhase::Reserved
                | VolumeSnapshotPhase::Capturing
                | VolumeSnapshotPhase::Publishing
                | VolumeSnapshotPhase::Captured
        ) {
            return Err(invalid(
                "volume snapshot cannot close its original producer at this phase",
            )
            .into());
        }
        let mut next = self.record.clone();
        next.phase = VolumeSnapshotPhase::Failed;
        next.failure = Some(if error.is_empty() {
            "original capture is unconfirmed".into()
        } else {
            error.chars().take(512).collect()
        });
        self.save(next)
    }

    /// The lifecycle manager calls this only after re-observing the original
    /// collected VM, supervisor, cgroups, mount aliases and attachment leases.
    /// Source absence closes an interrupted capture; it never fabricates thaw.
    pub(crate) fn close_collected_source(
        &mut self,
        source: &crate::checkpoint::CaptureIdentity,
    ) -> Result<()> {
        if source != &self.record.header.intent.source {
            return Err(invalid(
                "collected volume snapshot source differs from the original operation",
            )
            .into());
        }
        if self.record.collected_source.as_ref() == Some(source) {
            return Ok(());
        }
        let mut next = self.record.clone();
        if !matches!(
            next.phase,
            VolumeSnapshotPhase::Ready
                | VolumeSnapshotPhase::Collecting
                | VolumeSnapshotPhase::Collected
        ) {
            next.phase = VolumeSnapshotPhase::Failed;
            next.failure.get_or_insert_with(|| {
                "original volume snapshot source was collected before thaw confirmation".into()
            });
        }
        next.collected_source = Some(source.clone());
        self.save(next)
    }

    pub fn resume_started(&mut self) -> Result<()> {
        if !matches!(
            self.record.phase,
            VolumeSnapshotPhase::Captured | VolumeSnapshotPhase::Failed
        ) || !self.record.control.freeze_dispatched
            || self.record.control.resume_started
        {
            return Err(invalid(
                "volume snapshot source recovery is already spent or not yet closed",
            )
            .into());
        }
        let mut next = self.record.clone();
        next.control.resume_started = true;
        self.save(next)
    }

    /// Only an authenticated response from the original guest can settle a
    /// dispatched fence. Capture cannot become Ready as a side effect of Drop.
    pub fn confirm_source_thawed(
        &mut self,
        thawed: GuestVolumeBarrierInfo,
    ) -> Result<VolumeSnapshotStatus> {
        if !self.record.control.resume_started {
            return Err(invalid("volume snapshot has no original resume intent").into());
        }
        self.record.validate_thawed(&thawed)?;
        let scope = self.original_scope()?;
        if self.record.thawed.as_ref() == Some(&thawed) {
            return self.record.status();
        }
        if self.record.thawed.is_some()
            || !matches!(
                self.record.phase,
                VolumeSnapshotPhase::Captured | VolumeSnapshotPhase::Failed
            )
        {
            return Err(invalid("volume snapshot original source recovery differs").into());
        }
        let mut next = self.record.clone();
        next.thawed = Some(thawed);
        if next.phase == VolumeSnapshotPhase::Captured {
            let publication = next
                .publication
                .as_ref()
                .ok_or_else(|| invalid("volume snapshot publication absent"))?;
            next.phase = if publication.all_files(&scope)?.is_some() {
                VolumeSnapshotPhase::Ready
            } else {
                VolumeSnapshotPhase::Failed
            };
        }
        self.save(next)?;
        self.record.status()
    }

    fn collect(&mut self) -> Result<VolumeSnapshotStatus> {
        if self.record.phase == VolumeSnapshotPhase::Reserved {
            self.abandon()?;
        }
        if !self.record.source_released()
            || !matches!(
                self.record.phase,
                VolumeSnapshotPhase::Ready
                    | VolumeSnapshotPhase::Failed
                    | VolumeSnapshotPhase::Collecting
                    | VolumeSnapshotPhase::Collected
            )
        {
            return Err(invalid(
                "volume snapshot source release or collection boundary is unconfirmed",
            )
            .into());
        }
        let scope = self.original_scope()?;
        if self.record.phase != VolumeSnapshotPhase::Collected {
            let mut next = self.record.clone();
            next.phase = VolumeSnapshotPhase::Collecting;
            self.save(next)?;
            if let Some(publication) = &self.record.publication {
                publication.collect(&scope)?;
            }
        }
        for slot in 0..self.record.header.intent.slots.len() {
            if scope.exists(&object_name(self.record.header.id(), slot))? {
                return Err(
                    invalid("volume snapshot original output absence is unconfirmed").into(),
                );
            }
        }
        if self.record.phase != VolumeSnapshotPhase::Collected {
            let mut next = self.record.clone();
            next.phase = VolumeSnapshotPhase::Collected;
            self.save(next)?;
        }
        self.record.status()
    }
}

#[cfg(test)]
mod tests;
