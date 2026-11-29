//! Actual independent tasks in the newly cold-booted probe target. Any uncertain
//! effect still belongs to the original whole-target collector, never a replay.
use super::*;

impl NativeEngine {
    pub(super) async fn run_startup_ordinary_probe(
        &self,
        target: &RuntimeHandle,
        id: Uuid,
    ) -> Result<()> {
        let mut command =
            CommandSpec::new(["python3", "-c", "print('startup-ordinary',flush=True)"]);
        command.timeout_seconds = 20;
        command.max_output_bytes = 512;
        let started = match self
            .rpc(target, &AgentRequest::Start { id, command })
            .await?
        {
            AgentResponse::Execution(value)
                if value.id == id
                    && (value.sandbox_id.is_nil() || value.sandbox_id == target.sandbox_id) =>
            {
                value
            }
            _ => return Err(invalid("ordinary startup probe launch identity differs").into()),
        };
        let until = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let value = self.startup_record(target, id).await?;
            if value.sandbox_id != started.sandbox_id {
                return Err(invalid("ordinary startup probe owner changed").into());
            }
            if value.state.is_terminal() {
                if value.state != ExecutionState::Succeeded
                    || value.exit_code != Some(0)
                    || value.started_at.is_none()
                    || value.finished_at.is_none()
                    || value.cleanup != CleanupState::Complete
                    || self.probe_stdout(target, id).await? != "startup-ordinary\n"
                {
                    return Err(invalid("ordinary command failed beside resident startup").into());
                }
                return Ok(());
            }
            if tokio::time::Instant::now() >= until {
                return Err(invalid("ordinary startup probe completion deadline").into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn startup_record(&self, target: &RuntimeHandle, id: Uuid) -> Result<Execution> {
        match self.rpc(target, &AgentRequest::Inspect { id }).await? {
            AgentResponse::Execution(value)
                if value.id == id
                    && (value.sandbox_id.is_nil() || value.sandbox_id == target.sandbox_id) =>
            {
                Ok(value)
            }
            _ => Err(invalid("startup probe original execution identity differs").into()),
        }
    }

    async fn start_probe_task(
        &self,
        target: &RuntimeHandle,
        id: Uuid,
        code: &str,
        expected_output: &str,
    ) -> Result<Execution> {
        let mut command = CommandSpec::new(["python3", "-c", code]);
        command.timeout_seconds = 180;
        command.max_output_bytes = 512;
        match self
            .rpc(target, &AgentRequest::Start { id, command })
            .await?
        {
            AgentResponse::Execution(value)
                if value.id == id
                    && (value.sandbox_id.is_nil() || value.sandbox_id == target.sandbox_id) => {}
            _ => return Err(invalid("startup probe launch identity differs").into()),
        }
        let until = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let value = self.startup_record(target, id).await?;
            if value.state == ExecutionState::Running
                && value.started_at.is_some()
                && value.cleanup == CleanupState::Pending
                && self.probe_stdout(target, id).await? == expected_output
            {
                return Ok(value);
            }
            if value.state.is_terminal() || tokio::time::Instant::now() >= until {
                return Err(invalid("startup probe original running task was not observed").into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn cancel_probe_task(&self, target: &RuntimeHandle, original: &Execution) -> Result<()> {
        if !matches!(
            self.rpc(target, &AgentRequest::Cancel { id: original.id })
                .await?,
            AgentResponse::Execution(_)
        ) {
            return Err(invalid("startup probe cancellation response differs").into());
        }
        let until = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let value = self.startup_record(target, original.id).await?;
            if value.sandbox_id != original.sandbox_id || value.started_at != original.started_at {
                return Err(
                    invalid("startup probe task changed its original start identity").into(),
                );
            }
            if value.state.is_terminal() {
                if value.state != ExecutionState::Cancelled
                    || value.cleanup != CleanupState::Complete
                    || value.finished_at.is_none()
                {
                    return Err(invalid("startup probe scoped cancellation is unconfirmed").into());
                }
                return Ok(());
            }
            if tokio::time::Instant::now() >= until {
                return Err(invalid("startup probe scoped cancellation deadline").into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub(super) async fn begin_rootfs_startup_probe(
        &self,
        probe: &mut RootfsProbe,
        target: &RuntimeHandle,
        captured: &crate::rootfs::RootfsManifest,
    ) -> Result<Option<Execution>> {
        let Some(startup) = probe.startup.as_mut() else {
            return Ok(None);
        };
        if captured
            .barrier
            .task_ownership
            .as_ref()
            .is_none_or(|mode| mode.require_independent().is_err())
        {
            startup.error =
                Some("original capture has no independent task ownership observation".into());
            probe.save(&self.inner.cfg)?;
            return Ok(None);
        }
        let mode = match self.rpc(target, &AgentRequest::TaskOwnership {}).await {
            Ok(AgentResponse::TaskOwnership(mode)) => mode,
            Err(error)
                if matches!(
                    error.code,
                    ErrorCode::InvalidRequest | ErrorCode::UnsupportedCapability
                ) =>
            {
                startup.error = Some("cold boot agent does not support independent tasks".into());
                probe.save(&self.inner.cfg)?;
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
            _ => return Err(invalid("cold boot task ownership response differs").into()),
        };
        mode.require_independent()?;
        startup.boot_sha256 = Some(captured.intent.boot.fingerprint().map_err(invalid)?);
        let resident_id = startup.resident;
        let cancelled_id = startup.cancelled;
        probe.at(&self.inner.cfg, "startup_tasks")?;
        let resident = self
            .start_probe_task(
                target,
                resident_id,
                "import time; print('startup-resident',flush=True); time.sleep(150)",
                "startup-resident\n",
            )
            .await?;
        let cancelled = self.start_probe_task(target, cancelled_id,
            "import os,time\npid=os.fork()\nif pid==0:\n os.setsid(); print('scoped-cancel',flush=True); time.sleep(150); os._exit(0)\ntime.sleep(150)", "scoped-cancel\n").await?;
        self.cancel_probe_task(target, &cancelled).await?;
        let retained = self.startup_record(target, resident.id).await?;
        if retained.state != ExecutionState::Running
            || retained.started_at != resident.started_at
            || retained.sandbox_id != resident.sandbox_id
            || retained.cleanup != CleanupState::Pending
        {
            return Err(invalid("scoped cancellation changed the independent resident").into());
        }
        Ok(Some(resident))
    }

    pub(super) async fn finish_rootfs_startup_probe(
        &self,
        probe: &mut RootfsProbe,
        target: &RuntimeHandle,
        resident: &Execution,
    ) -> Result<()> {
        let retained = self.startup_record(target, resident.id).await?;
        if retained.state != ExecutionState::Running
            || retained.started_at != resident.started_at
            || retained.sandbox_id != resident.sandbox_id
            || retained.cleanup != CleanupState::Pending
        {
            return Err(invalid("ordinary finite command changed the independent resident").into());
        }
        self.cancel_probe_task(target, resident).await?;
        let startup = probe
            .startup
            .as_mut()
            .ok_or_else(|| invalid("startup probe intent disappeared"))?;
        startup.checked = true;
        startup.error = None;
        probe.save(&self.inner.cfg)
    }
}
