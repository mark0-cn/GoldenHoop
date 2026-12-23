//! PostgreSQL catalog, control schema migrations and worker session locking.

mod boot;
mod worker;
pub use boot::{RootBoot, RootCollection, RootWork};
pub(super) use worker::{WorkerObserver, acquire_worker_session, verify_worker_session};

use std::{net::IpAddr, str::FromStr};

use goldenhoop_core::{request_fingerprint, validate_idempotency_key};
use sqlx::{
    PgConnection, PgPool, Postgres, Transaction,
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
};

use super::{
    ApiError, CreateSandbox, DateTime, Duration, ErrorCode, RuntimeProfile, SandboxCreated, Utc,
    Uuid, db, decode, encode, internal, not_found,
};
use crate::lifecycle::{pending_sandbox, root_envelope};

const SCHEMA: &str = include_str!("postgres/schema.sql");
const SCHEMA_LIFECYCLE: &str = include_str!("postgres/schema-v2.sql");
const SCHEMA_RELATIONAL: &str = include_str!("postgres/schema-v3.sql");
const SCHEMA_OUTPUT_ACKS: &str = include_str!("postgres/schema-v4.sql");
const SCHEMA_DESKTOP: &str = include_str!("postgres/schema-v5.sql");
const SCHEMA_FORKS: &str = include_str!("postgres/schema-v6.sql");
const SCHEMA_VERSION: i16 = 9;
pub(super) const CONTROL_WRITE_LOCK: i64 = 0x4748_4354_524c_0001;
pub(super) const SHARED_MODE: &str = "shared-v1";
const ROOT_CREATE: &str = "sandboxes:create";

/// A PostgreSQL database's installation and root sandbox creation records.
/// Opening this store does not register a runtime or select it for the API.
#[derive(Clone)]
pub struct PostgresControl {
    pool: PgPool,
    installation_id: Uuid,
}

impl PostgresControl {
    /// Open a database dedicated to one control installation, using a trusted
    /// operator connection string. Remote connections require verified TLS.
    pub async fn open(url: &str) -> Result<Self, ApiError> {
        Self::open_catalog(url, false).await
    }

