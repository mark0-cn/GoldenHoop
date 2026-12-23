//! Request cancellation under the same fence as allocation and publication.
//! Only the worker removes Kubernetes objects. The source is never a target.
use super::*;

impl CopyView {
    pub fn task_state(&self) -> &'static str {
        match self.phase {
            Step::Cancelled => "cancelled",
            Step::Cancelling => "cancelling",
            Step::Ready => "succeeded",
            Step::Failed => "failed",
            Step::Attention => "attention",
            Step::Queued => "scheduled",
            _ => "running",
        }
    }
    pub fn cancelling(&self) -> bool {
        self.phase == Step::Cancelling || self.retry_from == Some(Step::Cancelling)
    }
    fn cancellable(&self) -> bool {
        let phase = if self.phase == Step::Attention {
            self.retry_from
        } else {
            Some(self.phase)
        };
        matches!(phase, Some(Step::Queued | Step::Allocating | Step::Copying))
    }
}

impl Registry {
    /// Fence a specific attempt. Replays after acceptance remain harmless.
    /// A verifying copy may already have published its volume after a crash.
    pub async fn cancel_copy(
        &self,
        owner: Uuid,
        id: Uuid,
        project: Uuid,
        retries: u32,
    ) -> Result<CopyView> {
        let original = self.task(owner, id)?.ok_or_else(missing)?;
        if original.project != project || original.retries != retries {
            return Err(conflict("Disk attempt changed"));
        }
        // Avoid holding an async executor while a worker is observing a Pod.
        let path = self.copy_path(id).with_extension("lock");
        let mut waits = 0;
        let guard = loop {
            match lock(&path) {
                Ok(g) => break g,
                Err(e) if waits < 24 && e.code == ErrorCode::Conflict => {
                    waits += 1;
                    tokio::time::sleep(Duration::from_millis(75)).await;
                }
                Err(e) => return Err(e),
            }
        };
        let mut j = self.job(id)?;
        if j.actor != owner || j.view.project != project || j.view.retries != retries {
            return Err(conflict("Disk attempt changed"));
        }
        if j.view.phase == Step::Cancelled {
            return Ok(j.view);
        }
        if j.view.phase != Step::Cancelling {
            if !j.view.cancellable() {
                return Err(conflict("Disk task is past the cancellation point"));
            }
            j.view.phase = Step::Cancelling;
            j.view.attempts = 0;
            j.view.retry_from = None;
            j.view.detail = None;
            self.commit_job(&j)?;
        }
        // A failed notification is replayed from the durable receipt.
        self.notify_disk(&j).await?;
        drop(guard);
        self.dispatch(id);
        Ok(j.view)
    }

    pub(super) async fn finish_cancel(&self, j: &mut Job) -> Result<()> {
        let v = &j.view;
        if v.phase != Step::Cancelling
            || j.source_name == j.target()
            || j.target_uid == Some(j.source_uid)
            || v.generation == 0 && !v.action.creates_workspace()
            || v.action.creates_workspace()
                && (v.result_id != v.project
                    || v.generation != 0
                    || self.disk_path(v.project).try_exists().map_err(io)?)
            || v.action == CopyAction::SaveVersion
                && self.path(v.result_id).try_exists().map_err(io)?
        {
            return Err(conflict("Refusing to cancel a changed or committed disk"));
        }
        if v.started_at.is_some() {
            // Even if a crash lost the UID receipt, remove() checks the
            // installation, operation and target, then pins the observed UID.
            let c = &self.cluster;
            c.remove(pod::POD, &j.pod(), v.result_id, j.intent, j.pod_uid)
                .await?;
            c.remove(PVC, &j.target(), v.result_id, j.intent, j.target_uid)
                .await?;
        } else if j.target_uid.is_some() || j.pod_uid.is_some() {
            return Err(conflict("Unscheduled disk has unexpected resources"));
        }
        if v.action.creates_workspace()
            && let Some(db) = self.copies.authority.get()
        {
            db.release_cancelled_disk(j.actor, v.id, v.project, v.image)
                .await?;
        }
        j.view.phase = Step::Cancelled;
        j.view.completed_at = Some(Utc::now());
        j.view.detail = None;
        self.commit_job(j)
    }
}
