//! Candidate discovery only. The lifecycle admission transaction rechecks ownership,
//! generation, activity and snapshot state before any destructive operation.
use super::*;

/// A live display without foreground work or a retained checkpoint due for collection.
pub enum DesktopPolicy {
    Idle {
        desktop: DesktopLifecycleState,
        last_input: Uuid,
        seconds: u32,
    },
    Expire {
        desktop: DesktopLifecycleState,
        seconds: u32,
    },
}

impl Store {
    /// Read opted-in policy candidates in two set queries, independent of historical
    /// workspace count. PostgreSQL's simple json_extract splits dotted metadata keys.
    pub async fn desktop_policy_candidates(&self) -> Result<Vec<DesktopPolicy>, ApiError> {
        let (policy, idle, retention, expired, active_source, join) = match self.backend {
            MetadataBackend::Sqlite => (
                r#"json_extract(b.request,'$.metadata."desktop.policy"')"#,
                r#"json_extract(b.request,'$.metadata."desktop.idle_seconds"')"#,
                r#"json_extract(b.request,'$.metadata."desktop.retention_seconds"')"#,
                "unixepoch(json_extract(s.payload,'$.observed_at'))",
                // Keep the partial running index outermost even on a fresh database
                // without statistics. Otherwise SQLite starts from all past anchors.
                "sandboxes b INDEXED BY desktop_policy_running",
                "CROSS JOIN",
            ),
            #[cfg(feature = "postgres")]
            MetadataBackend::Postgres | MetadataBackend::PostgresWorker(_) => (
                "b.request::json->'metadata'->>'desktop.policy'",
                "b.request::json->'metadata'->>'desktop.idle_seconds'",
                "b.request::json->'metadata'->>'desktop.retention_seconds'",
                "EXTRACT(EPOCH FROM (s.payload::json->>'observed_at')::timestamptz)",
                "sandboxes b",
                "JOIN",
            ),
        };
        // Keep the sort identical to LAST_ACTION, which is checked again at admission.
        let active = format!(
            "SELECT g.workspace_id,g.generation,g.sandbox_id,{idle} AS seconds,e.spec,
                 (SELECT id FROM executions WHERE sandbox_id=b.id
                  ORDER BY json_extract(payload,'$.created_at') DESC,id DESC LIMIT 1) AS last_input
             FROM {active_source} {join} desktop_workspace_generations g ON g.sandbox_id=b.id
             {join} executions e ON e.sandbox_id=b.id AND e.state='running'
             WHERE b.state='running' AND b.desired='running' AND b.cleanup='pending'
               AND g.hibernate_snapshot_id IS NULL AND {policy}='v1' AND {idle} IS NOT NULL
               AND NOT EXISTS(SELECT 1 FROM executions f WHERE f.sandbox_id=b.id AND f.id<>e.id
                              AND f.state IN('pending','running','unknown'))"
        );
        let mut work = Vec::new();
        // SQL fragments above are exclusively static backend-specific expressions.
        for row in sqlx::query(sqlx::AssertSqlSafe(active))
            .fetch_all(&self.pool)
            .await
            .map_err(db)?
        {
            let Some(seconds) =
                seconds(&row)?.filter(|v| (DESKTOP_MIN_IDLE_SECONDS..=86_400).contains(v))
            else {
                continue;
            };
            let spec: CommandSpec = decode(row.try_get("spec").map_err(db)?)?;
            if matches!(spec.argv.as_slice(), [helper, action, ..]
                if helper == "/usr/local/bin/goldenhoop-desktop" && action == "serve")
            {
                work.push(DesktopPolicy::Idle {
                    desktop: state(&row, DesktopPhase::Active)?,
                    last_input: Uuid::parse_str(row.try_get("last_input").map_err(db)?)
                        .map_err(|_| internal())?,
                    seconds,
                });
            }
        }
        // Avoid casting untrusted metadata to an integer in SQL. Limit PostgreSQL
        // conversions to a bounded decimal and recheck the exact timestamp in Store.
        let duration = match self.backend {
            MetadataBackend::Sqlite => format!("CAST({retention} AS INTEGER)"),
            #[cfg(feature = "postgres")]
            MetadataBackend::Postgres | MetadataBackend::PostgresWorker(_) => format!(
                "CASE WHEN ({retention}) ~ '^[0-9]{{1,10}}$' THEN ({retention})::bigint END"
            ),
        };
        let due = format!(
            "SELECT g.workspace_id,g.generation,g.sandbox_id,{retention} AS seconds
             FROM snapshots s JOIN desktop_workspace_generations g ON g.hibernate_snapshot_id=s.id
             JOIN sandboxes b ON b.id=g.sandbox_id
             WHERE s.state='ready' AND s.source_collected=1 AND s.source_fenced=0
               AND g.resume_sandbox_id IS NULL AND g.discard_operation_id IS NULL
               AND {policy}='v1' AND {retention} IS NOT NULL AND {expired}+({duration}) <= CAST($1 AS BIGINT)"
        );
        // Bind the clock value, never interpolate database or request data into SQL.
        for row in sqlx::query(sqlx::AssertSqlSafe(due))
            .bind(Utc::now().timestamp())
            .fetch_all(&self.pool)
            .await
            .map_err(db)?
        {
            if let Some(seconds) = seconds(&row)?.filter(|v| *v >= DESKTOP_MIN_RETENTION_SECONDS) {
                work.push(DesktopPolicy::Expire {
                    desktop: state(&row, DesktopPhase::Hibernated)?,
                    seconds,
                });
            }
        }
        Ok(work)
    }
}

fn seconds(row: &MetadataRow) -> Result<Option<u32>, ApiError> {
    Ok(row.try_get::<&str, _>("seconds").map_err(db)?.parse().ok())
}

fn state(row: &MetadataRow, phase: DesktopPhase) -> Result<DesktopLifecycleState, ApiError> {
    Ok(DesktopLifecycleState {
        workspace_id: Uuid::parse_str(row.try_get("workspace_id").map_err(db)?)
            .map_err(|_| internal())?,
        sandbox_id: Uuid::parse_str(row.try_get("sandbox_id").map_err(db)?)
            .map_err(|_| internal())?,
        generation: generation(row)?,
        phase,
    })
}