    async fn open_catalog(url: &str, allow_shared: bool) -> Result<Self, ApiError> {
        let options = options(url)?;
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(10))
            .after_connect(|connection, _| {
                Box::pin(async {
                    sqlx::query("SET search_path TO pg_catalog, pg_temp")
                        .execute(&mut *connection)
                        .await?;
                    sqlx::query("SET lock_timeout TO '10s'")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect_with(options)
            .await
            .map_err(db)?;
        let mut tx = begin_locked(&pool).await?;
        let (version, installation_id) = match private_schema(&mut tx).await? {
            None => {
                sqlx::raw_sql(SCHEMA).execute(&mut *tx).await.map_err(db)?;
                if private_schema(&mut tx).await? != Some(true) {
                    return Err(untrusted_schema());
                }
                let id = Uuid::new_v4();
                sqlx::query(
                    "INSERT INTO goldenhoop_control.metadata(singleton,schema_version,installation_id)
                     VALUES(true,1,$1)",
                )
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
                (1, id)
            }
            Some(true) => {
                sqlx::query_as(
                    "SELECT schema_version,installation_id FROM goldenhoop_control.metadata WHERE singleton",
                )
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?
            }
            Some(false) => return Err(untrusted_schema()),
        };
        if installation_id.is_nil() || !(1..=SCHEMA_VERSION).contains(&version) {
            return Err(internal());
        }
        for (target, migration) in [
            (2, SCHEMA_LIFECYCLE),
            (3, SCHEMA_RELATIONAL),
            (4, SCHEMA_OUTPUT_ACKS),
            (5, SCHEMA_DESKTOP),
            (6, SCHEMA_FORKS),
            (7, include_str!("postgres/schema-v7.sql")),
            (8, include_str!("postgres/schema-v8.sql")),
            (9, include_str!("postgres/schema-v9.sql")),
        ] {
            if version >= target {
                continue;
            }
            sqlx::raw_sql(migration)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            sqlx::query("UPDATE goldenhoop_control.metadata SET schema_version=$1 WHERE singleton")
                .bind(target)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        sqlx::raw_sql(concat!(
            "SET LOCAL search_path TO goldenhoop_control, pg_catalog, pg_temp;\n",
            include_str!("scheduler-indexes.sql"),
            "\n",
            include_str!("postgres/workflow.sql")
        ))
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS desktop_policy_running ON goldenhoop_control.sandboxes(id)
                     WHERE state='running' AND desired='running' AND cleanup='pending'",
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        let shared_id: String = sqlx::query_scalar(
            "SELECT value FROM goldenhoop_control.meta WHERE key='installation_id'",
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
        if pg_uuid(&shared_id)? != installation_id {
            return Err(internal());
        }
        let mode = store_mode(&mut tx).await?;
        if mode
            .as_deref()
            .is_some_and(|mode| mode != SHARED_MODE || !allow_shared)
        {
            return Err(shared_lane_conflict());
        }
        tx.commit().await.map_err(db)?;
        Ok(Self {
            pool,
            installation_id,
        })
    }

    pub fn installation_id(&self) -> Uuid {
        self.installation_id
    }

    /// Persist an ordinary root create intent as a pending sandbox and
    /// operation, with its charge, scope, key and audit observations.
    pub async fn create_root(
        &self,
        profile: &RuntimeProfile,
        request: &CreateSandbox,
        key: &str,
    ) -> Result<SandboxCreated, ApiError> {
        let fingerprint = request_fingerprint(request)?;
        let id = Uuid::new_v4();
        let mut tx = write(&self.pool).await?;
        if let Some(id) = reserve_key(&mut tx, ROOT_CREATE, key, &fingerprint, id).await? {
            let created = fetch_created(&mut *tx, id).await?;
            tx.commit().await.map_err(db)?;
            return Ok(created);
        }

        let envelope = root_envelope(profile, request)?;
        if !request.volumes.is_empty() {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "PostgreSQL control volume mount planning is unavailable",
            ));
        }
        let used = sqlx::query_as(
            "SELECT count(*),coalesce(sum(cpu_millis),0)::bigint,
                    coalesce(sum(memory_bytes),0)::bigint,coalesce(sum(pids),0)::bigint
             FROM goldenhoop_control.sandboxes WHERE cleanup <> 'complete'",
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
        let policy: Option<String> = sqlx::query_scalar(
            "SELECT value FROM goldenhoop_control.meta WHERE key='installation_quota_v1'",
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?;
        crate::quota::admit_postgres(policy.as_deref(), used, &envelope)?;
        let now = database_time(&mut tx).await?;
        let created = pending_sandbox(
            id,
            request,
            now,
            now + chrono::Duration::seconds(
                i64::try_from(request.ttl_seconds).map_err(|_| internal())?,
            ),
        );
        sqlx::query(
            "INSERT INTO goldenhoop_control.sandboxes
              (id,desired,state,cleanup,payload,request,cpu_millis,memory_bytes,pids,create_operation)
             VALUES($1,'running','pending','pending',$2,$3,$4,$5,$6,$7)",
        )
        .bind(id.to_string())
        .bind(encode(&created.sandbox)?)
        .bind(encode(request)?)
        .bind(i64::from(envelope.cpu_millis))
        .bind(i64::try_from(envelope.memory_bytes).map_err(|_| internal())?)
        .bind(i64::from(envelope.pids))
        .bind(created.operation.id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        sqlx::query(
            "INSERT INTO goldenhoop_control.operations(id,resource_id,kind,state,payload)
             VALUES($1,$2,'create','pending',$3)",
        )
        .bind(created.operation.id.to_string())
        .bind(id.to_string())
        .bind(encode(&created.operation)?)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        let children = request.child_budget.as_ref();
        sqlx::query(
            "INSERT INTO goldenhoop_control.sandbox_scopes
              (sandbox_id,root_id,depth,envelope_cpu,envelope_memory,envelope_pids,
               child_cpu,child_memory,child_pids,feature_limit)
             VALUES($1,$1,0,$2,$3,$4,$5,$6,$7,$8)",
        )
        .bind(id.to_string())
        .bind(i64::from(envelope.cpu_millis))
        .bind(i64::try_from(envelope.memory_bytes).map_err(|_| internal())?)
        .bind(i64::from(envelope.pids))
        .bind(children.map_or(0, |r| i64::from(r.cpu_millis)))
        .bind(i64::try_from(children.map_or(0, |r| r.memory_bytes)).map_err(|_| internal())?)
        .bind(children.map_or(0, |r| i64::from(r.pids)))
        .bind(request.feature_limit.as_ref().map(encode).transpose()?)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        tx.commit().await.map_err(db)?;
        Ok(created)
    }

    pub async fn created(&self, sandbox_id: Uuid) -> Result<SandboxCreated, ApiError> {
        fetch_created(&self.pool, sandbox_id).await
    }
}

pub(super) async fn prepare_shared(url: &str) -> Result<Uuid, ApiError> {
    let adapter = PostgresControl::open_catalog(url, true).await?;
    let id = adapter.installation_id;
    adapter.pool.close().await;
    Ok(id)
}

fn shared_lane_conflict() -> ApiError {
    ApiError::new(
        ErrorCode::Conflict,
        "PostgreSQL control store already has a different writer protocol",
    )
}

async fn store_mode(connection: &mut PgConnection) -> Result<Option<String>, ApiError> {
    sqlx::query_scalar("SELECT value FROM goldenhoop_control.meta WHERE key='store_protocol'")
        .fetch_optional(connection)
        .await
        .map_err(db)
}

async fn reserve_key(
    connection: &mut PgConnection,
    scope: &str,
    key: &str,
    fingerprint: &str,
    id: Uuid,
) -> Result<Option<Uuid>, ApiError> {
    validate_idempotency_key(key)?;
    let inserted = sqlx::query(
        "INSERT INTO goldenhoop_control.idempotency(scope,client_key,fingerprint,resource_id)
         VALUES($1,$2,$3,$4) ON CONFLICT(scope,client_key) DO NOTHING",
    )
    .bind(scope)
    .bind(key)
    .bind(fingerprint)
    .bind(id.to_string())
    .execute(&mut *connection)
    .await
    .map_err(db)?
    .rows_affected();
    if inserted != 0 {
        return Ok(None);
    }
    let (saved, id): (String, String) = sqlx::query_as(
        "SELECT fingerprint,resource_id FROM goldenhoop_control.idempotency
         WHERE scope=$1 AND client_key=$2",
    )
    .bind(scope)
    .bind(key)
    .fetch_one(connection)
    .await
    .map_err(db)?;
    if saved != fingerprint {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "idempotency key has different request content",
        ));
    }
    Ok(Some(pg_uuid(&id)?))
}

fn pg_uuid(value: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(value).map_err(|_| internal())
}

async fn database_time(connection: &mut PgConnection) -> Result<DateTime<Utc>, ApiError> {
    sqlx::query_scalar("SELECT pg_catalog.clock_timestamp()")
        .fetch_one(connection)
        .await
        .map_err(db)
}

fn untrusted_schema() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "PostgreSQL control schema is not private to its owner",
    )
}

async fn private_schema(connection: &mut PgConnection) -> Result<Option<bool>, ApiError> {
    sqlx::query_scalar(
        "SELECT n.nspowner = r.oid AND NOT EXISTS (
             SELECT 1 FROM pg_catalog.aclexplode(n.nspacl) a WHERE a.grantee <> n.nspowner
         ) FROM pg_catalog.pg_namespace n
         CROSS JOIN pg_catalog.pg_roles r
         WHERE n.nspname = 'goldenhoop_control' AND r.rolname = current_user",
    )
    .fetch_optional(connection)
    .await
    .map_err(db)
}

fn options(url: &str) -> Result<PgConnectOptions, ApiError> {
    let invalid = || ApiError::new(ErrorCode::InvalidRequest, "invalid PostgreSQL control URL");
    if !url.starts_with("postgres://") && !url.starts_with("postgresql://") {
        return Err(invalid());
    }
    let options = PgConnectOptions::from_str(url).map_err(|_| invalid())?;
    let local = options.get_socket().is_some()
        || options
            .get_host()
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if !local && !matches!(options.get_ssl_mode(), PgSslMode::VerifyFull) {
        return Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "remote PostgreSQL control storage requires sslmode=verify-full",
        ));
    }
    Ok(options)
}

