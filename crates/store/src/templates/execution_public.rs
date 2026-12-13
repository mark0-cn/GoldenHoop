//! Project startup results without exposing host-side transport diagnostics.
use super::*;

pub(super) fn redact(value: &mut Execution) {
    if value.reason.is_some() {
        value.reason = Some("original template startup execution requires reconciliation".into());
    }
}

impl Store {
    async fn is_template_startup_execution(&self, id: Uuid) -> Result<bool, ApiError> {
        sqlx::query_scalar::<_, crate::DbFlag>(
            "SELECT EXISTS(SELECT 1 FROM sandbox_startups WHERE execution_id=$1)",
        )
        .bind(id.to_string())
        .fetch_one(&self.pool)
        .await
        .map(|flag| flag.0)
        .map_err(db)
    }

    pub async fn redact_template_execution(&self, value: &mut Execution) -> Result<(), ApiError> {
        if self.is_template_startup_execution(value.id).await? {
            redact(value);
        }
        Ok(())
    }

    pub async fn public_execution(&self, id: Uuid) -> Result<Execution, ApiError> {
        let mut value = self.execution(id).await?.execution;
        self.redact_template_execution(&mut value).await?;
        Ok(value)
    }

    pub async fn public_restoration(
        &self,
        mut value: SnapshotRestored,
    ) -> Result<SnapshotRestored, ApiError> {
        if let Some(current) = self.volume_restored(value.sandbox.id).await? {
            // Keep the operation and its newly available mount inventory in
            // the same database snapshot.
            return Ok(current);
        }
        self.redact_template_sandbox(&mut value.sandbox).await?;
        value.operation = self.public_operation(value.operation.id).await?;
        for retained in &mut value.executions {
            self.redact_template_execution(&mut retained.execution)
                .await?;
        }
        Ok(value)
    }

    pub async fn public_execution_events(
        &self,
        id: Uuid,
        after: u64,
    ) -> Result<Vec<ExecutionEvent>, ApiError> {
        self.public_event_page(id, after, 256).await
    }

    /// Read a bounded, redacted batch for a streaming response. The client can
    /// always resume at the last delivered sequence without buffering a backlog.
    pub async fn stream_execution_events(
        &self,
        id: Uuid,
        after: u64,
    ) -> Result<Vec<ExecutionEvent>, ApiError> {
        self.public_event_page(id, after, 32).await
    }

    async fn public_event_page(
        &self,
        id: Uuid,
        after: u64,
        limit: i64,
    ) -> Result<Vec<ExecutionEvent>, ApiError> {
        let mut values = self.event_page(id, after, limit).await?;
        // An idle event stream has no data to redact until a later poll returns a page.
        if !values.is_empty() && self.is_template_startup_execution(id).await? {
            for event in &mut values {
                match event.kind {
                    EventKind::Completed => {
                        let mut value: Execution =
                            serde_json::from_value(event.data.clone()).map_err(|_| internal())?;
                        redact(&mut value);
                        event.data = serde_json::to_value(value).map_err(|_| internal())?;
                    }
                    EventKind::Diagnostic => {
                        event.data = serde_json::json!({
                            "reason": "original_template_startup_requires_reconciliation"
                        });
                    }
                    _ => {}
                }
            }
        }
        Ok(values)
    }
}
