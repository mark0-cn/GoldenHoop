//! Move released provider receipts out of the live namespace. Deduplication
//! still resolves exact IDs after a restart. No PVC or user file is changed.
use super::*;

impl Registry {
    pub(super) fn archive_path(&self, id: Uuid) -> PathBuf {
        self.root().join("closed-copies").join(format!("{id}.json"))
    }

    fn disposable(&self, job: &Job) -> Result<bool> {
        if job.view.active() {
            return Ok(false);
        }
        match job.view.phase {
            Step::Deleted => Ok(true),
            Step::Ready => Ok(!self.current_result(&job.view)),
            // Retain failures in the active UI for explicit retry until the
            // owning version is actually purged.
            Step::Failed | Step::Cancelled => Ok(self
                .record(job.view.image)
                .is_ok_and(|r| r.image.phase == Phase::Cancelled)),
            _ => Ok(false),
        }
    }

    /// Verify both the provider lock and the original operation before
    /// moving a record. Never archive an attached disk or a retained point.
    pub(super) fn archive_closed(&self, original: &Job) -> Result<bool> {
        if !self.disposable(original)? {
            return Ok(false);
        }
        let Ok(_registry) = lock(&self.root().join("registry.lock")) else {
            return Ok(false);
        };
        let id = original.view.id;
        let path = self.copy_path(id);
        let archived = self.archive_path(id);
        let Ok(_task) = lock(&path.with_extension("lock")) else {
            return Ok(false);
        };
        let job = self.job(id)?;
        if job.intent != original.intent || !self.disposable(&job)? {
            return Ok(false);
        }
        if !path.try_exists().map_err(io)? {
            return Ok(true);
        }
        let dir = archived.parent().ok_or_else(missing)?;
        if !dir.try_exists().map_err(io)? {
            fs::create_dir(dir).map_err(io)?;
        }
        if dir.is_symlink()
            || !dir.is_dir()
            || dir.canonicalize().map_err(io)?
                != self
                    .root()
                    .canonicalize()
                    .map_err(io)?
                    .join("closed-copies")
            || archived.try_exists().map_err(io)?
        {
            return Err(conflict(
                "Invalid closed disk receipt directory or duplicate ID",
            ));
        }
        fs::rename(path, archived.clone()).map_err(io)?;
        #[cfg(unix)]
        {
            fs::File::open(dir)
                .and_then(|dir| dir.sync_all())
                .map_err(io)?;
            fs::File::open(self.root())
                .and_then(|root| root.sync_all())
                .map_err(io)?;
        }
        Ok(true)
    }

    pub(super) fn archive_released(&self) -> Result<()> {
        // Only the API writes the index. The worker can finish an operation
        // while this pass is running, so re-open the original under its lock.
        for j in self.jobs()? {
            if self.archive_closed(&j)?
                && let Some(index) = self
                    .copies
                    .jobs
                    .write()
                    .map_err(|_| unavailable("Disk index unavailable"))?
                    .as_mut()
            {
                index.remove(&j.view.id);
            }
        }
        Ok(())
    }
}
