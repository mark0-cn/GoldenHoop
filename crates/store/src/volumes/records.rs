use super::*;
type Transaction<'a> = crate::MetadataTx<'a>;

fn optional_json(
    row: &crate::MetadataRow,
    field: &str,
) -> Result<Option<serde_json::Value>, ApiError> {
    row.try_get::<Option<&str>, _>(field)
        .map_err(db)?
        .map(decode)
        .transpose()
}

pub(super) fn never_dispatched(sha: &str) -> serde_json::Value {
    serde_json::json!({"request_sha256":sha,"never_dispatched":true})
}
pub(super) fn provider_receipt(sha: &str, receipt: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({"request_sha256":sha,"receipt":receipt})
}
fn validate_receipt(
    value: &serde_json::Value,
    sha: &str,
    dispatched: bool,
) -> Result<(), ApiError> {
    if value["request_sha256"] != sha {
        return Err(conflict(
            "volume receipt belongs to another original intent",
        ));
    }
    if dispatched {
        ManagedVolumeAttachment::reference_fingerprint(&value["receipt"])?;
        if value.get("never_dispatched").is_some() {
            return Err(conflict(
                "dispatched volume effect requires provider collection",
            ));
        }
    } else if value != &never_dispatched(sha) {
        return Err(conflict(
            "undispatched volume intent has an invalid closure",
        ));
    }
    Ok(())
}

pub(crate) async fn load_volume(
    tx: &mut Transaction<'_>,
    id: Uuid,
    installation: Uuid,
) -> Result<StoredManagedVolume, ApiError> {
    let row = sqlx::query("SELECT * FROM managed_volumes WHERE id=$1")
        .bind(id.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?
        .ok_or_else(|| not_found("managed volume"))?;
    let request: ManagedVolumeRequest = decode(row.try_get("request").map_err(db)?)?;
    let sha = request.fingerprint()?;
    let value = StoredManagedVolume {
        request,
        phase: decode(&format!(
            "\"{}\"",
            row.try_get::<&str, _>("phase").map_err(db)?
        ))?,
        dispatched: row.try_get::<crate::DbFlag, _>("dispatched").map_err(db)?.0,
        reference: optional_json(&row, "reference")?,
        delete_requested: row
            .try_get::<crate::DbFlag, _>("delete_requested")
            .map_err(db)?
            .0,
        delete_dispatched: row
            .try_get::<crate::DbFlag, _>("delete_dispatched")
            .map_err(db)?
            .0,
        reserved: row.try_get::<crate::DbFlag, _>("reserved").map_err(db)?.0,
        collection: optional_json(&row, "collection")?,
        created_at: row
            .try_get::<&str, _>("created_at")
            .map_err(db)?
            .parse()
            .map_err(|_| internal())?,
    };
    let request = &value.request;
    if request.volume != id
        || request.installation != installation
        || request.installation.to_string()
            != row.try_get::<&str, _>("installation_id").map_err(db)?
        || request.generation.to_string() != row.try_get::<&str, _>("generation").map_err(db)?
        || request.creation.to_string() != row.try_get::<&str, _>("creation_id").map_err(db)?
        || request.spec.profile != row.try_get::<&str, _>("profile").map_err(db)?
        || request.spec.capacity_bytes as i64
            != row.try_get::<i64, _>("capacity_bytes").map_err(db)?
        || sha != row.try_get::<&str, _>("request_sha256").map_err(db)?
        || (value.phase == ManagedVolumePhase::Collected) == value.reserved
        || value.delete_requested
            != matches!(
                value.phase,
                ManagedVolumePhase::Deleting | ManagedVolumePhase::Collected
            )
        || value.delete_dispatched && (!value.dispatched || !value.delete_requested)
        || !value.dispatched
            && (value.reference.is_some()
                || !matches!(
                    value.phase,
                    ManagedVolumePhase::Pending | ManagedVolumePhase::Collected
                ))
        || value.phase == ManagedVolumePhase::Pending && value.dispatched
        || value.phase == ManagedVolumePhase::Ready && value.reference.is_none()
        || (value.phase == ManagedVolumePhase::Collected) != value.collection.is_some()
        || value.phase == ManagedVolumePhase::Collected
            && value.dispatched
            && !value.delete_dispatched
    {
        return Err(conflict(
            "volume record differs from its immutable original intent",
        ));
    }
    if let Some(reference) = &value.reference {
        ManagedVolumeAttachment::reference_fingerprint(reference)?;
    }
    if let Some(collection) = &value.collection {
        validate_receipt(collection, &sha, value.dispatched)?;
    }
    Ok(value)
}

pub(super) async fn load_attachment(
    tx: &mut Transaction<'_>,
    id: Uuid,
    installation: Uuid,
) -> Result<StoredVolumeAttachment, ApiError> {
    let row = sqlx::query("SELECT * FROM managed_volume_attachments WHERE id=$1")
        .bind(id.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?
        .ok_or_else(|| not_found("volume attachment"))?;
    let request: ManagedVolumeAttachment = decode(row.try_get("request").map_err(db)?)?;
    let sha = request.fingerprint()?;
    let volume = load_volume(tx, request.volume.volume, installation).await?;
    let reference = volume
        .reference
        .as_ref()
        .ok_or_else(|| conflict("attachment has no original backing"))?;
    let value = StoredVolumeAttachment {
        request,
        dispatched: row.try_get::<crate::DbFlag, _>("dispatched").map_err(db)?.0,
        attached: row.try_get::<crate::DbFlag, _>("attached").map_err(db)?.0,
        closing: row.try_get::<crate::DbFlag, _>("closing").map_err(db)?.0,
        closed: row.try_get::<crate::DbFlag, _>("closed").map_err(db)?.0,
        receipt: optional_json(&row, "receipt")?,
        collection: optional_json(&row, "collection")?,
        created_at: row
            .try_get::<&str, _>("created_at")
            .map_err(db)?
            .parse()
            .map_err(|_| internal())?,
    };
    let request = &value.request;
    if request.attachment != id
        || request.volume != volume.request
        || request.reference_sha256 != ManagedVolumeAttachment::reference_fingerprint(reference)?
        || request.volume.volume.to_string() != row.try_get::<&str, _>("volume_id").map_err(db)?
        || request.target.to_string() != row.try_get::<&str, _>("target_id").map_err(db)?
        || request.mount_name != row.try_get::<&str, _>("mount_name").map_err(db)?
        || request.read_only != row.try_get::<crate::DbFlag, _>("read_only").map_err(db)?.0
        || sha != row.try_get::<&str, _>("request_sha256").map_err(db)?
        || value.attached && !value.dispatched
        || value.attached != value.receipt.is_some()
        || value.closed && !value.closing
        || value.closed != value.collection.is_some()
    {
        return Err(conflict(
            "volume attachment differs from its immutable original lease",
        ));
    }
    if let Some(receipt) = &value.receipt {
        validate_receipt(receipt, &sha, true)?;
    }
    if let Some(collection) = &value.collection {
        validate_receipt(collection, &sha, value.dispatched)?;
    }
    Ok(value)
}

pub(super) async fn require_closed_attachments(
    tx: &mut Transaction<'_>,
    id: Uuid,
    installation: Uuid,
) -> Result<(), ApiError> {
    let crate::DbFlag(open) = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM managed_volume_attachments WHERE volume_id=$1 AND closed=0)",
    )
    .bind(id.to_string())
    .fetch_one(&mut **tx)
    .await
    .map_err(db)?;
    if open {
        return Err(conflict(
            "original volume attachments still require physical collection",
        ));
    }
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM managed_volume_attachments WHERE volume_id=$1")
            .bind(id.to_string())
            .fetch_all(&mut **tx)
            .await
            .map_err(db)?;
    for id in ids {
        load_attachment(
            tx,
            Uuid::parse_str(&id).map_err(|_| internal())?,
            installation,
        )
        .await?;
    }
    Ok(())
}

