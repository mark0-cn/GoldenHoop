//! Offline, receipt-backed copies. A draft, a released version and a user's
//! restore point always have different targets. The browser never selects a
//! PVC, storage class, command, helper image or another user's disk.
use super::*;
use super::{
    cluster::{PVC, uid},
    driver::PrivateDisk,
    registry::{Record, atomic, lock, read},
};
use chrono::{DateTime, Utc};
use std::fs;
mod cancel;
mod history;
mod job;
mod policy;
mod schedule;
use goldenhoop_store::capacity::Budget;
use std::collections::BTreeMap;
use std::sync::RwLock;

#[derive(Default, Clone)]
pub(super) struct Index {
    jobs: Arc<RwLock<Option<BTreeMap<Uuid, Job>>>>,
    budget: Arc<RwLock<Budget>>,
    authority: Arc<std::sync::OnceLock<goldenhoop_store::Store>>,
}
mod pod;

pub(super) fn pinned(s: &str) -> bool {
    s.split_once("@sha256:").is_some_and(|(repo, hash)| {
        (1..=255).contains(&repo.len())
            && repo
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:/-".contains(&b))
            && digest(hash)
    })
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyAction {
    Prepare,
    SaveVersion,
    Snapshot,
    Restore,
}
impl CopyAction {
    pub fn creates_workspace(self) -> bool {
        matches!(self, Self::Prepare | Self::Restore)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    Queued,
    Allocating,
    Copying,
    Attention,
    Verifying,
    Ready,
    Cleaning,
    Cancelling,
    Cancelled,
    Failed,
    Deleting,
    Deleted,
}

/// Populated by the workbench after checking the current scope and generation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyOrder {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<Uuid>,
    /// Label for a new template. A personal disk never relabels the base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_version: Option<String>,
    pub actor: Uuid,
    pub request: Uuid,
    pub action: CopyAction,
    pub name: String,
    pub image: Uuid,
    pub project: Uuid,
    pub generation: u64,
    pub point: Option<Uuid>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CopyView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_version: Option<String>,
    pub id: Uuid,
    pub action: CopyAction,
    pub name: String,
    pub image: Uuid,
    pub project: Uuid,
    pub generation: u64,
    pub point: Option<Uuid>,
    pub result_id: Uuid,
    phase: Step,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub started_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub updated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub deleted_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub retries: u32,
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retry_from: Option<Step>,
    pub bytes: u64,
    pub written: Option<u64>,
    pub sha256: Option<String>,
    pub detail: Option<String>,
}
impl CopyView {
    fn active(&self) -> bool {
        !matches!(
            self.phase,
            Step::Ready | Step::Failed | Step::Deleted | Step::Cancelled
        )
    }
    pub fn cleanup_waiting(&self) -> bool {
        self.phase == Step::Attention
            && matches!(
                self.retry_from,
                Some(Step::Cleaning | Step::Deleting | Step::Cancelling)
            )
    }
    pub fn failed(&self) -> bool {
        self.phase == Step::Failed
    }
    pub fn complete(&self) -> bool {
        self.phase == Step::Ready
    }
    pub fn needs_attention(&self) -> bool {
        self.phase == Step::Attention
    }
    pub fn pending(&self) -> bool {
        self.active()
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Job {
    actor: Uuid,
    view: CopyView,
    intent: Uuid,
    source_uid: Uuid,
    source_name: String,
    expected: Option<String>,
    target_uid: Option<Uuid>,
    pod_uid: Option<Uuid>,
    helper: String,
}
impl Job {
    fn target(&self) -> String {
        let prefix = match self.view.action {
            CopyAction::Prepare | CopyAction::Restore => "system",
            CopyAction::SaveVersion => "image",
            CopyAction::Snapshot => "point",
        };
        format!("gh-{prefix}-{}", self.view.result_id)
    }
    fn pod(&self) -> String {
        format!("gh-copy-{}", self.intent)
    }
    fn check(&self, r: &CopyOrder) -> Result<CopyView> {
        let v = &self.view;
        if self.actor != r.actor {
            return Err(missing());
        }
        if v.space != r.space
            || v.action != r.action
            || v.image_version != r.image_version
            || v.name != r.name
            || v.image != r.image
            || v.project != r.project
            || v.generation != r.generation
            || v.point != r.point
        {
            return Err(conflict("Disk request identifier already used"));
        }
        Ok(v.clone())
    }
}

impl Registry {
    /// True only on installations with an operator-pinned data mover.
    pub fn set_copy_authority(&self, store: goldenhoop_store::Store) -> Result<()> {
        if store.installation_id() != self.cluster.config.installation {
            return Err(invalid("Installation mismatch"));
        }
        self.copies
            .authority
            .set(store)
            .map_err(|_| conflict("Disk authority already bound"))
    }
    pub fn copies_enabled(&self) -> bool {
        self.cluster.config.copy_image.is_some()
    }
    fn copy_path(&self, id: Uuid) -> PathBuf {
        self.root().join(format!("copy-{id}.json"))
    }
    fn job(&self, id: Uuid) -> Result<Job> {
        let j: Job = match read(&self.copy_path(id)) {
            Err(e) if e.code == ErrorCode::NotFound => read(&self.archive_path(id))?,
            x => x?,
        };
        if j.view.id != id || j.intent.is_nil() || j.view.result_id.is_nil() {
            return Err(conflict("Wrong offline disk identity"));
        }
        Ok(j)
    }
    fn commit_job(&self, j: &Job) -> Result<()> {
        let mut current = j.clone();
        current.view.updated_at = Some(Utc::now());
        atomic(&self.copy_path(j.view.id), &current)?;
        if let Some(index) = self
            .copies
            .jobs
            .write()
            .map_err(|_| unavailable("Disk index unavailable"))?
            .as_mut()
        {
            if j.view.phase == Step::Deleted {
                index.remove(&j.view.id);
            } else {
                index.insert(j.view.id, current);
            }
        }
        Ok(())
    }
    fn ids(&self, prefix: &str) -> Result<Vec<Uuid>> {
        let mut ids = Vec::new();
        for file in fs::read_dir(self.root()).map_err(io)? {
            let entry = file.map_err(io)?;
            if let Some(id) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.strip_prefix(prefix))
                .and_then(|n| n.strip_suffix(".json"))
                .and_then(|s| s.parse().ok())
            {
                ids.push(id);
            }
        }
        Ok(ids)
    }
    fn jobs(&self) -> Result<Vec<Job>> {
        // Only unfinished entries can be advanced by the worker. Reload
        // these while the API write lock prevents racing a new enqueue.
        if let Some(index) = self
            .copies
            .jobs
            .write()
            .map_err(|_| unavailable("Disk index unavailable"))?
            .as_mut()
        {
            for j in index.values_mut().filter(|j| j.view.active()) {
                *j = self.job(j.view.id)?;
            }
            return Ok(index.values().cloned().collect());
        }
        self.ids("copy-")?
            .into_iter()
            .map(|id| self.job(id))
            .collect()
    }
    /// Return only the original owner's records. No Pod names, UIDs or volume
    /// references are exposed to a consuming account.
    pub fn disk_tasks(&self, owner: Uuid) -> Result<Vec<CopyView>> {
        let mut v: Vec<_> = self
            .jobs()?
            .into_iter()
            .filter(|j| j.actor == owner && j.view.phase != Step::Deleted)
            .map(|j| j.view)
            .collect();
        v.retain(|j| j.phase != Step::Ready || self.current_result(j));
        v.sort_by_key(|j| std::cmp::Reverse(j.created_at));
        Ok(v)
    }
    /// An installation inventory can annotate the workspace without exposing copy sources.
    pub fn pending_disk_projects(&self) -> Result<std::collections::BTreeSet<(Uuid, Uuid)>> {
        Ok(self
            .jobs()?
            .into_iter()
            .filter(|job| job.view.active())
            .map(|job| (job.actor, job.view.project))
            .collect())
    }
    pub(super) fn check_disk_idle(&self, project: Uuid) -> Result<()> {
        if self
            .jobs()?
            .iter()
            .any(|j| j.view.project == project && j.view.active())
        {
            return Err(conflict(
                "Wait for the offline disk task before opening or deleting this workspace",
            ));
        }
        Ok(())
    }
    pub(super) fn copy_reservations(&self) -> Result<u64> {
        let mut held = 0u64;
        for job in self.jobs()? {
            if job.view.active() {
                held = held.saturating_add(super::capacity::provisioned_bytes(job.view.bytes));
            }
        }
        // Sparse writable disks can grow up to their virtual limit. Reserve
        // conservatively even when a desktop is stopped.
        for id in self.ids("disk-")? {
            let d: PrivateDisk = read(&self.disk_path(id))?;
            if d.copied {
                held = held.saturating_add(self.layer_limit(&self.record(d.image)?.image));
            }
        }
        Ok(held)
    }
    fn point(&self, request: &CopyOrder) -> Result<Job> {
        let j = self.job(request.point.ok_or_else(missing)?)?;
        if j.actor != request.actor
            || j.view.action != CopyAction::Snapshot
            || j.view.phase != Step::Ready
            || j.view.image != request.image
            || j.view.space != request.space
        {
            return Err(missing());
        }
        Ok(j)
    }
    fn offline_disk(&self, request: &CopyOrder) -> Result<PrivateDisk> {
        let disk: PrivateDisk = read(&self.disk_path(request.project))?;
        if disk.project != request.project
            || disk.image != request.image
            || !disk.copied
            || disk.holder.is_some()
            || !disk.lease.is_nil()
            || request.generation == 0
        {
            return Err(conflict(
                "Start the desktop, then shut it down and wait for disk release",
            ));
        }
        Ok(disk)
    }

    /// Queue one idempotent copy. Authorization is checked by the workbench;
    /// this layer additionally pins both endpoints and fences disk attachment.
    pub fn queue_copy(&self, r: CopyOrder) -> Result<CopyView> {
        let cfg = &self.cluster.config;
        let helper = cfg
            .copy_image
            .as_ref()
            .ok_or_else(|| unavailable("Offline disk copies are not configured"))?;
        if r.actor.is_nil()
            || r.project.is_nil()
            || r.request.is_nil()
            || r.image.is_nil()
            || r.name.is_empty()
            || r.name.trim() != r.name
            || r.name.chars().count() > 60
            || r.name
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\'))
            || (r.action == CopyAction::Restore) != r.point.is_some()
            || (r.action == CopyAction::SaveVersion
                && r.actor != cfg.installation
                && (r.space.is_none() || self.copies.authority.get().is_none()))
            || r.image_version.as_deref().is_some_and(|label| {
                r.action != CopyAction::SaveVersion || !valid_image_version(label)
            })
        {
            return Err(invalid("Invalid offline disk request"));
        }
        let _global = lock(&self.root().join("registry.lock"))?;
        if self.archive_path(r.request).try_exists().map_err(io)? {
            let _old = self.job(r.request)?.check(&r)?;
            return Err(conflict(
                "This operation was collected. Use a new request identifier",
            ));
        }
        if self.copy_path(r.request).try_exists().map_err(io)? {
            return self.job(r.request)?.check(&r);
        }
        let _disk = lock(&self.disk_path(r.project).with_extension("lock"))?;
        self.check_disk_idle(r.project)?;
        let image = self.selected(&environment(r.image), true)?;
        if !image.admin_only || image.spec.managed || image.spec.os != Guest::Windows {
            return Err(invalid("Use a restricted, display-only Windows version"));
        }
        let mut bytes = image.virtual_bytes.ok_or_else(missing)?;
        self.admit_copy(&r, &image)?;
        let result_id = if r.action.creates_workspace() {
            if self.disk_path(r.project).try_exists().map_err(io)? || r.generation != 0 {
                return Err(conflict("A fresh workspace is required"));
            }
            r.project
        } else {
            Uuid::new_v4()
        };
        let (source_name, source_uid, expected) = match r.action {
            CopyAction::Prepare => (
                format!("gh-image-{}", r.image),
                self.record(r.image)?.pv_uid,
                if image.spec.format == Format::Raw {
                    image.sha256
                } else {
                    None
                },
            ),
            CopyAction::Restore => {
                let j = self.point(&r)?;
                bytes = j.view.bytes;
                (j.target(), j.target_uid, j.view.sha256)
            }
            CopyAction::SaveVersion | CopyAction::Snapshot => {
                let disk = self.offline_disk(&r)?;
                bytes = disk.bytes.ok_or_else(missing)?;
                (format!("gh-system-{}", r.project), disk.pvc, None)
            }
        };
        let job = Job {
            actor: r.actor,
            helper: helper.clone(),
            intent: Uuid::new_v4(),
            source_uid: source_uid.ok_or_else(missing)?,
            source_name,
            expected,
            target_uid: None,
            pod_uid: None,
            view: CopyView {
                space: r.space,
                image_version: r.image_version,
                id: r.request,
                action: r.action,
                name: r.name,
                image: r.image,
                project: r.project,
                generation: r.generation,
                point: r.point,
                result_id,
                phase: Step::Queued,
                created_at: Utc::now(),
                completed_at: None,
                deleted_at: None,
                started_at: None,
                updated_at: None,
                attempts: 0,
                retries: 0,
                node: None,
                retry_from: None,
                bytes,
                written: None,
                sha256: None,
                detail: None,
            },
        };
        self.commit_job(&job)?;
        self.dispatch(job.view.id);
        Ok(job.view)
    }
    pub(super) fn resume_copies(&self) -> Result<()> {
        // Only the single-writer API keeps an in-memory index. A worker on
        // another process still re-reads the durable filesystem for fencing.
        let mut index = BTreeMap::new();
        for job in self.jobs()? {
            if self.archive_closed(&job)? {
                continue;
            }
            if matches!(job.view.phase, Step::Failed | Step::Cancelled)
                || self.still_retained(&job)?
            {
                index.insert(job.view.id, job);
            }
        }
        *self
            .copies
            .jobs
            .write()
            .map_err(|_| unavailable("Disk index unavailable"))? = Some(index);
        for j in self
            .jobs()?
            .into_iter()
            .filter(|j| j.view.active() && j.view.phase != Step::Attention)
        {
            self.dispatch(j.view.id);
        }
        Ok(())
    }
    pub(super) fn version_unused(&self, id: Uuid) -> Result<()> {
        let busy = || {
            conflict(
                "Remove the attached desktops, working disks and personal restore points first",
            )
        };
        if self.layer_counts(&self.list()?)?.contains_key(&id) {
            return Err(busy());
        }
        for project in self.ids("disk-")? {
            let disk: PrivateDisk = read(&self.disk_path(project))?;
            if disk.image == id {
                return Err(busy());
            }
        }
        for item in self.jobs()? {
            if item.view.image == id
                && (item.view.active()
                    || item.view.action == CopyAction::Snapshot && item.view.phase == Step::Ready)
            {
                return Err(busy());
            }
        }
        Ok(())
    }

    pub(super) async fn delete_version_volume(&self, record: &Record) -> Result<()> {
        let id = record.image.id;
        let receipt = self
            .jobs()?
            .into_iter()
            .find(|j| {
                j.view.result_id == id
                    && j.view.action == CopyAction::SaveVersion
                    && j.view.phase == Step::Ready
                    && j.view.sha256 == record.image.sha256
                    && j.target_uid == record.pv_uid
            })
            .ok_or_else(|| conflict("No matching sealed disk receipt"))?;
        self.cluster
            .remove(PVC, &receipt.target(), id, receipt.intent, record.pv_uid)
            .await
    }

    /// Delete only a private restore point, never a template or a workspace.
    /// Wait for any in-progress restoration to release the source first.
    pub fn delete_point(&self, owner: Uuid, id: Uuid) -> Result<()> {
        let _global = lock(&self.root().join("registry.lock"))?;
        let mut j = self.job(id)?;
        if j.actor != owner || j.view.action != CopyAction::Snapshot {
            return Err(missing());
        }
        if j.view.phase == Step::Deleted {
            return Ok(());
        }
        if j.view.phase != Step::Ready
            || self
                .jobs()?
                .iter()
                .any(|p| p.view.point == Some(id) && p.view.active())
        {
            return Err(conflict("Restore point is busy"));
        }
        j.view.phase = Step::Deleting;
        self.commit_job(&j)?;
        self.dispatch(id);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
