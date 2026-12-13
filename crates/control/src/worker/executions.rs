use super::*;
use goldenhoop_store::{ExecutionOutputAck, RestoredExecutionBinding, StoredExecution};

fn trace_dispatch(handle: &RuntimeHandle, id: Uuid, phase: &'static str) {
    static ENABLED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("GOLDENHOOP_TRACE_EXECUTION_DISPATCH").as_deref() == Ok("1")
    });
    if *ENABLED {
        eprintln!(
            "{}",
            serde_json::json!({
                "event": "execution_dispatch", "phase": phase, "timestamp": Utc::now(),
                "sandbox_id": handle.sandbox_id, "execution_id": id,
            })
        );
    }
}

pub(super) fn normalize(
    mut record: Execution,
    stored: &StoredExecution,
    binding: Option<&RestoredExecutionBinding>,
) -> Result<Execution, ApiError> {
    let agent_id = binding.map_or(stored.execution.id, |b| b.agent_id);
    let agent_sandbox = binding.map_or(stored.execution.sandbox_id, |b| b.agent_sandbox_id);
    if record.id != agent_id
        || (record.sandbox_id != Uuid::nil() && record.sandbox_id != agent_sandbox)
        || binding.is_some_and(|b| {
            b.target_id != stored.execution.sandbox_id
                || record.started_at != stored.execution.started_at
                || record.started_at.is_none()
                || record.state == ExecutionState::Pending
        })
    {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "agent returned a different execution identity",
        ));
    }
    record.id = stored.execution.id;
    record.sandbox_id = stored.execution.sandbox_id;
    record.created_at = stored.execution.created_at;
    Ok(record)
}
fn unexpected() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "unexpected execution-agent response",
    )
}

impl Worker {
    async fn acknowledge_output(
        &self,
        handle: &RuntimeHandle,
        driver: &dyn WorkerDriver,
        ack: ExecutionOutputAck,
    ) -> Result<(), ApiError> {
        let reply = self
            .rpc(
                driver,
                handle,
                &AgentRequest::Events {
                    id: ack.agent_id,
                    after: ack.agent_cursor,
                },
            )
            .await?;
        if !matches!(reply, AgentResponse::Events(events) if events.is_empty()) {
            return Err(unexpected());
        }
        self.store.confirm_output_ack(handle.sandbox_id, ack).await
    }

    /// Retry releases after worker restarts or lost replies without altering the
    /// already published result or letting a receipt failure invalidate startup.
    pub(super) async fn retry_output_acks(
        &self,
        handle: &RuntimeHandle,
        driver: &dyn WorkerDriver,
    ) {
        if let Err(error) = self.flush_output_ack_batch(handle, driver).await {
            report("execution_output_ack_deferred", &error);
        }
    }

    /// The caller holds the sandbox lock, so complete batches will eventually
    /// exhaust the queue. Ordinary reconciliation spends only one batch per pass.
    pub(super) async fn flush_output_ack_batch(
        &self,
        handle: &RuntimeHandle,
        driver: &dyn WorkerDriver,
    ) -> Result<bool, ApiError> {
        let acks = self.store.pending_output_acks(handle.sandbox_id).await?;
        let had_work = !acks.is_empty();
        for ack in acks {
            if let Err(error) = self.acknowledge_output(handle, driver, ack).await {
                // A transport outage could otherwise delay dispatch for every queued receipt.
                self.store.defer_output_ack(handle.sandbox_id, ack).await?;
                return Err(error);
            }
        }
        Ok(had_work)
    }

