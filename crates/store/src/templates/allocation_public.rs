//! Explicit public target DTOs; native source bindings remain host-side.
use super::*;

impl Store {
    pub async fn redact_template_sandbox(&self, value: &mut Sandbox) -> Result<(), ApiError> {
        if value.reason.is_some() {
            let crate::DbFlag(allocated) = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM template_allocations WHERE target_id=$1 UNION ALL SELECT 1 FROM sandbox_startups WHERE target_id=$2)",
            )
            .bind(value.id.to_string())
            .bind(value.id.to_string())
            .fetch_one(&self.pool)
            .await
            .map_err(db)?;
            if allocated {
                value.reason =
                    Some("original template target state requires reconciliation".into());
            }
        }
        Ok(())
    }
    pub async fn prior_template_allocation(
        &self,
        template: Uuid,
        version: Uuid,
        key: &str,
    ) -> Result<Option<StoredTemplateAllocation>, ApiError> {
        if template.is_nil() || version.is_nil() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "template and version must be nonnil",
            ));
        }
        let previous = self
            .idempotent_resource(
                &format!("templates:{template}:allocate"),
                key,
                &fingerprint(&(template, version))?,
            )
            .await?;
        let Some(target) = previous else {
            return Ok(None);
        };
        let value = self.template_allocation(target).await?;
        if value.template != template || value.version != version {
            return Err(conflict(
                "allocation retry differs from its original immutable version",
            ));
        }
        Ok(Some(value))
    }

    pub async fn template_allocation_if_any(
        &self,
        target: Uuid,
    ) -> Result<Option<StoredTemplateAllocation>, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let crate::DbFlag(present) = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM template_allocations WHERE target_id=$1)",
        )
        .bind(target.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
        let value = if present {
            Some(super::allocations::load(&mut tx, target).await?)
        } else {
            None
        };
        tx.commit().await.map_err(db)?;
        Ok(value)
    }

    pub async fn template_allocation_view(
        &self,
        target: Uuid,
    ) -> Result<TemplateAllocation, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = super::allocations::load(&mut tx, target).await?;
        let mut sandbox = super::super::isolated::source(&mut tx, target)
            .await?
            .sandbox;
        if sandbox.reason.is_some() {
            sandbox.reason = Some("original template target state requires reconciliation".into());
        }
        let operation = operation(
            &mut tx,
            value.restoration.request.restoration,
            target,
            "snapshot_restore",
        )
        .await?;
        let startup = if let Some(binding) = &value.startup {
            let payload: String = sqlx::query_scalar("SELECT payload FROM executions WHERE id=$1")
                .bind(binding.execution.to_string())
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?;
            let mut execution: Execution = decode(&payload)?;
            super::execution_public::redact(&mut execution);
            Some(execution)
        } else {
            None
        };
        let response = TemplateAllocation {
            template_id: value.template,
            version_id: value.version,
            version_sha256: value.version_sha256,
            sandbox,
            operation: super::public::public_operation(operation),
            startup,
        };
        tx.commit().await.map_err(db)?;
        Ok(response)
    }

    /// Resolve allocation operations by their stored kind and original target,
    /// before any generic source/catalog/artifact UUID lookup.
    pub async fn template_allocation_operation_target(
        &self,
        id: Uuid,
    ) -> Result<Option<Uuid>, ApiError> {
        let value: Option<String> = sqlx::query_scalar("SELECT a.target_id FROM operations o JOIN rootfs_snapshot_restorations r ON r.operation_id=o.id AND r.target_id=o.resource_id JOIN template_allocations a ON a.target_id=r.target_id WHERE o.id=$1 AND o.kind='snapshot_restore'")
            .bind(id.to_string()).fetch_optional(&self.pool).await.map_err(db)?;
        value
            .map(|s| Uuid::parse_str(&s).map_err(|_| internal()))
            .transpose()
    }
}
