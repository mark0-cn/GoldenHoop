//! A batch submits independent sandbox intents in one control transaction.
//! Native provisioning and collection still belong to each original member.
use goldenhoop_core::{allocation_envelope, validate_create};

use super::*;
use lifecycle::{check_quota_many, insert_sandbox_record};

pub const BATCH_CREATE_SCOPE: &str = "sandbox-batches:create";
const MAX_PAGE: u32 = 100;

impl Store {
    pub async fn create_sandbox_batch(
        &self,
        profile: &RuntimeProfile,
        request: &CreateSandboxBatch,
        key: &str,
    ) -> Result<SandboxBatch, ApiError> {
        let proposed = Uuid::new_v4();
        let mut tx = self.begin_write().await?;
        if let Some(original) = reserve(
            &mut tx,
            BATCH_CREATE_SCOPE,
            key,
            &fingerprint(request)?,
            proposed,
        )
        .await?
        {
            let batch = read(&mut tx, original).await?;
            tx.commit().await.map_err(db)?;
            return Ok(batch);
        }
        if !(1..=MAX_WORKBENCH_BATCH).contains(&request.replicas) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                format!("batch replicas must be 1..={MAX_WORKBENCH_BATCH}"),
            ));
        }
        let template = &request.template;
        validate_create(profile, template)?;
        crate::capacity::check_batch(&mut tx, request).await?;
        if template.ttl_seconds > 86400 {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "installation lifetime quota exceeded",
            ));
        }
        let charge = allocation_envelope(&template.resources, template.child_budget.as_ref())?;
        check_quota_many(&mut tx, &charge, request.replicas).await?;
        let created_at = Utc::now();
        let expires_at = created_at + chrono::Duration::seconds(template.ttl_seconds as i64);
        sqlx::query(
            "INSERT INTO sandbox_batches(id,created_at,expires_at,replicas) VALUES($1,$2,$3,$4)",
        )
        .bind(proposed.to_string())
        .bind(created_at.to_rfc3339())
        .bind(expires_at.to_rfc3339())
        .bind(i64::from(request.replicas))
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        for ordinal in 0..request.replicas {
            let id = Uuid::new_v4();
            insert_sandbox_record(&mut tx, id, template, created_at, expires_at, &charge).await?;
            self.plan_sandbox_volume_mounts(&mut tx, id, &template.volumes)
                .await?;
            isolated::insert_scope(&mut tx, id, None, template).await?;
            sqlx::query(
                "INSERT INTO sandbox_batch_members(batch_id,ordinal,sandbox_id) VALUES($1,$2,$3)",
            )
            .bind(proposed.to_string())
            .bind(i64::from(ordinal))
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        }
        let batch = read(&mut tx, proposed).await?;
        tx.commit().await.map_err(db)?;
        Ok(batch)
    }

    pub async fn sandbox_batch(&self, id: Uuid) -> Result<SandboxBatch, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let batch = read(&mut tx, id).await?;
        tx.commit().await.map_err(db)?;
        Ok(batch)
    }

    pub async fn sandbox_batches(
        &self,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<SandboxBatchPage, ApiError> {
        if !(1..=MAX_PAGE).contains(&limit) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                format!("batch page limit must be 1..={MAX_PAGE}"),
            ));
        }
        let mut tx = self.pool.begin().await.map_err(db)?;
        let ids = sqlx::query_scalar::<_, String>(
            "SELECT id FROM sandbox_batches WHERE id>$1 ORDER BY id LIMIT $2",
        )
        .bind(after.map(|id| id.to_string()).unwrap_or_default())
        .bind(i64::from(limit) + 1)
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
        let more = ids.len() > limit as usize;
        let mut items = Vec::with_capacity(ids.len().min(limit as usize));
        for id in ids.iter().take(limit as usize) {
            items.push(read(&mut tx, Uuid::parse_str(id).map_err(|_| internal())?).await?);
        }
        tx.commit().await.map_err(db)?;
        let next_cursor = if more {
            items.last().map(|batch| batch.id)
        } else {
            None
        };
        Ok(SandboxBatchPage { items, next_cursor })
    }

    /// A batch has one irreversible stop intent. Replay preserves its
    /// original operations, even if some members have since been collected.
    pub async fn terminate_sandbox_batch(&self, id: Uuid) -> Result<SandboxBatch, ApiError> {
        let mut tx = self.begin_write().await?;
        let batch = read(&mut tx, id).await?;
        if batch.termination_requested_at.is_some() {
            tx.commit().await.map_err(db)?;
            return Ok(batch);
        }
        let requested_at = Utc::now();
        for member in &batch.members {
            let sandbox = member.sandbox.id;
            let operation = Self::set_desired_tx(
                &mut tx,
                sandbox,
                DesiredState::Terminated,
                "batch-stop",
                Some(id),
            )
            .await?;
            let updated = sqlx::query(
                "UPDATE sandbox_batch_members SET termination_operation=$1
                 WHERE batch_id=$2 AND sandbox_id=$3 AND termination_operation IS NULL",
            )
            .bind(operation.id.to_string())
            .bind(id.to_string())
            .bind(sandbox.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
            if updated.rows_affected() != 1 {
                return Err(internal());
            }
        }
        sqlx::query("UPDATE sandbox_batches SET termination_requested_at=$1 WHERE id=$2")
            .bind(requested_at.to_rfc3339())
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let batch = read(&mut tx, id).await?;
        tx.commit().await.map_err(db)?;
        Ok(batch)
    }
}

