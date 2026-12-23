//! One durable reservation for each queued disk, with separate storage
//! accounting and execution lanes. Waiting consumes storage but no copy Pod.
use super::*;
mod native;
use goldenhoop_protocol::capacity::{Caps, MIB, Metric, limit};

#[derive(Default, Serialize, Clone)]
struct Use {
    working_disks: u64,
    snapshots: u64,
    disk_mib: u64,
    copies: u64,
    queued: u64,
}
impl Use {
    fn add(&mut self, v: &CopyView) {
        match v.action {
            CopyAction::Prepare | CopyAction::Restore => self.working_disks += 1,
            CopyAction::Snapshot => self.snapshots += 1,
            CopyAction::SaveVersion => (),
        }
        self.disk_mib = self
            .disk_mib
            .saturating_add(crate::qemu::capacity::provisioned_bytes(v.bytes) / MIB);
        self.copies += u64::from(matches!(
            v.phase,
            Step::Allocating | Step::Copying | Step::Verifying | Step::Cancelling
        ));
        self.queued += u64::from(v.phase == Step::Queued);
    }
    fn check(&self, scope: &str, caps: &Caps, order: &CopyOrder, cost: u64) -> Result<()> {
        use goldenhoop_store::capacity::check;
        if order.action.creates_workspace() {
            check(scope, caps, Metric::WorkingDisks, self.working_disks, 1)?
        }
        if order.action == CopyAction::Snapshot {
            check(scope, caps, Metric::Snapshots, self.snapshots, 1)?
        }
        check(scope, caps, Metric::DiskMib, self.disk_mib, cost)?;
        check(scope, caps, Metric::Copies, 0, 1)
    }
}
#[derive(Default, Serialize)]
struct Ledger {
    global: Use,
    users: BTreeMap<Uuid, Use>,
    templates: BTreeMap<String, Use>,
}

