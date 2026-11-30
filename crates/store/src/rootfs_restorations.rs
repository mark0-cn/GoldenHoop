//! Multi-target disk restoration references. Memory claims and retained agent
//! execution bindings remain in their original separate tables.
use super::*;
use goldenhoop_runtime::{RootfsMaterialization, RootfsRestoreObservation, RootfsRestoreRequest};
#[cfg(test)]
mod tests;

#[derive(Debug, Clone)]
pub struct StoredRootfsRestoration {
    pub request: RootfsRestoreRequest,
    pub dispatched: bool,
    pub materialized: bool,
    pub active: bool,
    pub collected: bool,
    pub handle: Option<RuntimeHandle>,
    pub materialization: Option<RootfsMaterialization>,
}
fn conflict(message: &str) -> ApiError {
    ApiError::new(ErrorCode::Conflict, message)
}
fn row(value: &sqlx::sqlite::SqliteRow) -> Result<StoredRootfsRestoration, ApiError> {
    let request: RootfsRestoreRequest = decode(value.try_get("request_payload").map_err(db)?)?;
    request.validate_identity()?;
    let r = StoredRootfsRestoration {
        request,
        dispatched: value.try_get("dispatched").map_err(db)?,
        materialized: value.try_get("materialized").map_err(db)?,
        active: value.try_get("active").map_err(db)?,
        collected: value.try_get("collected").map_err(db)?,
        handle: value
            .try_get::<Option<&str>, _>("runtime_handle")
            .map_err(db)?
            .map(decode)
            .transpose()?,
        materialization: value
            .try_get::<Option<&str>, _>("materialization")
            .map_err(db)?
            .map(decode)
            .transpose()?,
    };
    if value.try_get::<&str, _>("target_id").map_err(db)? != r.request.target.id.to_string()
        || value.try_get::<&str, _>("snapshot_id").map_err(db)? != r.request.snapshot_id.to_string()
        || value.try_get::<&str, _>("operation_id").map_err(db)?
            != r.request.restoration.to_string()
        || r.materialized != r.materialization.is_some()
        || r.active && (!r.dispatched || !r.materialized || r.collected)
        || r.handle.as_ref().is_some_and(|h| {
            h.sandbox_id != r.request.target.id
                || h.profile != r.request.target.profile
                || h.backend_ref.is_empty()
        })
    {
        return Err(conflict(
            "rootfs restoration row differs from its original intent",
        ));
    }
    if let Some(copy) = &r.materialization {
        copy.validate_for(&r.request)?;
        if !r.dispatched || r.handle.as_ref() != Some(&copy.target) {
            return Err(conflict(
                "rootfs copy receipt has no original dispatched target",
            ));
        }
    }
    Ok(r)
}
pub(super) async fn load(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    target: Uuid,
) -> Result<StoredRootfsRestoration, ApiError> {
    row(
        &sqlx::query("SELECT * FROM rootfs_snapshot_restorations WHERE target_id=?")
            .bind(target.to_string())
            .fetch_optional(&mut **tx)
            .await
            .map_err(db)?
            .ok_or_else(|| not_found("rootfs restoration"))?,
    )
}
async fn settle(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    r: &StoredRootfsRestoration,
    state: OperationState,
    error: Option<ApiError>,
) -> Result<(), ApiError> {
    let value: String = sqlx::query_scalar(
        "SELECT payload FROM operations WHERE id=? AND resource_id=? AND kind='snapshot_restore'",
    )
    .bind(r.request.restoration.to_string())
    .bind(r.request.target.id.to_string())
    .fetch_one(&mut **tx)
    .await
    .map_err(db)?;
    let mut op: Operation = decode(&value)?;
    if !op.state.is_terminal() {
        op.state = state;
        op.error = error;
        op.finished_at = state.is_terminal().then(Utc::now);
        sqlx::query("UPDATE operations SET state=?,payload=? WHERE id=?")
            .bind(tag(&state)?)
            .bind(encode(&op)?)
            .bind(op.id.to_string())
            .execute(&mut **tx)
            .await
            .map_err(db)?;
    }
    Ok(())
}
pub(super) async fn require_unreferenced(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    snapshot: Uuid,
) -> Result<(), ApiError> {
    let retained:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM rootfs_snapshot_restorations WHERE snapshot_id=? AND collected=0 AND materialized=0)")
        .bind(snapshot.to_string()).fetch_one(&mut **tx).await.map_err(db)?;
    if retained {
        return Err(ApiError::new(
            ErrorCode::InvalidState,
            "rootfs snapshot content has pending independent target copies",
        ));
    }
    Ok(())
}
pub(super) async fn observe(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    stored: &StoredSandbox,
) -> Result<(), ApiError> {
    let Some(value) = sqlx::query("SELECT * FROM rootfs_snapshot_restorations WHERE target_id=?")
        .bind(stored.sandbox.id.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?
    else {
        return Ok(());
    };
    let r = row(&value)?;
    if stored.sandbox.cleanup == CleanupState::Complete && !r.collected
        || stored.sandbox.state == SandboxState::Running && !r.active
        || r.handle
            .as_ref()
            .is_some_and(|h| !r.collected && stored.handle.as_ref() != Some(h))
        || stored
            .handle
            .as_ref()
            .is_some_and(|h| r.handle.as_ref() != Some(h))
    {
        return Err(conflict(
            "rootfs runtime state needs its original copy binding and positive collection",
        ));
    }
    Ok(())
}
/// Admit the original target under the caller's existing write transaction.
/// Snapshot restoration and immutable template allocation share this contract.
pub(super) async fn admit(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    profile: &RuntimeProfile,
    snapshot: Uuid,
    request: &RestoreSnapshot,
    target: Uuid,
) -> Result<(), ApiError> {
    let original = super::snapshots::load(tx, snapshot).await?;
    let source = super::isolated::source(tx, original.snapshot.source_sandbox_id).await?;
    if original.snapshot.kind != SnapshotKind::Rootfs
        || original.snapshot.state != SnapshotState::Ready
        || original.source_fenced
        || original.snapshot.cleanup != CleanupState::Pending
        || original.runtime_reference.is_none()
        || original.snapshot.manifest.is_none()
    {
        return Err(ApiError::new(
            ErrorCode::InvalidState,
            "rootfs restoration requires Ready inspected content and original source release",
        ));
    }
    goldenhoop_core::require_capability(profile, Capability::RootfsSnapshot)?;
    goldenhoop_core::validate_create(profile, &request.target)?;
    if profile.availability != Availability::Available {
        return Err(ApiError::new(
            ErrorCode::BackendUnavailable,
            "rootfs restoration profile is unavailable",
        ));
    }
    let wanted = &request.target;
    if wanted.profile != source.sandbox.profile
        || wanted.image != source.sandbox.image
        || wanted.child_budget.is_some()
        || wanted.feature_limit != source.request.feature_limit
        || wanted.network != NetworkPolicy::default()
    {
        return Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "rootfs restoration must preserve source image/profile/feature ceiling and isolated network",
        ));
    }
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM rootfs_snapshot_restorations")
        .fetch_one(&mut **tx)
        .await
        .map_err(db)?;
    let pending:i64=sqlx::query_scalar("SELECT COUNT(*) FROM rootfs_snapshot_restorations WHERE snapshot_id=? AND collected=0 AND materialized=0")
        .bind(snapshot.to_string()).fetch_one(&mut **tx).await.map_err(db)?;
    if count >= 8192 || pending >= 128 || wanted.ttl_seconds > 86400 {
        return Err(ApiError::new(
            ErrorCode::QuotaExceeded,
            "rootfs restoration reference or lifetime quota exceeded",
        ));
    }
    super::lifecycle::check_quota(tx, &wanted.resources).await?;
    let now = Utc::now();
    let created = super::lifecycle::insert_sandbox(
        tx,
        target,
        wanted,
        now,
        now + chrono::Duration::seconds(wanted.ttl_seconds as i64),
        &wanted.resources,
    )
    .await?;
    super::isolated::insert_scope(tx, target, None, wanted).await?;
    let intent = RootfsRestoreRequest {
        snapshot_id: snapshot,
        restoration: created.operation.id,
        source: original.source_handle,
        target: created.sandbox.clone(),
        request: wanted.clone(),
        manifest: original.snapshot.manifest.expect("validated manifest"),
        reference: original.runtime_reference.expect("validated reference"),
    };
    intent.validate_identity()?;
    sqlx::query("UPDATE operations SET kind='snapshot_restore' WHERE id=?")
        .bind(created.operation.id.to_string())
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    sqlx::query("INSERT INTO rootfs_snapshot_restorations(target_id,snapshot_id,operation_id,request_payload) VALUES(?,?,?,?)")
        .bind(target.to_string()).bind(snapshot.to_string()).bind(created.operation.id.to_string()).bind(encode(&intent)?).execute(&mut **tx).await.map_err(db)?;
    Ok(())
}

