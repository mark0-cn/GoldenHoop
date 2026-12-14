//! Exclusivity for one administrator's GPU acceptance sequence. Allocation
//! dispatch and collection still belong to the original durable journal.

use sha2::{Digest, Sha256};
use sqlx::pool::PoolConnection;

use super::{DurableReservation, DurableReservations, Isolation, JournalError, Postgres, database};
use crate::ReservationRequest;
use uuid::Uuid;

pub(crate) const NVIDIA_PROBE_GENERATION: u64 = 9_007_199_254_740_990;

pub(crate) struct NvidiaProbeSession {
    connection: PoolConnection<Postgres>,
    installation: Uuid,
    namespace: String,
    lock_key: i64,
}

impl NvidiaProbeSession {
    async fn acquire(
        pool: &sqlx::PgPool,
        installation: Uuid,
        namespace: &str,
    ) -> Result<Option<Self>, JournalError> {
        let mut hash = Sha256::new();
        hash.update(b"goldenhoop-kube-nvidia-acceptance-v1");
        hash.update(installation.as_bytes());
        hash.update(namespace.as_bytes());
        let lock_key = i64::from_be_bytes(hash.finalize()[..8].try_into().unwrap());
        let mut connection = database(pool.acquire()).await?;
        // An interrupted acquire can still have reached PostgreSQL. Close
        // the session on every exit so the pool never inherits its lock.
        connection.close_on_drop();
        let locked: bool = database(
            sqlx::query_scalar("SELECT pg_catalog.pg_try_advisory_lock($1)")
                .bind(lock_key)
                .fetch_one(&mut *connection),
        )
        .await?;
        Ok(locked.then(|| Self {
            connection,
            installation,
            namespace: namespace.to_owned(),
            lock_key,
        }))
    }

    pub(crate) async fn confirm(&mut self) -> Result<(), JournalError> {
        let held: bool = database(
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM pg_catalog.pg_locks
                   WHERE pid=pg_catalog.pg_backend_pid()
                     AND locktype='advisory' AND mode='ExclusiveLock' AND granted
                     AND objsubid=1 AND classid::bigint=(($1::bigint >> 32) & 4294967295::bigint)
                     AND objid::bigint=($1::bigint & 4294967295::bigint))",
            )
            .bind(self.lock_key)
            .fetch_one(&mut *self.connection),
        )
        .await?;
        if !held {
            return Err(JournalError::Conflict);
        }
        Ok(())
    }
}

