use sqlx::AnyConnection;

use crate::{ApiError, ErrorCode, db};

// This two-integer session lock is distinct from the one-integer
// installation write lock. The database itself scopes both locks.
const WORKER_LOCK_CLASS: i32 = 0x4748_574b;
const WORKER_LOCK_ID: i32 = 1;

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
    if !owns {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "PostgreSQL worker session no longer owns the installation",
        ));
    }
    Ok(())
}
