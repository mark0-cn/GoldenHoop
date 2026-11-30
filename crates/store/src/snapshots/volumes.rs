//! Database side of a volume capture. Only authenticated, complete native
//! publication evidence may make the snapshot visible as Ready.
use super::*;
use goldenhoop_runtime::volume_snapshots::{
    VolumeCaptureBinding, VolumeCaptureObservation, VolumeCaptureReady,
    VolumeCaptureRefusalReceipt, VolumeCaptureRequest, VolumeCaptureState,
};

impl Store {
    pub(super) async fn original_volume_capture(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        id: Uuid,
        handle: &RuntimeHandle,
        source: &StoredSandbox,
        require_open: bool,
    ) -> Result<VolumeCaptureRequest, ApiError> {
        if source.sandbox.id != handle.sandbox_id || source.sandbox.profile != handle.profile {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "volume capture source differs from its stored sandbox",
            ));
        }
        let request = VolumeCaptureRequest {
            installation: self.installation_id,
            capture: id,
            source: handle.clone(),
            attachments: self
                .snapshot_volume_mounts(tx, source, require_open)
                .await?,
        };
        request.validate()?;
        Ok(request)
    }

    pub(super) async fn record_volume_capture_dispatch(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        stored: &StoredSnapshot,
        source: &StoredSandbox,
        binding: &VolumeCaptureBinding,
    ) -> Result<(), ApiError> {
        let id = stored.snapshot.id;
        let request = self
            .original_volume_capture(tx, id, &stored.source_handle, source, true)
            .await?;
        if request != binding.request {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "volume capture dispatch differs from its original mounted group",
            ));
        }
        sqlx::query("INSERT INTO volume_snapshot_dispatches(snapshot_id,store_id,request_sha256) VALUES(?,?,?)")
            .bind(id.to_string())
            .bind(binding.store.to_string())
            .bind(request.fingerprint()?)
            .execute(&mut **tx)
            .await
            .map_err(db)?;
        Ok(())
    }

    pub(super) async fn original_volume_capture_binding(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        stored: &StoredSnapshot,
        source: &StoredSandbox,
    ) -> Result<VolumeCaptureBinding, ApiError> {
        if stored.snapshot.kind != SnapshotKind::Volumes || !stored.dispatched {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "snapshot has no original volume dispatch",
            ));
        }
        let id = stored.snapshot.id;
        let (store, sha): (String, String) = sqlx::query_as(
            "SELECT store_id,request_sha256 FROM volume_snapshot_dispatches WHERE snapshot_id=?",
        )
        .bind(id.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::Conflict,
                "the original dispatched volume snapshot store is not recorded",
            )
        })?;
        let request = self
            .original_volume_capture(tx, id, &stored.source_handle, source, false)
            .await?;
        if request.fingerprint()? != sha {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "durable volume capture request changed after dispatch",
            ));
        }
        let binding = VolumeCaptureBinding {
            request,
            store: Uuid::parse_str(&store).map_err(|_| internal())?,
        };
        binding.validate()?;
        Ok(binding)
    }

    pub async fn volume_capture_binding(&self, id: Uuid) -> Result<VolumeCaptureBinding, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let stored = load(&mut tx, id).await?;
        let source =
            super::super::isolated::source(&mut tx, stored.snapshot.source_sandbox_id).await?;
        let binding = self
            .original_volume_capture_binding(&mut tx, &stored, &source)
            .await?;
        tx.commit().await.map_err(db)?;
        Ok(binding)
    }

    /// Retains the original immutable tuple for inspection and later restore
    /// even when the source VM and all of its attachments are gone.
    pub async fn volume_capture_request(&self, id: Uuid) -> Result<VolumeCaptureRequest, ApiError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        let stored = load(&mut tx, id).await?;
        if stored.snapshot.kind != SnapshotKind::Volumes {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "snapshot is not an original volume capture",
            ));
        }
        let source =
            super::super::isolated::source(&mut tx, stored.snapshot.source_sandbox_id).await?;
        let request = self
            .original_volume_capture(
                &mut tx,
                id,
                &stored.source_handle,
                &source,
                !stored.dispatched,
            )
            .await?;
        tx.commit().await.map_err(db)?;
        Ok(request)
    }

    /// Publish the typed result, lift the original source fence, and settle
    /// the create operation in one transaction. The public manifest contains
    /// only the mount names and content hashes for the original slots.
    pub async fn volume_capture_ready(
        &self,
        evidence: &VolumeCaptureReady,
    ) -> Result<(), ApiError> {
        let id = evidence.reference().capture;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let mut stored = load(&mut tx, id).await?;
        let source =
            super::super::isolated::source(&mut tx, stored.snapshot.source_sandbox_id).await?;
        if stored.snapshot.kind != SnapshotKind::Volumes
            || !stored.dispatched
            || stored.capture_refusal.is_some()
            || stored.source_fenced
                && !stored.source_collected
                && source.handle.as_ref() != Some(&stored.source_handle)
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "volume publication differs from its dispatched source or runtime",
            ));
        }
        let binding = self
            .original_volume_capture_binding(&mut tx, &stored, &source)
            .await?;
        let manifest = SnapshotManifest {
            id,
            format_version: 1,
            source_sandbox_id: source.sandbox.id,
            kind: SnapshotKind::Volumes,
            driver: stored.source_handle.profile.clone(),
            architecture: evidence.runtime().architecture.clone(),
            image_digest: source.sandbox.image,
            objects: evidence.public_objects(&binding)?,
            runtime_version: evidence.runtime().version.clone(),
            created_at: stored.snapshot.created_at,
        };
        let reference = serde_json::to_value(evidence.reference()).map_err(|_| internal())?;
        stored.source_fenced = false;
        capture_ready(&mut tx, &mut stored, &manifest, &reference).await?;
        tx.commit().await.map_err(db)
    }

    /// A durable unused-ID closure is the only refusal that can retire a
    /// dispatch without collecting backend contents.
    pub async fn volume_capture_refused(
        &self,
        receipt: &VolumeCaptureRefusalReceipt,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let mut stored = load(&mut tx, receipt.capture).await?;
        let source =
            super::super::isolated::source(&mut tx, stored.snapshot.source_sandbox_id).await?;
        let binding = self
            .original_volume_capture_binding(&mut tx, &stored, &source)
            .await?;
        receipt.validate_for(&binding)?;
        let reason = ApiError::new(
            ErrorCode::InvalidState,
            "the original volume capture was closed before allocation",
        );
        let receipt = serde_json::to_value(receipt).map_err(|_| internal())?;
        record_capture_refusal(&mut tx, &mut stored, &reason, &receipt).await?;
        tx.commit().await.map_err(db)
    }

    /// A backend failure can settle the request without granting source release
    /// or artifact cleanup. Only the corresponding native observations do so.
    pub async fn volume_capture_terminal(
        &self,
        evidence: &VolumeCaptureObservation,
    ) -> Result<(), ApiError> {
        let (source_released, collected) = match evidence.state() {
            VolumeCaptureState::Failed { source_released } => (*source_released, false),
            VolumeCaptureState::Collected => (true, true),
            _ => {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "volume capture observation is not a failure or collection",
                ));
            }
        };
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let mut stored = load(&mut tx, evidence.capture()).await?;
        let source =
            super::super::isolated::source(&mut tx, stored.snapshot.source_sandbox_id).await?;
        let binding = self
            .original_volume_capture_binding(&mut tx, &stored, &source)
            .await?;
        evidence.validate_for(&binding)?;
        if stored.capture_refusal.is_some() {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "a closed unused volume capture cannot own backend contents",
            ));
        }
        if collected
            && matches!(
                stored.snapshot.state,
                SnapshotState::Collecting | SnapshotState::Collected
            )
        {
            collection::complete_collection(&mut tx, &mut stored, None).await?;
            return tx.commit().await.map_err(db);
        }
        if !matches!(
            stored.snapshot.state,
            SnapshotState::Capturing | SnapshotState::Unknown | SnapshotState::Failed
        ) {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "volume capture is not unresolved",
            ));
        }
        if stored.snapshot.state != SnapshotState::Failed {
            let reason = ApiError::new(ErrorCode::InvalidState, "original volume capture failed");
            stored.snapshot.state = SnapshotState::Failed;
            stored.snapshot.cleanup = CleanupState::Pending;
            stored.snapshot.error = Some(reason.clone());
            operation(
                &mut tx,
                stored.create_operation,
                OperationState::Failed,
                Some(reason),
            )
            .await?;
        }
        if source_released {
            stored.source_fenced = false;
        }
        if collected {
            stored.snapshot.cleanup = CleanupState::Complete;
        }
        stored.snapshot.observed_at = Some(Utc::now());
        save(&mut tx, &stored).await?;
        tx.commit().await.map_err(db)
    }
}
