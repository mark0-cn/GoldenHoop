use super::*;

fn id(row: &crate::MetadataRow, column: &str) -> Result<Uuid, ApiError> {
    let value = Uuid::parse_str(row.try_get(column).map_err(db)?).map_err(|_| internal())?;
    if value.is_nil() {
        return Err(internal());
    }
    Ok(value)
}
fn optional_id(row: &crate::MetadataRow, column: &str) -> Result<Option<Uuid>, ApiError> {
    row.try_get::<Option<&str>, _>(column)
        .map_err(db)?
        .map(|value| {
            Uuid::parse_str(value)
                .ok()
                .filter(|id| !id.is_nil())
                .ok_or_else(internal)
        })
        .transpose()
}
pub(super) fn name(value: &str) -> Result<String, ApiError> {
    let value = value.trim();
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "template name is invalid",
        ));
    }
    Ok(value.to_owned())
}
pub(super) fn template_row(row: &crate::MetadataRow) -> Result<StoredTemplate, ApiError> {
    let value = StoredTemplate {
        id: id(row, "id")?,
        name: row.try_get("name").map_err(db)?,
        created_at: row
            .try_get::<&str, _>("created_at")
            .map_err(db)?
            .parse()
            .map_err(|_| internal())?,
        create_operation: id(row, "create_operation")?,
        current_version: optional_id(row, "current_version")?,
        retired: row.try_get::<crate::DbFlag, _>("retired").map_err(db)?.0,
        retire_operation: optional_id(row, "retire_operation")?,
    };
    if name(&value.name)? != value.name
        || value.retired != value.retire_operation.is_some()
        || value.retired && value.current_version.is_some()
    {
        return Err(conflict(
            "template catalog record differs from its original identity",
        ));
    }
    Ok(value)
}
pub(super) fn version_row(row: &crate::MetadataRow) -> Result<StoredTemplateVersion, ApiError> {
    let value = StoredTemplateVersion {
        definition: decode(row.try_get("definition").map_err(db)?)?,
        pin: decode(row.try_get("pin_request").map_err(db)?)?,
        expected_current: optional_id(row, "expected_current")?,
        phase: decode(&format!(
            "\"{}\"",
            row.try_get::<&str, _>("phase").map_err(db)?
        ))?,
        dispatched: row.try_get::<crate::DbFlag, _>("dispatched").map_err(db)?.0,
        source_reserved: row
            .try_get::<crate::DbFlag, _>("source_reserved")
            .map_err(db)?
            .0,
        created_at: row
            .try_get::<&str, _>("created_at")
            .map_err(db)?
            .parse()
            .map_err(|_| internal())?,
        retire_operation: optional_id(row, "retire_operation")?,
        error: row
            .try_get::<Option<&str>, _>("error")
            .map_err(db)?
            .map(decode)
            .transpose()?,
        close_receipt: row
            .try_get::<Option<&str>, _>("close_receipt")
            .map_err(db)?
            .map(decode)
            .transpose()?,
    };
    value.pin.validate_identity()?;
    let digest = value.definition.fingerprint()?;
    let mut expected = value.definition.pin(
        value.pin.template,
        value.pin.version,
        value.pin.publication,
        digest,
    );
    // Preserve the exact old private fingerprint for inspection/closure. Such
    // a content-only key cannot become a public validated template publication.
    if value.pin.defaults.is_none() {
        expected.defaults = None;
    }
    if value.pin.version != id(row, "id")?
        || value.pin.template != id(row, "template_id")?
        || value.pin.snapshot_id != id(row, "snapshot_id")?
        || value.pin.publication != id(row, "publication")?
        || value.pin.fingerprint()? != row.try_get::<&str, _>("pin_request_sha256").map_err(db)?
        || encode(&value.pin)? != encode(&expected)?
        || (value.phase == TemplateVersionPhase::Closed) == value.source_reserved
        || value.phase == TemplateVersionPhase::Pending && value.dispatched
        || matches!(
            value.phase,
            TemplateVersionPhase::Verifying
                | TemplateVersionPhase::Ready
                | TemplateVersionPhase::Unknown
        ) && !value.dispatched
        || matches!(
            value.phase,
            TemplateVersionPhase::Retiring | TemplateVersionPhase::Closed
        ) && value.retire_operation.is_none()
        || (value.phase == TemplateVersionPhase::Closed) != value.close_receipt.is_some()
        || value.expected_current == Some(value.pin.version)
    {
        return Err(conflict(
            "template version row differs from its frozen publication",
        ));
    }
    if let Some(receipt) = &value.close_receipt
        && (receipt["request_sha256"] != value.pin.fingerprint()?
            || receipt["receipt"].as_object().is_none_or(|v| v.is_empty()))
    {
        return Err(conflict(
            "template source release lacks its original permanent closure",
        ));
    }
    Ok(value)
}
pub(super) async fn load_template(
    tx: &mut crate::MetadataTx<'_>,
    template: Uuid,
) -> Result<StoredTemplate, ApiError> {
    let value = template_row(
        &sqlx::query("SELECT * FROM templates WHERE id=$1")
            .bind(template.to_string())
            .fetch_optional(&mut **tx)
            .await
            .map_err(db)?
            .ok_or_else(|| not_found("template"))?,
    )?;
    if let Some(current) = value.current_version {
        let crate::DbFlag(valid) = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM template_versions WHERE id=$1 AND template_id=$2 AND phase='ready' AND dispatched=1 AND source_reserved=1)")
            .bind(current.to_string()).bind(template.to_string()).fetch_one(&mut **tx).await.map_err(db)?;
        if !valid {
            return Err(conflict(
                "template current version is not its own Ready publication",
            ));
        }
    }
    Ok(value)
}
pub(super) async fn load_version(
    tx: &mut crate::MetadataTx<'_>,
    version: Uuid,
) -> Result<StoredTemplateVersion, ApiError> {
    let value = version_row(
        &sqlx::query("SELECT * FROM template_versions WHERE id=$1")
            .bind(version.to_string())
            .fetch_optional(&mut **tx)
            .await
            .map_err(db)?
            .ok_or_else(|| not_found("template version"))?,
    )?;
    if let Some(previous) = value.expected_current {
        let crate::DbFlag(valid) = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM template_versions WHERE id=$1 AND template_id=$2)",
        )
        .bind(previous.to_string())
        .bind(value.pin.template.to_string())
        .fetch_one(&mut **tx)
        .await
        .map_err(db)?;
        if !valid {
            return Err(conflict(
                "template publication parent belongs to another catalog",
            ));
        }
    }
    let op = operation(
        tx,
        value.pin.publication,
        value.pin.version,
        "template_publish",
    )
    .await?;
    if value.phase == TemplateVersionPhase::Ready && op.state != OperationState::Succeeded
        || matches!(
            value.phase,
            TemplateVersionPhase::Pending
                | TemplateVersionPhase::Verifying
                | TemplateVersionPhase::Unknown
        ) && op.state.is_terminal()
    {
        return Err(conflict(
            "template publication phase differs from its original operation",
        ));
    }
    Ok(value)
}
pub(super) async fn save_version(
    tx: &mut crate::MetadataTx<'_>,
    value: &StoredTemplateVersion,
) -> Result<(), ApiError> {
    let changed = sqlx::query("UPDATE template_versions SET phase=$1,dispatched=$2,source_reserved=$3,retire_operation=$4,error=$5,close_receipt=$6 WHERE id=$7")
        .bind(tag(&value.phase)?).bind(i64::from(value.dispatched)).bind(i64::from(value.source_reserved))
        .bind(value.retire_operation.map(|id| id.to_string())).bind(value.error.as_ref().map(encode).transpose()?)
        .bind(value.close_receipt.as_ref().map(encode).transpose()?).bind(value.pin.version.to_string())
        .execute(&mut **tx).await.map_err(db)?;
    if changed.rows_affected() != 1 {
        return Err(internal());
    }
    Ok(())
}
pub(super) async fn operation(
    tx: &mut crate::MetadataTx<'_>,
    id: Uuid,
    resource: Uuid,
    kind: &str,
) -> Result<Operation, ApiError> {
    let row = sqlx::query(
        "SELECT state,payload FROM operations WHERE id=$1 AND resource_id=$2 AND kind=$3",
    )
    .bind(id.to_string())
    .bind(resource.to_string())
    .bind(kind)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db)?
    .ok_or_else(internal)?;
    let value: Operation = decode(row.try_get("payload").map_err(db)?)?;
    if value.id != id
        || value.resource_id != resource
        || tag(&value.state)? != row.try_get::<&str, _>("state").map_err(db)?
        || value.state.is_terminal() != value.finished_at.is_some()
    {
        return Err(conflict(
            "template operation differs from its original resource",
        ));
    }
    Ok(value)
}
pub(super) async fn insert_operation(
    tx: &mut crate::MetadataTx<'_>,
    id: Uuid,
    resource: Uuid,
    kind: &str,
    state: OperationState,
) -> Result<Operation, ApiError> {
    let value = Operation {
        id,
        resource_id: resource,
        state,
        created_at: Utc::now(),
        finished_at: state.is_terminal().then(Utc::now),
        error: None,
    };
    sqlx::query("INSERT INTO operations(id,resource_id,kind,state,payload) VALUES($1,$2,$3,$4,$5)")
        .bind(id.to_string())
        .bind(resource.to_string())
        .bind(kind)
        .bind(tag(&state)?)
        .bind(encode(&value)?)
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    Ok(value)
}
pub(super) async fn settle_operation(
    tx: &mut crate::MetadataTx<'_>,
    id: Uuid,
    resource: Uuid,
    kind: &str,
    state: OperationState,
    error: Option<ApiError>,
) -> Result<Operation, ApiError> {
    let mut value = operation(tx, id, resource, kind).await?;
    if !value.state.is_terminal() {
        value.state = state;
        value.error = error;
        value.finished_at = state.is_terminal().then(Utc::now);
        sqlx::query(
            "UPDATE operations SET state=$1,payload=$2 WHERE id=$3 AND kind=$4 AND resource_id=$5",
        )
        .bind(tag(&state)?)
        .bind(encode(&value)?)
        .bind(id.to_string())
        .bind(kind)
        .bind(resource.to_string())
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    }
    Ok(value)
}
