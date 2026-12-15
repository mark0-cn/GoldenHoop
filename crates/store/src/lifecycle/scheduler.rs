//! Durable work is the committed operation, execution, or resource state. The
//! indexes are transactionally maintained projections, not extra jobs to ack.
use super::*;

/// Independent worker queues. Only Artifact returns artifact IDs. The other
/// queues identify sandboxes whose current state must be reread under the lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkClass {
    Cleanup,
    Command,
    Lifecycle,
    Inspection,
    Artifact,
}

impl Store {
    /// Return an exclusive, stable ID page. Lost notifications, restarts, and
    /// failed dispatches leave the original rows eligible for the next pass.
    /// No page grants authority to start or stop a workload.
    pub async fn work_page(
        &self,
        class: WorkClass,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<Vec<Uuid>, ApiError> {
        if !(1..=128).contains(&limit) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "invalid worker page size",
            ));
        }
        let sql = match class {
            // A post-collection crash can leave an unacknowledged stop even
            // after the sandbox no longer contributes to the live index.
            WorkClass::Cleanup => "
                SELECT id FROM sandboxes WHERE id > $1 AND cleanup <> 'complete' AND desired = 'terminated'
                UNION SELECT resource_id FROM operations WHERE resource_id > $1
                    AND state IN ('pending','running') AND kind = 'terminate'
                UNION SELECT id FROM sandboxes WHERE id > $1 AND cleanup <> 'complete'
                    AND substr(json_extract(payload,'$.expires_at'),1,19) <= $3
                ORDER BY 1 LIMIT $2",
            WorkClass::Command => "
                SELECT sandbox_id FROM executions WHERE sandbox_id > $1 AND state IN ('pending','running','unknown')
                UNION SELECT sandbox_id FROM code_contexts c WHERE sandbox_id > $1 AND cleanup <> 'complete'
                    AND (desired <> 'open' OR state <> 'ready' OR EXISTS(
                        SELECT 1 FROM code_runs r WHERE r.context_id = c.id AND r.settled = 0))
                ORDER BY 1 LIMIT $2",
            WorkClass::Lifecycle => "
                SELECT DISTINCT resource_id FROM operations WHERE resource_id > $1
                    AND state IN ('pending','running') AND kind IN ('create','snapshot_restore','pause','resume')
                ORDER BY 1 LIMIT $2",
            // Include orphans whose sandbox was already marked collected.
            WorkClass::Inspection => "
                SELECT id FROM sandboxes WHERE id > $1 AND cleanup <> 'complete'
                UNION SELECT sandbox_id FROM code_contexts WHERE sandbox_id > $1 AND cleanup <> 'complete'
                UNION SELECT sandbox_id FROM network_controllers WHERE sandbox_id > $1 AND phase <> 'collected'
                ORDER BY 1 LIMIT $2",
            WorkClass::Artifact => "
                SELECT id FROM artifacts WHERE id > $1 AND
                    (state IN ('pending','uploading','deleting') OR (state IN ('failed','deleted') AND cleanup <> 'complete'))
                ORDER BY id LIMIT $2",
        };
        // Filter before LIMIT: a busy command queue must never starve the
        // desktop node (or the reverse). Durable rows retain their profile.
        let scoped;
        let sql = if self.worker_role() == WorkerRole::Exclusive {
            sql
        } else {
            let (candidates, _) = sql.rsplit_once("ORDER BY").ok_or_else(internal)?;
            let join = if class == WorkClass::Artifact {
                "JOIN artifacts a ON a.id=c.id JOIN sandboxes s ON s.id=a.sandbox_id"
            } else {
                "JOIN sandboxes s ON s.id=c.id"
            };
            let predicate = match self.worker_role() {
                WorkerRole::Kubernetes => "LIKE 'kubernetes-%'",
                WorkerRole::DesktopNode => "= 'local-firecracker'",
                WorkerRole::Exclusive => unreachable!(),
            };
            scoped = format!(
                "WITH candidates(id) AS ({candidates}) SELECT c.id FROM candidates c {join} WHERE json_extract(s.payload,'$.profile') {predicate} ORDER BY c.id LIMIT $2"
            );
            &scoped
        };
        let mut query = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_owned()))
            .bind(after.map(|id| id.to_string()).unwrap_or_default())
            .bind(i64::from(limit));
        if class == WorkClass::Cleanup {
            // UTC second prefix works across variable fractional precision.
            // The worker checks the authoritative, precise deadline again.
            query = query.bind(Utc::now().format("%Y-%m-%dT%H:%M:%S").to_string());
        }
        query
            .fetch_all(&self.pool)
            .await
            .map_err(db)?
            .into_iter()
            .map(|id| Uuid::parse_str(&id).map_err(|_| internal()))
            .collect()
    }
}
