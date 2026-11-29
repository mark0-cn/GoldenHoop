//! Explicit public projections and typed operation ownership, never raw receipts.
use super::*;

impl From<&TemplateSpec> for TemplateDefinition {
    fn from(value: &TemplateSpec) -> Self {
        Self {
            defaults: value.defaults.clone(),
            startup: value.startup.clone(),
        }
    }
}

pub(super) fn public_error(value: &ApiError) -> ApiError {
    let message = match value.code {
        ErrorCode::InvalidRequest => "template defaults fail runtime validation",
        ErrorCode::UnsupportedCapability => "template requests an unavailable feature",
        ErrorCode::BackendUnavailable => "original runtime has not confirmed the template state",
        ErrorCode::Conflict => {
            "template publication identity or expected current version conflicted"
        }
        ErrorCode::QuotaExceeded => "template capacity limit was reached",
        ErrorCode::InvalidState => "template lifecycle state forbids this operation",
        _ => "template operation could not be confirmed",
    };
    let mut result = ApiError::new(value.code, message);
    result.retryable = value.retryable;
    result.request_id = value.request_id;
    result
}
pub(super) fn public_operation(mut value: Operation) -> Operation {
    value.error = value.error.as_ref().map(public_error);
    value
}
fn version_view(value: StoredTemplateVersion) -> TemplateVersion {
    let legacy = value.pin.defaults.is_none()
        && !matches!(
            value.phase,
            TemplateVersionPhase::Retiring | TemplateVersionPhase::Closed
        );
    let state = if legacy {
        TemplateVersionState::LegacyUnverified
    } else {
        match value.phase {
            TemplateVersionPhase::Pending => TemplateVersionState::Pending,
            TemplateVersionPhase::Verifying => TemplateVersionState::Verifying,
            TemplateVersionPhase::Ready => TemplateVersionState::Ready,
            TemplateVersionPhase::Unknown => TemplateVersionState::Unknown,
            TemplateVersionPhase::Retiring => TemplateVersionState::Retiring,
            TemplateVersionPhase::Closed => TemplateVersionState::Closed,
        }
    };
    TemplateVersion {
        id: value.pin.version,
        template_id: value.pin.template,
        snapshot_id: value.pin.snapshot_id,
        definition: TemplateSpec {
            defaults: value.definition.definition.defaults,
            startup: value.definition.definition.startup,
        },
        version_sha256: value.pin.version_sha256,
        expected_current: value.expected_current,
        state,
        created_at: value.created_at,
        publication_operation: value.pin.publication,
        retire_operation: value.retire_operation,
        error: if legacy {
            Some(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "legacy template has no bound machine defaults",
            ))
        } else {
            value.error.as_ref().map(public_error)
        },
    }
}
async fn catalog_view(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    value: StoredTemplate,
) -> Result<Template, ApiError> {
    let state = if let Some(id) = value.retire_operation {
        let op = operation(tx, id, value.id, "template_retire").await?;
        if op.state == OperationState::Succeeded {
            TemplateState::Retired
        } else {
            TemplateState::Retiring
        }
    } else {
        TemplateState::Active
    };
    Ok(Template {
        id: value.id,
        name: value.name,
        created_at: value.created_at,
        state,
        current_version: value.current_version,
        create_operation: value.create_operation,
        retire_operation: value.retire_operation,
    })
}
fn page_limit(limit: u32, after: Option<Uuid>) -> Result<(), ApiError> {
    if !(1..=1000).contains(&limit) || after.is_some_and(|id| id.is_nil()) {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "template page requires limit 1..1000 and a nonnil cursor",
        ));
    }
    Ok(())
}
async fn owned_version(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    template: Uuid,
    version: Uuid,
) -> Result<StoredTemplateVersion, ApiError> {
    let value = load_version(tx, version).await?;
    if value.pin.template != template {
        return Err(not_found("template version"));
    }
    Ok(value)
}

