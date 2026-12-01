use goldenhoop_core::{expired, transition};
use serde_json::json;
use sqlx::{Row, postgres::PgRow};

use super::{
    ApiError, ErrorCode, PgConnection, PostgresControl, Uuid, append_observation, database_time,
    db, decode, encode, internal, not_found, reserve_key, write,
};
use crate::{
    CleanupState, DesiredState, Operation, OperationState, RuntimeHandle, SandboxState,
    StoredSandbox, fingerprint, tag,
};

/// Identity of the single durable startup dispatch for this root sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootBoot {
    pub sandbox_id: Uuid,
    pub dispatch_id: Uuid,
}

/// Private collection evidence from the original runtime. The trusted worker
/// must have confirmed removal and permanently fenced the original dispatch
/// against reopening. A missing lookup is not sufficient.
#[derive(Debug, Clone)]
pub struct RootCollection {
    pub boot: RootBoot,
    pub handle: RuntimeHandle,
}

#[derive(Debug, Clone)]
pub struct RootWork {
    pub stored: StoredSandbox,
    /// A worker can observe and collect this dispatch after a restart.
    /// Reading its identity does not grant a fresh startup attempt.
    pub boot: Option<RootBoot>,
}

impl PostgresControl {
    pub async fn root_work(&self, id: Uuid) -> Result<RootWork, ApiError> {
        fetch_root(&self.pool, id).await
    }

    pub async fn live_roots(&self) -> Result<Vec<RootWork>, ApiError> {
        sqlx::query(
            "SELECT b.* FROM goldenhoop_control.sandboxes b
             JOIN goldenhoop_control.sandbox_scopes s ON s.sandbox_id=b.id
             WHERE s.parent_id IS NULL AND b.cleanup <> 'complete' ORDER BY b.id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db)?
        .iter()
        .map(root_row)
        .collect()
    }

    /// Spend the startup dispatch before any external effect. The caller must
    /// reconcile the original dispatch if its commit or delivery is uncertain.
    pub async fn claim_root_boot(&self, id: Uuid) -> Result<Option<RootBoot>, ApiError> {
        let mut tx = write(&self.pool).await?;
        let mut root = fetch_root(&mut *tx, id).await?;
        let now = database_time(&mut tx).await?;
        let sandbox = &root.stored.sandbox;
        if root.boot.is_some()
            || sandbox.state != SandboxState::Pending
            || sandbox.desired_state != DesiredState::Running
            || expired(sandbox, now)
        {
            tx.commit().await.map_err(db)?;
            return Ok(None);
        }
        let boot = RootBoot {
            sandbox_id: id,
            dispatch_id: Uuid::new_v4(),
        };
        root.boot = Some(boot);
        root.stored.sandbox.state = transition(sandbox.state, SandboxState::Starting)?;
        let mut creation = operation(&mut tx, id, root.stored.create_operation).await?;
        if creation.state != OperationState::Pending {
            return Err(internal());
        }
        creation.state = OperationState::Running;
        save_root(&mut tx, &root).await?;
        save_operation(&mut tx, &creation).await?;
        tx.commit().await.map_err(db)?;
        Ok(Some(boot))
    }

