//! Installation-wide lifecycle totals. Group in the database so the result
//! stays bounded and no workload payload or resource identity leaves the store.
use super::*;

pub const LATENCY_MILLIS: &[i64] = &[
    5, 10, 20, 30, 50, 100, 250, 500, 1000, 2000, 5000, 10000, 30000, 60000, 120000, 300000,
];

#[derive(Debug)]
pub struct LifecycleBucket {
    pub operation: String,
    pub outcome: String,
    pub upper_ms: i64,
    pub count: i64,
    pub total_ms: i64,
}

#[derive(Default)]
pub struct OperationalMetrics {
    pub completed: Vec<LifecycleBucket>,
    pub pending_operations: i64,
    pub pending_executions: i64,
    pub oldest_cleanup_ms: i64,
    pub retained_snapshots: i64,
    pub unconfirmed_snapshots: i64,
    pub unconfirmed_artifacts: i64,
}

impl Store {
    /// Return duration buckets for completed operations and the current queue.
    /// Termination age starts at durable deletion admission, never last observation.
    pub async fn operational_metrics(
        &self,
        now: DateTime<Utc>,
    ) -> Result<OperationalMetrics, ApiError> {
        let elapsed = match self.backend {
            MetadataBackend::Sqlite =>
                "CAST(round((julianday(COALESCE(json_extract(o.payload,'$.finished_at'),$1)) -
                        julianday(json_extract(o.payload,'$.created_at'))) * 86400000) AS BIGINT)",
            #[cfg(feature = "postgres")]
            MetadataBackend::Postgres | MetadataBackend::PostgresWorker(_) =>
                "CAST(extract(epoch FROM (CAST(COALESCE(json_extract(o.payload,'$.finished_at'),CAST($1 AS TEXT)) AS timestamptz)
                  - CAST(json_extract(o.payload,'$.created_at') AS timestamptz))) * 1000 AS BIGINT)",
        };
        let thresholds = LATENCY_MILLIS
            .iter()
            .map(|limit| format!("WHEN ms <= {limit} THEN {limit}"))
            .collect::<Vec<_>>()
            .join(" ");
        let sql = format!(
            "WITH samples AS (
                SELECT CASE WHEN o.kind IN ('create','snapshot_restore','snapshot_capture','terminate','snapshot_collect')
                            THEN o.kind ELSE 'other' END kind,
                       o.state, {elapsed} AS ms
                FROM operations o WHERE o.state IN ('pending','running')
                    OR o.kind IN ('create','snapshot_restore','snapshot_capture','terminate','snapshot_collect')
            ), grouped AS (
                SELECT kind, state, ms, CASE {thresholds} ELSE -1 END AS bound FROM samples WHERE ms >= 0
            )
            SELECT kind, state, CAST(bound AS BIGINT), COUNT(*), CAST(SUM(ms) AS BIGINT), MAX(ms)
            FROM grouped GROUP BY kind,state,bound");
        // Only static backend fragments and the constant histogram boundaries
        // above are interpolated. The sampling timestamp is a bound parameter.
        let rows =
            sqlx::query_as::<_, (String, String, i64, i64, i64, i64)>(sqlx::AssertSqlSafe(sql))
                .bind(now.to_rfc3339())
                .fetch_all(&self.pool)
                .await
                .map_err(db)?;
        let mut stats = OperationalMetrics::default();
        for (operation, outcome, upper_ms, count, total_ms, max_ms) in rows {
            if matches!(outcome.as_str(), "pending" | "running") {
                stats.pending_operations += count;
                if matches!(operation.as_str(), "terminate" | "snapshot_collect") {
                    stats.oldest_cleanup_ms = stats.oldest_cleanup_ms.max(max_ms);
                }
            } else if matches!(outcome.as_str(), "succeeded" | "failed" | "cancelled") {
                stats.completed.push(LifecycleBucket {
                    operation,
                    outcome,
                    upper_ms,
                    count,
                    total_ms,
                });
            }
        }
        (
            stats.pending_executions,
            stats.retained_snapshots,
            stats.unconfirmed_snapshots,
            stats.unconfirmed_artifacts,
        ) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM executions WHERE state IN('pending','running')),
                 (SELECT COUNT(*) FROM snapshots WHERE state='ready'),
                 (SELECT COUNT(*) FROM snapshots WHERE state IN ('collecting','unknown')
                        OR (state='failed' AND json_extract(payload,'$.cleanup')<>'complete')),
                 (SELECT COUNT(*) FROM artifacts WHERE state='deleting'
                        OR (state IN ('failed','deleted') AND cleanup<>'complete'))",
        )
        .fetch_one(&self.pool)
        .await
        .map_err(db)?;
        Ok(stats)
    }
}
