//! Group admission and import receipts for data-only volume restoration.
use super::*;
use goldenhoop_runtime::{
    volume_snapshots::{
        VolumeCaptureBinding, VolumeRestoreBinding, VolumeRestoreImported,
        VolumeRestoreRefusalReceipt, VolumeRestoreRetired, VolumeRestoreSlot, VolumeRestoreSource,
        VolumeSnapshotReference,
    },
    volumes::{ManagedVolumeAttachment, ManagedVolumeCollected, ManagedVolumeRequest},
};
use volumes::{
    ManagedVolumePhase, ManagedVolumeQuota, close_undispatched_volume, insert_volume_reservation,
    read_volume, require_new_volume_capacity,
};

type Transaction<'a> = sqlx::Transaction<'a, sqlx::Sqlite>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeRestorationPhase {
    Pending,
    Importing,
    Materialized,
    Active,
    Discarding,
    Discarded,
}
use VolumeRestorationPhase as Phase;

#[derive(Clone, Debug)]
pub struct StoredVolumeRestoration {
    pub binding: VolumeRestoreBinding,
    pub phase: VolumeRestorationPhase,
    pub dispatched: bool,
}

fn conflict(message: &'static str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}

fn invalid(message: &'static str) -> ApiError {
    ApiError::new(ErrorCode::InvalidState, message)
}

fn mounts(binding: &VolumeRestoreBinding) -> impl Iterator<Item = VolumeMount> + '_ {
    binding
        .slots
        .iter()
        .zip(&binding.source.capture.request.attachments)
        .map(|(target, source)| VolumeMount {
            volume_id: target.volume.volume,
            mount_name: source.mount_name.clone(),
            read_only: source.read_only,
        })
}

fn admit_boot(target: &StoredSandbox) -> bool {
    target.sandbox.desired_state == DesiredState::Running
        && !goldenhoop_core::expired(&target.sandbox, Utc::now())
        && !target.ever_running
        && matches!(
            target.sandbox.state,
            SandboxState::Pending | SandboxState::Starting | SandboxState::Unknown
        )
}

