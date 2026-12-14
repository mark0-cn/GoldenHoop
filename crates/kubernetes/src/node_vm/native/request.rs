//! The committed permission to submit one held Kubernetes reservation.
use sqlx::{Postgres, Row, Transaction, postgres::PgRow, types::Json};

use super::*;
use crate::node_vm::native::journal::db;

const READ: &str =
    "SELECT sandbox_id, submission_id, scope_sha256, request, phase, stop_requested, pod_uid
                   FROM goldenhoop_kube_firecracker_requests_v1
                   WHERE installation_id=$1 AND sandbox_id=$2";
const LOCK: &str =
    "SELECT sandbox_id, submission_id, scope_sha256, request, phase, stop_requested, pod_uid
                   FROM goldenhoop_kube_firecracker_requests_v1
                   WHERE installation_id=$1 AND sandbox_id=$2 FOR UPDATE";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeVmLaunchRequest {
    pub sandbox: Uuid,
    pub generation: u64,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub image: String,
    pub resources: ResourceLimits,
}

impl NodeVmLaunchRequest {
    pub(super) fn intent(&self, submission: Uuid) -> Result<NodeVmIntent, NodeVmWorkerError> {
        let lifetime = (self.expires_at - self.created_at)
            .to_std()
            .map_err(|_| NodeVmWorkerError::Intent)?;
        let guest_mib = self.resources.memory_bytes / MIB;
        if !nonnil(self.sandbox)
            || !nonnil(submission)
            || !(1..=9_007_199_254_740_991).contains(&self.generation)
            || lifetime.subsec_nanos() != 0
            || !(1..=86400).contains(&lifetime.as_secs())
            || self.created_at > Utc::now()
            || !self.image.strip_prefix("sha256:").is_some_and(sha256_hex)
            || !self.resources.memory_bytes.is_multiple_of(MIB)
            || !(128..=16_384).contains(&guest_mib)
            || !(16..=65535).contains(&self.resources.pids)
            || !(1..=8000).contains(&self.resources.cpu_millis)
        {
            return Err(NodeVmWorkerError::Intent);
        }
        Ok(NodeVmIntent {
            sandbox: self.sandbox,
            submission,
            generation: self.generation,
            expires_at: self.expires_at,
            host_cpu_millis: self.resources.cpu_millis,
            host_memory_mib: u32::try_from(guest_mib).map_err(|_| NodeVmWorkerError::Intent)?
                + VM_HOST_MEMORY_OVERHEAD_MIB
                + HOLDER_MEMORY_MIB,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeVmReservationPhase {
    Prepared,
    Submitting,
    Recorded,
    Withdrawn,
    Released,
}

impl NodeVmReservationPhase {
    fn parse(value: &str) -> Result<Self, NodeVmWorkerError> {
        match value {
            "prepared" => Ok(Self::Prepared),
            "submitting" => Ok(Self::Submitting),
            "recorded" => Ok(Self::Recorded),
            "withdrawn" => Ok(Self::Withdrawn),
            "released" => Ok(Self::Released),
            _ => Err(NodeVmWorkerError::Conflict),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::Submitting => "submitting",
            Self::Recorded => "recorded",
            Self::Withdrawn => "withdrawn",
            Self::Released => "released",
        }
    }
}

#[derive(Clone, Debug)]
pub struct NodeVmReservation {
    pub request: NodeVmLaunchRequest,
    pub intent: NodeVmIntent,
    pub phase: NodeVmReservationPhase,
    pub stop_requested: bool,
    pub pod_uid: Option<Uuid>,
}

pub(super) enum ReservationUpdate {
    Record(Uuid),
    Stop,
    Release,
}

impl NodeVmJournal {
    async fn lock_creation_gate(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        sandbox: Uuid,
    ) -> Result<bool, NodeVmWorkerError> {
        sqlx::query(
            "INSERT INTO goldenhoop_kube_firecracker_request_gates_v1
                (installation_id, sandbox_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(self.installation)
        .bind(sandbox)
        .execute(&mut **tx)
        .await?;
        Ok(sqlx::query_scalar(
            "SELECT closed FROM goldenhoop_kube_firecracker_request_gates_v1
                WHERE installation_id=$1 AND sandbox_id=$2 FOR UPDATE",
        )
        .bind(self.installation)
        .bind(sandbox)
        .fetch_one(&mut **tx)
        .await?)
    }

    #[cfg(any(test, feature = "runtime"))]
    pub(super) async fn fence_reservation_creation(
        &self,
        scope_digest: &str,
        sandbox: Uuid,
    ) -> Result<Option<NodeVmReservation>, NodeVmWorkerError> {
        if !nonnil(sandbox) {
            return Err(NodeVmWorkerError::Intent);
        }
        db(async {
            let mut tx = self.synchronous().await?;
            self.lock_creation_gate(&mut tx, sandbox).await?;
            let original = match self.lock_request(&mut tx, sandbox, scope_digest).await {
                Ok(row) => Some(row),
                Err(NodeVmWorkerError::Missing) => {
                    // An inconsistent journal is not evidence that nothing was started.
                    let has_boot = sqlx::query_scalar::<_, bool>(
                        "SELECT EXISTS (SELECT FROM goldenhoop_kube_firecracker_boots_v1
                            WHERE installation_id=$1 AND sandbox_id=$2)",
                    )
                    .bind(self.installation)
                    .bind(sandbox)
                    .fetch_one(&mut *tx)
                    .await?;
                    if has_boot {
                        return Err(NodeVmWorkerError::Conflict);
                    }
                    sqlx::query(
                        "UPDATE goldenhoop_kube_firecracker_request_gates_v1 SET closed=true
                            WHERE installation_id=$1 AND sandbox_id=$2",
                    )
                    .bind(self.installation)
                    .bind(sandbox)
                    .execute(&mut *tx)
                    .await?;
                    None
                }
                Err(error) => return Err(error),
            };
            tx.commit().await?;
            Ok(original)
        })
        .await
    }

    pub(super) async fn prepare_reservation(
        &self,
        scope_digest: &str,
        request: &NodeVmLaunchRequest,
    ) -> Result<NodeVmReservation, NodeVmWorkerError> {
        let proposed = request.intent(Uuid::new_v4())?;
        db(async {
            let mut tx = self.synchronous().await?;
            if self.lock_creation_gate(&mut tx, request.sandbox).await? {
                return Err(NodeVmWorkerError::Phase);
            }
            sqlx::query(
                "INSERT INTO goldenhoop_kube_firecracker_requests_v1
                    (installation_id,sandbox_id,submission_id,scope_sha256,request)
                 SELECT $1,$2,$3,$4,$5
                 WHERE NOT EXISTS (SELECT FROM goldenhoop_kube_firecracker_boots_v1
                     WHERE installation_id=$1 AND sandbox_id=$2)
                 ON CONFLICT DO NOTHING",
            )
            .bind(self.installation)
            .bind(request.sandbox)
            .bind(proposed.submission)
            .bind(scope_digest)
            .bind(Json(request))
            .execute(&mut *tx)
            .await?;
            let row = self
                .lock_request(&mut tx, request.sandbox, scope_digest)
                .await?;
            if &row.request != request {
                return Err(NodeVmWorkerError::Conflict);
            }
            tx.commit().await?;
            Ok(row)
        })
        .await
    }

    #[cfg(feature = "runtime")]
    pub(super) async fn active_reservations(
        &self,
        scope_digest: &str,
        generation: u64,
        expired_only: bool,
    ) -> Result<Vec<NodeVmReservation>, NodeVmWorkerError> {
        let generation = i64::try_from(generation).map_err(|_| NodeVmWorkerError::Intent)?;
        db(async {
            let rows = sqlx::query(
                "SELECT sandbox_id, submission_id, scope_sha256, request, phase, stop_requested, pod_uid
                    FROM goldenhoop_kube_firecracker_requests_v1
                    WHERE installation_id=$1 AND phase IN ('prepared', 'submitting', 'recorded')
                        AND (request->>'generation')::bigint=$2
                        AND (NOT $3 OR (request->>'expiresAt')::timestamptz <= statement_timestamp())
                    ORDER BY sandbox_id LIMIT 4097",
            )
            .bind(self.installation)
            .bind(generation)
            .bind(expired_only)
            .fetch_all(&self.pool)
            .await?;
            if rows.len() > 4096 {
                return Err(NodeVmWorkerError::Unconfirmed);
            }
            rows.iter()
                .map(|row| prepared_row(row, row.try_get("sandbox_id")?, scope_digest))
                .collect()
        })
        .await
    }

    pub(super) async fn read_reservation(
        &self,
        scope_digest: &str,
        sandbox: Uuid,
    ) -> Result<NodeVmReservation, NodeVmWorkerError> {
        db(async {
            let row = sqlx::query(READ)
                .bind(self.installation)
                .bind(sandbox)
                .fetch_optional(&self.pool)
                .await?
                .ok_or(NodeVmWorkerError::Missing)?;
            prepared_row(&row, sandbox, scope_digest)
        })
        .await
    }

    pub(super) async fn claim_reservation(
        &self,
        scope_digest: &str,
        sandbox: Uuid,
    ) -> Result<bool, NodeVmWorkerError> {
        db(async {
            let mut tx = self.synchronous().await?;
            let mut row = self.lock_request(&mut tx, sandbox, scope_digest).await?;
            if row.phase != NodeVmReservationPhase::Prepared || row.intent.expires_at <= Utc::now()
            {
                return Ok(false);
            }
            row.phase = NodeVmReservationPhase::Submitting;
            self.write_request(&mut tx, &row).await?;
            tx.commit().await?;
            Ok(true)
        })
        .await
    }

    pub(super) async fn update_reservation(
        &self,
        scope_digest: &str,
        sandbox: Uuid,
        update: ReservationUpdate,
    ) -> Result<NodeVmReservation, NodeVmWorkerError> {
        db(async {
            let mut tx = self.synchronous().await?;
            let mut row = self.lock_request(&mut tx, sandbox, scope_digest).await?;
            match update {
                ReservationUpdate::Record(uid) => match row.phase {
                    NodeVmReservationPhase::Submitting if nonnil(uid) => {
                        row.phase = NodeVmReservationPhase::Recorded;
                        row.pod_uid = Some(uid);
                    }
                    NodeVmReservationPhase::Recorded | NodeVmReservationPhase::Released
                        if row.pod_uid == Some(uid) => {}
                    _ => return Err(NodeVmWorkerError::Conflict),
                },
                ReservationUpdate::Stop => {
                    row.stop_requested = true;
                    if row.phase == NodeVmReservationPhase::Prepared {
                        row.phase = NodeVmReservationPhase::Withdrawn;
                    }
                    // This lock order is also used by insertion of a boot.
                    // A first stop either fences binding or stops its result.
                    sqlx::query("UPDATE goldenhoop_kube_firecracker_boots_v1 SET phase='collecting'
                                 WHERE installation_id=$1 AND sandbox_id=$2 AND phase IN ('placed','starting','ready')")
                        .bind(self.installation).bind(sandbox).execute(&mut *tx).await?;
                }
                ReservationUpdate::Release if row.stop_requested
                    && matches!(row.phase, NodeVmReservationPhase::Recorded | NodeVmReservationPhase::Released) =>
                {
                    row.phase = NodeVmReservationPhase::Released;
                }
                ReservationUpdate::Release => return Err(NodeVmWorkerError::Phase),
            }
            self.write_request(&mut tx, &row).await?;
            tx.commit().await?;
            Ok(row)
        }).await
    }

    pub(super) async fn bind_reservation(
        &self,
        scope_digest: &str,
        sandbox: Uuid,
        placement: NodeVmPlacement,
    ) -> Result<NodeVmRecord, NodeVmWorkerError> {
        db(async {
            let mut tx = self.synchronous().await?;
            let row = self.lock_request(&mut tx, sandbox, scope_digest).await?;
            if row.stop_requested
                || row.intent.expires_at <= Utc::now()
                || row.phase != NodeVmReservationPhase::Recorded
            {
                return Err(NodeVmWorkerError::Phase);
            }
            if row.pod_uid != Some(placement.pod_uid) || placement.sandbox != sandbox {
                return Err(NodeVmWorkerError::Conflict);
            }
            let boot = NodeVmBoot {
                intent: row.intent,
                placement,
                image: row.request.image,
                created_at: row.request.created_at,
                resources: row.request.resources,
            };
            let pinned = self.insert_boot(&mut tx, &boot).await?;
            tx.commit().await?;
            Ok(pinned)
        })
        .await
    }

    async fn lock_request(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        sandbox: Uuid,
        scope_digest: &str,
    ) -> Result<NodeVmReservation, NodeVmWorkerError> {
        let row = sqlx::query(LOCK)
            .bind(self.installation)
            .bind(sandbox)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(NodeVmWorkerError::Missing)?;
        prepared_row(&row, sandbox, scope_digest)
    }

    async fn write_request(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &NodeVmReservation,
    ) -> Result<(), NodeVmWorkerError> {
        sqlx::query(
            "UPDATE goldenhoop_kube_firecracker_requests_v1
                     SET phase=$3, stop_requested=$4, pod_uid=$5
                     WHERE installation_id=$1 AND sandbox_id=$2",
        )
        .bind(self.installation)
        .bind(row.request.sandbox)
        .bind(row.phase.as_str())
        .bind(row.stop_requested)
        .bind(row.pod_uid)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

fn prepared_row(
    row: &PgRow,
    sandbox: Uuid,
    scope_digest: &str,
) -> Result<NodeVmReservation, NodeVmWorkerError> {
    let Json(request): Json<NodeVmLaunchRequest> = row.try_get("request")?;
    if request.sandbox != sandbox
        || row.try_get::<Uuid, _>("sandbox_id")? != sandbox
        || row.try_get::<&str, _>("scope_sha256")? != scope_digest
    {
        return Err(NodeVmWorkerError::Conflict);
    }
    let intent = request.intent(row.try_get("submission_id")?)?;
    Ok(NodeVmReservation {
        request,
        intent,
        phase: NodeVmReservationPhase::parse(row.try_get("phase")?)?,
        stop_requested: row.try_get("stop_requested")?,
        pod_uid: row.try_get("pod_uid")?,
    })
}