impl Store {
    pub async fn rootfs_restoration(
        &self,
        target: Uuid,
    ) -> Result<Option<StoredRootfsRestoration>, ApiError> {
        sqlx::query("SELECT * FROM rootfs_snapshot_restorations WHERE target_id=?")
            .bind(target.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?
            .as_ref()
            .map(row)
            .transpose()
    }
    pub async fn rootfs_restored(&self, target: Uuid) -> Result<SnapshotRestored, ApiError> {
        let r = self
            .rootfs_restoration(target)
            .await?
            .ok_or_else(|| not_found("rootfs restoration"))?;
        Ok(SnapshotRestored {
            snapshot_id: r.request.snapshot_id,
            sandbox: self.sandbox(target).await?.sandbox,
            operation: self.operation(r.request.restoration).await?,
            executions: Vec::new(),
            volumes: Vec::new(),
        })
    }
    pub async fn create_rootfs_restoration(
        &self,
        profile: &RuntimeProfile,
        snapshot: Uuid,
        request: &RestoreSnapshot,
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
            return self.rootfs_restored(previous).await;
        }
        admit(&mut tx, profile, snapshot, request, target).await?;
        tx.commit().await.map_err(db)?;
        self.rootfs_restored(target).await
    }
    pub async fn begin_rootfs_restoration(&self, target: Uuid) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let r = load(&mut tx, target).await?;
        if r.collected || r.active {
            return Err(conflict("rootfs restoration is already settled"));
        }
        let current = super::isolated::source(&mut tx, target).await?;
        let operation: String = sqlx::query_scalar("SELECT state FROM operations WHERE id=?")
            .bind(r.request.restoration.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
        if current.sandbox.desired_state != DesiredState::Running
            || goldenhoop_core::expired(&current.sandbox, Utc::now())
            || !matches!(operation.as_str(), "pending" | "running")
        {
            return Err(conflict(
                "rootfs target was cancelled, failed or expired before dispatch",
            ));
        }
        if !r.dispatched {
            let source = super::snapshots::load(&mut tx, r.request.snapshot_id).await?;
            if source.snapshot.state != SnapshotState::Ready
                || source.source_fenced
                || source.runtime_reference.as_ref() != Some(&r.request.reference)
            {
                return Err(conflict(
                    "rootfs original source content changed before dispatch",
                ));
            }
            sqlx::query("UPDATE rootfs_snapshot_restorations SET dispatched=1 WHERE target_id=?")
                .bind(target.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            settle(&mut tx, &r, OperationState::Running, None).await?;
        }
        tx.commit().await.map_err(db)
    }
    /// Worker-only trusted runtime observation. Merely binding a handle cannot
    /// release source content; the original independent-copy receipt is required.
    pub async fn record_rootfs_materialization(
        &self,
        target: Uuid,
        observation: &RootfsRestoreObservation,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let r = load(&mut tx, target).await?;
        observation.validate_for(&r.request)?;
        if !r.dispatched
            || r.collected
            || r.handle.as_ref().is_some_and(|h| h != &observation.handle)
            || r.materialization
                .as_ref()
                .is_some_and(|old| old != &observation.materialization)
        {
            return Err(conflict(
                "rootfs target copy cannot replace an original binding",
            ));
        }
        sqlx::query("UPDATE rootfs_snapshot_restorations SET materialized=1,runtime_handle=?,materialization=? WHERE target_id=?")
            .bind(encode(&observation.handle)?).bind(encode(&observation.materialization)?).bind(target.to_string()).execute(&mut *tx).await.map_err(db)?;
        sqlx::query("UPDATE sandboxes SET handle=? WHERE id=?")
            .bind(encode(&observation.handle)?)
            .bind(target.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)
    }
    pub async fn activate_rootfs_restoration(
        &self,
        target: Uuid,
        handle: &RuntimeHandle,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let r = load(&mut tx, target).await?;
        let mut stored = super::isolated::source(&mut tx, target).await?;
        let operation: String = sqlx::query_scalar("SELECT state FROM operations WHERE id=?")
            .bind(r.request.restoration.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
        if !r.dispatched
            || !r.materialized
            || r.collected
            || r.handle.as_ref() != Some(handle)
            || stored.sandbox.desired_state != DesiredState::Running
            || goldenhoop_core::expired(&stored.sandbox, Utc::now())
            || !matches!(operation.as_str(), "pending" | "running" | "succeeded")
        {
            return Err(conflict(
                "rootfs activation lost its original target intent or copy acknowledgement",
            ));
        }
        if !r.active {
            super::templates::require_startup_activation(&mut tx, target).await?;
            stored.sandbox.state = SandboxState::Running;
            stored.sandbox.cleanup = CleanupState::Pending;
            stored.sandbox.observed_at = Some(Utc::now());
            stored.sandbox.reason = None;
            sqlx::query("UPDATE rootfs_snapshot_restorations SET active=1 WHERE target_id=?")
                .bind(target.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            sqlx::query("UPDATE sandboxes SET state='running',cleanup='pending',ever_running=1,payload=? WHERE id=?")
                .bind(encode(&stored.sandbox)?).bind(target.to_string()).execute(&mut *tx).await.map_err(db)?;
            settle(&mut tx, &r, OperationState::Succeeded, None).await?;
        }
        tx.commit().await.map_err(db)
    }
    pub async fn rootfs_restoration_collected(&self, target: Uuid) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        load(&mut tx, target).await?;
        sqlx::query(
            "UPDATE rootfs_snapshot_restorations SET collected=1,active=0 WHERE target_id=?",
        )
        .bind(target.to_string())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        tx.commit().await.map_err(db)
    }
    pub async fn rootfs_restoration_failed(
        &self,
        target: Uuid,
        error: &ApiError,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let r = load(&mut tx, target).await?;
        if r.active {
            return Err(conflict(
                "active rootfs restoration retains its original successful operation",
            ));
        }
        settle(&mut tx, &r, OperationState::Failed, Some(error.clone())).await?;
        let mut stored = super::isolated::source(&mut tx, target).await?;
        if stored.sandbox.cleanup != CleanupState::Complete {
            stored.sandbox.state = SandboxState::Failed;
            stored.sandbox.reason = Some(error.message.clone());
            sqlx::query("UPDATE sandboxes SET state='failed',payload=? WHERE id=?")
                .bind(encode(&stored.sandbox)?)
                .bind(target.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        tx.commit().await.map_err(db)
    }
}
