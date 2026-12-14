use super::*;
use goldenhoop_store::StoredExecution;

impl Worker {
    pub(super) async fn sync_session_controls(
        &self,
        handle: &RuntimeHandle,
        driver: &dyn WorkerDriver,
        stored: &StoredExecution,
        actual: &Execution,
    ) -> Result<(), ApiError> {
        let id = stored.execution.id;
        for pending in self.store.session_control_work(id).await? {
            let sequence = pending.request.sequence;
            // The agent reserves (execution, sequence, digest) before writing
            // and returns the original receipt for an identical request. A
            // separate status RPC on each keystroke duplicates a full node
            // placement check. Once fenced, only recover existing receipts.
            let mut writable = actual.state == ExecutionState::Running
                && !self.store.execution(id).await?.cancel_requested
                && self.store.effective_desired(handle.sandbox_id).await? == DesiredState::Running;
            if writable {
                match self
                    .store
                    .authorize_work(handle.sandbox_id, Capability::ShellSessions)
                    .await
                {
                    Ok(()) => {}
                    Err(error) if error.code == ErrorCode::InvalidState => writable = false,
                    Err(error) => return Err(error),
                }
            }
            if writable
                && self
                    .store
                    .session_spec(id)
                    .await?
                    .is_some_and(|spec| spec.terminal.is_some())
            {
                self.store
                    .authorize_feature(handle.sandbox_id, Capability::Pty)
                    .await?;
            }
            let request = if writable {
                AgentRequest::SessionControl {
                    id,
                    control: pending.request,
                }
            } else {
                AgentRequest::SessionControlStatus { id, sequence }
            };
            let receipt = match self.rpc(driver, handle, &request).await {
                Ok(AgentResponse::SessionControl(receipt)) => receipt,
                Ok(_) => return Err(unexpected()),
                Err(error) if !writable && error.code == ErrorCode::NotFound => break,
                Err(error) if writable && error.code == ErrorCode::InvalidState => break,
                Err(error)
                    if writable
                        && matches!(
                            error.code,
                            ErrorCode::Conflict
                                | ErrorCode::InvalidRequest
                                | ErrorCode::Forbidden
                                | ErrorCode::QuotaExceeded
                        ) =>
                {
                    SessionControlReceipt {
                        execution_id: id,
                        sequence,
                        state: SessionControlState::Unknown,
                        observed_at: Utc::now(),
                        error: Some(error),
                    }
                }
                Err(error) => return Err(error),
            };
            if receipt.execution_id != id
                || receipt.sequence != sequence
                || receipt.state == SessionControlState::Pending
            {
                return Err(unexpected());
            }
            self.store.observe_session_control(&receipt).await?;
        }
        Ok(())
    }
}
fn unexpected() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "unexpected session control response",
    )
}
