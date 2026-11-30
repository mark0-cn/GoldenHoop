//! Intent and lease accounting. Public projections omit provider evidence.
use super::*;
use goldenhoop_runtime::volumes::{
    ManagedVolumeAttachment, ManagedVolumeAttachmentObservation, ManagedVolumeCollected,
    ManagedVolumeProvisioned, ManagedVolumeRequest, ManagedVolumeSpec,
};
mod attachments;
mod records;
use records::*;
#[cfg(test)]
mod tests;

pub(super) use records::load_volume as read_volume;

pub use goldenhoop_protocol::VolumeState as ManagedVolumePhase;

#[derive(Clone, Copy, Debug)]
pub struct ManagedVolumeQuota {
    pub count: u32,
    pub capacity_bytes: u64,
}

#[derive(Clone, Debug)]
pub struct StoredManagedVolume {
    pub request: ManagedVolumeRequest,
    pub phase: ManagedVolumePhase,
    pub dispatched: bool,
    pub reference: Option<serde_json::Value>,
    pub delete_requested: bool,
    pub delete_dispatched: bool,
    pub reserved: bool,
    pub collection: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}
impl StoredManagedVolume {
    pub fn public(&self) -> Volume {
        Volume {
            id: self.request.volume,
            profile: self.request.spec.profile.clone(),
            capacity_bytes: self.request.spec.capacity_bytes,
            state: self.phase,
            cleanup: match self.phase {
                ManagedVolumePhase::Deleting => CleanupState::Pending,
                ManagedVolumePhase::Collected => CleanupState::Complete,
                _ => CleanupState::NotRequired,
            },
            created_at: self.created_at,
        }
    }
}

#[derive(Clone, Debug)]
pub struct StoredVolumeAttachment {
    pub request: ManagedVolumeAttachment,
    pub dispatched: bool,
    pub attached: bool,
    pub closing: bool,
    pub closed: bool,
    pub receipt: Option<serde_json::Value>,
    pub collection: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

fn conflict(message: &str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}

pub(super) async fn require_new_volume_capacity(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    quota: ManagedVolumeQuota,
    count: usize,
    capacity: u64,
) -> Result<(), ApiError> {
    let row = sqlx::query("SELECT COUNT(*) AS total,COALESCE(SUM(reserved),0) AS active,COALESCE(SUM(CASE WHEN reserved=1 THEN capacity_bytes ELSE 0 END),0) AS capacity FROM managed_volumes")
        .fetch_one(&mut **tx).await.map_err(db)?;
    let count = i64::try_from(count).map_err(|_| internal())?;
    let total: i64 = row.try_get("total").map_err(db)?;
    let active: i64 = row.try_get("active").map_err(db)?;
    let used: i64 = row.try_get("capacity").map_err(db)?;
    if total + count > 65536
        || active + count > i64::from(quota.count)
        || u64::try_from(used)
            .ok()
            .and_then(|value| value.checked_add(capacity))
            .is_none_or(|value| value > quota.capacity_bytes.min(i64::MAX as u64))
    {
        return Err(ApiError::new(
            ErrorCode::QuotaExceeded,
            "managed volume reservation quota exceeded",
        ));
    }
    Ok(())
}

pub(super) async fn insert_volume_reservation(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    request: &ManagedVolumeRequest,
) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO managed_volumes(id,installation_id,generation,creation_id,profile,capacity_bytes,request_sha256,request,phase,created_at) VALUES(?,?,?,?,?,?,?,?,'pending',?)")
        .bind(request.volume.to_string()).bind(request.installation.to_string()).bind(request.generation.to_string())
        .bind(request.creation.to_string()).bind(&request.spec.profile).bind(request.spec.capacity_bytes as i64)
        .bind(request.fingerprint()?).bind(encode(request)?).bind(Utc::now().to_rfc3339())
        .execute(&mut **tx).await.map_err(db)?;
    Ok(())
}

pub(super) async fn close_undispatched_volume(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    request: &ManagedVolumeRequest,
) -> Result<(), ApiError> {
    let receipt = never_dispatched(&request.fingerprint()?);
    let affected = sqlx::query("UPDATE managed_volumes SET delete_requested=1,phase='collected',reserved=0,collection=? WHERE id=? AND dispatched=0 AND reserved=1")
        .bind(encode(&receipt)?).bind(request.volume.to_string()).execute(&mut **tx).await.map_err(db)?;
    if affected.rows_affected() != 1 {
        return Err(conflict(
            "volume closure requires the original undispatched reservation",
        ));
    }
    Ok(())
}

