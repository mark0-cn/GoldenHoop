//! Persistent controller decisions for one Kubernetes installation. The
//! database grants a single create and remembers collection before API ack.

use std::{future::Future, time::Duration};

use chrono::Utc;
use sqlx::{
    Acquire, PgConnection, PgPool, Postgres, Row, Transaction, postgres::PgArguments, query::Query,
    types::Json,
};
use thiserror::Error;
use tokio::time::timeout;
use uuid::Uuid;

use crate::{
    AllocationIntent, AllocationObservation, AllocationReceipt, ControlError, ControlReservations,
    Isolation, ReservationRequest,
};

#[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "runtime"))]
pub(crate) mod nvidia;

pub const ALLOCATION_JOURNAL_SCHEMA: &str = include_str!("allocation-journal-v1.sql");
const DB_BUDGET: Duration = Duration::from_secs(10);
const READ: &str = "SELECT intent, phase, stop_requested, receipt, collection
    FROM goldenhoop_kube_allocations_v1
    WHERE installation_id=$1 AND namespace_uid=$2 AND sandbox_id=$3 AND generation=$4";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReservationKey {
    pub sandbox_id: Uuid,
    pub generation: u64,
}

impl ReservationKey {
    fn verify(self) -> Result<i64, JournalError> {
        if self.sandbox_id.is_nil() || !(1..=9_007_199_254_740_991).contains(&self.generation) {
            return Err(JournalError::Intent);
        }
        Ok(self.generation as i64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DurablePhase {
    Prepared,
    Dispatching,
    Bound,
    Collecting,
    /// The API collection observation is already committed to PostgreSQL.
    ApiCollected,
    /// The CR holding that API observation has left Kubernetes.
    Acknowledged,
    /// The row was withdrawn before any create was authorized.
    Withdrawn,
}

impl DurablePhase {
    fn parse(value: &str) -> Result<Self, JournalError> {
        match value {
            "prepared" => Ok(Self::Prepared),
            "dispatching" => Ok(Self::Dispatching),
            "bound" => Ok(Self::Bound),
            "collecting" => Ok(Self::Collecting),
            "api_collected" => Ok(Self::ApiCollected),
            "acknowledged" => Ok(Self::Acknowledged),
            "withdrawn" => Ok(Self::Withdrawn),
            _ => Err(JournalError::Corrupt),
        }
    }

    fn terminal(self) -> bool {
        matches!(self, Self::Acknowledged | Self::Withdrawn)
    }
}

#[derive(Clone, Debug)]
pub struct DurableReservation {
    pub key: ReservationKey,
    pub phase: DurablePhase,
    pub stop_requested: bool,
    pub receipt: Option<AllocationReceipt>,
    pub collection: Option<AllocationObservation>,
    intent: AllocationIntent,
}

#[cfg(all(target_os = "linux", feature = "runtime"))]
impl DurableReservation {
    pub(crate) fn supervised(&self, isolation: Isolation) -> bool {
        self.intent.spec.supervised_agent
            && self.intent.spec.confirm_native_exit
            && self.intent.spec.isolation == isolation
            && match isolation {
                Isolation::Gvisor => self.intent.spec.host_task_limit.is_some(),
                Isolation::Kata => self.intent.spec.guest_task_limit.is_some(),
            }
    }

    pub(crate) fn submission(&self) -> Result<Uuid, JournalError> {
        self.intent.spec.submission_id.ok_or(JournalError::Corrupt)
    }

    pub(crate) fn expires_at(&self) -> chrono::DateTime<Utc> {
        self.intent.spec.expires_at
    }

    pub(crate) fn gpu_count(&self) -> Option<u32> {
        self.intent.spec.gpu_count
    }

    pub(crate) fn volume_mounts(&self) -> &[crate::KubernetesVolumeMount] {
        &self.intent.spec.volume_mounts
    }
}

#[derive(Debug, Error)]
pub enum JournalError {
    #[error("invalid reservation key")]
    Intent,
    #[error("the persisted allocation has different immutable parameters")]
    Conflict,
    #[error("a submitted allocation still fences this Kubernetes name")]
    ActiveGeneration,
    #[error("the original CSI volume already has a Pod holder or is unavailable")]
    VolumeUnavailable,
    #[error("no allocation was prepared for this key")]
    Missing,
    #[error("the original allocation key was closed before preparation")]
    Closed,
    #[error("the allocation journal has inconsistent identity or state")]
    Corrupt,
    #[cfg(all(target_os = "linux", feature = "runtime"))]
    #[error("the allocation discovery scan exceeded its supported bound")]
    ObservationLimit,
    #[error("the allocation journal requires a writable PostgreSQL server with fsync enabled")]
    DatabaseConfiguration,
    #[error("the allocation journal operation did not finish within its database deadline")]
    DatabaseDeadline,
    #[error("the allocation journal database operation failed")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Control(#[from] ControlError),
}

pub struct DurableReservations {
    pool: PgPool,
    control: ControlReservations,
}

impl DurableReservations {
    #[cfg(all(target_os = "linux", feature = "runtime"))]
    pub(crate) fn scope(&self) -> &crate::Scope {
        self.control.scope()
    }

    #[cfg(all(target_os = "linux", feature = "runtime"))]
    pub(crate) async fn unopened_was_fenced(
        &self,
        key: ReservationKey,
    ) -> Result<bool, JournalError> {
        database(self.query(
            "SELECT EXISTS (SELECT FROM goldenhoop_kube_allocation_gates_v1
                    WHERE installation_id=$1 AND namespace_uid=$2 AND sandbox_id=$3 AND generation=$4 AND closed)
               AND NOT EXISTS (SELECT FROM goldenhoop_kube_allocations_v1
                    WHERE installation_id=$1 AND namespace_uid=$2 AND sandbox_id=$3 AND generation=$4)",
            key,
        )?.fetch_one(&self.pool)).await?.try_get(0).map_err(JournalError::from)
    }

    #[cfg(all(target_os = "linux", feature = "runtime"))]
    pub(crate) async fn native_volume_released(
        &self,
        key: ReservationKey,
        mount: &crate::KubernetesVolumeMount,
    ) -> Result<bool, JournalError> {
        let namespace = self
            .scope()
            .namespace_uid
            .parse::<Uuid>()
            .map_err(|_| JournalError::Corrupt)?;
        database(
            sqlx::query_scalar(
                "SELECT released FROM goldenhoop_kube_volume_leases_v1
             WHERE installation_id=$1 AND namespace_uid=$2 AND sandbox_id=$3 AND generation=$4
               AND volume_id=$5 AND attachment_id=$6",
            )
            .bind(self.scope().installation_id)
            .bind(namespace)
            .bind(key.sandbox_id)
            .bind(key.verify()?)
            .bind(mount.volume.volume_id)
            .bind(mount.attachment_id)
            .fetch_optional(&self.pool),
        )
        .await
        .map(|present| present == Some(true))
    }

    #[cfg(all(target_os = "linux", feature = "runtime"))]
    pub(crate) async fn pending_supervised(
        &self,
        generation: u64,
        expired_only: bool,
        isolation: Isolation,
    ) -> Result<Vec<ReservationKey>, JournalError> {
        let generation = i64::try_from(generation).map_err(|_| JournalError::Intent)?;
        let scope = self.scope();
        let owner = scope.installation_id;
        let namespace = &scope.namespace_uid;
        let rows: Vec<Uuid> = database(
            sqlx::query_scalar(
                "SELECT sandbox_id FROM goldenhoop_kube_allocations_v1
                 WHERE installation_id=$1 AND namespace_uid=$2 AND generation=$3
                   AND phase NOT IN ('acknowledged','withdrawn')
                   AND intent #>> '{spec,supervisedAgent}' = 'true'
                   AND intent #>> '{spec,isolation}' = $6
                   AND (($6 = 'gvisor' AND intent #>> '{spec,hostTaskLimit}' IS NOT NULL)
                        OR ($6 = 'kata' AND intent #>> '{spec,guestTaskLimit}' IS NOT NULL))
                   AND (NOT $4 OR (intent #>> '{spec,expiresAt}')::timestamptz <= $5::text::timestamptz)
                 ORDER BY sandbox_id LIMIT 4097",
            )
            .bind(owner)
            .bind(namespace)
            .bind(generation)
            .bind(expired_only)
            .bind(Utc::now().to_rfc3339())
            .bind(isolation.as_str())
            .fetch_all(&self.pool),
        ).await?;
        if rows.len() > 4096 {
            return Err(JournalError::ObservationLimit);
        }
        Ok(rows
            .into_iter()
            .map(|sandbox_id| ReservationKey {
                sandbox_id,
                generation: generation as u64,
            })
            .collect())
    }

    /// The administrator installs the schema and supplies its scoped pool.
    /// Do not create or migrate tables from an allocation request.
    pub async fn new(pool: PgPool, control: ControlReservations) -> Result<Self, JournalError> {
        let safe = database(
            sqlx::query_scalar::<_, bool>(
                "SELECT NOT pg_is_in_recovery() AND current_setting('fsync') = 'on'
                    AND current_setting('transaction_read_only') = 'off'",
            )
            .fetch_one(&pool),
        )
        .await?;
        if !safe {
            return Err(JournalError::DatabaseConfiguration);
        }
        database(
            sqlx::query("SELECT closed FROM goldenhoop_kube_allocation_gates_v1 LIMIT 0")
                .execute(&pool),
        )
        .await?;
        if control.scope().managed_volumes.is_some() {
            database(crate::volume::verify_attachment_schema(&pool)).await?;
        }
        Ok(Self { pool, control })
    }

    /// Persist the absolute expiry and exact prepared intent. A repeated
    /// submission with the same key must retain the original intent ID.
    pub async fn prepare(
        &self,
        request: ReservationRequest,
    ) -> Result<DurableReservation, JournalError> {
        #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "runtime"))]
        if request.generation == nvidia::NVIDIA_PROBE_GENERATION {
            return Err(JournalError::Intent);
        }
        self.prepare_for(request, Isolation::Gvisor, None).await
    }

    /// Use the same durable dispatch or collection fence for a configured,
    /// supervised Kata allocation.
    pub async fn prepare_kata(
        &self,
        request: ReservationRequest,
    ) -> Result<DurableReservation, JournalError> {
        self.prepare_for(request, Isolation::Kata, None).await
    }

    async fn prepare_for(
        &self,
        request: ReservationRequest,
        isolation: Isolation,
        connection: Option<&mut PgConnection>,
    ) -> Result<DurableReservation, JournalError> {
        let key = ReservationKey {
            sandbox_id: request.sandbox_id,
            generation: request.generation,
        };
        if let Some(row) = self.get(key).await? {
            return matching_request(row, &request, isolation);
        }
        let intent = self.control.prepare_for(request.clone(), isolation)?;
        let insert = self
            .query(
                "INSERT INTO goldenhoop_kube_allocations_v1
                    (installation_id,namespace_uid,sandbox_id,generation,intent)
                    VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
                key,
            )?
            .bind(Json(intent));
        let generation = key.verify()?;
        let closed = database(async {
            let mut transaction = match connection {
                Some(owned) => owned.begin().await?,
                None => self.pool.begin().await?,
            };
            synchronous(&mut transaction).await?;
            let closed = self
                .lock_gate(&mut transaction, key, generation, false)
                .await?;
            if !closed {
                insert.execute(&mut *transaction).await?;
            }
            transaction.commit().await?;
            Ok(closed)
        })
        .await?;
        let row = self.get(key).await?.ok_or(if closed {
            JournalError::Closed
        } else {
            JournalError::ActiveGeneration
        })?;
        matching_request(row, &request, isolation)
    }

    pub async fn get(
        &self,
        key: ReservationKey,
    ) -> Result<Option<DurableReservation>, JournalError> {
        let Some(row) = database(self.query(READ, key)?.fetch_optional(&self.pool)).await? else {
            return Ok(None);
        };
        let Json(intent) = row.try_get::<Json<AllocationIntent>, _>("intent")?;
        let receipt = row
            .try_get::<Option<Json<AllocationReceipt>>, _>("receipt")?
            .map(|Json(receipt)| receipt);
        let collection = row
            .try_get::<Option<Json<AllocationObservation>>, _>("collection")?
            .map(|Json(collection)| collection);
        let phase = DurablePhase::parse(row.try_get("phase")?)?;
        let stop_requested = row.try_get("stop_requested")?;
        if intent.validate(self.control.scope()).is_err()
            || intent.spec.sandbox_id != key.sandbox_id
            || intent.spec.generation != key.generation
            || receipt
                .as_ref()
                .is_some_and(|receipt| !matches_intent(&intent, receipt))
            || collection.as_ref().is_some_and(|collected| {
                receipt.as_ref() != Some(&collected.receipt)
                    || !is_api_collection(collected, &intent)
            })
            || receipt.is_some()
                != matches!(
                    phase,
                    DurablePhase::Bound
                        | DurablePhase::Collecting
                        | DurablePhase::ApiCollected
                        | DurablePhase::Acknowledged
                )
            || collection.is_some()
                != matches!(
                    phase,
                    DurablePhase::ApiCollected | DurablePhase::Acknowledged
                )
            || (phase != DurablePhase::Dispatching
                && stop_requested
                    != matches!(
                        phase,
                        DurablePhase::Collecting
                            | DurablePhase::ApiCollected
                            | DurablePhase::Acknowledged
                            | DurablePhase::Withdrawn
                    ))
        {
            return Err(JournalError::Corrupt);
        }
        Ok(Some(DurableReservation {
            key,
            phase,
            stop_requested,
            receipt,
            collection,
            intent,
        }))
    }

    /// Serialize cancellation with the dispatch grant. An unresolved grant
    /// can retain a stop request, but cannot be treated as undispatched.
    pub async fn request_collection(
        &self,
        key: ReservationKey,
    ) -> Result<DurableReservation, JournalError> {
        self.fence_collection(key)
            .await?
            .ok_or(JournalError::Missing)
    }

    /// Durably prevent any future preparation for this generation. None
    /// confirms that closure won before the journal authorized a create.
    pub async fn fence_collection(
        &self,
        key: ReservationKey,
    ) -> Result<Option<DurableReservation>, JournalError> {
        self.fence_collection_for(key, None).await
    }

    pub(crate) async fn fence_collection_for(
        &self,
        key: ReservationKey,
        isolation: Option<Isolation>,
    ) -> Result<Option<DurableReservation>, JournalError> {
        let update = self.query(
            "UPDATE goldenhoop_kube_allocations_v1 SET stop_requested=true,
                 phase=CASE phase WHEN 'prepared' THEN 'withdrawn'
                                  WHEN 'bound' THEN 'collecting' ELSE phase END
             WHERE installation_id=$1 AND namespace_uid=$2 AND sandbox_id=$3
               AND generation=$4 AND NOT stop_requested",
            key,
        )?;
        let generation = key.verify()?;
        let closed = database(async {
            let mut transaction = self.pool.begin().await?;
            synchronous(&mut transaction).await?;
            self.lock_gate(&mut transaction, key, generation, true)
                .await?;
            if let Some(isolation) = isolation {
                let scope = self.control.scope();
                let original: Option<String> = sqlx::query_scalar(
                    "SELECT intent #>> '{spec,isolation}' FROM goldenhoop_kube_allocations_v1
                     WHERE installation_id=$1 AND namespace_uid=$2 AND sandbox_id=$3 AND generation=$4",
                )
                .bind(scope.installation_id)
                .bind(&scope.namespace_uid)
                .bind(key.sandbox_id)
                .bind(generation)
                .fetch_optional(&mut *transaction)
                .await?;
                if original.is_some_and(|existing| existing != isolation.as_str()) {
                    transaction.rollback().await?;
                    return Ok(false);
                }
            }
            update.execute(&mut *transaction).await?;
            transaction.commit().await?;
            Ok(true)
        })
        .await?;
        if !closed {
            return Err(JournalError::Conflict);
        }
        self.get(key).await
    }

    /// Read live Kubernetes status through the persisted original allocation.
    pub async fn observe(
        &self,
        key: ReservationKey,
    ) -> Result<AllocationObservation, JournalError> {
        let row = self.read(key).await?;
        let receipt = row.receipt.as_ref().ok_or(JournalError::Missing)?;
        Ok(Box::pin(self.control.observe(&row.intent, receipt)).await?)
    }

    #[cfg(all(target_os = "linux", feature = "runtime"))]
    pub(crate) async fn workspace_request(
        &self,
        row: &DurableReservation,
        binding: &crate::NativePodBinding,
        observed: u32,
        desired: Option<u32>,
    ) -> Result<(u32, u32), JournalError> {
        let receipt = row.receipt.as_ref().ok_or(JournalError::Missing)?;
        Ok(self
            .control
            .workspace_request(&row.intent, receipt, binding, observed, desired)
            .await?)
    }
    /// Advance one persisted decision. A later driver can call this using
    /// the same sandbox key after restart, even with a new Kubernetes client.
    pub async fn reconcile(&self, key: ReservationKey) -> Result<DurableReservation, JournalError> {
        let mut row = self.read(key).await?;
        if !row.stop_requested && !row.phase.terminal() && Utc::now() >= row.intent.spec.expires_at
        {
            row = self.request_collection(key).await?;
        }
        match row.phase {
            DurablePhase::Prepared => {
                let proposal = match Box::pin(self.control.verify_submission(&row.intent)).await {
                    Ok(preview) => preview,
                    Err(error) => {
                        // Another process may have claimed and submitted
                        // while this process was reading the preflight.
                        let current = self.read(key).await?;
                        if current.phase != DurablePhase::Prepared {
                            return Ok(current);
                        }
                        return Err(error.into());
                    }
                };
                if self.claim_dispatch(key).await? {
                    let created =
                        Box::pin(self.control.dispatch_verified(&row.intent, &proposal)).await?;
                    self.bind(&row, created.receipt).await?;
                }
            }
            DurablePhase::Dispatching => {
                if let Some(original) = Box::pin(self.control.recover(&row.intent)).await? {
                    self.bind(&row, original.receipt).await?;
                }
                // An absent original leaves the committed grant unresolved.
            }
            DurablePhase::Collecting => {
                let receipt = row.receipt.as_ref().ok_or(JournalError::Corrupt)?;
                let observed = Box::pin(self.control.observe(&row.intent, receipt)).await?;
                if is_api_collection(&observed, &row.intent) {
                    self.commit(
                        self.query(
                            "UPDATE goldenhoop_kube_allocations_v1
                         SET phase='api_collected', collection=$5
                         WHERE installation_id=$1 AND namespace_uid=$2 AND sandbox_id=$3
                           AND generation=$4 AND phase='collecting' AND receipt=$6",
                            key,
                        )?
                        .bind(Json(observed))
                        .bind(Json(receipt)),
                    )
                    .await?;
                } else if !observed.deletion_requested {
                    reassess_on_conflict(
                        Box::pin(self.control.request_collection(&row.intent, receipt)).await,
                    )?;
                }
            }
            DurablePhase::ApiCollected => {
                let receipt = row.receipt.as_ref().ok_or(JournalError::Corrupt)?;
                if !self
                    .control
                    .original_api_object_absent(&row.intent, receipt)
                    .await?
                {
                    reassess_on_conflict(
                        Box::pin(
                            self.control
                                .acknowledge_api_collection(&row.intent, receipt),
                        )
                        .await,
                    )?;
                }
                if self
                    .control
                    .original_api_object_absent(&row.intent, receipt)
                    .await?
                {
                    self.commit(
                        self.query(
                            "UPDATE goldenhoop_kube_allocations_v1 SET phase='acknowledged'
                         WHERE installation_id=$1 AND namespace_uid=$2 AND sandbox_id=$3
                           AND generation=$4 AND phase='api_collected' AND receipt=$5",
                            key,
                        )?
                        .bind(Json(receipt)),
                    )
                    .await?;
                }
            }
            DurablePhase::Bound | DurablePhase::Acknowledged | DurablePhase::Withdrawn => {}
        }
        self.read(key).await
    }

    async fn read(&self, key: ReservationKey) -> Result<DurableReservation, JournalError> {
        self.get(key).await?.ok_or(JournalError::Missing)
    }

    async fn claim_dispatch(&self, key: ReservationKey) -> Result<bool, JournalError> {
        Ok(self
            .commit(self.query(
                "UPDATE goldenhoop_kube_allocations_v1 SET phase='dispatching'
             WHERE installation_id=$1 AND namespace_uid=$2 AND sandbox_id=$3
               AND generation=$4 AND phase='prepared' AND NOT stop_requested",
                key,
            )?)
            .await?
            == 1)
    }

    async fn bind(
        &self,
        original: &DurableReservation,
        receipt: AllocationReceipt,
    ) -> Result<(), JournalError> {
        if !matches_intent(&original.intent, &receipt) {
            return Err(JournalError::Corrupt);
        }
        let changed = self
            .commit(
                self.query(
                    "UPDATE goldenhoop_kube_allocations_v1
             SET receipt=$5, phase=CASE WHEN stop_requested THEN 'collecting' ELSE 'bound' END
             WHERE installation_id=$1 AND namespace_uid=$2 AND sandbox_id=$3
               AND generation=$4 AND phase='dispatching'",
                    original.key,
                )?
                .bind(Json(&receipt)),
            )
            .await?;
        if changed == 0 && self.read(original.key).await?.receipt.as_ref() != Some(&receipt) {
            return Err(JournalError::Corrupt);
        }
        Ok(())
    }

    fn query(
        &self,
        statement: &'static str,
        key: ReservationKey,
    ) -> Result<Query<'static, Postgres, PgArguments>, JournalError> {
        let version = key.verify()?;
        let scope = self.control.scope();
        Ok(sqlx::query(statement)
            .bind(scope.installation_id)
            .bind(scope.namespace_uid.clone())
            .bind(key.sandbox_id)
            .bind(version))
    }

    async fn lock_gate(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        key: ReservationKey,
        generation: i64,
        close: bool,
    ) -> Result<bool, sqlx::Error> {
        let scope = self.control.scope();
        sqlx::query_scalar(
            "INSERT INTO goldenhoop_kube_allocation_gates_v1 AS gate
                (installation_id,namespace_uid,sandbox_id,generation,closed)
             VALUES ($1,$2,$3,$4,$5)
             ON CONFLICT (installation_id,namespace_uid,sandbox_id,generation)
             DO UPDATE SET closed = gate.closed OR excluded.closed
             RETURNING closed",
        )
        .bind(scope.installation_id)
        .bind(&scope.namespace_uid)
        .bind(key.sandbox_id)
        .bind(generation)
        .bind(close)
        .fetch_one(&mut **transaction)
        .await
    }

    async fn commit(
        &self,
        statement: Query<'_, Postgres, PgArguments>,
    ) -> Result<u64, JournalError> {
        database(async {
            let mut transaction = self.pool.begin().await?;
            synchronous(&mut transaction).await?;
            let changed = statement.execute(&mut *transaction).await?.rows_affected();
            transaction.commit().await?;
            Ok(changed)
        })
        .await
    }
}

async fn synchronous(transaction: &mut Transaction<'_, Postgres>) -> Result<(), sqlx::Error> {
    sqlx::query("SET LOCAL synchronous_commit = 'on'")
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

fn matching_request(
    row: DurableReservation,
    request: &ReservationRequest,
    isolation: Isolation,
) -> Result<DurableReservation, JournalError> {
    let spec = &row.intent.spec;
    if spec.isolation != isolation
        || spec.image != request.image
        || spec.cpu_millis != request.cpu_millis
        || spec.memory_mib != request.memory_mib
        || spec.gpu_count != request.gpu_count
        || spec.expires_at != request.expires_at
        || spec.confirm_native_exit != request.confirm_native_exit
        || spec.supervised_agent != request.supervised_agent
        || spec.host_task_limit != request.host_task_limit
        || spec.volume_mounts != request.volume_mounts
    {
        return Err(JournalError::Conflict);
    }
    Ok(row)
}

fn matches_intent(intent: &AllocationIntent, receipt: &AllocationReceipt) -> bool {
    receipt.allocation == intent.name()
        && !receipt.allocation_uid.is_empty()
        && receipt.namespace_uid == intent.namespace_uid
        && receipt.installation_id == intent.spec.installation_id
        && Some(receipt.submission_id) == intent.spec.submission_id
}

fn is_api_collection(observation: &AllocationObservation, intent: &AllocationIntent) -> bool {
    observation.deletion_requested
        && observation.pod_object_collected
        && observation
            .status
            .as_ref()
            .is_some_and(|status| status.closed(&intent.spec))
}

async fn database<T>(
    call: impl Future<Output = Result<T, sqlx::Error>>,
) -> Result<T, JournalError> {
    timeout(DB_BUDGET, call)
        .await
        .map_err(|_| JournalError::DatabaseDeadline)?
        .map_err(|error| {
            if error
                .as_database_error()
                .and_then(|db| db.constraint())
                .is_some_and(|name| {
                    matches!(
                        name,
                        "goldenhoop_kube_volume_one_holder"
                            | "goldenhoop_kube_volume_not_ready"
                            | "goldenhoop_kube_volume_leases_v1_pkey"
                    )
                })
            {
                JournalError::VolumeUnavailable
            } else {
                JournalError::Database(error)
            }
        })
}

fn reassess_on_conflict(write: Result<(), ControlError>) -> Result<(), ControlError> {
    // Keep the pending decision. A later step uses the same UID and a fresh
    // resourceVersion rather than treating contention as confirmation.
    match write {
        Err(ControlError::ConcurrentChange) => Ok(()),
        other => other,
    }
}

#[cfg(test)]
pub(crate) mod tests;
