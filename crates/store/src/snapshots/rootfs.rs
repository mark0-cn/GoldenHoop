//! Worker-only original-source release. A timeout or missing runtime record is
//! not authority to lift the source fence.
use super::*;

impl Store {
    /// Call only after the trusted backend observes original source recovery or
    /// a durable never-dispatched closure. Content cleanup remains independent.
    pub async fn rootfs_source_released(
        &self,
        id: Uuid,
        source: &RuntimeHandle,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await.map_err(db)?;
        let mut stored = load(&mut tx, id).await?;
        let current = super::super::isolated::source(&mut tx, source.sandbox_id).await?;
        if stored.snapshot.kind != SnapshotKind::Rootfs
            || !stored.dispatched
            || !same_handle(source, &stored.source_handle)
            || !stored.source_collected && current.handle.as_ref() != Some(source)
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "rootfs release differs from its original dispatched source",
            ));
        }
        stored.source_fenced = false;
        save(&mut tx, &stored).await?;
        tx.commit().await.map_err(db)
    }
}