    /// The caller holds the sandbox lock. Advance after each selected row so
    /// even an early return on a repeatedly failing command cannot pin the
    /// next pass to the front of a full page. A restart begins at the head.
    pub(super) async fn sync_execution_batch(
        &self,
        handle: &RuntimeHandle,
        driver: &dyn WorkerDriver,
        protected_network: bool,
    ) -> Result<(), ApiError> {
        let id = handle.sandbox_id;
        let offset = self
            .execution_offsets
            .lock()
            .await
            .remove(&id)
            .unwrap_or_default();
        let (offset, batch) = self.store.execution_batch(id, offset).await?;
        let count = batch.len();
        for (index, execution) in batch.into_iter().enumerate() {
            if protected_network {
                self.require_network_dispatch(id).await?;
            } else if self.store.effective_desired(id).await? != DesiredState::Running {
                break;
            }
            {
                let mut offsets = self.execution_offsets.lock().await;
                if index + 1 < count || count == Store::EXECUTION_BATCH {
                    offsets.insert(id, offset + index + 1);
                } else {
                    offsets.remove(&id);
                }
            }
            if !self.sync_execution(handle, driver, execution).await? {
                break;
            }
        }
        Ok(())
    }

    pub(super) async fn sync_execution(
        &self,
        handle: &RuntimeHandle,
        driver: &dyn WorkerDriver,
        stored: StoredExecution,
    ) -> Result<bool, ApiError> {
        if stored.execution.state == ExecutionState::Pending {
            trace_dispatch(handle, stored.execution.id, "worker_selected");
        }
        let startup = self
            .store
            .template_startup(handle.sandbox_id)
            .await?
            .filter(|value| value.execution == stored.execution.id);
        // Keep the new status/cleanup branch off callers' nested poll frames.
        let result =
            Box::pin(self.sync_execution_bound(handle, driver, stored, startup.as_ref())).await;
        match result {
            Err(error)
                if startup.is_some()
                    && matches!(
                        error.code,
                        ErrorCode::InvalidRequest
                            | ErrorCode::InvalidState
                            | ErrorCode::UnsupportedCapability
                            | ErrorCode::Forbidden
                            | ErrorCode::Conflict
                            | ErrorCode::NotFound
                    ) =>
            {
                report("template_startup_refused", &error);
                self.fail_template_startup(handle, driver, "original startup execution or task ownership was refused; target requires collection").await
            }
            Err(error) if startup.is_some() => {
                report("template_startup_transport_unconfirmed", &error);
                let recovery = self
                    .store
                    .execution(startup.as_ref().unwrap().execution)
                    .await?;
                if recovery.execution.state.is_terminal()
                    && recovery.execution.state != ExecutionState::Succeeded
                {
                    self.save(self.store.sandbox(handle.sandbox_id).await?, SandboxState::Failed, CleanupState::Unknown,
                        Some("startup failed; original target collection is unconfirmed and must be retried".into())).await?;
                    return Ok(false);
                }
                self.save(self.store.sandbox(handle.sandbox_id).await?, SandboxState::Unknown, CleanupState::Unknown,
                    Some("startup transport is unconfirmed; retain original execution without replay".into())).await?;
                if recovery.execution.state.is_terminal() {
                    return Ok(false);
                }
                self.execution_unknown(handle, driver, recovery, &error)
                    .await
            }
            other => other,
        }
    }