async fn read(tx: &mut crate::MetadataTx<'_>, id: Uuid) -> Result<SandboxBatch, ApiError> {
    let parent = sqlx::query(
        "SELECT created_at,expires_at,replicas,termination_requested_at FROM sandbox_batches WHERE id=$1",
    ).bind(id.to_string()).fetch_optional(&mut **tx).await.map_err(db)?
        .ok_or_else(|| not_found("sandbox batch"))?;
    let created_at = timestamp(parent.try_get("created_at").map_err(db)?)?;
    let expires_at = timestamp(parent.try_get("expires_at").map_err(db)?)?;
    let replicas: u32 = parent
        .try_get::<i64, _>("replicas")
        .map_err(db)?
        .try_into()
        .map_err(|_| internal())?;
    let termination_requested_at = parent
        .try_get::<Option<&str>, _>("termination_requested_at")
        .map_err(db)?
        .map(timestamp)
        .transpose()?;
    let rows = sqlx::query(
        "SELECT m.ordinal,m.sandbox_id,m.termination_operation,s.payload AS sandbox,
                c.payload AS created,t.payload AS terminated
         FROM sandbox_batch_members m
         JOIN sandboxes s ON s.id=m.sandbox_id
         JOIN operations c ON c.id=s.create_operation AND c.resource_id=s.id AND c.kind='create'
         LEFT JOIN operations t ON t.id=m.termination_operation AND t.resource_id=s.id AND t.kind='terminate'
         WHERE m.batch_id=$1 ORDER BY m.ordinal",
    ).bind(id.to_string()).fetch_all(&mut **tx).await.map_err(db)?;
    if rows.len() != replicas as usize || !(1..=MAX_WORKBENCH_BATCH).contains(&replicas) {
        return Err(internal());
    }
    let mut members = Vec::with_capacity(rows.len());
    for (ordinal, row) in rows.into_iter().enumerate() {
        let sandbox: Sandbox = decode(row.try_get("sandbox").map_err(db)?)?;
        let create_operation: Operation = decode(row.try_get("created").map_err(db)?)?;
        let termination_operation: Option<Operation> = row
            .try_get::<Option<&str>, _>("terminated")
            .map_err(db)?
            .map(decode)
            .transpose()?;
        if row.try_get::<i64, _>("ordinal").map_err(db)? != ordinal as i64
            || row.try_get::<&str, _>("sandbox_id").map_err(db)? != sandbox.id.to_string()
            || sandbox.created_at != created_at
            || sandbox.expires_at != expires_at
            || create_operation.resource_id != sandbox.id
            || row
                .try_get::<Option<&str>, _>("termination_operation")
                .map_err(db)?
                .is_some()
                != termination_operation.is_some()
            || termination_requested_at.is_some() != termination_operation.is_some()
            || termination_operation
                .as_ref()
                .is_some_and(|op| op.resource_id != sandbox.id)
        {
            return Err(internal());
        }
        members.push(SandboxBatchMember {
            sandbox,
            create_operation,
            termination_operation,
        });
    }
    Ok(SandboxBatch {
        id,
        created_at,
        expires_at,
        termination_requested_at,
        members,
    })
}

fn timestamp(value: &str) -> Result<DateTime<Utc>, ApiError> {
    value.parse::<DateTime<Utc>>().map_err(|_| internal())
}