impl Store {
    pub async fn template_view(&self, id: Uuid) -> Result<Template, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = load_template(&mut tx, id).await?;
        let result = catalog_view(&mut tx, value).await?;
        tx.commit().await.map_err(db)?;
        Ok(result)
    }
    pub async fn template_created_view(&self, id: Uuid) -> Result<TemplateCreated, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = load_template(&mut tx, id).await?;
        let op = operation(&mut tx, value.create_operation, id, "template_create").await?;
        let template = catalog_view(&mut tx, value).await?;
        tx.commit().await.map_err(db)?;
        Ok(TemplateCreated {
            template,
            operation: public_operation(op),
        })
    }
    pub async fn template_version_view(
        &self,
        template: Uuid,
        version: Uuid,
    ) -> Result<TemplateVersion, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = owned_version(&mut tx, template, version).await?;
        tx.commit().await.map_err(db)?;
        Ok(version_view(value))
    }
    pub async fn template_version_created_view(
        &self,
        template: Uuid,
        version: Uuid,
    ) -> Result<TemplateVersionCreated, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = owned_version(&mut tx, template, version).await?;
        let op = operation(&mut tx, value.pin.publication, version, "template_publish").await?;
        tx.commit().await.map_err(db)?;
        Ok(TemplateVersionCreated {
            version: version_view(value),
            operation: public_operation(op),
        })
    }
    pub async fn list_templates(
        &self,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<TemplatePage, ApiError> {
        page_limit(limit, after)?;
        let mut tx = self.pool.begin().await.map_err(db)?;
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM templates WHERE id>? ORDER BY id LIMIT ?")
                .bind(after.map(|id| id.to_string()).unwrap_or_default())
                .bind(i64::from(limit) + 1)
                .fetch_all(&mut *tx)
                .await
                .map_err(db)?;
        let more = ids.len() > limit as usize;
        let mut items = Vec::new();
        for id in ids.into_iter().take(limit as usize) {
            let value =
                load_template(&mut tx, Uuid::parse_str(&id).map_err(|_| internal())?).await?;
            items.push(catalog_view(&mut tx, value).await?);
        }
        let next_cursor = if more {
            items.last().map(|v| v.id)
        } else {
            None
        };
        tx.commit().await.map_err(db)?;
        Ok(TemplatePage { items, next_cursor })
    }
    pub async fn list_template_versions(
        &self,
        template: Uuid,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<TemplateVersionPage, ApiError> {
        page_limit(limit, after)?;
        let mut tx = self.pool.begin().await.map_err(db)?;
        load_template(&mut tx, template).await?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM template_versions WHERE template_id=? AND id>? ORDER BY id LIMIT ?",
        )
        .bind(template.to_string())
        .bind(after.map(|id| id.to_string()).unwrap_or_default())
        .bind(i64::from(limit) + 1)
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
        let more = ids.len() > limit as usize;
        let mut items = Vec::new();
        for id in ids.into_iter().take(limit as usize) {
            items.push(version_view(
                owned_version(
                    &mut tx,
                    template,
                    Uuid::parse_str(&id).map_err(|_| internal())?,
                )
                .await?,
            ));
        }
        let next_cursor = if more {
            items.last().map(|v| v.id)
        } else {
            None
        };
        tx.commit().await.map_err(db)?;
        Ok(TemplateVersionPage { items, next_cursor })
    }
    /// Resolve the operation kind before any generic sandbox/artifact UUID lookup.
    pub async fn template_operation_resource(&self, id: Uuid) -> Result<Option<Uuid>, ApiError> {
        let value: Option<String> = sqlx::query_scalar("SELECT resource_id FROM operations WHERE id=? AND kind IN('template_create','template_publish','template_version_retire','template_retire')")
            .bind(id.to_string()).fetch_optional(&self.pool).await.map_err(db)?;
        value
            .map(|s| Uuid::parse_str(&s).map_err(|_| internal()))
            .transpose()
    }
    /// Public operation responses strip private backend diagnostic text.
    pub async fn public_operation(&self, id: Uuid) -> Result<Operation, ApiError> {
        let value = self.operation(id).await?;
        Ok(
            if self.template_operation_resource(id).await?.is_some()
                || self
                    .template_allocation_operation_target(id)
                    .await?
                    .is_some()
                || self.template_startup(value.resource_id).await?.is_some()
            {
                public_operation(value)
            } else {
                value
            },
        )
    }
    /// Read the original request before checking mutable backend availability.
    pub async fn prior_template_version_request(
        &self,
        template: Uuid,
        snapshot: Uuid,
        definition: &TemplateDefinition,
        expected_current: Option<Uuid>,
        key: &str,
    ) -> Result<Option<StoredTemplateVersion>, ApiError> {
        let scope = format!("templates:{template}:versions:create");
        let previous = self
            .idempotent_resource(
                &scope,
                key,
                &fingerprint(&(snapshot, definition, expected_current))?,
            )
            .await?;
        match previous {
            Some(id) => self.template_version(id).await.map(Some),
            None => Ok(None),
        }
    }
}
