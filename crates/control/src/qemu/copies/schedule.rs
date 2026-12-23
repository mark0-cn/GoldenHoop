//! The API reserves an immutable operation and queues its ID. The elected
//! worker alone advances provider state. A lost queue/acknowledgement write
//! is replayable from the provider receipt without resubmitting a Pod.
use super::*;
use goldenhoop_store::{Store, disk_queue::Dispatch};
impl Job {
    fn task_entry(&self, worker: Option<Uuid>, delay: i64) -> Result<Dispatch> {
        let v = &self.view;
        let now = Utc::now().timestamp();
        let phase = serde_json::to_value(v.phase).map_err(|_| invalid("Disk phase unavailable"))?;
        Ok(Dispatch {
            id: v.id,
            intent: self.intent,
            actor: self.actor,
            project: v.project,
            phase: phase.as_str().ok_or_else(missing)?.to_owned(),
            worker,
            updated: v.updated_at.unwrap_or(v.created_at).timestamp_millis(),
            observed: worker.map(|_| now),
            due: now + delay,
        })
    }
    fn needs_worker(&self) -> bool {
        self.view.active() && !self.view.needs_attention()
    }
}

impl Registry {
    pub async fn enqueue_disk(&self, id: Uuid) -> Result<()> {
        if self.copies.authority.get().is_none() {
            return Ok(());
        }
        let guard = lock(&self.copy_path(id).with_extension("lock"))?;
        let task = self.job(id)?;
        self.notify_disk(&task).await?;
        drop(guard);
        Ok(())
    }
    pub(super) async fn notify_disk(&self, task: &Job) -> Result<()> {
        if let Some(db) = self.copies.authority.get() {
            db.record_disk_task(&task.task_entry(None, 0)?, task.needs_worker())
                .await?;
        }
        Ok(())
    }
    /// Replay an interrupted hand-off at startup and at the health interval.
    /// Terminal records are not resubmitted. The incoming receipt must still
    /// have the same installation and owner.
    pub async fn replay_disks(&self) -> Result<()> {
        self.archive_released()?;
        for task in self.jobs()?.into_iter().filter(Job::needs_worker) {
            match self.enqueue_disk(task.view.id).await {
                Err(e) if e.code == ErrorCode::Conflict => continue,
                e => e?,
            }
        }
        Ok(())
    }
    pub(crate) async fn poll_disks(
        &self,
        store: &Store,
        worker: Uuid,
        pressure: bool,
    ) -> Result<()> {
        let due = store.due_disks(Utc::now().timestamp(), 32).await?;
        if due.is_empty() {
            return Ok(());
        }
        self.set_copy_budget(store.budget().await?)?;
        for ticket in due {
            if let Err(e) = self.advance_ticket(store, worker, pressure, &ticket).await {
                eprintln!("Disk task {} deferred ({:?})", ticket.id, e.code);
            }
        }
        Ok(())
    }
    async fn advance_ticket(
        &self,
        store: &Store,
        worker: Uuid,
        pressure: bool,
        ticket: &Dispatch,
    ) -> Result<()> {
        let id = ticket.id;
        let _guard = lock(&self.copy_path(id).with_extension("lock"))?;
        store.check_worker_ownership().await?;
        if store.worker().await?.id != worker {
            return Err(conflict("Worker registration changed"));
        }
        let mut job = self.job(id)?;
        if ticket.project != job.view.project || ticket.actor != job.actor {
            return Err(conflict("Disk queue owner mismatch"));
        }
        if ticket.intent != job.intent {
            // A new retry intent was persisted, then the writer stopped
            // before the DB handoff. Publish it but never run the stale one.
            return store
                .record_disk_task(&job.task_entry(None, 0)?, job.needs_worker())
                .await;
        }
        let mut delay = 3;
        let expired = Utc::now() - job.view.created_at > chrono::Duration::minutes(125);
        if job.needs_worker() && (expired || !pressure || job.view.phase != Step::Queued) {
            if let Err(e) = self.reconcile_copy(id).await {
                self.failed_attempt(id, &e)?;
                delay = 15;
            }
            job = self.job(id)?;
        }
        store.check_worker_ownership().await?;
        store
            .record_disk_task(&job.task_entry(Some(worker), delay)?, job.needs_worker())
            .await
    }
}