async fn write(pool: &PgPool) -> Result<Transaction<'_, Postgres>, ApiError> {
    let mut tx = begin_locked(pool).await?;
    if store_mode(&mut tx).await?.is_some() {
        return Err(shared_lane_conflict());
    }
    Ok(tx)
}

async fn begin_locked(pool: &PgPool) -> Result<Transaction<'_, Postgres>, ApiError> {
    // Each statement sees commits made by the previous holder of the lock,
    // even when the server or connection default isolation differs.
    let mut tx = pool
        .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
        .await
        .map_err(db)?;
    sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock($1)")
        .bind(CONTROL_WRITE_LOCK)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    Ok(tx)
}

async fn fetch_created<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    id: Uuid,
) -> Result<SandboxCreated, ApiError> {
    let (sandbox, operation): (String, String) = sqlx::query_as(
        "SELECT s.payload,o.payload FROM goldenhoop_control.sandboxes s
         JOIN goldenhoop_control.operations o ON o.resource_id=s.id AND o.id=s.create_operation
         WHERE s.id=$1",
    )
    .bind(id.to_string())
    .fetch_optional(executor)
    .await
    .map_err(db)?
    .ok_or_else(|| not_found("sandbox"))?;
    Ok(SandboxCreated {
        sandbox: decode(&sandbox)?,
        operation: decode(&operation)?,
    })
}