async fn load(
    tx: &mut Transaction<'_>,
    target: Uuid,
) -> Result<Option<StoredVolumeRestoration>, ApiError> {
    let Some(row) = sqlx::query("SELECT * FROM volume_snapshot_restorations WHERE target_id=?")
        .bind(target.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?
    else {
        return Ok(None);
    };
    let binding: VolumeRestoreBinding = decode(row.try_get("binding").map_err(db)?)?;
    let target_record = super::isolated::source(tx, target).await?;
    if binding.target != target
        || binding.source.reference.capture.to_string()
            != row.try_get::<&str, _>("snapshot_id").map_err(db)?
        || binding.restore.to_string() != row.try_get::<&str, _>("operation_id").map_err(db)?
        || binding.restore != target_record.create_operation
        || binding.fingerprint()? != row.try_get::<&str, _>("binding_sha256").map_err(db)?
        || target_record.request.profile != binding.source.capture.request.source.profile
        || !target_record
            .request
            .volumes
            .iter()
            .cloned()
            .eq(mounts(&binding))
    {
        return Err(conflict(
            "volume restoration target differs from its immutable plan",
        ));
    }
    let slots: Vec<(String, String, i64, String, bool)> = sqlx::query_as(
        "SELECT volume_id,attachment_id,ordinal,mount_name,read_only FROM volume_snapshot_restore_slots WHERE target_id=? ORDER BY ordinal LIMIT 9",
    )
    .bind(target.to_string())
    .fetch_all(&mut **tx)
    .await
    .map_err(db)?;
    if !slots
        .into_iter()
        .eq(binding.slots.iter().zip(mounts(&binding)).enumerate().map(
            |(ordinal, (slot, mount))| {
                (
                    mount.volume_id.to_string(),
                    slot.attachment.to_string(),
                    ordinal as i64,
                    mount.mount_name,
                    mount.read_only,
                )
            },
        ))
    {
        return Err(conflict(
            "volume restoration lost its complete reserved mount group",
        ));
    }
    Ok(Some(StoredVolumeRestoration {
        phase: decode(&format!(
            "\"{}\"",
            row.try_get::<&str, _>("phase").map_err(db)?
        ))?,
        dispatched: row.try_get("dispatched").map_err(db)?,
        binding,
    }))
}

async fn require_restore(
    tx: &mut Transaction<'_>,
    target: Uuid,
) -> Result<StoredVolumeRestoration, ApiError> {
    load(tx, target)
        .await?
        .ok_or_else(|| not_found("volume restoration"))
}

async fn phase(tx: &mut Transaction<'_>, target: Uuid, next: Phase) -> Result<(), ApiError> {
    sqlx::query("UPDATE volume_snapshot_restorations SET phase=? WHERE target_id=?")
        .bind(tag(&next)?)
        .bind(target.to_string())
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    Ok(())
}

async fn operation(
    tx: &mut Transaction<'_>,
    binding: &VolumeRestoreBinding,
    next: OperationState,
    error: Option<ApiError>,
) -> Result<(), ApiError> {
    let payload: String = sqlx::query_scalar(
        "SELECT payload FROM operations WHERE id=? AND resource_id=? AND kind='snapshot_restore'",
    )
    .bind(binding.restore.to_string())
    .bind(binding.target.to_string())
    .fetch_one(&mut **tx)
    .await
    .map_err(db)?;
    let mut value: Operation = decode(&payload)?;
    if value.state.is_terminal() {
        // A desired-state request can cancel the operation before the
        // independently owned resources are known to be gone.
        if next == OperationState::Failed
            && matches!(
                value.state,
                OperationState::Cancelled | OperationState::Failed
            )
        {
            return Ok(());
        }
        return Err(conflict("volume restore operation is already settled"));
    }
    value.state = next;
    value.finished_at = next.is_terminal().then(Utc::now);
    value.error = error;
    sqlx::query("UPDATE operations SET state=?,payload=? WHERE id=?")
        .bind(tag(&next)?)
        .bind(encode(&value)?)
        .bind(binding.restore.to_string())
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    Ok(())
}

pub(super) async fn require_ordinary_volume_owner(
    tx: &mut Transaction<'_>,
    volume: Uuid,
    collection: bool,
) -> Result<(), ApiError> {
    let state: Option<String> = sqlx::query_scalar("SELECT r.phase FROM volume_snapshot_restore_slots s JOIN volume_snapshot_restorations r USING(target_id) WHERE s.volume_id=?")
        .bind(volume.to_string()).fetch_optional(&mut **tx).await.map_err(db)?;
    if state.as_deref().is_none_or(|state| {
        state == "active" || collection && matches!(state, "discarding" | "discarded")
    }) {
        Ok(())
    } else {
        Err(invalid(
            "volume is reserved by an unsettled snapshot restore",
        ))
    }
}

pub(super) async fn require_attachment_owner(
    tx: &mut Transaction<'_>,
    request: &ManagedVolumeAttachment,
) -> Result<(), ApiError> {
    let target = request.target.to_string();
    let allowed: bool = sqlx::query_scalar("SELECT CASE WHEN EXISTS(SELECT 1 FROM volume_snapshot_restorations WHERE target_id=?) THEN EXISTS(SELECT 1 FROM volume_snapshot_restore_slots s JOIN volume_snapshot_restorations r USING(target_id) WHERE s.target_id=? AND s.volume_id=? AND s.attachment_id=? AND s.mount_name=? AND s.read_only=? AND r.phase='materialized') ELSE NOT EXISTS(SELECT 1 FROM volume_snapshot_restore_slots s JOIN volume_snapshot_restorations r USING(target_id) WHERE s.volume_id=? AND r.phase<>'active') END")
        .bind(&target).bind(&target).bind(request.volume.volume.to_string()).bind(request.attachment.to_string())
        .bind(&request.mount_name).bind(request.read_only).bind(request.volume.volume.to_string())
        .fetch_one(&mut **tx).await.map_err(db)?;
    if !allowed {
        return Err(invalid(
            "volume lease would cross the original restoration group",
        ));
    }
    Ok(())
}

pub(super) async fn allocated_mount_slots(
    tx: &mut Transaction<'_>,
    converting: Option<Uuid>,
) -> Result<i64, ApiError> {
    sqlx::query_scalar("SELECT (SELECT COUNT(*) FROM managed_volume_attachments) + (SELECT COUNT(*) FROM volume_snapshot_restore_slots s JOIN volume_snapshot_restorations r USING(target_id) WHERE r.phase NOT IN('discarding','discarded') AND s.attachment_id<>? AND NOT EXISTS(SELECT 1 FROM managed_volume_attachments a WHERE a.id=s.attachment_id))")
        .bind(converting.map(|id| id.to_string()).unwrap_or_default())
        .fetch_one(&mut **tx).await.map_err(db)
}

pub(super) async fn discarded_before_mounts(
    tx: &mut Transaction<'_>,
    target: Uuid,
) -> Result<bool, ApiError> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM volume_snapshot_restorations WHERE target_id=? AND phase='discarded')")
        .bind(target.to_string()).fetch_one(&mut **tx).await.map_err(db)
}