    /// Record a verified ready observation; provisioning alone is no evidence
    /// of readiness. A late observation cannot override a stop or expiry.
    pub async fn observe_root_running(
        &self,
        boot: RootBoot,
        handle: &RuntimeHandle,
    ) -> Result<(), ApiError> {
        let mut tx = write(&self.pool).await?;
        let mut root = fetch_root(&mut *tx, boot.sandbox_id).await?;
        verify_generation(&root, boot, handle)?;
        let now = database_time(&mut tx).await?;
        let sandbox = &mut root.stored.sandbox;
        if sandbox.desired_state != DesiredState::Running || expired(sandbox, now) {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "ready observation arrived after stop intent or expiry",
            ));
        }
        if sandbox.state == SandboxState::Running && root.stored.handle.as_ref() == Some(handle) {
            return tx.commit().await.map_err(db);
        }
        let mut creation =
            operation(&mut tx, boot.sandbox_id, root.stored.create_operation).await?;
        if creation.state != OperationState::Running {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "root has no unresolved startup dispatch",
            ));
        }
        sandbox.state = transition(sandbox.state, SandboxState::Running)?;
        sandbox.observed_at = Some(now);
        root.stored.handle = Some(handle.clone());
        root.stored.ever_running = true;
        creation.state = OperationState::Succeeded;
        creation.finished_at = Some(now);
        save_root(&mut tx, &root).await?;
        save_operation(&mut tx, &creation).await?;
        tx.commit().await.map_err(db)
    }

    pub async fn request_root_stop(&self, id: Uuid, key: &str) -> Result<Operation, ApiError> {
        let mut tx = write(&self.pool).await?;
        let scope = format!("sandboxes:{id}:terminate");
        let operation_id = Uuid::new_v4();
        if let Some(saved) = reserve_key(
            &mut tx,
            &scope,
            key,
            &fingerprint(&DesiredState::Terminated)?,
            operation_id,
        )
        .await?
        {
            let replay = operation(&mut tx, id, saved).await?;
            tx.commit().await.map_err(db)?;
            return Ok(replay);
        }
        let mut root = fetch_root(&mut *tx, id).await?;
        if let Some(pending) = pending_stop(&mut tx, id).await? {
            sqlx::query(
                "UPDATE goldenhoop_control.idempotency SET resource_id=$3
                 WHERE scope=$1 AND client_key=$2",
            )
            .bind(scope)
            .bind(key)
            .bind(pending.id)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
            tx.commit().await.map_err(db)?;
            return Ok(pending);
        }
        let now = database_time(&mut tx).await?;
        let complete = root.stored.sandbox.cleanup == CleanupState::Complete;
        let stop = Operation {
            id: operation_id,
            resource_id: id,
            state: if complete {
                OperationState::Succeeded
            } else {
                OperationState::Pending
            },
            created_at: now,
            finished_at: complete.then_some(now),
            error: None,
        };
        if !complete {
            root.stored.sandbox.desired_state = DesiredState::Terminated;
            save_root(&mut tx, &root).await?;
            let mut creation = operation(&mut tx, id, root.stored.create_operation).await?;
            if !creation.state.is_terminal() {
                creation.state = OperationState::Cancelled;
                creation.finished_at = Some(now);
                creation.error = Some(ApiError::new(
                    ErrorCode::Conflict,
                    "operation superseded by desired-state request",
                ));
                save_operation(&mut tx, &creation).await?;
            }
        }
        sqlx::query(
            "INSERT INTO goldenhoop_control.operations(id,resource_id,kind,state,payload)
             VALUES($1,$2,'terminate',$3,$4)",
        )
        .bind(stop.id)
        .bind(id)
        .bind(tag(&stop.state)?)
        .bind(encode(&stop)?)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        audit_operation(&mut tx, &stop).await?;
        tx.commit().await.map_err(db)?;
        Ok(stop)
    }

    /// Complete an original stop only with native evidence for a dispatched
    /// root. An undispatched root can close without a runtime receipt.
    pub async fn complete_root_stop(
        &self,
        id: Uuid,
        collected: Option<&RootCollection>,
    ) -> Result<(), ApiError> {
        let mut tx = write(&self.pool).await?;
        let mut root = fetch_root(&mut *tx, id).await?;
        match (root.boot, collected) {
            (Some(_), Some(evidence)) => verify_generation(&root, evidence.boot, &evidence.handle)?,
            (None, None) => {}
            (Some(_), None) => {
                return Err(ApiError::new(
                    ErrorCode::InvalidState,
                    "dispatched sandbox still requires original runtime collection",
                ));
            }
            _ => return Err(wrong_generation()),
        }
        let sandbox = &mut root.stored.sandbox;
        if sandbox.desired_state != DesiredState::Terminated {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "sandbox has no durable stop intent",
            ));
        }
        if sandbox.cleanup == CleanupState::Complete {
            return tx.commit().await.map_err(db);
        }
        let mut stop = pending_stop(&mut tx, id).await?.ok_or_else(internal)?;
        let now = database_time(&mut tx).await?;
        let stopping = match sandbox.state {
            SandboxState::Stopping | SandboxState::Failed => sandbox.state,
            previous => transition(previous, SandboxState::Stopping)?,
        };
        sandbox.state = if stopping == SandboxState::Failed {
            stopping
        } else {
            transition(stopping, SandboxState::Terminated)?
        };
        sandbox.observed_at = Some(now);
        sandbox.cleanup = CleanupState::Complete;
        if let Some(evidence) = collected {
            // Keep the original handle as a private tombstone for late retries.
            root.stored.handle = Some(evidence.handle.clone());
        }
        stop.state = OperationState::Succeeded;
        stop.finished_at = Some(now);
        save_root(&mut tx, &root).await?;
        save_operation(&mut tx, &stop).await?;
        tx.commit().await.map_err(db)
    }
}

async fn fetch_root<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    id: Uuid,
) -> Result<RootWork, ApiError> {
    root_row(
        &sqlx::query(
            "SELECT b.* FROM goldenhoop_control.sandboxes b
             JOIN goldenhoop_control.sandbox_scopes s ON s.sandbox_id=b.id
             WHERE b.id=$1 AND s.parent_id IS NULL",
        )
        .bind(id)
        .fetch_optional(executor)
        .await
        .map_err(db)?
        .ok_or_else(|| not_found("root sandbox"))?,
    )
}