impl Store {
    pub async fn prior_managed_volume(
        &self,
        spec: &ManagedVolumeSpec,
        key: &str,
    ) -> Result<Option<StoredManagedVolume>, ApiError> {
        if let Some(id) = self
            .idempotent_resource("managed_volumes:create", key, &spec.fingerprint()?)
            .await?
        {
            self.managed_volume(id).await.map(Some)
        } else {
            Ok(None)
        }
    }

    pub async fn list_managed_volumes(
        &self,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<VolumePage, ApiError> {
        if !(1..=1000).contains(&limit) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "volume page limit must be 1..1000",
            ));
        }
        let mut tx = self.pool.begin().await.map_err(db)?;
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM managed_volumes WHERE id>? ORDER BY id LIMIT ?")
                .bind(after.map(|id| id.to_string()).unwrap_or_default())
                .bind(i64::from(limit) + 1)
                .fetch_all(&mut *tx)
                .await
                .map_err(db)?;
        let more = ids.len() > limit as usize;
        let mut items = Vec::new();
        for id in ids.into_iter().take(limit as usize) {
            items.push(
                load_volume(
                    &mut tx,
                    Uuid::parse_str(&id).map_err(|_| internal())?,
                    self.installation_id,
                )
                .await?
                .public(),
            );
        }
        tx.commit().await.map_err(db)?;
        let next_cursor = if more {
            items.last().map(|item| item.id)
        } else {
            None
        };
        Ok(VolumePage { items, next_cursor })
    }

    pub async fn next_managed_volume_work(
        &self,
        after: Option<Uuid>,
    ) -> Result<Option<Uuid>, ApiError> {
        let id: Option<String> = sqlx::query_scalar("SELECT id FROM managed_volumes AS v WHERE id>? AND reserved=1 AND ((delete_requested=0 AND phase<>'ready') OR (delete_requested=1 AND NOT EXISTS(SELECT 1 FROM managed_volume_attachments a WHERE a.volume_id=v.id AND a.closed=0))) AND NOT EXISTS(SELECT 1 FROM volume_snapshot_restore_slots s JOIN volume_snapshot_restorations r USING(target_id) WHERE s.volume_id=v.id AND r.phase NOT IN('active','discarding')) ORDER BY id LIMIT 1")
            .bind(after.map(|id| id.to_string()).unwrap_or_default())
            .fetch_optional(&self.pool).await.map_err(db)?;
        id.map(|id| Uuid::parse_str(&id).map_err(|_| internal()))
            .transpose()
    }

    pub async fn create_managed_volume(
        &self,
        spec: &ManagedVolumeSpec,
        quota: ManagedVolumeQuota,
        key: &str,
    ) -> Result<StoredManagedVolume, ApiError> {
        let fingerprint = spec.fingerprint()?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let id = Uuid::new_v4();
        if let Some(previous) =
            reserve(&mut tx, "managed_volumes:create", key, &fingerprint, id).await?
        {
            let value = load_volume(&mut tx, previous, self.installation_id).await?;
            tx.commit().await.map_err(db)?;
            return Ok(value);
        }
        require_new_volume_capacity(&mut tx, quota, 1, spec.capacity_bytes).await?;
        let request = ManagedVolumeRequest {
            installation: self.installation_id,
            volume: id,
            generation: Uuid::new_v4(),
            creation: Uuid::new_v4(),
            spec: spec.clone(),
        };
        insert_volume_reservation(&mut tx, &request).await?;
        let value = load_volume(&mut tx, id, self.installation_id).await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }

    pub async fn managed_volume(&self, id: Uuid) -> Result<StoredManagedVolume, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = load_volume(&mut tx, id, self.installation_id).await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }

    /// Recovery candidates retain unknown/deleting effects and original IDs.
    /// Reading these rows supplies no fresh provider observation or permit.
    pub async fn outstanding_managed_volumes(&self) -> Result<Vec<StoredManagedVolume>, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM managed_volumes WHERE reserved=1 ORDER BY created_at,id",
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
        let mut values = Vec::with_capacity(ids.len());
        for id in ids {
            values.push(
                load_volume(
                    &mut tx,
                    Uuid::parse_str(&id).map_err(|_| internal())?,
                    self.installation_id,
                )
                .await?,
            );
        }
        tx.commit().await.map_err(db)?;
        Ok(values)
    }

    /// Returned once, before any provisioning effect. Recovery inspects the
    /// original request; uncertainty never creates another generation.
    pub async fn begin_managed_volume_creation(
        &self,
        id: Uuid,
    ) -> Result<Option<ManagedVolumeRequest>, ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        super::volume_restorations::require_ordinary_volume_owner(&mut tx, id, false).await?;
        let value = load_volume(&mut tx, id, self.installation_id).await?;
        let request = if !value.dispatched && !value.delete_requested {
            sqlx::query("UPDATE managed_volumes SET dispatched=1,phase='provisioning' WHERE id=?")
                .bind(id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            Some(value.request)
        } else {
            None
        };
        tx.commit().await.map_err(db)?;
        Ok(request)
    }

    pub async fn managed_volume_unknown(&self, id: Uuid) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        super::volume_restorations::require_ordinary_volume_owner(&mut tx, id, false).await?;
        let value = load_volume(&mut tx, id, self.installation_id).await?;
        if value.dispatched && !value.delete_requested {
            sqlx::query("UPDATE managed_volumes SET phase='unknown' WHERE id=?")
                .bind(id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        tx.commit().await.map_err(db)?;
        Ok(())
    }

    /// A late ACK during deletion can identify the original backing for cleanup
    /// but cannot reopen attachment admission or release reserved capacity.
    pub async fn managed_volume_ready(
        &self,
        id: Uuid,
        observed: &ManagedVolumeProvisioned,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        super::volume_restorations::require_ordinary_volume_owner(&mut tx, id, false).await?;
        let value = load_volume(&mut tx, id, self.installation_id).await?;
        observed.validate_for(&value.request)?;
        if !value.dispatched
            || !value.reserved
            || value
                .reference
                .as_ref()
                .is_some_and(|reference| reference != observed.reference())
        {
            return Err(conflict(
                "volume ACK cannot replace or revive the original backing",
            ));
        }
        sqlx::query("UPDATE managed_volumes SET reference=?,phase=CASE WHEN delete_requested=1 THEN 'deleting' ELSE 'ready' END WHERE id=?")
            .bind(encode(observed.reference())?).bind(id.to_string()).execute(&mut *tx).await.map_err(db)?;
        tx.commit().await.map_err(db)?;
        Ok(())
    }

    pub async fn delete_managed_volume(&self, id: Uuid) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        super::volume_restorations::require_ordinary_volume_owner(&mut tx, id, true).await?;
        let value = load_volume(&mut tx, id, self.installation_id).await?;
        if !value.delete_requested {
            sqlx::query(
                "UPDATE managed_volumes SET delete_requested=1,phase='deleting' WHERE id=?",
            )
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
            close_volume_attachments(&mut tx, id, self.installation_id).await?;
            if !value.dispatched {
                close_undispatched_volume(&mut tx, &value.request).await?;
            }
        }
        tx.commit().await.map_err(db)?;
        Ok(())
    }

    pub async fn begin_managed_volume_collection(
        &self,
        id: Uuid,
    ) -> Result<Option<ManagedVolumeRequest>, ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        super::volume_restorations::require_ordinary_volume_owner(&mut tx, id, true).await?;
        let value = load_volume(&mut tx, id, self.installation_id).await?;
        let request = if value.delete_requested
            && value.dispatched
            && value.reserved
            && !value.delete_dispatched
        {
            require_closed_attachments(&mut tx, id, self.installation_id).await?;
            sqlx::query("UPDATE managed_volumes SET delete_dispatched=1 WHERE id=?")
                .bind(id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            Some(value.request)
        } else {
            None
        };
        tx.commit().await.map_err(db)?;
        Ok(request)
    }

    pub async fn managed_volume_collected(
        &self,
        id: Uuid,
        observed: &ManagedVolumeCollected,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        super::volume_restorations::require_ordinary_volume_owner(&mut tx, id, true).await?;
        let value = load_volume(&mut tx, id, self.installation_id).await?;
        observed.validate_for(&value.request)?;
        if !value.delete_requested || !value.delete_dispatched {
            return Err(conflict(
                "volume collection lacks its original dispatched deletion",
            ));
        }
        require_closed_attachments(&mut tx, id, self.installation_id).await?;
        let receipt = provider_receipt(&value.request.fingerprint()?, observed.receipt());
        if value.collection.as_ref().is_some_and(|old| old != &receipt) {
            return Err(conflict(
                "volume collection cannot replace its permanent receipt",
            ));
        }
        sqlx::query(
            "UPDATE managed_volumes SET phase='collected',reserved=0,collection=? WHERE id=?",
        )
        .bind(encode(&receipt)?)
        .bind(id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        tx.commit().await.map_err(db)?;
        Ok(())
    }
}
