use super::*;
use goldenhoop_runtime::RootfsPinObservation;

pub(super) async fn retire_version(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    value: &mut StoredTemplateVersion,
    error: Option<ApiError>,
    publication_state: OperationState,
) -> Result<Operation, ApiError> {
    if let Some(id) = value.retire_operation {
        return operation(tx, id, value.pin.version, "template_version_retire").await;
    }
    let op = insert_operation(
        tx,
        Uuid::new_v4(),
        value.pin.version,
        "template_version_retire",
        OperationState::Running,
    )
    .await?;
    sqlx::query("UPDATE templates SET current_version=NULL WHERE id=? AND current_version=?")
        .bind(value.pin.template.to_string())
        .bind(value.pin.version.to_string())
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    settle_operation(
        tx,
        value.pin.publication,
        value.pin.version,
        "template_publish",
        publication_state,
        error.clone(),
    )
    .await?;
    value.phase = TemplateVersionPhase::Retiring;
    value.retire_operation = Some(op.id);
    value.error = error;
    // Even an undispatched key retains usage until the native store confirms a
    // permanent preemptive tombstone. A stale waiter may still send its old call.
    save_version(tx, value).await?;
    Ok(op)
}
impl Store {
    pub async fn retire_template_version(
        &self,
        version: Uuid,
        key: &str,
    ) -> Result<Operation, ApiError> {
        let id = Uuid::new_v4();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let scope = format!("template-versions:{version}:retire");
        if let Some(previous) = reserve(&mut tx, &scope, key, "retire", id).await? {
            let value = operation(&mut tx, previous, version, "template_version_retire").await?;
            tx.commit().await.map_err(db)?;
            return Ok(value);
        }
        let mut value = load_version(&mut tx, version).await?;
        let op = retire_version(&mut tx, &mut value, None, OperationState::Cancelled).await?;
        sqlx::query("UPDATE idempotency SET resource_id=? WHERE scope=? AND client_key=?")
            .bind(op.id.to_string())
            .bind(scope)
            .bind(key)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)?;
        Ok(op)
    }
    pub async fn retire_template(&self, template: Uuid, key: &str) -> Result<Operation, ApiError> {
        let id = Uuid::new_v4();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let scope = format!("templates:{template}:retire");
        if let Some(previous) = reserve(&mut tx, &scope, key, "retire", id).await? {
            let value = operation(&mut tx, previous, template, "template_retire").await?;
            tx.commit().await.map_err(db)?;
            return Ok(value);
        }
        let catalog = load_template(&mut tx, template).await?;
        if let Some(previous) = catalog.retire_operation {
            sqlx::query("UPDATE idempotency SET resource_id=? WHERE scope=? AND client_key=?")
                .bind(previous.to_string())
                .bind(scope)
                .bind(key)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            let value = operation(&mut tx, previous, template, "template_retire").await?;
            tx.commit().await.map_err(db)?;
            return Ok(value);
        }
        insert_operation(
            &mut tx,
            id,
            template,
            "template_retire",
            OperationState::Running,
        )
        .await?;
        sqlx::query(
            "UPDATE templates SET current_version=NULL,retired=1,retire_operation=? WHERE id=?",
        )
        .bind(id.to_string())
        .bind(template.to_string())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM template_versions WHERE template_id=? AND phase!='closed' ORDER BY id",
        )
        .bind(template.to_string())
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
        for version in &ids {
            let mut value =
                load_version(&mut tx, Uuid::parse_str(version).map_err(|_| internal())?).await?;
            retire_version(&mut tx, &mut value, None, OperationState::Cancelled).await?;
        }
        let op = if ids.is_empty() {
            settle_operation(
                &mut tx,
                id,
                template,
                "template_retire",
                OperationState::Succeeded,
                None,
            )
            .await?
        } else {
            operation(&mut tx, id, template, "template_retire").await?
        };
        tx.commit().await.map_err(db)?;
        Ok(op)
    }
    /// Retain the version hold until every accepted allocation has its own
    /// independent copy or positive original-target collection acknowledgement.
    pub async fn template_version_closed(
        &self,
        version: Uuid,
        observed: &RootfsPinObservation,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let mut value = load_version(&mut tx, version).await?;
        observed.require_closed(&value.pin)?;
        if value.phase == TemplateVersionPhase::Closed {
            tx.commit().await.map_err(db)?;
            return Ok(());
        }
        if value.phase != TemplateVersionPhase::Retiring {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "template pin has no original retirement intent",
            ));
        }
        if super::allocations::pending(&mut tx, version).await? {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "template version still has pending independent target copies",
            ));
        }
        value.phase = TemplateVersionPhase::Closed;
        value.source_reserved = false;
        value.close_receipt = Some(
            serde_json::json!({"request_sha256":observed.request_sha256,"receipt":observed.receipt}),
        );
        save_version(&mut tx, &value).await?;
        settle_operation(
            &mut tx,
            value.retire_operation.ok_or_else(internal)?,
            version,
            "template_version_retire",
            OperationState::Succeeded,
            None,
        )
        .await?;
        let catalog = load_template(&mut tx, value.pin.template).await?;
        if let Some(id) = catalog.retire_operation {
            let outstanding: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM template_versions WHERE template_id=? AND phase!='closed')")
                .bind(catalog.id.to_string()).fetch_one(&mut *tx).await.map_err(db)?;
            if !outstanding {
                settle_operation(
                    &mut tx,
                    id,
                    catalog.id,
                    "template_retire",
                    OperationState::Succeeded,
                    None,
                )
                .await?;
            }
        }
        tx.commit().await.map_err(db)?;
        Ok(())
    }
}