pub(super) async fn require_target(
    tx: &mut Transaction<'_>,
    request: &ManagedVolumeAttachment,
) -> Result<(), ApiError> {
    let row = sqlx::query("SELECT * FROM sandboxes WHERE id=$1")
        .bind(request.target.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?
        .ok_or_else(|| not_found("attachment target"))?;
    let target = sandbox_row(&row)?;
    if target.sandbox.id != request.target
        || target.sandbox.profile != request.volume.spec.profile
        || target.sandbox.state != SandboxState::Pending
        || target.sandbox.desired_state != DesiredState::Running
        || target.ever_running
        || target.handle.is_some()
        || target.sandbox.expires_at <= Utc::now()
        || target.request.profile != request.volume.spec.profile
    {
        return Err(conflict(
            "volume attachment requires its unstarted original target and profile",
        ));
    }
    Ok(())
}

pub(super) async fn close_attachment(
    tx: &mut Transaction<'_>,
    value: &StoredVolumeAttachment,
) -> Result<(), ApiError> {
    if !value.closing {
        if value.dispatched {
            sqlx::query("UPDATE managed_volume_attachments SET closing=1 WHERE id=$1")
                .bind(value.request.attachment.to_string())
                .execute(&mut **tx)
                .await
                .map_err(db)?;
        } else {
            sqlx::query(
                "UPDATE managed_volume_attachments SET closing=1,closed=1,collection=$1 WHERE id=$2",
            )
            .bind(encode(&never_dispatched(&value.request.fingerprint()?))?)
            .bind(value.request.attachment.to_string())
            .execute(&mut **tx)
            .await
            .map_err(db)?;
        }
    }
    Ok(())
}

pub(super) async fn close_volume_attachments(
    tx: &mut Transaction<'_>,
    id: Uuid,
    installation: Uuid,
) -> Result<(), ApiError> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM managed_volume_attachments WHERE volume_id=$1 AND closed=0",
    )
    .bind(id.to_string())
    .fetch_all(&mut **tx)
    .await
    .map_err(db)?;
    for id in ids {
        let value = load_attachment(
            tx,
            Uuid::parse_str(&id).map_err(|_| internal())?,
            installation,
        )
        .await?;
        close_attachment(tx, &value).await?;
    }
    Ok(())
}
