use std::time::Duration;

use sqlx::{AnyConnection, PgPool, postgres::PgPoolOptions};

use crate::{ApiError, ErrorCode, WorkerRole, db};

// This two-integer session lock is distinct from the one-integer
// installation write lock. The database itself scopes both locks.
const WORKER_LOCK_CLASS: i32 = 0x4748_574b;
const WORKER_LOCK_ID: i32 = 1;
const STREAM_LOCK_CLASS: i32 = 0x4748_4556;
const OWNS_SESSION: &str = "SELECT EXISTS(SELECT FROM pg_catalog.pg_locks l
             JOIN pg_catalog.pg_stat_activity a ON a.pid=l.pid AND a.datid=l.database
             WHERE l.pid=$1 AND (EXTRACT(EPOCH FROM a.backend_start)*1000000)::bigint=$2
             AND a.datname=pg_catalog.current_database() AND l.locktype='advisory'
             AND l.classid=CAST($3 AS oid) AND l.objid=CAST($4 AS oid) AND l.objsubid=2
             AND l.mode='ExclusiveLock' AND l.granted AND ($4=1 OR EXISTS(SELECT 1 FROM pg_catalog.pg_locks f WHERE f.pid=l.pid AND f.locktype='advisory' AND f.classid=l.classid AND f.objid=1 AND f.objsubid=2 AND f.granted AND f.mode='ShareLock')))";

/// A catalog reader can reconnect, but it can never acquire the worker lock
/// or stand in for the original writer. The start timestamp prevents PID reuse.
#[derive(Clone)]
pub(crate) struct WorkerObserver {
    pub(crate) role: WorkerRole,
    owner: crate::MetadataPool,
    catalog: PgPool,
    pid: i32,
    started_us: i64,
}

impl WorkerObserver {
    pub(crate) async fn open(
        owner: crate::MetadataPool,
        url: &str,
        role: WorkerRole,
    ) -> Result<Self, ApiError> {
        let (pid, started_us) = sqlx::query_as(
            "SELECT pid, (EXTRACT(EPOCH FROM backend_start) * 1000000)::bigint
             FROM pg_catalog.pg_stat_activity WHERE pid=pg_catalog.pg_backend_pid()",
        )
        .fetch_one(&owner)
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
            role,
            owner,
            catalog,
            pid,
            started_us,
        })
    }

    pub(crate) fn owner(&self) -> &crate::MetadataPool {
        &self.owner
    }

    pub(crate) async fn listen(
        &self,
        channel: &str,
    ) -> Result<sqlx::postgres::PgListener, sqlx::Error> {
        // LISTEN occupies a connection for its entire lifetime. Never borrow
        // the watchdog connection or the session carrying the ownership lock.
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .connect_lazy_with((*self.catalog.connect_options()).clone());
        let mut listener = sqlx::postgres::PgListener::connect_with(&pool).await?;
        listener.listen(channel).await?;
        Ok(listener)
    }

    /// A successor must obtain the exclusive control lock before taking over.
    /// Verify the original session after acquiring the shared lock, so its
    /// last commits drain before takeover and stale processes cannot write.
    pub(crate) async fn lock_resource(
        &self,
        tx: &mut crate::MetadataTx<'_>,
        id: uuid::Uuid,
    ) -> Result<(), ApiError> {
        sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock_shared($1) IS NULL")
            .bind(super::CONTROL_WRITE_LOCK)
            .execute(&mut **tx)
            .await
            .map_err(db)?;
        // A hash collision only serializes unrelated streams. The data
        // queries always address a complete UUID.
        sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock($1,pg_catalog.hashtext($2)) IS NULL")
            .bind(STREAM_LOCK_CLASS)
            .bind(id.to_string())
            .execute(&mut **tx)
            .await
            .map_err(db)?;
        self.verify_owner_on(tx).await
    }

    // Pooled readers and event writers never hold the installation lock.
    // Check the original session without occupying the watchdog connection.
    pub(crate) async fn verify_owner_on(
        &self,
        connection: &mut AnyConnection,
    ) -> Result<(), ApiError> {
        let owns = sqlx::query_scalar(OWNS_SESSION)
            .bind(self.pid)
            .bind(self.started_us)
            .bind(WORKER_LOCK_CLASS)
            .bind(self.role.lock_id())
            .fetch_one(connection)
            .await
            .map_err(db)?;
        require_ownership(owns)
    }

    pub(crate) async fn check(&self) -> Result<(), ApiError> {
        // This query must never queue behind a business transaction on the
        // writer. Only an explicit negative observation proves loss.
        let query = sqlx::query_scalar(OWNS_SESSION)
            .bind(self.pid)
            .bind(self.started_us)
            .bind(WORKER_LOCK_CLASS)
            .bind(self.role.lock_id())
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
        self.owner.close().await;
    }
}

pub(crate) async fn acquire_worker_session(
    connection: &mut AnyConnection,
    role: WorkerRole,
) -> Result<bool, sqlx::Error> {
    if role != WorkerRole::Exclusive {
        let shared: bool =
            sqlx::query_scalar("SELECT pg_catalog.pg_try_advisory_lock_shared($1,$2)")
                .bind(WORKER_LOCK_CLASS)
                .bind(WORKER_LOCK_ID)
                .fetch_one(&mut *connection)
                .await?;
        if !shared {
            return Ok(false);
        }
    }
    sqlx::query_scalar("SELECT pg_catalog.pg_try_advisory_lock($1,$2)")
        .bind(WORKER_LOCK_CLASS)
        .bind(role.lock_id())
        .fetch_one(connection)
        .await
}

pub(crate) async fn verify_worker_session(
    connection: &mut AnyConnection,
    role: WorkerRole,
) -> Result<(), ApiError> {
    let owns: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_locks
         WHERE pid=pg_catalog.pg_backend_pid() AND locktype='advisory'
         AND classid=CAST($1 AS oid) AND objid=CAST($2 AS oid) AND objsubid=2
         AND mode='ExclusiveLock' AND granted AND ($2=1 OR EXISTS(SELECT 1 FROM pg_catalog.pg_locks f WHERE f.pid=pg_catalog.pg_backend_pid() AND f.locktype='advisory' AND f.classid=CAST($1 AS oid) AND f.objid=1 AND f.objsubid=2 AND f.granted AND f.mode='ShareLock')))",
    )
    .bind(WORKER_LOCK_CLASS)
    .bind(role.lock_id())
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