impl DurableReservations {
    /// A committed request can still own capacity until original collection,
    /// even when the API has requested a stop or the lease has expired.
    pub(crate) async fn has_unsettled_gpu_reservations(
        &self,
        generation: u64,
    ) -> Result<bool, JournalError> {
        let generation = i64::try_from(generation).map_err(|_| JournalError::Intent)?;
        let scope = self.scope();
        database(
            sqlx::query_scalar(
                "SELECT EXISTS(
                    SELECT FROM goldenhoop_kube_allocations_v1
                    WHERE installation_id=$1 AND namespace_uid=$2 AND generation=$3
                      AND phase NOT IN ('acknowledged','withdrawn')
                      AND intent #>> '{spec,gpuCount}' IS NOT NULL
                )",
            )
            .bind(scope.installation_id)
            .bind(&scope.namespace_uid)
            .bind(generation)
            .fetch_one(&self.pool),
        )
        .await
    }

    pub(crate) async fn nvidia_probe_session(
        &self,
    ) -> Result<Option<NvidiaProbeSession>, JournalError> {
        let scope = self.scope();
        if scope.gvisor_nvidia.is_none() {
            return Err(JournalError::Intent);
        }
        NvidiaProbeSession::acquire(&self.pool, scope.installation_id, &scope.namespace_uid).await
    }

    pub(crate) async fn prepare_nvidia_probe(
        &self,
        session: &mut NvidiaProbeSession,
        request: ReservationRequest,
    ) -> Result<DurableReservation, JournalError> {
        let scope = self.scope();
        if scope.installation_id != session.installation
            || scope.namespace_uid != session.namespace
            || scope.gvisor_nvidia.is_none()
            || request.generation != NVIDIA_PROBE_GENERATION
            || !request.supervised_agent
        {
            return Err(JournalError::Intent);
        }
        session.confirm().await?;
        // The connection holding the lock must also persist the fresh row.
        // Losing the session cannot fall back to another pooled connection.
        self.prepare_for(request, Isolation::Gvisor, Some(&mut session.connection))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ControlReservations, DurablePhase, GvisorLoopback, GvisorNvidia, ReservationKey, Scope,
    };
    use chrono::{TimeDelta, Utc};

    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL database"]
    async fn dead_session_cannot_commit_new_probe_and_successor_sees_original() {
        let url = std::env::var("GOLDENHOOP_NVIDIA_TEST_DATABASE_URL")
            .expect("point at a disposable PostgreSQL database");
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .unwrap();
        sqlx::raw_sql(crate::ALLOCATION_JOURNAL_SCHEMA)
            .execute(&pool)
            .await
            .unwrap();
        let image = format!("example.invalid/agent@sha256:{}", "f".repeat(64));
        let scope = Scope {
            namespace: "gpu-acceptance".into(),
            namespace_uid: Uuid::new_v4().to_string(),
            installation_id: Uuid::new_v4(),
            runtime_classes: [("runsc".into(), Uuid::new_v4().to_string())].into(),
            gvisor_loopback: Some(GvisorLoopback {
                runtime_class: "runsc".into(),
                guard_image: image.clone(),
            }),
            gvisor_nvidia: Some(GvisorNvidia { max_devices: 2 }),
            kata_detached: None,
            environments: Default::default(),
            agent_image: Some(image.clone()),
            managed_volumes: None,
        };
        let control = ControlReservations::new(
            kube::Config::new("https://localhost".parse().unwrap()),
            scope,
        )
        .unwrap();
        let journal = DurableReservations::new(pool.clone(), control)
            .await
            .unwrap();
        let mut session = journal.nvidia_probe_session().await.unwrap().unwrap();
        assert!(journal.nvidia_probe_session().await.unwrap().is_none());
        let request = || ReservationRequest {
            sandbox_id: Uuid::new_v4(),
            generation: NVIDIA_PROBE_GENERATION,
            expires_at: Utc::now() + TimeDelta::minutes(5),
            image: image.clone(),
            cpu_millis: 1000,
            memory_mib: 1024,
            confirm_native_exit: true,
            supervised_agent: true,
            host_task_limit: Some(128),
            volume_mounts: Vec::new(),
            gpu_count: Some(2),
        };
        let original = journal
            .prepare_nvidia_probe(&mut session, request())
            .await
            .unwrap();
        assert_eq!(original.phase, DurablePhase::Prepared);
        let mut cpu_request = request();
        cpu_request.generation = 1;
        cpu_request.gpu_count = None;
        let cpu = journal.prepare(cpu_request).await.unwrap();
        assert!(!journal.has_unsettled_gpu_reservations(1).await.unwrap());
        let mut gpu_request = request();
        gpu_request.generation = 1;
        let gpu = journal.prepare(gpu_request).await.unwrap();
        assert!(journal.has_unsettled_gpu_reservations(1).await.unwrap());
        let mut other_scope = journal.scope().clone();
        other_scope.namespace_uid = Uuid::new_v4().to_string();
        let other_control = ControlReservations::new(
            kube::Config::new("https://localhost".parse().unwrap()),
            other_scope,
        )
        .unwrap();
        let other = DurableReservations::new(pool.clone(), other_control)
            .await
            .unwrap();
        assert!(!other.has_unsettled_gpu_reservations(1).await.unwrap());
        assert_eq!(
            journal.request_collection(gpu.key).await.unwrap().phase,
            DurablePhase::Withdrawn
        );
        assert!(!journal.has_unsettled_gpu_reservations(1).await.unwrap());
        assert_eq!(
            journal.request_collection(cpu.key).await.unwrap().phase,
            DurablePhase::Withdrawn
        );
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *session.connection)
            .await
            .unwrap();
        let terminated: bool = sqlx::query_scalar("SELECT pg_terminate_backend($1, 5000)")
            .bind(pid)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(terminated);

        let mut successor = journal.nvidia_probe_session().await.unwrap().unwrap();
        successor.confirm().await.unwrap();
        let uncommitted = request();
        let key = ReservationKey {
            sandbox_id: uncommitted.sandbox_id,
            generation: NVIDIA_PROBE_GENERATION,
        };
        assert!(
            journal
                .prepare_nvidia_probe(&mut session, uncommitted)
                .await
                .is_err()
        );
        assert!(journal.get(key).await.unwrap().is_none());
        assert_eq!(
            journal
                .pending_supervised(NVIDIA_PROBE_GENERATION, false, Isolation::Gvisor)
                .await
                .unwrap(),
            [original.key]
        );
        assert!(
            journal
                .pending_supervised(NVIDIA_PROBE_GENERATION, true, Isolation::Gvisor)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            journal
                .request_collection(original.key)
                .await
                .unwrap()
                .phase,
            DurablePhase::Withdrawn
        );
        assert!(
            journal
                .pending_supervised(NVIDIA_PROBE_GENERATION, false, Isolation::Gvisor)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
