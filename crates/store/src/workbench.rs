//! Claim logical sandboxes before issuing any runtime operations. A caller's
//! idempotency key stays consumed after deletion, so an old retry cannot create
//! another sandbox or start a new generation.
use super::*;

impl Store {
    /// Atomically create the durable identity and reserve one owner-scoped key.
    /// An exact replay returns the original ID even after its record is removed.
    /// No runtime or quota is acquired by this call.
    pub async fn claim_workspace(
        &self,
        owner: Uuid,
        id: Uuid,
        name: &str,
        record: &str,
        key: &str,
        digest: &str,
    ) -> Result<Uuid, ApiError> {
        self.development_catalog()?;
        let mut tx = self.begin_write().await?;
        if let Some(original) =
            reserve(&mut tx, &format!("launch:{owner}"), key, digest, id).await?
        {
            return Ok(original);
        }
        // Transient workspaces do not retain project revisions. Release only
        // their descriptors after the original sandbox confirms cleanup.
        sqlx::query(
            "DELETE FROM workspaces w WHERE owner=$1
            AND w.record::jsonb->'settings'->>'temporary'='true'
            AND EXISTS(SELECT 1 FROM sandboxes b WHERE b.id=w.sandbox AND b.cleanup='complete')",
        )
        .bind(owner.to_string())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM workspaces WHERE owner=$1")
            .bind(owner.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
        if count >= 64 {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "workspace limit reached",
            ));
        }
        let inserted=sqlx::query("INSERT INTO workspaces(id,owner,name,record) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
            .bind(id.to_string()).bind(owner.to_string()).bind(name).bind(record)
            .execute(&mut *tx).await.map_err(db)?;
        if inserted.rows_affected() != 1 {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "sandbox name is already in use",
            ));
        }
        tx.commit().await.map_err(db)?;
        Ok(id)
    }
}
