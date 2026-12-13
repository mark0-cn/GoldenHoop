use super::*;
use goldenhoop_core::validate_command;
use std::sync::LazyLock;
use tokio::sync::broadcast;

// These hints never carry output. Independent stores in the same process must
// filter on installation identity before exposing a committed execution ID.
static COMMITS: LazyLock<broadcast::Sender<(Uuid, Uuid)>> =
    LazyLock::new(|| broadcast::channel(1024).0);

/// Final guest cursor awaiting confirmation. A restored execution uses its
/// original agent identity and an offset; the public replay cursor stays local.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionOutputAck {
    pub execution_id: Uuid,
    pub agent_id: Uuid,
    pub agent_cursor: u64,
}

async fn queue_output_ack(
    tx: &mut crate::MetadataTx<'_>,
    record: &Execution,
    cursor: u64,
) -> Result<ExecutionOutputAck, ApiError> {
    let binding = sqlx::query("SELECT * FROM restored_execution_bindings WHERE execution_id=$1")
        .bind(record.id.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?
        .as_ref()
        .map(super::restorations::binding)
        .transpose()?;
    if binding
        .as_ref()
        .is_some_and(|b| b.target_id != record.sandbox_id)
    {
        return Err(internal());
    }
    let agent_id = binding.as_ref().map_or(record.id, |b| b.agent_id);
    let agent_cursor = cursor
        .checked_add(binding.map_or(0, |b| b.event_offset))
        .and_then(|n| i64::try_from(n).ok())
        .ok_or_else(internal)?;
    sqlx::query("INSERT INTO execution_output_acks(execution_id,sandbox_id,agent_id,agent_cursor) VALUES($1,$2,$3,$4)")
        .bind(record.id.to_string()).bind(record.sandbox_id.to_string()).bind(agent_id.to_string()).bind(agent_cursor)
        .execute(&mut **tx).await.map_err(db)?;
    Ok(ExecutionOutputAck {
        execution_id: record.id,
        agent_id,
        agent_cursor: agent_cursor as u64,
    })
}

fn execution_row(row: &crate::MetadataRow) -> Result<StoredExecution, ApiError> {
    Ok(StoredExecution {
        execution: decode(row.try_get("payload").map_err(db)?)?,
        spec: decode(row.try_get("spec").map_err(db)?)?,
        cancel_requested: row
            .try_get::<crate::DbFlag, _>("cancel_requested")
            .map_err(db)?
            .0,
        cursor: row
            .try_get::<i64, _>("cursor")
            .map_err(db)?
            .try_into()
            .map_err(|_| internal())?,
    })
}

/// Insert under an already authorized admission transaction. Ordinary commands
/// still require Running scope; template startup uses its immutable allocation.
pub(super) async fn insert_pending(
    tx: &mut crate::MetadataTx<'_>,
    sandbox_id: Uuid,
    id: Uuid,
    spec: &CommandSpec,
) -> Result<Execution, ApiError> {
    validate_command(spec)?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM executions WHERE sandbox_id=$1")
        .bind(sandbox_id.to_string())
        .fetch_one(&mut **tx)
        .await
        .map_err(db)?;
    if count >= 256 {
        return Err(ApiError::new(
            ErrorCode::QuotaExceeded,
            "sandbox execution history limit reached",
        ));
    }
    let record = Execution {
        id,
        sandbox_id,
        state: ExecutionState::Pending,
        exit_code: None,
        created_at: Utc::now(),
        started_at: None,
        finished_at: None,
        output_truncated: false,
        cleanup: CleanupState::NotRequired,
        reason: None,
    };
    sqlx::query(
        "INSERT INTO executions(id,sandbox_id,state,payload,spec) VALUES($1,$2,'pending',$3,$4)",
    )
    .bind(id.to_string())
    .bind(sandbox_id.to_string())
    .bind(encode(&record)?)
    .bind(encode(spec)?)
    .execute(&mut **tx)
    .await
    .map_err(db)?;
    Ok(record)
}

/// Lossy, installation-scoped wakeups, never an authority for event contents.
pub struct ExecutionCommits {
    installation: Uuid,
    receiver: broadcast::Receiver<(Uuid, Uuid)>,
}

impl ExecutionCommits {
    /// A nil ID means the receiver lagged and must refresh every active cursor.
    pub async fn recv(&mut self) -> Uuid {
        loop {
            match self.receiver.recv().await {
                Ok((owner, id)) if owner == self.installation => return id,
                Ok(_) => continue,
                Err(_) => return Uuid::nil(),
            }
        }
    }
}

impl Store {
    /// Subscribe to output committed by workers in this process.
    pub fn execution_commits(&self) -> ExecutionCommits {
        ExecutionCommits {
            installation: self.installation_id,
            receiver: COMMITS.subscribe(),
        }
    }

    /// Read the committed event high-water mark and outcome without loading the
    /// command's potentially large arguments and environment.
    pub async fn execution_progress(&self, id: Uuid) -> Result<(u64, bool), ApiError> {
        let (cursor, state): (i64, String) =
            sqlx::query_as("SELECT cursor, state FROM executions WHERE id=$1")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await
                .map_err(db)?
                .ok_or_else(|| not_found("execution"))?;
        let state: ExecutionState =
            serde_json::from_value(serde_json::Value::String(state)).map_err(|_| internal())?;
        Ok((
            cursor.try_into().map_err(|_| internal())?,
            state.is_terminal(),
        ))
    }

    pub async fn execution(&self, id: Uuid) -> Result<StoredExecution, ApiError> {
        execution_row(
            &sqlx::query("SELECT * FROM executions WHERE id=$1")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await
                .map_err(db)?
                .ok_or_else(|| not_found("execution"))?,
        )
    }

    pub async fn create_execution(
        &self,
        sandbox_id: Uuid,
        spec: &CommandSpec,
        key: &str,
    ) -> Result<Execution, ApiError> {
        self.create_process(sandbox_id, spec, key, None).await
    }

    pub(crate) async fn create_process(
        &self,
        sandbox_id: Uuid,
        spec: &CommandSpec,
        key: &str,
        session: Option<&SessionSpec>,
    ) -> Result<Execution, ApiError> {
        let id = Uuid::new_v4();
        let mut tx = self.begin_write().await?;
        let (scope, request_fingerprint) = if let Some(session) = session {
            (format!("sessions:{sandbox_id}"), fingerprint(session)?)
        } else {
            (format!("commands:{sandbox_id}"), fingerprint(spec)?)
        };
        if let Some(existing) = reserve(&mut tx, &scope, key, &request_fingerprint, id).await? {
            tx.commit().await.map_err(db)?;
            return Ok(self.execution(existing).await?.execution);
        }
        validate_command(spec)?;
        if let Some(session) = session {
            goldenhoop_core::validate_session(session)?;
        }
        super::isolated::require_work(
            &mut tx,
            sandbox_id,
            if session.is_some() {
                Capability::ShellSessions
            } else {
                Capability::Commands
            },
        )
        .await?;
        if session.is_some_and(|spec| spec.terminal.is_some()) {
            super::isolated::require_feature_limit(&mut tx, sandbox_id, Capability::Pty).await?;
        }
        let record = insert_pending(&mut tx, sandbox_id, id, spec).await?;
        if let Some(session) = session {
            sqlx::query("INSERT INTO sessions(execution_id,spec) VALUES($1,$2)")
                .bind(id.to_string())
                .bind(encode(session)?)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        tx.commit().await.map_err(db)?;
        Ok(record)
    }

    pub async fn execution_work(&self, sandbox_id: Uuid) -> Result<Vec<StoredExecution>, ApiError> {
        // Recovery and collection need the full outstanding set.
        self.execution_window(sandbox_id, i64::MAX, 0).await
    }

    /// Maximum active records decoded per ordinary dispatch pass.
    pub const EXECUTION_BATCH: usize = 16;

    /// Page in cancellation, active-work and creation order. Offsets are
    /// short-lived scheduling hints, never acknowledgements. When completed
    /// commands shrink the set past the requested offset, wrap immediately.
    ///
    /// # Errors
    /// Rejects an offset outside the database integer range. Returns a store
    /// error if the active rows cannot be read or decoded.
    pub async fn execution_batch(
        &self,
        sandbox_id: Uuid,
        offset: usize,
    ) -> Result<(usize, Vec<StoredExecution>), ApiError> {
        let limit = Self::EXECUTION_BATCH as i64;
        let page = self.execution_window(sandbox_id, limit, offset).await?;
        if offset != 0 && page.is_empty() {
            return Ok((0, self.execution_window(sandbox_id, limit, 0).await?));
        }
        Ok((offset, page))
    }

    async fn execution_window(
        &self,
        sandbox_id: Uuid,
        limit: i64,
        offset: usize,
    ) -> Result<Vec<StoredExecution>, ApiError> {
        let offset = i64::try_from(offset).map_err(|_| {
            ApiError::new(ErrorCode::InvalidRequest, "execution offset is too large")
        })?;
        sqlx::query(
            "SELECT * FROM executions WHERE sandbox_id=$1 AND state IN('pending','running','unknown')
             ORDER BY cancel_requested DESC,CASE state WHEN 'running' THEN 0 WHEN 'unknown' THEN 1 ELSE 2 END,
                 json_extract(payload,'$.created_at'),id LIMIT $2 OFFSET $3",
        )
        .bind(sandbox_id.to_string())
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.pool).await.map_err(db)?
        .iter().map(execution_row).collect()
    }

    pub async fn cancel_execution(&self, id: Uuid) -> Result<Execution, ApiError> {
        let mut tx = self.begin_write().await?;
        let source: String = sqlx::query_scalar("SELECT sandbox_id FROM executions WHERE id=$1")
            .bind(id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?
            .ok_or_else(|| not_found("execution"))?;
        super::snapshots::require_dispatch(
            &mut tx,
            Uuid::parse_str(&source).map_err(|_| internal())?,
        )
        .await?;
        sqlx::query("UPDATE executions SET cancel_requested=1 WHERE id=$1")
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)?;
        Ok(self.execution(id).await?.execution)
    }

    pub async fn events(&self, id: Uuid, after: u64) -> Result<Vec<ExecutionEvent>, ApiError> {
        self.event_page(id, after, 256).await
    }

    pub(super) async fn event_page(
        &self,
        id: Uuid,
        after: u64,
        limit: i64,
    ) -> Result<Vec<ExecutionEvent>, ApiError> {
        let after = i64::try_from(after)
            .map_err(|_| ApiError::new(ErrorCode::InvalidRequest, "event cursor is too large"))?;
        sqlx::query("SELECT payload FROM events WHERE execution_id=$1 AND sequence>$2 ORDER BY sequence LIMIT $3")
            .bind(id.to_string()).bind(after).bind(limit).fetch_all(&self.pool).await.map_err(db)?
            .iter().map(|row| decode(row.try_get("payload").map_err(db)?)).collect()
    }

    /// Commit observed guest events with the public result. The first terminal
    /// commit also schedules an idempotent release of the guest's final output.
    pub async fn persist_execution(
        &self,
        record: &Execution,
        events: &[ExecutionEvent],
    ) -> Result<Option<ExecutionOutputAck>, ApiError> {
        self.persist_result(record, events, true).await
    }

    async fn persist_result(
        &self,
        record: &Execution,
        events: &[ExecutionEvent],
        guest_observed: bool,
    ) -> Result<Option<ExecutionOutputAck>, ApiError> {
        let mut tx = self.begin_resource_write(record.id).await?;
        let previous = execution_row(
            &sqlx::query("SELECT * FROM executions WHERE id=$1")
                .bind(record.id.to_string())
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?,
        )?;
        if previous.execution.sandbox_id != record.sandbox_id
            || previous.execution.created_at != record.created_at
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "execution identity is immutable",
            ));
        }
        if previous.execution.state.is_terminal() && encode(&previous.execution)? != encode(record)?
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "terminal execution result is immutable",
            ));
        }
        let mut cursor = previous.cursor;
        let mut completions: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM events WHERE execution_id=$1 AND kind='completed'",
        )
        .bind(record.id.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
        for event in events {
            if event.execution_id != record.id || event.sequence > i64::MAX as u64 {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "event identity or sequence is invalid",
                ));
            }
            let payload = encode(event)?;
            if event.sequence <= cursor {
                let existing: Option<String> = sqlx::query_scalar(
                    "SELECT payload FROM events WHERE execution_id=$1 AND sequence=$2",
                )
                .bind(record.id.to_string())
                .bind(event.sequence as i64)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db)?;
                if existing.as_deref() != Some(&payload) {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "event sequence has different content",
                    ));
                }
                continue;
            }
            if event.sequence != cursor + 1 {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "event sequence has a gap",
                ));
            }
            if previous.execution.state.is_terminal() || completions > 0 {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "completed event stream is immutable",
                ));
            }
            if event.kind == EventKind::Completed {
                let terminal: Execution =
                    serde_json::from_value(event.data.clone()).map_err(|_| internal())?;
                if !terminal.state.is_terminal() || encode(&terminal)? != encode(record)? {
                    return Err(ApiError::new(
                        ErrorCode::InvalidState,
                        "completion event requires the matching terminal result",
                    ));
                }
                completions += 1;
            }
            sqlx::query(
                "INSERT INTO events(execution_id,sequence,kind,payload) VALUES($1,$2,$3,$4)",
            )
            .bind(record.id.to_string())
            .bind(event.sequence as i64)
            .bind(tag(&event.kind)?)
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
            cursor = event.sequence;
        }
        if record.state.is_terminal()
            && (completions != 1
                || record.cleanup != CleanupState::Complete
                || record.finished_at.is_none()
                || (record.state == ExecutionState::Succeeded && record.exit_code != Some(0)))
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "terminal result requires completion, cleanup and exit observations",
            ));
        }
        sqlx::query("UPDATE executions SET state=$1,payload=$2,cursor=$3 WHERE id=$4")
            .bind(tag(&record.state)?)
            .bind(encode(record)?)
            .bind(cursor as i64)
            .bind(record.id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        if record.state.is_terminal() {
            super::sessions::finish_pending_controls(&mut tx, record.id).await?;
        }
        let ack = if guest_observed
            && record.state.is_terminal()
            && !previous.execution.state.is_terminal()
        {
            Some(queue_output_ack(&mut tx, record, cursor).await?)
        } else {
            None
        };
        tx.commit().await.map_err(db)?;
        if previous.cursor != cursor {
            let _ = COMMITS.send((self.installation_id, record.id));
        }
        Ok(ack)
    }

    /// Work for a live agent only; these executions must never be dispatched again.
    pub async fn pending_output_acks(
        &self,
        sandbox: Uuid,
    ) -> Result<Vec<ExecutionOutputAck>, ApiError> {
        // Bound each pass and let other receipts advance if one agent job keeps failing.
        sqlx::query("SELECT execution_id,agent_id,agent_cursor FROM execution_output_acks WHERE sandbox_id=$1 ORDER BY attempts,execution_id LIMIT 16")
            .bind(sandbox.to_string()).fetch_all(&self.pool).await.map_err(db)?
            .iter().map(|row| Ok(ExecutionOutputAck {
                execution_id: Uuid::parse_str(row.try_get("execution_id").map_err(db)?).map_err(|_| internal())?,
                agent_id: Uuid::parse_str(row.try_get("agent_id").map_err(db)?).map_err(|_| internal())?,
                agent_cursor: u64::try_from(row.try_get::<i64, _>("agent_cursor").map_err(db)?).map_err(|_| internal())?,
            })).collect()
    }

    /// Forget a receipt after the target agent confirmed its exact final cursor.
    pub async fn confirm_output_ack(
        &self,
        sandbox: Uuid,
        ack: ExecutionOutputAck,
    ) -> Result<(), ApiError> {
        let mut tx = self.begin_resource_write(ack.execution_id).await?;
        sqlx::query("DELETE FROM execution_output_acks WHERE sandbox_id=$1 AND execution_id=$2 AND agent_id=$3 AND agent_cursor=$4")
            .bind(sandbox.to_string()).bind(ack.execution_id.to_string()).bind(ack.agent_id.to_string())
            .bind(i64::try_from(ack.agent_cursor).map_err(|_| internal())?).execute(&mut *tx).await.map_err(db)?;
        tx.commit().await.map_err(db)
    }

    /// Move a failed receipt behind its peers so that a single bad reply cannot
    /// indefinitely prevent other completed commands from releasing their output.
    pub async fn defer_output_ack(
        &self,
        sandbox: Uuid,
        ack: ExecutionOutputAck,
    ) -> Result<(), ApiError> {
        let mut tx = self.begin_resource_write(ack.execution_id).await?;
        sqlx::query("UPDATE execution_output_acks SET attempts=attempts+1 WHERE sandbox_id=$1 AND execution_id=$2")
            .bind(sandbox.to_string()).bind(ack.execution_id.to_string()).execute(&mut *tx).await.map_err(db)?;
        tx.commit().await.map_err(db)
    }

    pub async fn finish_execution(
        &self,
        id: Uuid,
        state: ExecutionState,
        reason: &str,
    ) -> Result<(), ApiError> {
        if !matches!(
            state,
            ExecutionState::Failed | ExecutionState::Cancelled | ExecutionState::TimedOut
        ) {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "worker cannot synthesize command success",
            ));
        }
        let stored = self.execution(id).await?;
        if stored.execution.state.is_terminal() {
            return Ok(());
        }
        let mut record = stored.execution;
        record.state = state;
        record.cleanup = CleanupState::Complete;
        record.finished_at = Some(Utc::now());
        record.reason = Some(reason.into());
        let event = ExecutionEvent {
            sequence: stored.cursor + 1,
            execution_id: id,
            timestamp: Utc::now(),
            kind: EventKind::Completed,
            data: serde_json::to_value(&record).map_err(|_| internal())?,
        };
        // The control plane synthesized this result; no guest event was observed.
        self.persist_result(&record, &[event], false)
            .await
            .map(drop)
    }
}
