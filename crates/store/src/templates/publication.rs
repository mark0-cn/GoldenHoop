use super::*;
use goldenhoop_runtime::RootfsPinObservation;

impl Store {
    /// End the publication while retaining the original pin/source until a
    /// permanent native closure is acknowledged, including pre-dispatch errors.
    pub async fn fail_template_publication(
        &self,
        version: Uuid,
        error: &ApiError,
    ) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let mut value = load_version(&mut tx, version).await?;
        if matches!(
            value.phase,
            TemplateVersionPhase::Pending
                | TemplateVersionPhase::Verifying
                | TemplateVersionPhase::Unknown
        ) {
            retire_version(
                &mut tx,
                &mut value,
                Some(error.clone()),
                OperationState::Failed,
            )
            .await?;
        }
        tx.commit().await.map_err(db)?;
        Ok(())
    }
    /// Preserve uncertain native effects and permanent source usage. A stale
    /// error cannot regress a concurrently Ready or Closed version.
    pub async fn template_reconciliation_error(
        &self,
        version: Uuid,
        error: &ApiError,
    ) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let mut value = load_version(&mut tx, version).await?;
        match value.phase {
            TemplateVersionPhase::Pending => {
                value.error = Some(error.clone());
                save_version(&mut tx, &value).await?;
                settle_operation(
                    &mut tx,
                    value.pin.publication,
                    version,
                    "template_publish",
                    OperationState::Pending,
                    Some(error.clone()),
                )
                .await?;
            }
            TemplateVersionPhase::Verifying | TemplateVersionPhase::Unknown => {
                value.phase = TemplateVersionPhase::Unknown;
                value.error = Some(error.clone());
                save_version(&mut tx, &value).await?;
                settle_operation(
                    &mut tx,
                    value.pin.publication,
                    version,
                    "template_publish",
                    OperationState::Running,
                    Some(error.clone()),
                )
                .await?;
            }
            TemplateVersionPhase::Retiring => {
                settle_operation(
                    &mut tx,
                    value.retire_operation.ok_or_else(internal)?,
                    version,
                    "template_version_retire",
                    OperationState::Running,
                    Some(error.clone()),
                )
                .await?;
            }
            TemplateVersionPhase::Ready | TemplateVersionPhase::Closed => {}
        }
        tx.commit().await.map_err(db)?;
        Ok(())
    }
    pub async fn create_template(&self, name: &str, key: &str) -> Result<StoredTemplate, ApiError> {
        let name = super::name(name)?;
        let id = Uuid::new_v4();
        let mut tx = self.begin_write().await?;
        if let Some(previous) =
            reserve(&mut tx, "templates:create", key, &fingerprint(&name)?, id).await?
        {
            let value = load_template(&mut tx, previous).await?;
            tx.commit().await.map_err(db)?;
            return Ok(value);
        }
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM templates WHERE retired=0")
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
        let budget = crate::capacity::budget(&mut tx).await?;
        budget.require_fresh()?;
        let caps = budget.effective(Uuid::nil(), "");
        if count as u64
            >= goldenhoop_protocol::capacity::limit(
                &caps,
                goldenhoop_protocol::capacity::Metric::NativeTemplates,
                1024,
            )
        {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "active native template quota exceeded",
            ));
        }
        let op = insert_operation(
            &mut tx,
            Uuid::new_v4(),
            id,
            "template_create",
            OperationState::Succeeded,
        )
        .await?;
        sqlx::query(
            "INSERT INTO templates(id,name,created_at,create_operation) VALUES($1,$2,$3,$4)",
        )
        .bind(id.to_string())
        .bind(name)
        .bind(op.created_at.to_rfc3339())
        .bind(op.id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        let value = load_template(&mut tx, id).await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }
    pub async fn template(&self, id: Uuid) -> Result<StoredTemplate, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = load_template(&mut tx, id).await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }
    pub async fn template_version(&self, version: Uuid) -> Result<StoredTemplateVersion, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = load_version(&mut tx, version).await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }
    /// Reserve source content and freeze all intent in the same transaction as
    /// snapshot deletion. This performs no native call or sandbox allocation.
    pub async fn create_template_version(
        &self,
        template: Uuid,
        snapshot: Uuid,
        definition: &TemplateDefinition,
        expected_current: Option<Uuid>,
        profile: &RuntimeProfile,
        key: &str,
    ) -> Result<StoredTemplateVersion, ApiError> {
        if template.is_nil() || snapshot.is_nil() || expected_current.is_some_and(|id| id.is_nil())
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "template publication IDs are invalid",
            ));
        }
        let version = Uuid::new_v4();
        let mut tx = self.begin_write().await?;
        let scope = format!("templates:{template}:versions:create");
        if let Some(previous) = reserve(
            &mut tx,
            &scope,
            key,
            &fingerprint(&(snapshot, definition, expected_current))?,
            version,
        )
        .await?
        {
            let value = load_version(&mut tx, previous).await?;
            if value.pin.template != template {
                return Err(internal());
            }
            tx.commit().await.map_err(db)?;
            return Ok(value);
        }
        let catalog = load_template(&mut tx, template).await?;
        if catalog.retired || catalog.current_version != expected_current {
            return Err(conflict(
                "template publication differs from expected current version",
            ));
        }
        let source = super::super::snapshots::load(&mut tx, snapshot).await?;
        let original =
            super::super::isolated::source(&mut tx, source.snapshot.source_sandbox_id).await?;
        let frozen = FrozenTemplateDefinition::normalize(profile, &source, &original, definition)?;
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM template_versions WHERE phase!='closed'")
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?;
        let held: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM template_versions WHERE source_reserved=1")
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?;
        let budget = crate::capacity::budget(&mut tx).await?;
        budget.require_fresh()?;
        use goldenhoop_protocol::capacity::{Metric, limit};
        let caps = budget.effective(Uuid::nil(), "");
        if count as u64 >= limit(&caps, Metric::NativeVersions, 8192)
            || held as u64 >= limit(&caps, Metric::NativeVersions, 128)
        {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "template version content-reference quota exceeded",
            ));
        }
        let op = insert_operation(
            &mut tx,
            Uuid::new_v4(),
            version,
            "template_publish",
            OperationState::Pending,
        )
        .await?;
        let pin = frozen.pin(template, version, op.id, frozen.fingerprint()?);
        pin.validate_identity()?;
        sqlx::query("INSERT INTO template_versions(id,template_id,snapshot_id,publication,expected_current,definition,pin_request,pin_request_sha256,phase,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'pending',$9)")
            .bind(version.to_string()).bind(template.to_string()).bind(snapshot.to_string()).bind(op.id.to_string())
            .bind(expected_current.map(|id| id.to_string())).bind(encode(&frozen)?).bind(encode(&pin)?).bind(pin.fingerprint()?)
            .bind(op.created_at.to_rfc3339()).execute(&mut *tx).await.map_err(db)?;
        let value = load_version(&mut tx, version).await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }
    /// Mark before dispatch. Reconciliation must reuse this exact pin identity;
    /// this method cannot grant a different version or reopen a retired key.
    pub async fn begin_template_publication(
        &self,
        version: Uuid,
    ) -> Result<StoredTemplateVersion, ApiError> {
        let mut tx = self.begin_write().await?;
        let mut value = load_version(&mut tx, version).await?;
        if !matches!(
            value.phase,
            TemplateVersionPhase::Pending
                | TemplateVersionPhase::Verifying
                | TemplateVersionPhase::Unknown
        ) {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "template publication is no longer open",
            ));
        }
        let catalog = load_template(&mut tx, value.pin.template).await?;
        if catalog.retired || catalog.current_version != value.expected_current {
            retire_version(
                &mut tx,
                &mut value,
                Some(conflict("template current version changed before dispatch")),
                OperationState::Failed,
            )
            .await?;
        } else {
            let source = super::super::snapshots::load(&mut tx, value.pin.snapshot_id).await?;
            if source.snapshot.state != SnapshotState::Ready
                || source.source_fenced
                || source.snapshot.cleanup != CleanupState::Pending
                || source.source_handle != value.pin.source
                || source.runtime_reference.as_ref() != Some(&value.pin.reference)
                || source.snapshot.manifest.as_ref().map(encode).transpose()?
                    != Some(encode(&value.pin.manifest)?)
            {
                return Err(conflict(
                    "template source changed before original pin dispatch",
                ));
            }
            value.dispatched = true;
            value.phase = TemplateVersionPhase::Verifying;
            value.error = None;
            save_version(&mut tx, &value).await?;
            settle_operation(
                &mut tx,
                value.pin.publication,
                version,
                "template_publish",
                OperationState::Running,
                None,
            )
            .await?;
        }
        tx.commit().await.map_err(db)?;
        Ok(value)
    }
    pub async fn template_publication_unknown(
        &self,
        version: Uuid,
        error: &ApiError,
    ) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let mut value = load_version(&mut tx, version).await?;
        if !value.dispatched
            || !matches!(
                value.phase,
                TemplateVersionPhase::Verifying | TemplateVersionPhase::Unknown
            )
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "template has no uncertain original pin publication",
            ));
        }
        value.phase = TemplateVersionPhase::Unknown;
        value.error = Some(error.clone());
        save_version(&mut tx, &value).await?;
        settle_operation(
            &mut tx,
            value.pin.publication,
            version,
            "template_publish",
            OperationState::Running,
            Some(error.clone()),
        )
        .await?;
        tx.commit().await.map_err(db)?;
        Ok(())
    }
    /// Commit only a fresh verified original hold. The SQL CAS and the source
    /// reservation are atomic; a losing publication retains its own close work.
    pub async fn template_publication_ready(
        &self,
        version: Uuid,
        observed: &RootfsPinObservation,
    ) -> Result<StoredTemplateVersion, ApiError> {
        let mut tx = self.begin_write().await?;
        let mut value = load_version(&mut tx, version).await?;
        observed.require_verified_held(&value.pin)?;
        if value.definition.definition.startup.is_some() {
            observed.require_startup(&value.pin)?;
        }
        if value.pin.defaults.is_none() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "legacy content-only version has no bound native machine defaults",
            ));
        }
        if value.phase == TemplateVersionPhase::Ready {
            tx.commit().await.map_err(db)?;
            return Ok(value);
        }
        if !value.dispatched
            || !matches!(
                value.phase,
                TemplateVersionPhase::Verifying | TemplateVersionPhase::Unknown
            )
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "template publication cannot become Ready from this phase",
            ));
        }
        value.phase = TemplateVersionPhase::Ready;
        value.error = None;
        save_version(&mut tx, &value).await?;
        let changed = sqlx::query("UPDATE templates SET current_version=$1 WHERE id=$2 AND current_version IS NOT DISTINCT FROM $3 AND retired=0")
            .bind(version.to_string()).bind(value.pin.template.to_string()).bind(value.expected_current.map(|id| id.to_string()))
            .execute(&mut *tx).await.map_err(db)?;
        if changed.rows_affected() == 1 {
            settle_operation(
                &mut tx,
                value.pin.publication,
                version,
                "template_publish",
                OperationState::Succeeded,
                None,
            )
            .await?;
        } else {
            retire_version(
                &mut tx,
                &mut value,
                Some(conflict(
                    "concurrent template publication lost expected-current comparison",
                )),
                OperationState::Failed,
            )
            .await?;
        }
        tx.commit().await.map_err(db)?;
        Ok(value)
    }
    /// Select candidates before spending a permit on loading an entire template version.
    pub async fn pending_template_ids(&self) -> Result<Vec<Uuid>, ApiError> {
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM template_versions WHERE phase IN('pending','verifying','unknown','retiring') ORDER BY id LIMIT 256")
          .fetch_all(&self.pool).await.map_err(db)?;
        ids.iter()
            .map(|id| Uuid::parse_str(id).map_err(|_| internal()))
            .collect()
    }

    pub async fn template_version_work(&self) -> Result<Vec<StoredTemplateVersion>, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM template_versions WHERE phase IN('pending','verifying','unknown','retiring') ORDER BY id LIMIT 256")
            .fetch_all(&mut *tx).await.map_err(db)?;
        let mut values = Vec::new();
        for id in ids {
            values
                .push(load_version(&mut tx, Uuid::parse_str(&id).map_err(|_| internal())?).await?);
        }
        tx.commit().await.map_err(db)?;
        Ok(values)
    }
}
