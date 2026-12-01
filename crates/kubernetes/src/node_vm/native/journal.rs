//! One immutable placement per sandbox, retained even after native closure.
use std::future::Future;

use sqlx::{PgPool, Postgres, Row, Transaction, postgres::PgRow, types::Json};

use super::*;

pub const NODE_VM_JOURNAL_SCHEMA: &str = include_str!("journal-v1.sql");
const SELECT: &str =
    "SELECT sandbox_id, submission_id, boot, phase, manager_scope, handle, collection
    FROM goldenhoop_kube_firecracker_boots_v1 WHERE installation_id=$1 AND sandbox_id=$2";
const LOCK: &str = "SELECT sandbox_id, submission_id, boot, phase, manager_scope, handle, collection
    FROM goldenhoop_kube_firecracker_boots_v1 WHERE installation_id=$1 AND sandbox_id=$2 FOR UPDATE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeVmPhase {
    Placed,
    Starting,
    Ready,
    Collecting,
    Closed,
}

impl NodeVmPhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Placed => "placed",
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Collecting => "collecting",
            Self::Closed => "closed",
        }
    }

    fn parse(value: &str) -> Result<Self, NodeVmWorkerError> {
        match value {
            "placed" => Ok(Self::Placed),
            "starting" => Ok(Self::Starting),
            "ready" => Ok(Self::Ready),
            "collecting" => Ok(Self::Collecting),
            "closed" => Ok(Self::Closed),
            _ => Err(NodeVmWorkerError::Conflict),
        }
    }
}

#[derive(Clone, Debug)]
pub struct NodeVmRecord {
    pub boot: NodeVmBoot,
    pub phase: NodeVmPhase,
    pub handle: Option<RuntimeHandle>,
    pub collection: Option<FixedBootClosure>,
    pub(super) manager_scope: Option<String>,
}

#[derive(Clone)]
pub struct NodeVmJournal {
    pub(super) pool: PgPool,
    pub(super) installation: Uuid,
}

