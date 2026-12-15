//! Each ordinary continuation and each explicit branch has one durable launch claim.
use super::*;
use crate::control::{
    GuestAuthorityInfo, GuestAuthorityTransfer, GuestBarrierInfo, GuestBarrierPhase,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RestoreIntent {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fork: bool,
    pub reference: CheckpointReference,
    pub runtime: CheckpointRuntime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rootfs_origin: Option<crate::rootfs::RootfsOrigin>,
    pub restoration: Uuid,
    pub sandbox: Uuid,
    pub generation: Uuid,
    pub destination: Destination,
}
impl RestoreIntent {
    fn branch(&self) -> Option<Uuid> {
        self.fork.then_some(self.restoration)
    }
    fn witness(&self) -> Uuid {
        self.branch().unwrap_or(self.reference.capture)
    }
    fn digest(&self) -> Result<String> {
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self)?)))
    }
    fn validate(&self, record: &Record, root: &Root) -> Result<()> {
        if self.restoration.is_nil()
            || self.sandbox.is_nil()
            || self.generation.is_nil()
            || self.generation == record.intent.source.source_generation
            || self.sandbox == record.intent.source.sandbox
            || record.reference.as_ref() != Some(&self.reference)
            || self.runtime != record.intent.runtime
            || self.rootfs_origin != record.intent.rootfs_origin
        {
            return Err(invalid("restore identity, reference or runtime differs").into());
        }
        self.destination
            .validate(self.generation, &root.path, &record.intent.source_directory)
    }
    fn transfer(&self, record: &Record) -> GuestAuthorityTransfer {
        GuestAuthorityTransfer {
            source_generation: record.intent.source.source_generation,
            target_generation: self.generation,
            barrier: record.intent.barrier,
            restoration: self.restoration,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RestorePhase {
    Claimed,
    Allocated,
    Launching,
    Tracked,
    Transferred,
    Activated,
    Failed,
    Closed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RestoreOutcome {
    Pending,
    Activated,
    Failed,
    Unconfirmed,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Restoration {
    intent: RestoreIntent,
    producer: Writer,
    mutex: Identity,
    phase: RestorePhase,
    outcome: RestoreOutcome,
    producer_settled: bool,
    launch_intent: bool,
    directory: Option<SourceDirectory>,
    writer: Option<Writer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native_collection: Option<crate::lifecycle::CollectedNativeRestore>,
    error: Option<String>,
}
impl Restoration {
    pub(super) fn validate(&self, record: &Record, root: &Root) -> Result<()> {
        self.intent.validate(record, root)?;
        self.producer.validate()?;
        root.continuation_mutex(self.intent.witness(), &self.mutex, &self.intent.digest()?)?;
        if record.outcome != Outcome::Ready
            || self.producer.context != record.intent.writer.context
                && record.released_to.as_ref() != Some(&self.producer.context)
            || self.producer.process.uid != 0
            || self.error.as_ref().is_some_and(|s| s.len() > 2048)
            || self.producer_settled
                && !matches!(
                    self.outcome,
                    RestoreOutcome::Activated | RestoreOutcome::Failed
                )
            || self.launch_intent && self.directory.is_none()
            || self.writer.is_some() && !self.launch_intent
            || matches!(
                self.phase,
                RestorePhase::Tracked | RestorePhase::Transferred | RestorePhase::Activated
            ) && self.writer.is_none()
            || self.phase == RestorePhase::Activated && self.outcome != RestoreOutcome::Activated
            || self.phase == RestorePhase::Closed && self.outcome == RestoreOutcome::Pending
            || self.native_collection.is_some()
                && (self.phase != RestorePhase::Closed
                    || !self.launch_intent
                    || self.writer.is_some())
            || self.phase == RestorePhase::Closed
                && self.launch_intent
                && self.writer.is_none()
                && self.native_collection.is_none()
            || self.outcome == RestoreOutcome::Activated
                && (!self.producer_settled || self.error.is_some())
        {
            return Err(invalid("restore durable phase/producer binding differs").into());
        }
        if let Some(directory) = &self.directory {
            self.intent.destination.matches(directory)?;
            directory.validate(self.intent.generation, &root.path)?;
        }
        if let Some(writer) = &self.writer {
            writer.validate()?;
            if writer.context != self.producer.context
                || writer.process.executable_sha256 != self.intent.runtime.firecracker_sha256
                || writer.process.uid != record.intent.writer.process.uid
            {
                return Err(invalid("restore VMM writer identity differs").into());
            }
        }
        if let Some(proof) = &self.native_collection {
            proof.matches(&self.intent, &self.producer.process)?;
            if !proof.directory().context_matches(
                &self.producer.context.boot,
                self.producer.context.namespace_device,
                self.producer.context.namespace_inode,
            ) {
                return Err(invalid("native collected producer observer context differs").into());
            }
            self.directory
                .as_ref()
                .ok_or_else(|| invalid("native collection original directory absent"))?
                .matches_collected(proof.directory())?;
        }
        Ok(())
    }
    pub(super) fn active_bytes(&self, disk: u64) -> u64 {
        // Capture already reserves two RAM/state copies. A target additionally
        // needs its own mutable drive rather than the sole retained drive copy.
        if self.closed() { 0 } else { disk }
    }
    pub(super) fn closed(&self) -> bool {
        self.phase == RestorePhase::Closed
    }
    fn target_absent(&self) -> Result<()> {
        if let Some(writer) = &self.writer {
            writer.require_absent()?;
        } else if self.launch_intent {
            let proof = self.native_collection.as_ref().ok_or_else(|| {
                invalid("restore launch lacks an acknowledged VMM writer; absence is unconfirmed")
            })?;
            proof.require_absent()?;
        }
        self.intent.destination.require_absent()?;
        if let Some(directory) = &self.directory {
            directory.require_absent()?;
        }
        Ok(())
    }
}

impl Record {
    fn target(&self, branch: Option<Uuid>) -> Option<&Restoration> {
        match branch {
            Some(id) => self.forks.iter().find(|r| r.intent.restoration == id),
            None => self.restoration.as_ref(),
        }
    }
    fn target_mut(&mut self, branch: Option<Uuid>) -> Option<&mut Restoration> {
        match branch {
            Some(id) => self.forks.iter_mut().find(|r| r.intent.restoration == id),
            None => self.restoration.as_mut(),
        }
    }
    pub(super) fn validate_forks(&self, root: &Root) -> Result<()> {
        if self.forks.len() > 64 || self.restoration.as_ref().is_some_and(|r| r.intent.fork) {
            return Err(invalid("invalid continuation catalog").into());
        }
        if self.forks.is_empty() {
            return Ok(());
        }
        let mut ids = std::collections::HashSet::new();
        ids.insert(self.intent.source.capture);
        for branch in self.forks.iter().chain(self.restoration.iter()) {
            let intent = &branch.intent;
            if ![intent.sandbox, intent.restoration, intent.generation]
                .into_iter()
                .all(|id| ids.insert(id))
            {
                return Err(invalid("branch reuses an identity").into());
            }
        }
        for branch in &self.forks {
            if !branch.intent.fork || self.phase == Phase::Collected && !branch.closed() {
                return Err(invalid("fork ownership or collection proof differs").into());
            }
            branch.validate(self, root)?;
        }
        Ok(())
    }
    // During concurrent restores, siblings may progress independently. All original
    // capture fields, including the immutable content receipts, must still match.
    fn same_source(&self, other: &Self) -> Result<bool> {
        let without = |r: &Self| {
            let mut value = r.clone();
            value.restoration = None;
            value.forks.clear();
            serde_json::to_vec(&value)
        };
        Ok(without(self)? == without(other)?)
    }
}

pub(crate) enum RestoreAdmission {
    Existing(serde_json::Value),
    Granted(Box<RestoreSession>),
}
pub(crate) struct RestoreSession {
    store: CheckpointStore,
    _lease: crate::file_lock::ProcessLock,
    _continuation_lease: crate::file_lock::ProcessLock,
    branch: Option<Uuid>,
    record: Record,
}
struct NativeClose<'a> {
    intent: &'a RestoreIntent,
    producer: &'a crate::lifecycle::ProcessIdentity,
    collected: Option<&'a crate::lifecycle::CollectedNativeRestore>,
}
impl CheckpointStore {
    pub(crate) fn require_fresh_native_target(
        &self,
        reference: &CheckpointReference,
    ) -> Result<()> {
        let _quota = self.root.quota(false)?;
        let record: Record = self.root.json(&record_name(reference.capture))?;
        record.validate(&self.root)?;
        if record.reference.as_ref() != Some(reference)
            || record.phase != Phase::Ready
            || record.restoration.is_some()
        {
            return Err(goldenhoop_protocol::ApiError::new(
                goldenhoop_protocol::ErrorCode::Conflict,
                "checkpoint continuation already has an immutable target or is not Ready",
            )
            .into());
        }
        self.root.job_mutex(
            reference.capture,
            &record.mutex,
            &record.intent.digest()?,
            false,
        )?;
        Ok(())
    }
    pub(crate) fn close_native_restore(
        &self,
        intent: &RestoreIntent,
        producer: &crate::lifecycle::ProcessIdentity,
        collected: Option<&crate::lifecycle::CollectedNativeRestore>,
    ) -> Result<serde_json::Value> {
        self.close_restore_inner(
            intent.reference.capture,
            Some(NativeClose {
                intent,
                producer,
                collected,
            }),
        )
    }

    pub(crate) fn claim_restore(&self, intent: RestoreIntent) -> Result<RestoreAdmission> {
        let id = intent.reference.capture;
        let quota = self.root.producer_quota()?;
        self.root.recover_capture(id)?;
        let record: Record = self.root.json(&record_name(id))?;
        record.validate(&self.root)?;
        intent.validate(&record, &self.root)?;
        self.root
            .job_mutex(id, &record.mutex, &record.intent.digest()?, false)?;
        let branch = intent.branch();
        if let Some(original) = record.target(branch) {
            if original.intent != intent {
                return Err(goldenhoop_protocol::ApiError::new(
                    goldenhoop_protocol::ErrorCode::Conflict,
                    "checkpoint continuation already has a different immutable target",
                )
                .into());
            }
            return Ok(RestoreAdmission::Existing(serde_json::to_value(original)?));
        }
        if record.phase != Phase::Ready
            || record.restoration.is_some()
            || (branch.is_some() && record.forks.len() >= 64)
        {
            return Err(invalid("restore requires Ready content").into());
        }
        let lease = self
            .root
            .job_lock(id, &record.mutex, &record.intent.digest()?, false)?;
        drop(quota);
        self.root.verify_objects(&record.objects)?;
        let _quota = self.root.producer_quota()?;
        self.root.current()?;
        let actual: Record = self.root.json(&record_name(id))?;
        if !actual.same_source(&record)?
            || actual.restoration.is_some()
            || actual.target(branch).is_some()
            || (branch.is_some() && actual.forks.len() >= 64)
        {
            return Err(invalid("restore capture preimage changed").into());
        }
        actual.validate(&self.root)?;
        let record = actual;
        record.require_retired_source()?;
        intent.destination.require_absent()?;
        let records = self.root.records()?;
        if records
            .iter()
            .flat_map(|r| r.restoration.iter().chain(&r.forks))
            .any(|r| {
                r.intent.restoration == intent.restoration
                    || r.intent.generation == intent.generation
                    || r.intent.sandbox == intent.sandbox
            })
        {
            return Err(invalid("restore operation or target identifier already consumed").into());
        }
        let needed = if intent.fork {
            record.fork_bytes()?
        } else {
            record.intent.disk_bytes
        };
        let bytes = records.iter().try_fold(needed, |sum, r| -> Result<u64> {
            sum.checked_add(r.active_bytes()?)
                .ok_or_else(|| invalid("restore quota overflows").into())
        })?;
        if bytes > self.policy.max_bytes {
            return Err(goldenhoop_protocol::ApiError::new(
                goldenhoop_protocol::ErrorCode::QuotaExceeded,
                "restore target disk capacity is reserved",
            )
            .into());
        }
        let (continuation_lease, mutex) = self
            .root
            .new_continuation(intent.witness(), &intent.digest()?)?;
        let mut next = record;
        let fresh = Restoration {
            intent,
            producer: Writer::current()?,
            mutex,
            phase: RestorePhase::Claimed,
            outcome: RestoreOutcome::Pending,
            producer_settled: false,
            launch_intent: false,
            directory: None,
            writer: None,
            native_collection: None,
            error: None,
        };
        if branch.is_some() {
            next.forks.push(fresh);
        } else {
            next.restoration = Some(fresh);
        }
        next.validate(&self.root)?;
        metadata::atomic_json(&self.root.path.join(record_name(id)), &next)?;
        // The shared content lease excludes collection throughout the launch.
        Ok(RestoreAdmission::Granted(Box::new(RestoreSession {
            store: CheckpointStore {
                root: self.root.duplicate()?,
                policy: self.policy.clone(),
            },
            _lease: lease,
            _continuation_lease: continuation_lease,
            branch,
            record: next,
        })))
    }

    pub(crate) fn close_restore(&self, id: Uuid) -> Result<serde_json::Value> {
        self.close_restore_inner(id, None)
    }
    fn close_restore_inner(
        &self,
        id: Uuid,
        native: Option<NativeClose<'_>>,
    ) -> Result<serde_json::Value> {
        let _quota = self.root.producer_quota()?;
        self.root.recover_capture(id)?;
        let mut record: Record = self.root.json(&record_name(id))?;
        record.validate(&self.root)?;
        let branch = native.as_ref().and_then(|n| n.intent.branch());
        if let Some(NativeClose {
            intent, producer, ..
        }) = &native
        {
            match record.target(branch) {
                None => return Ok(serde_json::json!({"owned_restoration":false})),
                Some(original) if original.intent != **intent => {
                    return Ok(serde_json::json!({"owned_restoration":false}));
                }
                Some(original) if original.producer.process != **producer => {
                    return Err(invalid("native restoration original supervisor differs").into());
                }
                Some(_) => (),
            }
        }
        let _lease = self
            .root
            .job_lock(id, &record.mutex, &record.intent.digest()?, false)?;
        let binding = record
            .target(branch)
            .ok_or_else(|| invalid("restore claim absent"))?;
        let continuation = self.root.continuation_mutex(
            binding.intent.witness(),
            &binding.mutex,
            &binding.intent.digest()?,
        )?;
        fs2::FileExt::try_lock_exclusive(&continuation)?;
        let _continuation = crate::file_lock::ProcessLock::held(continuation);
        let restoration = record
            .target_mut(branch)
            .ok_or_else(|| invalid("restore claim absent"))?;
        if !restoration.closed() {
            if !restoration.producer_settled {
                restoration.producer.require_absent()?;
            }
            if restoration.launch_intent
                && restoration.writer.is_none()
                && let Some(NativeClose {
                    intent,
                    producer,
                    collected: Some(proof),
                }) = &native
            {
                proof.matches(intent, producer)?;
                proof.require_absent()?;
                restoration
                    .directory
                    .as_ref()
                    .ok_or_else(|| invalid("native restore original directory absent"))?
                    .matches_collected(proof.directory())?;
                restoration.native_collection = Some((*proof).clone());
            }
            restoration.target_absent()?;
            if restoration.outcome == RestoreOutcome::Pending {
                restoration.outcome = RestoreOutcome::Unconfirmed;
            }
            restoration.phase = RestorePhase::Closed;
            record.validate(&self.root)?;
            metadata::atomic_json(&self.root.path.join(record_name(id)), &record)?;
        }
        record
            .target(branch)
            .expect("restore claim")
            .target_absent()?;
        Ok(
            serde_json::json!({"capture":id,"target_absent":true,"target_reserved_bytes":0,"restoration":record.target(branch)}),
        )
    }
}
impl RestoreSession {
    fn state(&self) -> &Restoration {
        self.record.target(self.branch).expect("owned restoration")
    }
    pub(crate) fn intent(&self) -> &RestoreIntent {
        &self.state().intent
    }
    pub(crate) fn manifest(&self) -> &CheckpointManifest {
        self.record.manifest.as_ref().expect("Ready manifest")
    }
    pub(crate) fn transfer(&self) -> GuestAuthorityTransfer {
        self.intent().transfer(&self.record)
    }
    pub(crate) fn source_absent(&self) -> Result<()> {
        self.record.require_retired_source()
    }
    pub(crate) fn verify_runtime(&self, mut current: CheckpointRuntime) -> Result<()> {
        self.source_absent()?;
        if self.record.released_to.is_some() {
            // Recompute the original fingerprint using this CPU and the original
            // observer context. The transfer receipt authorizes only the boot change.
            current.host_compatibility_sha256 =
                compatibility_for(&self.record.intent.writer.context)?;
        }
        if current != self.manifest().runtime {
            return Err(invalid("checkpoint runtime or CPU is incompatible").into());
        }
        Ok(())
    }
    pub(crate) fn sibling_backings(&self) -> Vec<std::path::PathBuf> {
        if self.branch.is_none() {
            return Vec::new();
        }
        self.record
            .forks
            .iter()
            .filter(|r| {
                r.intent.branch() != self.branch
                    && r.outcome == RestoreOutcome::Activated
                    && !r.closed()
            })
            .map(|r| {
                r.intent
                    .destination
                    .path()
                    .join("j/firecracker")
                    .join(r.intent.generation.to_string())
                    .join("root/restore/memory")
            })
            .collect()
    }

    pub(crate) fn files(&self) -> Result<CheckpointFiles> {
        self.store.root.verify_objects(&self.record.objects)
    }
    fn save(&mut self, next: Restoration) -> Result<()> {
        let _quota = self.store.root.producer_quota()?;
        let actual: Record = self
            .store
            .root
            .json(&record_name(self.record.intent.source.capture))?;
        actual.validate(&self.store.root)?;
        if !actual.same_source(&self.record)?
            || serde_json::to_vec(&actual.target(self.branch))?
                != serde_json::to_vec(&Some(self.state()))?
            || self.state().producer != Writer::current()?
        {
            return Err(invalid("restore producer or durable preimage differs").into());
        }
        let mut record = actual;
        *record
            .target_mut(self.branch)
            .ok_or_else(|| invalid("restoration disappeared"))? = next;
        record.validate(&self.store.root)?;
        metadata::atomic_json(
            &self
                .store
                .root
                .path
                .join(record_name(record.intent.source.capture)),
            &record,
        )?;
        self.record = record;
        Ok(())
    }
    pub(crate) fn allocated(&mut self) -> Result<()> {
        if self.state().phase != RestorePhase::Claimed {
            return Err(invalid("restore target allocation cannot be replayed").into());
        }
        let mut next = self.state().clone();
        next.directory = Some(next.intent.destination.acknowledge()?);
        next.phase = RestorePhase::Allocated;
        self.save(next)
    }
    pub(crate) fn launching(&mut self) -> Result<()> {
        if self.state().phase != RestorePhase::Allocated {
            return Err(invalid("restore launch has no original allocation").into());
        }
        let mut next = self.state().clone();
        next.directory
            .as_ref()
            .expect("target directory")
            .require_present()?;
        next.launch_intent = true;
        next.phase = RestorePhase::Launching;
        self.save(next)
    }
    pub(crate) fn tracked(&mut self, pid: u32) -> Result<()> {
        if self.state().phase != RestorePhase::Launching {
            return Err(invalid("restore VMM tracking is out of order").into());
        }
        let mut next = self.state().clone();
        next.writer = Some(Writer::observe(pid)?);
        next.phase = RestorePhase::Tracked;
        self.save(next)
    }
    pub(crate) fn transferred(&mut self, info: &GuestAuthorityInfo) -> Result<()> {
        if self.state().phase != RestorePhase::Tracked {
            return Err(invalid("restore authority transition has no tracked target").into());
        }
        info.validate_frozen(&self.transfer()).map_err(invalid)?;
        self.state()
            .writer
            .as_ref()
            .expect("target writer")
            .require_present()?;
        let mut next = self.state().clone();
        next.phase = RestorePhase::Transferred;
        self.save(next)
    }
    pub(crate) fn activated(&mut self, info: &GuestBarrierInfo) -> Result<()> {
        if self.state().phase != RestorePhase::Transferred {
            return Err(invalid("restore thaw has no authority transition").into());
        }
        info.validate(self.intent().generation, self.record.intent.barrier)
            .map_err(invalid)?;
        if info.phase != GuestBarrierPhase::Resumed {
            return Err(invalid("restore workload thaw is unconfirmed").into());
        }
        self.state()
            .writer
            .as_ref()
            .expect("target writer")
            .require_present()?;
        self.source_absent()?;
        let mut next = self.state().clone();
        next.phase = RestorePhase::Activated;
        next.outcome = RestoreOutcome::Activated;
        next.producer_settled = true;
        self.save(next)
    }
    pub(crate) fn fail(&mut self, error: &str) -> Result<()> {
        let mut next = self.state().clone();
        next.phase = RestorePhase::Failed;
        next.outcome = RestoreOutcome::Failed;
        next.producer_settled = true;
        next.error = Some(error.chars().take(512).collect());
        self.save(next)
    }
}