    async fn sync_execution_bound(
        &self,
        handle: &RuntimeHandle,
        driver: &dyn WorkerDriver,
        stored: StoredExecution,
        startup: Option<&goldenhoop_store::StoredTemplateStartup>,
    ) -> Result<bool, ApiError> {
        let id = stored.execution.id;
        if startup.is_some() {
            match self
                .rpc(driver, handle, &AgentRequest::TaskOwnership {})
                .await?
            {
                AgentResponse::TaskOwnership(info) => info.require_independent()?,
                _ => {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "agent task ownership response differs",
                    ));
                }
            }
            if stored.execution.state.is_terminal() {
                // Activation can restart after the terminal commit, once the
                // guest's final events have already been acknowledged and freed.
                return if stored.execution.state == ExecutionState::Succeeded {
                    self.store
                        .acknowledge_template_startup(handle.sandbox_id, handle)
                        .await
                } else {
                    self.fail_template_startup(
                        handle,
                        driver,
                        "startup exited unsuccessfully; original target requires collection",
                    )
                    .await
                };
            }
        }
        let binding = self.store.restored_execution_binding(id).await?;
        if binding
            .as_ref()
            .is_some_and(|b| b.target_id != handle.sandbox_id)
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "retained execution belongs to a different target generation",
            ));
        }
        let agent_id = binding.as_ref().map_or(id, |b| b.agent_id);
        let offset = binding.as_ref().map_or(0, |b| b.event_offset);
        let session = self.store.session_spec(id).await?;
        if stored.cancel_requested {
            self.cancellations
                .lock()
                .await
                .entry(id)
                .or_insert_with(Instant::now);
        }
        let mut actual = match self
            .rpc(driver, handle, &AgentRequest::Inspect { id: agent_id })
            .await
        {
            Ok(AgentResponse::Execution(record)) => normalize(record, &stored, binding.as_ref())?,
            Ok(_) => return Err(unexpected()),
            Err(error) if error.code == ErrorCode::NotFound => {
                if startup.is_some_and(|value| value.dispatched) {
                    return self
                        .fail_template_startup(
                            handle,
                            driver,
                            "previously dispatched startup is absent; refusing to replay Start",
                        )
                        .await;
                }
                if binding.is_some() {
                    self.stop(
                        self.store.sandbox(handle.sandbox_id).await?,
                        driver,
                        "retained snapshot execution is absent; refusing to replay Start",
                        ExecutionState::Failed,
                    )
                    .await?;
                    return Ok(false);
                }
                if session.is_some() && stored.execution.started_at.is_some() {
                    self.stop(
                        self.store.sandbox(handle.sandbox_id).await?,
                        driver,
                        "previously started session is absent from its agent; refusing to rerun it",
                        ExecutionState::Failed,
                    )
                    .await?;
                    return Ok(false);
                }
                if driver.inspect(handle).await?.state != ObservedState::Running {
                    let sandbox = self.store.sandbox(handle.sandbox_id).await?;
                    self.stop(
                        sandbox,
                        driver,
                        "runtime was lost while locating an execution",
                        ExecutionState::Failed,
                    )
                    .await?;
                    return Ok(false);
                }
                if stored.cancel_requested {
                    self.store
                        .finish_execution(
                            id,
                            ExecutionState::Cancelled,
                            "cancelled before agent launch",
                        )
                        .await?;
                    self.cancellations.lock().await.remove(&id);
                    if startup.is_some() {
                        return self
                            .fail_template_startup(
                                handle,
                                driver,
                                "startup was cancelled before launch",
                            )
                            .await;
                    }
                    return Ok(true);
                }
                let feature = if session.is_some() {
                    Capability::ShellSessions
                } else {
                    Capability::Commands
                };
                if startup.is_some() {
                    if !self
                        .store
                        .begin_template_startup(handle.sandbox_id, handle)
                        .await?
                    {
                        return Ok(false);
                    }
                } else if let Err(error) =
                    self.store.authorize_work(handle.sandbox_id, feature).await
                {
                    if error.code == ErrorCode::InvalidState {
                        return Ok(false);
                    }
                    return Err(error);
                }
                let start = if let Some(session) = &session {
                    if session.terminal.is_some() {
                        self.store
                            .authorize_feature(handle.sandbox_id, Capability::Pty)
                            .await?;
                    }
                    AgentRequest::StartSession {
                        id,
                        session: session.clone(),
                    }
                } else {
                    AgentRequest::Start {
                        id,
                        command: stored.spec.clone(),
                    }
                };
                trace_dispatch(handle, id, "start_requested");
                if stored.execution.state == ExecutionState::Pending {
                    self.metrics
                        .dispatch("command_dispatch", stored.execution.created_at);
                }
                match self.rpc(driver, handle, &start).await {
                    Ok(AgentResponse::Execution(record)) => {
                        let accepted = normalize(record, &stored, binding.as_ref())?;
                        trace_dispatch(handle, id, "guest_start_acknowledged");
                        accepted
                    }
                    Ok(_) => return Err(unexpected()),
                    Err(error)
                        if matches!(
                            error.code,
                            ErrorCode::InvalidRequest
                                | ErrorCode::Forbidden
                                | ErrorCode::QuotaExceeded
                                | ErrorCode::NotFound
                        ) =>
                    {
                        if driver.inspect(handle).await?.state != ObservedState::Running {
                            self.stop(
                                self.store.sandbox(handle.sandbox_id).await?,
                                driver,
                                "runtime disappeared before command launch",
                                ExecutionState::Failed,
                            )
                            .await?;
                            return Ok(false);
                        }
                        self.store
                            .finish_execution(id, ExecutionState::Failed, &error.message)
                            .await?;
                        if startup.is_some() {
                            return self
                                .fail_template_startup(
                                    handle,
                                    driver,
                                    "startup launch was definitively refused",
                                )
                                .await;
                        }
                        return Ok(true);
                    }
                    Err(error) => {
                        return self.execution_unknown(handle, driver, stored, &error).await;
                    }
                }
            }
            Err(error) => {
                return self.execution_unknown(handle, driver, stored, &error).await;
            }
        };
        if stored.cancel_requested && !actual.state.is_terminal() {
            match self
                .rpc(driver, handle, &AgentRequest::Cancel { id: agent_id })
                .await
            {
                Ok(AgentResponse::Execution(record)) => {
                    actual = normalize(record, &stored, binding.as_ref())?
                }
                Ok(_) => return Err(unexpected()),
                Err(error) => {
                    return self.execution_unknown(handle, driver, stored, &error).await;
                }
            }
        }
        if session.is_some()
            && let Err(error) = self
                .sync_session_controls(handle, driver, &stored, &actual)
                .await
        {
            if actual.state.is_terminal() {
                report("terminal_session_input_unconfirmed", &error);
            } else {
                return self.execution_unknown(handle, driver, stored, &error).await;
            }
        }
        let AgentResponse::Events(mut events) = self
            .rpc(
                driver,
                handle,
                &AgentRequest::Events {
                    id: agent_id,
                    after: stored
                        .cursor
                        .checked_add(offset)
                        .filter(|n| *n <= i64::MAX as u64)
                        .ok_or_else(|| {
                            ApiError::new(
                                ErrorCode::Conflict,
                                "retained execution event cursor overflows",
                            )
                        })?,
                },
            )
            .await?
        else {
            return Err(unexpected());
        };
        let mut completion = None;
        let mut escalate = false;
        for event in &mut events {
            if event.execution_id != agent_id || event.sequence <= offset {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "retained execution event identity or cursor differs",
                ));
            }
            event.execution_id = id;
            event.sequence -= offset;
            if event.kind == EventKind::Completed {
                let reported = normalize(
                    serde_json::from_value(event.data.clone()).map_err(|_| unexpected())?,
                    &stored,
                    binding.as_ref(),
                )?;
                if !reported.state.is_terminal() || reported.cleanup != CleanupState::Complete {
                    event.kind = EventKind::Diagnostic;
                    event.data = serde_json::json!({"reason":"agent_cleanup_unconfirmed","reported_result":reported});
                    escalate = true;
                } else {
                    event.data = serde_json::to_value(&reported).map_err(|_| unexpected())?;
                    completion = Some(reported);
                }
            }
        }
        if actual.state == ExecutionState::Pending
            && !escalate
            && completion.is_none()
            && events.iter().any(|event| event.kind == EventKind::Started)
        {
            // Start can reply Pending before the guest spawns the process. The event's
            // timestamp is when it was queued, not the original process start time.
            // Read the same execution before committing this batch and its cursor.
            let AgentResponse::Execution(fresh) = self
                .rpc(driver, handle, &AgentRequest::Inspect { id: agent_id })
                .await?
            else {
                return Err(unexpected());
            };
            actual = normalize(fresh, &stored, binding.as_ref())?;
            if actual.state == ExecutionState::Pending || actual.started_at.is_none() {
                return Err(ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "guest execution has a Started event but no confirmed start record",
                ));
            }
        }
        let terminated = actual.state.is_terminal() && actual.cleanup == CleanupState::Complete;
        let mut record = completion.clone().unwrap_or(actual);
        if record.state.is_terminal() && completion.is_none() {
            // The terminal event may be in a later output batch. Do not publish a
            // terminal API result until that event is durably collected.
            record.state = if record.started_at.is_some() {
                ExecutionState::Running
            } else {
                ExecutionState::Pending
            };
            record.exit_code = None;
            record.finished_at = None;
            record.cleanup = if record.started_at.is_some() {
                CleanupState::Pending
            } else {
                CleanupState::NotRequired
            };
        }
        if escalate {
            record.state = ExecutionState::Unknown;
            record.cleanup = CleanupState::Unknown;
            record.finished_at = None;
        }
        if startup
            .and_then(|value| value.started_at)
            .is_some_and(|expected| record.started_at != Some(expected))
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "startup changed its original start identity",
            ));
        }
        if let Some(ack) = self.store.persist_execution(&record, &events).await?
            && let Err(error) = self.acknowledge_output(handle, driver, ack).await
        {
            // Losing the reply leaves the durable cursor queued; the guest may
            // already have freed it. Never route that failure into startup cleanup.
            report("execution_output_ack_deferred", &error);
        }
        if stored.execution.state != ExecutionState::Running
            && record.state == ExecutionState::Running
        {
            trace_dispatch(handle, id, "running_persisted");
        }
        if escalate {
            self.stop(
                self.store.sandbox(handle.sandbox_id).await?,
                driver,
                "worker terminated the whole sandbox after unconfirmed descendant cleanup",
                ExecutionState::Failed,
            )
            .await?;
            return Ok(false);
        }
        if record.state.is_terminal() {
            self.cancellations.lock().await.remove(&id);
            if startup.is_some() && record.state != ExecutionState::Succeeded {
                return self
                    .fail_template_startup(
                        handle,
                        driver,
                        "startup exited unsuccessfully; original target requires collection",
                    )
                    .await;
            }
        } else if stored.cancel_requested && !terminated && self.cancel_overdue(id).await {
            return self.escalate_cancel(handle, driver, id).await;
        }
        if startup.is_some_and(|value| !value.acknowledged)
            && (record.state == ExecutionState::Running
                || record.state == ExecutionState::Succeeded)
        {
            self.store
                .acknowledge_template_startup(handle.sandbox_id, handle)
                .await?;
        }
        Ok(true)
    }

    async fn execution_unknown(
        &self,
        handle: &RuntimeHandle,
        driver: &dyn WorkerDriver,
        stored: StoredExecution,
        error: &ApiError,
    ) -> Result<bool, ApiError> {
        let id = stored.execution.id;
        let cancel = stored.cancel_requested;
        let mut record = stored.execution;
        if record.state.is_terminal() {
            return Ok(true);
        }
        record.state = ExecutionState::Unknown;
        record.cleanup = CleanupState::Unknown;
        record.reason = Some(error.message.clone());
        record.finished_at = None;
        self.store.persist_execution(&record, &[]).await?;
        if self
            .store
            .template_startup(handle.sandbox_id)
            .await?
            .is_some_and(|value| value.execution == id)
        {
            self.save(
                self.store.sandbox(handle.sandbox_id).await?,
                SandboxState::Unknown,
                CleanupState::Unknown,
                Some(
                    "startup execution is unconfirmed; retain original dispatch without replay"
                        .into(),
                ),
            )
            .await?;
        }
        if cancel && self.cancel_overdue(id).await {
            return self.escalate_cancel(handle, driver, id).await;
        }
        Ok(true)
    }

    async fn cancel_overdue(&self, id: Uuid) -> bool {
        self.cancellations
            .lock()
            .await
            .get(&id)
            .is_some_and(|start| start.elapsed() >= Duration::from_secs(5))
    }

    async fn escalate_cancel(
        &self,
        handle: &RuntimeHandle,
        driver: &dyn WorkerDriver,
        id: Uuid,
    ) -> Result<bool, ApiError> {
        self.store
            .set_desired(
                handle.sandbox_id,
                DesiredState::Terminated,
                &format!("cancel-escalation-{id}"),
            )
            .await?;
        Box::pin(self.stop(
            self.store.sandbox(handle.sandbox_id).await?,
            driver,
            "whole sandbox terminated because command cancellation could not be confirmed",
            ExecutionState::Cancelled,
        ))
        .await?;
        Ok(false)
    }
}
