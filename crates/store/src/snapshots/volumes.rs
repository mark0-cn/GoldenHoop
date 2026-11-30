//! Database side of a volume capture. Only authenticated, complete native
//! publication evidence may make the snapshot visible as Ready.
use super::*;
use goldenhoop_runtime::volume_snapshots::{VolumeCaptureReady, VolumeCaptureRequest};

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
        architecture: &str,
        runtime_version: &str,
    ) -> Result<(), ApiError> {
        let id = evidence.reference().capture;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let mut stored = load(&mut tx, id).await?;
        let source =
            super::super::isolated::source(&mut tx, stored.snapshot.source_sandbox_id).await?;
        if stored.snapshot.kind != SnapshotKind::Volumes
            || !stored.dispatched
            || stored.capture_refusal.is_some()
            || ![architecture, runtime_version].into_iter().all(|value| {
                !value.is_empty()
                    && value.len() <= 64
                    && value.bytes().all(|byte| byte.is_ascii_graphic())
            })
            || stored.source_fenced
                && !stored.source_collected
                && source.handle.as_ref() != Some(&stored.source_handle)
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "volume publication differs from its dispatched source or runtime",
            ));
        }
        let request = self
            .original_volume_capture(&mut tx, id, &stored.source_handle, &source, false)
            .await?;
        let manifest = SnapshotManifest {
            id,
            format_version: 1,
            source_sandbox_id: source.sandbox.id,
            kind: SnapshotKind::Volumes,
            driver: stored.source_handle.profile.clone(),
            architecture: architecture.into(),
            image_digest: source.sandbox.image,
            objects: evidence.public_objects(&request)?,
            runtime_version: runtime_version.into(),
            created_at: stored.snapshot.created_at,
        };
        let reference = serde_json::to_value(evidence.reference()).map_err(|_| internal())?;
        stored.source_fenced = false;
        capture_ready(&mut tx, &mut stored, &manifest, &reference).await?;
        tx.commit().await.map_err(db)
    }
}