pub(super) enum Mutation<'a> {
    Start(&'a str),
    Ready(&'a str, &'a RuntimeHandle),
    Stop,
    Collect(&'a str),
    Closed(&'a str, &'a FixedBootClosure),
}

impl NodeVmJournal {
    /// The administrator installs the schema on its durable metadata database.
    pub async fn new(pool: PgPool, installation: Uuid) -> Result<Self, NodeVmWorkerError> {
        if !nonnil(installation) {
            return Err(NodeVmWorkerError::Intent);
        }
        db(async {
            let safe = sqlx::query_scalar::<_, bool>(
                "SELECT NOT pg_is_in_recovery() AND current_setting('fsync')='on'
                    AND current_setting('transaction_read_only')='off'",
            )
            .fetch_one(&pool)
            .await?;
            if !safe {
                return Err(NodeVmWorkerError::DatabaseConfiguration);
            }
            sqlx::query(SELECT)
                .bind(installation)
                .bind(Uuid::nil())
                .execute(&pool)
                .await?;
            sqlx::query("SELECT phase FROM goldenhoop_kube_firecracker_requests_v1 LIMIT 0")
                .execute(&pool)
                .await?;
            sqlx::query("SELECT closed FROM goldenhoop_kube_firecracker_request_gates_v1 LIMIT 0")
                .execute(&pool)
                .await?;
            Ok(Self { pool, installation })
        })
        .await
    }

    pub(super) fn installation(&self) -> Uuid {
        self.installation
    }

    /// Call only with the prepared reservation row locked. No boot may be
    /// recorded after that row has committed a stop request.
    pub(super) async fn insert_boot(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        boot: &NodeVmBoot,
    ) -> Result<NodeVmRecord, NodeVmWorkerError> {
        boot.validate()?;
        if boot.placement.installation != self.installation {
            return Err(NodeVmWorkerError::Ownership);
        }
        let sandbox = boot.intent.sandbox;
        sqlx::query(
            "INSERT INTO goldenhoop_kube_firecracker_boots_v1
                            (installation_id, sandbox_id, submission_id, boot)
                         VALUES ($1,$2,$3,$4) ON CONFLICT DO NOTHING",
        )
        .bind(self.installation)
        .bind(sandbox)
        .bind(boot.intent.submission)
        .bind(Json(boot))
        .execute(&mut **tx)
        .await?;
        let row = self.lock(tx, sandbox).await.map_err(|error| {
            if matches!(error, NodeVmWorkerError::Missing) {
                NodeVmWorkerError::Conflict
            } else {
                error
            }
        })?;
        if row.boot.intent != boot.intent
            || row.boot.image != boot.image
            || row.boot.resources != boot.resources
            || row.boot.created_at != boot.created_at
            || row.boot.placement.pod_uid != boot.placement.pod_uid
            || row.boot.placement.namespace_uid != boot.placement.namespace_uid
        {
            return Err(NodeVmWorkerError::Conflict);
        }
        Ok(row)
    }

    pub async fn read(&self, sandbox: Uuid) -> Result<NodeVmRecord, NodeVmWorkerError> {
        db(async {
            let row = sqlx::query(SELECT)
                .bind(self.installation)
                .bind(sandbox)
                .fetch_optional(&self.pool)
                .await?
                .ok_or(NodeVmWorkerError::Missing)?;
            self.decode(row)
        })
        .await
    }

    pub async fn request_stop(&self, sandbox: Uuid) -> Result<NodeVmRecord, NodeVmWorkerError> {
        self.mutate(sandbox, Mutation::Stop).await
    }

    pub(super) async fn synchronous(&self) -> Result<Transaction<'_, Postgres>, NodeVmWorkerError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET LOCAL synchronous_commit = 'on'")
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }

    async fn lock(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        sandbox: Uuid,
    ) -> Result<NodeVmRecord, NodeVmWorkerError> {
        let row = sqlx::query(LOCK)
            .bind(self.installation)
            .bind(sandbox)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(NodeVmWorkerError::Missing)?;
        self.decode(row)
    }

    fn decode(&self, row: PgRow) -> Result<NodeVmRecord, NodeVmWorkerError> {
        let Json(boot): Json<NodeVmBoot> = row.try_get("boot")?;
        boot.validate()?;
        let handle = row
            .try_get::<Option<Json<RuntimeHandle>>, _>("handle")?
            .map(|v| v.0);
        let manager_scope: Option<String> = row.try_get("manager_scope")?;
        let collection = row
            .try_get::<Option<Json<FixedBootClosure>>, _>("collection")?
            .map(|v| v.0);
        if boot.placement.installation != self.installation
            || boot.intent.sandbox != row.try_get::<Uuid, _>("sandbox_id")?
            || boot.intent.submission != row.try_get::<Uuid, _>("submission_id")?
            || handle.as_ref().is_some_and(|h| !boot.owns_handle(h))
            || manager_scope.as_deref().is_some_and(|pin| !sha256_hex(pin))
            || collection
                .as_ref()
                .is_some_and(|receipt| !valid_collection(&boot, handle.as_ref(), receipt))
        {
            return Err(NodeVmWorkerError::Conflict);
        }
        Ok(NodeVmRecord {
            boot,
            phase: NodeVmPhase::parse(row.try_get("phase")?)?,
            manager_scope,
            handle,
            collection,
        })
    }

    pub(super) async fn mutate(
        &self,
        sandbox: Uuid,
        mutation: Mutation<'_>,
    ) -> Result<NodeVmRecord, NodeVmWorkerError> {
        db(async {
            let mut tx = self.synchronous().await?;
            let mut row = self.lock(&mut tx, sandbox).await?;
            let pin = match mutation {
                Mutation::Start(pin)
                | Mutation::Ready(pin, _)
                | Mutation::Collect(pin)
                | Mutation::Closed(pin, _) => Some(pin),
                Mutation::Stop => None,
            };
            if let Some(pin) = pin {
                if !sha256_hex(pin)
                    || row
                        .manager_scope
                        .as_deref()
                        .is_some_and(|stored| stored != pin)
                {
                    return Err(NodeVmWorkerError::Conflict);
                }
                row.manager_scope = Some(pin.to_owned());
            }
            match mutation {
                Mutation::Start(_) if row.boot.intent.expires_at <= Utc::now() => {
                    return Err(NodeVmWorkerError::Phase);
                }
                Mutation::Start(_) if row.phase == NodeVmPhase::Placed => {
                    row.phase = NodeVmPhase::Starting
                }
                Mutation::Start(_)
                    if matches!(row.phase, NodeVmPhase::Starting | NodeVmPhase::Ready) => {}
                Mutation::Ready(_, handle)
                    if matches!(row.phase, NodeVmPhase::Starting | NodeVmPhase::Ready) =>
                {
                    if !row.boot.owns_handle(handle)
                        || row.handle.as_ref().is_some_and(|stored| stored != handle)
                    {
                        return Err(NodeVmWorkerError::Conflict);
                    }
                    row.handle = Some(handle.clone());
                    row.phase = NodeVmPhase::Ready;
                }
                Mutation::Stop if row.phase != NodeVmPhase::Closed => {
                    row.phase = NodeVmPhase::Collecting
                }
                Mutation::Stop => {}
                Mutation::Collect(_)
                    if matches!(row.phase, NodeVmPhase::Collecting | NodeVmPhase::Closed) => {}
                Mutation::Closed(_, receipt)
                    if matches!(row.phase, NodeVmPhase::Collecting | NodeVmPhase::Closed) =>
                {
                    if !valid_collection(&row.boot, row.handle.as_ref(), receipt)
                        || row
                            .collection
                            .as_ref()
                            .is_some_and(|stored| stored != receipt)
                    {
                        return Err(NodeVmWorkerError::Conflict);
                    }
                    row.collection = Some(receipt.clone());
                    row.phase = NodeVmPhase::Closed;
                }
                _ => return Err(NodeVmWorkerError::Phase),
            }
            sqlx::query(
                "UPDATE goldenhoop_kube_firecracker_boots_v1
                         SET phase=$3, manager_scope=$4, handle=$5, collection=$6
                         WHERE installation_id=$1 AND sandbox_id=$2",
            )
            .bind(self.installation)
            .bind(sandbox)
            .bind(row.phase.as_str())
            .bind(&row.manager_scope)
            .bind(row.handle.as_ref().map(Json))
            .bind(row.collection.as_ref().map(Json))
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok(row)
        })
        .await
    }
}

fn valid_collection(
    boot: &NodeVmBoot,
    handle: Option<&RuntimeHandle>,
    receipt: &FixedBootClosure,
) -> bool {
    match receipt {
        FixedBootClosure::UnstartedFenced => handle.is_none(),
        FixedBootClosure::NativeCollected { closure } => {
            boot.owns_handle(&closure.handle)
                && handle.is_none_or(|original| original == &closure.handle && closure.ever_ready)
        }
    }
}

pub(super) async fn db<T>(
    operation: impl Future<Output = Result<T, NodeVmWorkerError>>,
) -> Result<T, NodeVmWorkerError> {
    tokio::time::timeout(Duration::from_secs(10), operation)
        .await
        .map_err(|_| NodeVmWorkerError::DatabaseDeadline)?
}