impl Store {
    async fn ready_volume_capture(
        &self,
        tx: &mut Transaction<'_>,
        snapshot: Uuid,
    ) -> Result<(VolumeCaptureBinding, VolumeSnapshotReference), ApiError> {
        let original = super::snapshots::load(tx, snapshot).await?;
        if original.snapshot.kind != SnapshotKind::Volumes
            || original.snapshot.state != SnapshotState::Ready
            || original.snapshot.cleanup != CleanupState::Pending
            || original.source_fenced
            || original.snapshot.manifest.is_none()
        {
            return Err(invalid(
                "volume restoration requires the original Ready capture",
            ));
        }
        let reference = serde_json::from_value(
            original
                .runtime_reference
                .clone()
                .ok_or_else(|| invalid("volume snapshot has no retained reference"))?,
        )
        .map_err(|_| internal())?;
        let source = super::isolated::source(tx, original.snapshot.source_sandbox_id).await?;
        let binding = self
            .original_volume_capture_binding(tx, &original, &source)
            .await?;
        Ok((binding, reference))
    }

    pub async fn volume_restore_source(
        &self,
        snapshot: Uuid,
    ) -> Result<(VolumeCaptureBinding, VolumeSnapshotReference), ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = self.ready_volume_capture(&mut tx, snapshot).await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }

    pub async fn create_volume_restoration(
        &self,
        profile: &RuntimeProfile,
        snapshot: Uuid,
        request: &RestoreSnapshot,
        provider: &VolumeRestoreSource,
        quota: ManagedVolumeQuota,
        key: &str,
    ) -> Result<SnapshotRestored, ApiError> {
        let target = Uuid::new_v4();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        if let Some(previous) = reserve(
            &mut tx,
            &format!("snapshots:{snapshot}:restore"),
            key,
            &fingerprint(request)?,
            target,
        )
        .await?
        {
            tx.commit().await.map_err(db)?;
            return self.restored(previous).await;
        }
        let (capture, reference) = self.ready_volume_capture(&mut tx, snapshot).await?;
        provider.validate()?;
        if provider.capture != capture || provider.reference != reference {
            return Err(conflict(
                "native restore admission differs from the retained capture",
            ));
        }
        if !request.target.volumes.is_empty()
            || request.target.profile != capture.request.source.profile
            || profile.id != request.target.profile
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "volume restore assigns its own volumes in the source profile",
            ));
        }
        if profile.availability != Availability::Available {
            return Err(ApiError::new(
                ErrorCode::BackendUnavailable,
                "volume restoration profile is unavailable",
            ));
        }
        goldenhoop_core::require_capability(profile, Capability::VolumeSnapshot)?;
        let originals = &capture.request.attachments;
        let slots = originals
            .iter()
            .map(|original| VolumeRestoreSlot {
                volume: ManagedVolumeRequest {
                    installation: self.installation_id,
                    volume: Uuid::new_v4(),
                    generation: Uuid::new_v4(),
                    creation: Uuid::new_v4(),
                    spec: original.volume.spec.clone(),
                },
                attachment: Uuid::new_v4(),
            })
            .collect::<Vec<_>>();
        require_new_volume_capacity(
            &mut tx,
            quota,
            slots.len(),
            slots
                .iter()
                .map(|slot| slot.volume.spec.capacity_bytes)
                .sum(),
        )
        .await?;
        if allocated_mount_slots(&mut tx, None).await? + slots.len() as i64 > 65536 {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "volume restore mount reservation quota exceeded",
            ));
        }
        let mut boot = request.target.clone();
        boot.volumes = slots
            .iter()
            .zip(originals)
            .map(|(slot, original)| VolumeMount {
                volume_id: slot.volume.volume,
                mount_name: original.mount_name.clone(),
                read_only: original.read_only,
            })
            .collect();
        goldenhoop_core::validate_create(profile, &boot)?;
        if boot.ttl_seconds > 86400 {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "volume restoration lifetime quota exceeded",
            ));
        }
        let charge =
            goldenhoop_core::allocation_envelope(&boot.resources, boot.child_budget.as_ref())?;
        super::lifecycle::check_quota(&mut tx, &charge).await?;
        let now = Utc::now();
        let created = super::lifecycle::insert_sandbox_record(
            &mut tx,
            target,
            &boot,
            now,
            now + chrono::Duration::seconds(boot.ttl_seconds as i64),
            &charge,
        )
        .await?;
        super::isolated::insert_scope(&mut tx, target, None, &boot).await?;
        let binding = VolumeRestoreBinding {
            source: provider.clone(),
            restore: created.operation.id,
            target,
            slots,
        };
        sqlx::query("UPDATE operations SET kind='snapshot_restore' WHERE id=?")
            .bind(binding.restore.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        sqlx::query("INSERT INTO volume_snapshot_restorations(target_id,snapshot_id,operation_id,binding,binding_sha256) VALUES(?,?,?,?,?)")
            .bind(target.to_string()).bind(snapshot.to_string()).bind(binding.restore.to_string())
            .bind(encode(&binding)?).bind(binding.fingerprint()?).execute(&mut *tx).await.map_err(db)?;
        for (index, (slot, mount)) in binding.slots.iter().zip(mounts(&binding)).enumerate() {
            insert_volume_reservation(&mut tx, &slot.volume).await?;
            sqlx::query("INSERT INTO volume_snapshot_restore_slots(volume_id,target_id,attachment_id,ordinal,mount_name,read_only) VALUES(?,?,?,?,?,?)")
                .bind(mount.volume_id.to_string()).bind(target.to_string()).bind(slot.attachment.to_string())
                .bind(index as i64).bind(&mount.mount_name).bind(mount.read_only).execute(&mut *tx).await.map_err(db)?;
        }
        tx.commit().await.map_err(db)?;
        Ok(SnapshotRestored {
            snapshot_id: snapshot,
            sandbox: created.sandbox,
            operation: created.operation,
            executions: Vec::new(),
            volumes: Vec::new(),
        })
    }

    pub async fn volume_restoration(
        &self,
        target: Uuid,
    ) -> Result<Option<StoredVolumeRestoration>, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let value = load(&mut tx, target).await?;
        tx.commit().await.map_err(db)?;
        Ok(value)
    }

    pub(super) async fn volume_restored(
        &self,
        id: Uuid,
    ) -> Result<Option<SnapshotRestored>, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let Some(restore) = load(&mut tx, id).await? else {
            tx.commit().await.map_err(db)?;
            return Ok(None);
        };
        let target = super::isolated::source(&mut tx, id).await?;
        let payload: String = sqlx::query_scalar("SELECT payload FROM operations WHERE id=? AND resource_id=? AND kind='snapshot_restore'")
            .bind(restore.binding.restore.to_string()).bind(id.to_string()).fetch_one(&mut *tx).await.map_err(db)?;
        let operation = decode(&payload)?;
        tx.commit().await.map_err(db)?;
        Ok(Some(SnapshotRestored {
            snapshot_id: restore.binding.source.reference.capture,
            sandbox: target.sandbox,
            operation,
            executions: Vec::new(),
            volumes: if restore.phase == Phase::Active {
                target.request.volumes
            } else {
                Vec::new()
            },
        }))
    }

    /// The import permit covers the entire immutable group. Recovery receives
    /// the same binding but never a second start permission.
    pub async fn begin_volume_restoration(
        &self,
        target: Uuid,
    ) -> Result<(VolumeRestoreBinding, bool), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let stored = require_restore(&mut tx, target).await?;
        let first = !stored.dispatched;
        match stored.phase {
            Phase::Pending if admit_boot(&super::isolated::source(&mut tx, target).await?) => {
                sqlx::query("UPDATE volume_snapshot_restorations SET phase='importing',dispatched=1 WHERE target_id=?")
                    .bind(target.to_string()).execute(&mut *tx).await.map_err(db)?;
                let changed = sqlx::query("UPDATE managed_volumes SET dispatched=1,phase='provisioning' WHERE dispatched=0 AND phase='pending' AND id IN(SELECT volume_id FROM volume_snapshot_restore_slots WHERE target_id=?)")
                    .bind(target.to_string()).execute(&mut *tx).await.map_err(db)?.rows_affected();
                if changed != stored.binding.slots.len() as u64 {
                    return Err(conflict(
                        "only part of the original restore group could dispatch",
                    ));
                }
                operation(&mut tx, &stored.binding, OperationState::Running, None).await?;
            }
            Phase::Importing => {}
            _ => {
                return Err(invalid(
                    "volume restore cannot dispatch in its current state",
                ));
            }
        }
        tx.commit().await.map_err(db)?;
        Ok((stored.binding, first))
    }

    /// Persist all backing and lease bindings together. A late positive import
    /// for a terminated target enters disposal without ever creating a lease.
    pub async fn record_volume_restore_import(
        &self,
        evidence: &VolumeRestoreImported,
    ) -> Result<(), ApiError> {
        let id = evidence.target();
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let stored = require_restore(&mut tx, id).await?;
        evidence.validate_for(&stored.binding)?;
        if !stored.dispatched {
            return Err(conflict("volume import has no original dispatch"));
        }
        let first = stored.phase == Phase::Importing;
        let boot = first && admit_boot(&super::isolated::source(&mut tx, id).await?);
        for (slot, receipt) in stored.binding.slots.iter().zip(evidence.volumes()) {
            let volume = read_volume(&mut tx, slot.volume.volume, self.installation_id).await?;
            if slot.volume != volume.request
                || !volume.dispatched
                || first && (volume.phase != ManagedVolumePhase::Provisioning || !volume.reserved)
                || !first && volume.reference.as_ref() != Some(receipt.reference())
            {
                return Err(conflict(
                    "volume import differs from its original reserved backing",
                ));
            }
            if first {
                sqlx::query(
                    "UPDATE managed_volumes SET reference=?,phase=?,delete_requested=? WHERE id=?",
                )
                .bind(encode(receipt.reference())?)
                .bind(if boot { "ready" } else { "deleting" })
                .bind(!boot)
                .bind(slot.volume.volume.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            }
        }
        if first {
            phase(
                &mut tx,
                id,
                if boot {
                    Phase::Materialized
                } else {
                    Phase::Discarding
                },
            )
            .await?;
            if boot {
                for (slot, mount) in stored.binding.slots.iter().zip(mounts(&stored.binding)) {
                    self.materialize_restore_volume_mount(&mut tx, slot.attachment, id, &mount)
                        .await?;
                }
            }
        }
        tx.commit().await.map_err(db)
    }

    /// Group closure is one native effect that covers every output ID. A
    /// missing lookup or an RPC error cannot construct either of these proofs.
    pub async fn record_volume_restore_refusal(
        &self,
        receipt: &VolumeRestoreRefusalReceipt,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let stored = require_restore(&mut tx, receipt.target).await?;
        receipt.validate_for(&stored.binding)?;
        let proofs = stored
            .binding
            .slots
            .iter()
            .map(|slot| {
                ManagedVolumeCollected::from_provider(
                    &slot.volume,
                    serde_json::json!({"original_unused_restore": receipt}),
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.settle_volume_restore_failure(
            &mut tx,
            &stored,
            &proofs,
            "native volume restore was durably closed before import",
        )
        .await?;
        tx.commit().await.map_err(db)
    }

    pub async fn record_volume_restore_retirement(
        &self,
        evidence: &VolumeRestoreRetired,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let stored = require_restore(&mut tx, evidence.target()).await?;
        evidence.validate_for(&stored.binding)?;
        self.settle_volume_restore_failure(
            &mut tx,
            &stored,
            evidence.volumes(),
            "original volume restore failed and its outputs were collected",
        )
        .await?;
        tx.commit().await.map_err(db)
    }

    async fn settle_volume_restore_failure(
        &self,
        tx: &mut Transaction<'_>,
        stored: &StoredVolumeRestoration,
        proofs: &[ManagedVolumeCollected],
        reason: &'static str,
    ) -> Result<(), ApiError> {
        let first = stored.phase == Phase::Importing;
        let target = stored.binding.target;
        if !stored.dispatched
            || !matches!(stored.phase, Phase::Importing | Phase::Discarded)
            || proofs.len() != stored.binding.slots.len()
        {
            return Err(conflict(
                "native restore closure differs from an unresolved dispatch",
            ));
        }
        for (proof, slot) in proofs.iter().zip(&stored.binding.slots) {
            proof.validate_for(&slot.volume)?;
            let receipt = serde_json::json!({
                "request_sha256": slot.volume.fingerprint()?, "receipt": proof.receipt()
            });
            let old = read_volume(tx, slot.volume.volume, self.installation_id).await?;
            if old.request != slot.volume || old.reference.is_some() {
                return Err(conflict(
                    "failed restore output crosses an observed backing",
                ));
            }
            if !first {
                if old.phase != ManagedVolumePhase::Collected
                    || old.collection.as_ref() != Some(&receipt)
                {
                    return Err(conflict("original restore closure is immutable"));
                }
                continue;
            }
            if old.phase != ManagedVolumePhase::Provisioning || !old.reserved || !old.dispatched {
                return Err(conflict(
                    "restore closure lacks its dispatched member reservation",
                ));
            }
            sqlx::query("UPDATE managed_volumes SET delete_requested=1,delete_dispatched=1,phase='collected',reserved=0,collection=? WHERE id=?")
                .bind(encode(&receipt)?).bind(slot.volume.volume.to_string()).execute(&mut **tx).await.map_err(db)?;
        }
        if first {
            phase(tx, target, Phase::Discarding).await?;
            phase(tx, target, Phase::Discarded).await?;
            operation(
                tx,
                &stored.binding,
                OperationState::Failed,
                Some(invalid(reason)),
            )
            .await?;
        }
        Ok(())
    }

    /// Retire only this restore's resources. A dispatched but unresolved import
    /// remains fenced; it cannot be declared absent by this local method.
    pub async fn discard_volume_restoration(&self, target: Uuid) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let restore = require_restore(&mut tx, target).await?;
        let current = super::isolated::source(&mut tx, target).await?;
        if admit_boot(&current) || current.ever_running {
            return Err(invalid(
                "restore target must be stopped before discarding its volumes",
            ));
        }
        match restore.phase {
            Phase::Pending => {
                for slot in &restore.binding.slots {
                    close_undispatched_volume(&mut tx, &slot.volume).await?;
                }
                phase(&mut tx, target, Phase::Discarded).await?;
                operation(
                    &mut tx,
                    &restore.binding,
                    OperationState::Failed,
                    Some(invalid("volume restore was stopped before dispatch")),
                )
                .await?;
            }
            Phase::Materialized => {
                let mounts_open: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM managed_volume_attachments WHERE target_id=? AND closed=0)")
                    .bind(target.to_string()).fetch_one(&mut *tx).await.map_err(db)?;
                if mounts_open {
                    return Err(invalid(
                        "original restore leases must close before volume disposal",
                    ));
                }
                let changed = sqlx::query("UPDATE managed_volumes SET delete_requested=1,phase='deleting' WHERE phase='ready' AND reserved=1 AND id IN(SELECT volume_id FROM volume_snapshot_restore_slots WHERE target_id=?)")
                    .bind(target.to_string()).execute(&mut *tx).await.map_err(db)?.rows_affected();
                if changed != restore.binding.slots.len() as u64 {
                    return Err(conflict(
                        "restore disposal does not own the complete original group",
                    ));
                }
                phase(&mut tx, target, Phase::Discarding).await?;
            }
            Phase::Discarding => {
                for slot in &restore.binding.slots {
                    let volume =
                        read_volume(&mut tx, slot.volume.volume, self.installation_id).await?;
                    if volume.request != slot.volume
                        || volume.phase != ManagedVolumePhase::Collected
                    {
                        return Err(invalid(
                            "original restore volume collection remains unconfirmed",
                        ));
                    }
                }
                phase(&mut tx, target, Phase::Discarded).await?;
                operation(
                    &mut tx,
                    &restore.binding,
                    OperationState::Failed,
                    Some(invalid("volume restore stopped before the target booted")),
                )
                .await?;
            }
            Phase::Discarded => {}
            _ => {
                return Err(invalid(
                    "restore still needs an authoritative import outcome",
                ));
            }
        }
        tx.commit().await.map_err(db)
    }

    pub(super) async fn observe_volume_restoration(
        &self,
        tx: &mut Transaction<'_>,
        previous: &StoredSandbox,
        reported: &StoredSandbox,
    ) -> Result<(), ApiError> {
        let id = previous.sandbox.id;
        let Some(restore) = load(tx, id).await? else {
            return Ok(());
        };
        if reported.handle.is_some()
            && matches!(
                restore.phase,
                Phase::Pending | Phase::Importing | Phase::Discarded
            )
        {
            return Err(conflict(
                "restore target has no admitted runtime generation",
            ));
        }
        if reported.sandbox.cleanup == CleanupState::Complete
            && !matches!(restore.phase, Phase::Active | Phase::Discarded)
        {
            return Err(conflict(
                "restore cleanup still owns its original volume group",
            ));
        }
        if matches!(
            reported.sandbox.state,
            SandboxState::Running | SandboxState::Paused
        ) && restore.phase != Phase::Active
        {
            if restore.phase != Phase::Materialized
                || reported.sandbox.state != SandboxState::Running
                || !admit_boot(previous)
                || reported.handle.is_none()
            {
                return Err(conflict(
                    "restore cannot activate before its complete original mounted boot",
                ));
            }
            // The enclosing observe transaction already required every exact
            // original mount ACK. Activate the target and its operation together.
            phase(tx, id, Phase::Active).await?;
            operation(tx, &restore.binding, OperationState::Succeeded, None).await?;
        }
        Ok(())
    }
}
