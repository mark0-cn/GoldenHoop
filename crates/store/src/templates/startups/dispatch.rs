//! Durable dispatch before RPC, original start identity and acknowledgement.
use super::*;

async fn require_handle(
    tx: &mut crate::MetadataTx<'_>,
    value: &StoredTemplateStartup,
    handle: &RuntimeHandle,
) -> Result<(), ApiError> {
    let current = super::super::super::isolated::source(tx, value.target).await?;
    if current.handle.as_ref() != Some(handle)
        || current.sandbox.desired_state != DesiredState::Running
        || goldenhoop_core::expired(&current.sandbox, Utc::now())
        || matches!(
            current.sandbox.state,
            SandboxState::Failed | SandboxState::Terminated | SandboxState::Stopping
        )
    {
        return Err(conflict(
            "startup lost its original live target handle or lifetime",
        ));
    }
    super::super::super::snapshots::require_dispatch(tx, value.target).await?;
    if value.source_execution.is_some() {
        let crate::DbFlag(exists) = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM snapshot_restorations WHERE target_id=$1 AND dispatched=1 AND collected=0 AND runtime_handle=$2)")
            .bind(value.target.to_string()).bind(encode(handle)?).fetch_one(&mut **tx).await.map_err(db)?;
        if !exists {
            return Err(conflict("retained startup has no original memory target"));
        }
    } else {
        let r = super::super::super::rootfs_restorations::load(tx, value.target).await?;
        if !r.dispatched || !r.materialized || r.collected || r.handle.as_ref() != Some(handle) {
            return Err(conflict(
                "startup requires its original independent rootfs copy",
            ));
        }
    }
    Ok(())
}

impl Store {
    /// True authorizes the single initial Start attempt. False grants no replay.
    pub async fn begin_template_startup(
        &self,
        target: Uuid,
        handle: &RuntimeHandle,
    ) -> Result<bool, ApiError> {
        let mut tx = self.begin_write().await?;
        let value = load(&mut tx, target)
            .await?
            .ok_or_else(|| not_found("template startup"))?;
        require_handle(&mut tx, &value, handle).await?;
        if value.source_execution.is_some() {
            return Err(conflict(
                "retained startup can only inspect its captured agent execution",
            ));
        }
        if value.dispatched {
            tx.commit().await.map_err(db)?;
            return Ok(false);
        }
        let row = sqlx::query("SELECT cancel_requested,payload FROM executions WHERE id=$1")
            .bind(value.execution.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
        let execution: Execution = decode(row.try_get("payload").map_err(db)?)?;
        if row
            .try_get::<crate::DbFlag, _>("cancel_requested")
            .map_err(db)?
            .0
            || execution.state != ExecutionState::Pending
            || execution.started_at.is_some()
        {
            return Err(conflict(
                "startup no longer has its original pending command intent",
            ));
        }
        sqlx::query("UPDATE sandbox_startups SET dispatched=1 WHERE target_id=$1")
            .bind(target.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)?;
        Ok(true)
    }

    /// Call only after authenticated original status/events are durably persisted.
    pub async fn acknowledge_template_startup(
        &self,
        target: Uuid,
        handle: &RuntimeHandle,
    ) -> Result<bool, ApiError> {
        let mut tx = self.begin_write().await?;
        let value = load(&mut tx, target)
            .await?
            .ok_or_else(|| not_found("template startup"))?;
        require_handle(&mut tx, &value, handle).await?;
        let row = sqlx::query("SELECT payload,cancel_requested FROM executions WHERE id=$1")
            .bind(value.execution.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
        let execution: Execution = decode(row.try_get("payload").map_err(db)?)?;
        let observed = execution.started_at.is_some()
            && match execution.state {
                ExecutionState::Running => execution.cleanup == CleanupState::Pending,
                ExecutionState::Succeeded => {
                    execution.exit_code == Some(0) && execution.cleanup == CleanupState::Complete
                }
                _ => false,
            };
        if !value.dispatched
            || !observed
            || row
                .try_get::<crate::DbFlag, _>("cancel_requested")
                .map_err(db)?
                .0
        {
            tx.commit().await.map_err(db)?;
            return Ok(false);
        }
        if value
            .started_at
            .is_some_and(|previous| execution.started_at != Some(previous))
        {
            return Err(conflict(
                "startup acknowledgement changed its original start identity",
            ));
        }
        sqlx::query("UPDATE sandbox_startups SET acknowledged=1,started_at=$1 WHERE target_id=$2")
            .bind(
                execution
                    .started_at
                    .map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)),
            )
            .bind(target.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)?;
        Ok(true)
    }
}