impl Registry {
    pub fn set_copy_budget(&self, budget: Budget) -> Result<()> {
        let mut latest = self
            .copies
            .budget
            .write()
            .map_err(|_| unavailable("Capacity policy unavailable"))?;
        if latest.document.revision <= budget.document.revision
            && latest.observation.as_ref().map(|v| v.sampled_at)
                <= budget.observation.as_ref().map(|v| v.sampled_at)
        {
            *latest = budget;
        }
        Ok(())
    }
    fn plan(&self) -> Result<Budget> {
        self.copies
            .budget
            .read()
            .map_err(|_| unavailable("Capacity policy unavailable"))
            .map(|b| b.clone())
    }
    pub(super) fn current_result(&self, v: &CopyView) -> bool {
        match v.action {
            CopyAction::Prepare | CopyAction::Restore => {
                self.disk_path(v.project).try_exists().unwrap_or(true)
            }
            CopyAction::Snapshot => true,
            CopyAction::SaveVersion => !self
                .record(v.result_id)
                .is_ok_and(|r| r.image.phase == Phase::Cancelled),
        }
    }
    pub(super) fn still_retained(&self, j: &Job) -> Result<bool> {
        Ok(match j.view.phase {
            Step::Ready => self.current_result(&j.view),
            Step::Failed | Step::Deleted | Step::Cancelled => false,
            _ => true,
        })
    }
    fn ledger(&self) -> Result<Ledger> {
        let mut l = Ledger::default();
        for j in self.jobs()? {
            if self.still_retained(&j)? {
                l.global.add(&j.view);
                l.users.entry(j.actor).or_default().add(&j.view);
                l.templates
                    .entry(environment(j.view.image))
                    .or_default()
                    .add(&j.view);
            }
        }
        self.include_native(&mut l)?;
        for d in self.retained_layers()? {
            let add = |u: &mut Use| {
                u.working_disks += 1;
                u.disk_mib = u.disk_mib.saturating_add(d.charge());
                u.snapshots += u64::from(d.mode == super::super::layers::Retain::Memory);
            };
            add(&mut l.global);
            add(l.users.entry(d.actor).or_default());
            add(l.templates.entry(environment(d.image)).or_default());
        }
        Ok(l)
    }
    pub(in crate::qemu) fn admit_layer(&self, d: &super::super::layers::Layer) -> Result<()> {
        use goldenhoop_store::capacity::check;
        let b = self.plan()?;
        b.require_fresh()?;
        let remaining = self.local_budget(&self.list()?)?.unwrap_or_else(|| {
            fs2::available_space(self.root())
                .unwrap_or(0)
                .saturating_sub(16 * GIB)
        });
        if remaining < d.charge().saturating_mul(MIB) {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "Insufficient storage for a retained Windows volume",
            ));
        }
        let held = self.reserved_memory()?;
        if d.ram_mib > 0
            && self
                .cluster
                .config
                .desktop
                .as_ref()
                .is_none_or(|n| held.saturating_add(d.ram_mib) > n.budget)
        {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "Native snapshot storage budget reached",
            ));
        }
        let mut l = self.ledger()?;
        let policy = &b.document.policy;
        let apply = |name: &str, caps: &Caps, used: &Use| -> Result<()> {
            check(name, caps, Metric::WorkingDisks, used.working_disks, 1)?;
            check(name, caps, Metric::DiskMib, used.disk_mib, d.charge())?;
            if d.ram_mib > 0 {
                check(name, caps, Metric::Snapshots, used.snapshots, 1)?
            }
            Ok(())
        };
        apply("global", &policy.global, &l.global)?;
        if let Some(c) = policy.users.get(&d.actor) {
            apply("user", c, l.users.entry(d.actor).or_default())?
        }
        let key = environment(d.image);
        if let Some(c) = policy.templates.get(&key) {
            apply("template", c, l.templates.entry(key).or_default())?
        }
        Ok(())
    }
    /// The administrator sees usage, not another user's file paths or contents.
    pub fn disk_usage(&self) -> Result<Value> {
        serde_json::to_value(self.ledger()?).map_err(|_| invalid("Invalid disk ledger"))
    }
    fn lanes(&self, budget: &Budget) -> u64 {
        limit(
            &budget.automatic,
            Metric::Copies,
            std::thread::available_parallelism().map_or(1, |n| (n.get() as u64 / 4).max(1)),
        )
        .min(limit(
            &budget.document.policy.global,
            Metric::Copies,
            u64::MAX,
        ))
    }
    /// Counts apply to retained results and queued writes. Storage also uses a
    /// fresh filesystem observation while the interprocess registry lock is held.
    pub(super) fn admit_copy(&self, r: &CopyOrder, image: &Image) -> Result<()> {
        let b = self.plan()?;
        b.require_fresh()?;
        let bytes = self.layer_limit(image);
        let cost = bytes.div_ceil(MIB);
        let left = self.local_budget(&self.list()?)?;
        if left.is_some_and(|n| n < bytes) {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "Insufficient free space for an independent disk",
            ));
        }
        let policy = &b.document.policy;
        let l = self.ledger()?;
        l.global.check("global", &policy.global, r, cost)?;
        if let Some(caps) = policy.users.get(&r.actor) {
            l.users
                .get(&r.actor)
                .unwrap_or(&Use::default())
                .check("user", caps, r, cost)?;
        }
        let key = environment(r.image);
        if let Some(caps) = policy.templates.get(&key) {
            l.templates
                .get(&key)
                .unwrap_or(&Use::default())
                .check("template", caps, r, cost)?;
        }
        // External stores without observable capacity need a deliberate upper
        // bound. Never present unknown shared space as unbounded capacity.
        if left.is_none()
            && !policy.global.contains_key(&Metric::DiskMib)
            && l.global.disk_mib.saturating_add(cost) > self.cluster.config.external_budget_mib()
        {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "Configure external disk budget before allocating more storage",
            ));
        }
        if self.lanes(&b) == 0 {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "Disk copy disabled by policy",
            ));
        }
        Ok(())
    }
    pub fn copy_capacity(&self, owner: Uuid, image: &Image) -> Result<Value> {
        let b = self.plan()?;
        let l = self.ledger()?;
        let key = environment(image.id);
        let disk = self.layer_limit(image).div_ceil(MIB).max(1);
        let mut bytes = self
            .local_budget(&self.list()?)?
            .map(|n| n / MIB)
            .unwrap_or_else(|| {
                limit(
                    &b.document.policy.global,
                    Metric::DiskMib,
                    self.cluster.config.external_budget_mib(),
                )
                .saturating_sub(l.global.disk_mib)
            });
        let mut disks = u64::MAX;
        let mut snapshots = u64::MAX;
        let mut copies = self.lanes(&b);
        let empty = Use::default();
        let policy = &b.document.policy;
        for (caps, u) in [
            (Some(&policy.global), &l.global),
            (
                policy.users.get(&owner),
                l.users.get(&owner).unwrap_or(&empty),
            ),
            (
                policy.templates.get(&key),
                l.templates.get(&key).unwrap_or(&empty),
            ),
        ] {
            if let Some(scope) = caps {
                let spare = |k, used| limit(scope, k, u64::MAX).saturating_sub(used);
                disks = disks.min(spare(Metric::WorkingDisks, u.working_disks));
                snapshots = snapshots.min(spare(Metric::Snapshots, u.snapshots));
                bytes = bytes.min(spare(Metric::DiskMib, u.disk_mib));
                copies = copies.min(limit(scope, Metric::Copies, u64::MAX));
            }
        }
        let rooms = if b.require_fresh().is_err() || copies == 0 {
            0
        } else {
            bytes / disk
        };
        Ok(
            json!({"working_disks":rooms.min(disks),"snapshots":rooms.min(snapshots),"available_mib":bytes,
            "unit_mib":disk,"copies":copies,"my_usage":l.users.get(&owner).unwrap_or(&empty)}),
        )
    }
    // Admission is FIFO among runnable tasks. A throttled account must not
    // block an unrelated user even if their request arrived later.
    pub(super) fn start_if_available(&self, job: &mut Job) -> Result<()> {
        let Ok(_admission) = lock(&self.root().join("registry.lock")) else {
            return Ok(());
        };
        let budget = self.plan()?;
        budget.require_fresh()?;
        let mut queued = self.jobs()?;
        let l = self.ledger()?;
        if l.global.copies >= self.lanes(&budget) {
            return Ok(());
        }
        queued.retain(|j| j.view.phase == Step::Queued);
        queued.sort_by_key(|j| (j.view.created_at, j.view.id));
        let policy = &budget.document.policy;
        for next in queued {
            let name = environment(next.view.image);
            if policy.users.get(&next.actor).is_some_and(|caps| {
                l.users.get(&next.actor).map_or(0, |u| u.copies)
                    >= limit(caps, Metric::Copies, u64::MAX)
            }) || policy.templates.get(&name).is_some_and(|caps| {
                l.templates.get(&name).map_or(0, |u| u.copies)
                    >= limit(caps, Metric::Copies, u64::MAX)
            }) {
                continue;
            }
            if job.view.id != next.view.id {
                return Ok(());
            }
            job.view.phase = Step::Allocating;
            job.view.started_at = Some(Utc::now());
            self.commit_job(job)?;
            return Ok(());
        }
        Ok(())
    }

    pub(super) fn failed_attempt(&self, id: Uuid, e: &ApiError) -> Result<bool> {
        let mut j = self.job(id)?;
        if !j.view.active() {
            return Ok(true);
        }
        j.view.attempts = j.view.attempts.saturating_add(1);
        j.view.detail = Some(e.message.clone());
        if j.view.attempts >= 8 {
            j.view.retry_from = Some(j.view.phase);
            j.view.phase = Step::Attention;
        }
        self.commit_job(&j)?;
        Ok(j.view.phase == Step::Attention)
    }
    /// A stalled copy retains the disk fence. Only resume the original intent
    /// after a user has confirmed the operation. Never fabricate a new target.
    pub fn retry_copy(&self, owner: Uuid, id: Uuid) -> Result<CopyView> {
        let _guard = lock(&self.copy_path(id).with_extension("lock"))?;
        let mut j = self.job(id)?;
        if j.actor != owner {
            return Err(missing());
        }
        if j.view.phase != Step::Attention {
            return Err(conflict(
                "Only an interrupted disk operation can be resumed",
            ));
        }
        let next = j.view.retry_from.take().ok_or_else(missing)?;
        if !matches!(
            next,
            Step::Queued
                | Step::Allocating
                | Step::Copying
                | Step::Verifying
                | Step::Cleaning
                | Step::Cancelling
                | Step::Deleting
        ) {
            return Err(missing());
        }
        j.view.phase = next;
        j.view.attempts = 0;
        j.view.retries = j.view.retries.saturating_add(1);
        j.view.detail = None;
        self.commit_job(&j)?;
        drop(_guard);
        self.dispatch(id);
        Ok(j.view)
    }
    /// Failed means any partial target has already been removed. Re-admit
    /// and fence the exact same endpoints with a fresh Kubernetes intent.
    pub fn restart_failed(&self, owner: Uuid, id: Uuid) -> Result<CopyView> {
        let guard = lock(&self.copy_path(id).with_extension("lock"))?;
        let _global = lock(&self.root().join("registry.lock"))?;
        let mut j = self.job(id)?;
        if j.actor != owner {
            return Err(missing());
        }
        let v = &j.view;
        if !v.failed() {
            return Err(conflict("Disk operation is not in a failed state"));
        }
        let _disk = lock(&self.disk_path(v.project).with_extension("lock"))?;
        self.check_disk_idle(v.project)?;
        let order = CopyOrder {
            space: v.space,
            image_version: v.image_version.clone(),
            actor: owner,
            request: id,
            image: v.image,
            action: v.action,
            project: v.project,
            point: v.point,
            generation: v.generation,
            name: v.name.clone(),
        };
        let image = self.selected(&environment(v.image), true)?;
        if !image.admin_only || image.spec.managed || image.spec.os != Guest::Windows {
            return Err(missing());
        }
        if v.action.creates_workspace() && self.disk_path(v.project).try_exists().map_err(io)? {
            return Err(conflict("A fresh workspace is required"));
        }
        let uid = match v.action {
            CopyAction::Prepare => self.record(v.image)?.pv_uid,
            CopyAction::Restore => self.point(&order)?.target_uid,
            CopyAction::Snapshot | CopyAction::SaveVersion => self.offline_disk(&order)?.pvc,
        };
        if uid != Some(j.source_uid) || self.cluster.config.copy_image.as_ref() != Some(&j.helper) {
            return Err(conflict("Disk source or approved helper changed"));
        }
        self.admit_copy(&order, &image)?;
        j.view.phase = Step::Queued;
        j.view.created_at = Utc::now();
        j.view.started_at = None;
        j.view.completed_at = None;
        j.view.node = None;
        j.view.attempts = 0;
        j.view.retries = j.view.retries.saturating_add(1);
        j.view.detail = None;
        j.view.written = None;
        j.view.sha256 = None;
        j.pod_uid = None;
        j.target_uid = None;
        j.intent = Uuid::new_v4();
        self.commit_job(&j)?;
        drop(guard);
        self.dispatch(id);
        Ok(j.view)
    }
    pub fn task(&self, owner: Uuid, id: Uuid) -> Result<Option<CopyView>> {
        if !self.copy_path(id).try_exists().map_err(io)?
            && !self.archive_path(id).try_exists().map_err(io)?
        {
            return Ok(None);
        }
        let j = self.job(id)?;
        if j.actor != owner {
            return Err(missing());
        }
        Ok(Some(j.view))
    }
}
