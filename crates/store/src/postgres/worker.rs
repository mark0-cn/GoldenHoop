use std::time::Duration;

use sqlx::{AnyConnection, PgPool, postgres::PgPoolOptions};

use crate::{ApiError, ErrorCode, db};

// This two-integer session lock is distinct from the one-integer
// installation write lock. The database itself scopes both locks.
const WORKER_LOCK_CLASS: i32 = 0x4748_574b;
const WORKER_LOCK_ID: i32 = 1;

/// A catalog reader can reconnect, but it can never acquire the worker lock
/// or stand in for the original writer. The start timestamp prevents PID reuse.
#[derive(Clone)]
pub(crate) struct WorkerObserver {
    catalog: PgPool,
    pid: i32,
    started_us: i64,
}

impl WorkerObserver {
    pub(crate) async fn open(writer: &crate::MetadataPool, url: &str) -> Result<Self, ApiError> {
        let (pid, started_us) = sqlx::query_as(
            "SELECT pid, (EXTRACT(EPOCH FROM backend_start) * 1000000)::bigint
             FROM pg_catalog.pg_stat_activity WHERE pid=pg_catalog.pg_backend_pid()",
        )
        .fetch_one(writer)
        .await
        .map_err(db)?;
        let catalog = PgPoolOptions::new()
            .max_connections(1)
            .after_connect(|connection, _| {
                Box::pin(async {
                    sqlx::query("SET default_transaction_read_only TO on")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect_with(super::options(url)?)
            .await
            .map_err(db)?;
        Ok(Self {
            catalog,
            pid,
            started_us,
        })
    }

    pub(crate) async fn check(&self) -> Result<(), ApiError> {
        // This query must never queue behind a business transaction on the
        // writer. Only an explicit negative observation proves loss.
        let query = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM pg_catalog.pg_locks l
             JOIN pg_catalog.pg_stat_activity a ON a.pid=l.pid AND a.datid=l.database
             WHERE l.pid=$1 AND (EXTRACT(EPOCH FROM a.backend_start)*1000000)::bigint=$2
             AND a.datname=pg_catalog.current_database() AND l.locktype='advisory'
             AND l.classid=CAST($3 AS oid) AND l.objid=CAST($4 AS oid) AND l.objsubid=2
             AND l.mode='ExclusiveLock' AND l.granted)",
        )
        .bind(self.pid)
        .bind(self.started_us)
        .bind(WORKER_LOCK_CLASS)
        .bind(WORKER_LOCK_ID)
        .fetch_one(&self.catalog);
        let owns = tokio::time::timeout(Duration::from_secs(2), query)
            .await
            .map_err(|_| {
                ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "worker ownership probe timed out",
                )
            })?
            .map_err(db)?;
        require_ownership(owns)
    }

    pub(crate) async fn close(&self) {
        self.catalog.close().await;
    }
}

pub(crate) async fn acquire_worker_session(
    connection: &mut AnyConnection,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT pg_catalog.pg_try_advisory_lock($1,$2)")
        .bind(WORKER_LOCK_CLASS)
        .bind(WORKER_LOCK_ID)
        .fetch_one(connection)
        .await
}

pub(crate) async fn verify_worker_session(connection: &mut AnyConnection) -> Result<(), ApiError> {
    let owns: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_locks
         WHERE pid=pg_catalog.pg_backend_pid() AND locktype='advisory'
         AND classid=CAST($1 AS oid) AND objid=CAST($2 AS oid) AND objsubid=2
         AND mode='ExclusiveLock' AND granted)",
    )
    .bind(WORKER_LOCK_CLASS)
    .bind(WORKER_LOCK_ID)
    .fetch_one(connection)
    .await
    .map_err(db)?;
    require_ownership(owns)
}

fn require_ownership(owns: bool) -> Result<(), ApiError> {
    if !owns {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "PostgreSQL worker session no longer owns the installation",
        ));
    }
    Ok(())
}