fn root_row(row: &PgRow) -> Result<RootWork, ApiError> {
    let id: Uuid = row.try_get("id").map_err(db)?;
    let sandbox: crate::Sandbox = decode(row.try_get("payload").map_err(db)?)?;
    let request: crate::CreateSandbox = decode(row.try_get("request").map_err(db)?)?;
    if sandbox.id != id
        || sandbox.profile != request.profile
        || tag(&sandbox.state)? != row.try_get::<&str, _>("state").map_err(db)?
        || tag(&sandbox.desired_state)? != row.try_get::<&str, _>("desired").map_err(db)?
        || tag(&sandbox.cleanup)? != row.try_get::<&str, _>("cleanup").map_err(db)?
    {
        return Err(internal());
    }
    let boot = row
        .try_get::<Option<Uuid>, _>("start_dispatch_id")
        .map_err(db)?
        .map(|dispatch_id| RootBoot {
            sandbox_id: id,
            dispatch_id,
        });
    let stored = StoredSandbox {
        sandbox,
        request,
        handle: row
            .try_get::<Option<&str>, _>("handle")
            .map_err(db)?
            .map(decode)
            .transpose()?,
        ever_running: row.try_get("ever_running").map_err(db)?,
        create_operation: row.try_get("create_operation").map_err(db)?,
    };
    Ok(RootWork { stored, boot })
}

fn wrong_generation() -> ApiError {
    ApiError::new(
        ErrorCode::Conflict,
        "runtime evidence does not match the original startup dispatch",
    )
}

fn verify_generation(
    root: &RootWork,
    boot: RootBoot,
    handle: &RuntimeHandle,
) -> Result<(), ApiError> {
    if root.boot != Some(boot)
        || handle.sandbox_id != root.stored.sandbox.id
        || handle.profile != root.stored.sandbox.profile
        || handle.backend_ref.is_empty()
        || root
            .stored
            .handle
            .as_ref()
            .is_some_and(|original| original != handle)
    {
        return Err(wrong_generation());
    }
    Ok(())
}

async fn save_root(connection: &mut PgConnection, root: &RootWork) -> Result<(), ApiError> {
    let saved = &root.stored;
    let sandbox = &saved.sandbox;
    sqlx::query(
        "UPDATE goldenhoop_control.sandboxes SET desired=$2,state=$3,cleanup=$4,payload=$5,
            handle=$6,ever_running=$7,start_dispatch_id=$8 WHERE id=$1",
    )
    .bind(sandbox.id)
    .bind(tag(&sandbox.desired_state)?)
    .bind(tag(&sandbox.state)?)
    .bind(tag(&sandbox.cleanup)?)
    .bind(encode(sandbox)?)
    .bind(saved.handle.as_ref().map(encode).transpose()?)
    .bind(saved.ever_running)
    .bind(root.boot.map(|boot| boot.dispatch_id))
    .execute(&mut *connection)
    .await
    .map_err(db)?;
    append_observation(
        connection,
        sandbox.id,
        sandbox.id,
        "sandbox",
        json!({"state":sandbox.state,"cleanup":sandbox.cleanup,"desired":sandbox.desired_state}),
    )
    .await
}

async fn operation(
    connection: &mut PgConnection,
    root: Uuid,
    id: Uuid,
) -> Result<Operation, ApiError> {
    let payload: String = sqlx::query_scalar(
        "SELECT payload FROM goldenhoop_control.operations WHERE id=$1 AND resource_id=$2",
    )
    .bind(id)
    .bind(root)
    .fetch_optional(connection)
    .await
    .map_err(db)?
    .ok_or_else(|| not_found("operation"))?;
    let op: Operation = decode(&payload)?;
    if op.id != id || op.resource_id != root {
        return Err(internal());
    }
    Ok(op)
}

async fn pending_stop(
    connection: &mut PgConnection,
    root: Uuid,
) -> Result<Option<Operation>, ApiError> {
    let payload: Option<String> = sqlx::query_scalar(
        "SELECT payload FROM goldenhoop_control.operations WHERE resource_id=$1 AND kind='terminate'
         AND state IN('pending','running')",
    )
    .bind(root)
    .fetch_optional(connection)
    .await
    .map_err(db)?;
    payload.as_deref().map(decode).transpose()
}

async fn save_operation(connection: &mut PgConnection, op: &Operation) -> Result<(), ApiError> {
    let changed = sqlx::query(
        "UPDATE goldenhoop_control.operations SET state=$3,payload=$4
         WHERE id=$1 AND resource_id=$2 AND state IN('pending','running')",
    )
    .bind(op.id)
    .bind(op.resource_id)
    .bind(tag(&op.state)?)
    .bind(encode(op)?)
    .execute(&mut *connection)
    .await
    .map_err(db)?
    .rows_affected();
    if changed != 1 {
        return Err(internal());
    }
    audit_operation(connection, op).await
}

async fn audit_operation(connection: &mut PgConnection, op: &Operation) -> Result<(), ApiError> {
    append_observation(
        connection,
        op.resource_id,
        op.id,
        "operation",
        json!({"state":op.state}),
    )
    .await
}
