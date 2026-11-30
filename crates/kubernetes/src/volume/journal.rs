//! One committed create dispatch per volume ID. Absence after a dispatched
//! create is unresolved; a same-name replacement can never supply a receipt.
use std::{future::Future, time::Duration};

use kube::Config;
use sqlx::{PgPool, Postgres, Row, Transaction, postgres::PgArguments, query::Query, types::Json};
use tokio::time::timeout;

use super::{native::NativeVolumes, *};

pub const KUBERNETES_VOLUME_JOURNAL_SCHEMA: &str = include_str!("journal-v1.sql");
const DB_BUDGET: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KubernetesVolumePhase {
    Prepared,
    Dispatching,
    Binding,
    Ready,
    Deleting,
    Collected,
    Withdrawn,
}

impl KubernetesVolumePhase {
    fn parse(value: &str) -> Result<Self, VolumeError> {
        Ok(match value {
            "prepared" => Self::Prepared,
            "dispatching" => Self::Dispatching,
            "binding" => Self::Binding,
            "ready" => Self::Ready,
            "deleting" => Self::Deleting,
            "collected" => Self::Collected,
            "withdrawn" => Self::Withdrawn,
            _ => return Err(VolumeError::Conflict),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KubernetesVolumeBacking {
    pub claim_uid: Uuid,
    pub persistent_volume: String,
    pub persistent_volume_uid: Uuid,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KubernetesVolumeRecord {
    pub phase: KubernetesVolumePhase,
    pub stop_requested: bool,
    pub claim_uid: Option<Uuid>,
    pub backing: Option<KubernetesVolumeBacking>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Plan {
    scope: KubernetesVolumeScope,
    original: KubernetesVolumeIntent,
}

pub struct DurableKubeVolumes {
    pool: PgPool,
    pub(super) native: NativeVolumes,
}

impl DurableKubeVolumes {
    /// The admin installs the database schema and the separate volume writer
    /// account. Missing storage configuration does not enable mounting.
    pub async fn new(
        pool: PgPool,
        writer: Config,
        scope: KubernetesVolumeScope,
    ) -> Result<Self, VolumeError> {
        let native = NativeVolumes::new(writer, scope)?;
        let allowed = db(sqlx::query_scalar::<_, bool>(
            "SELECT NOT pg_is_in_recovery() AND current_setting('fsync')='on'
                 AND current_setting('transaction_read_only')='off'",
        )
        .fetch_one(&pool))
        .await?;
        if !allowed {
            return Err(VolumeError::DatabaseConfiguration);
        }
        db(sqlx::query("SELECT plan FROM goldenhoop_kube_volumes_v1 LIMIT 0").execute(&pool))
            .await?;
        if native.scope().mount_driver_uid.is_some() {
            db(verify_attachment_schema(&pool)).await?;
        }
        native.verify_namespace().await?;
        Ok(Self { pool, native })
    }

    fn plan(&self, intent: &KubernetesVolumeIntent) -> Result<Plan, VolumeError> {
        let scope = self.native.scope();
        intent.validate(scope)?;
        let mut scope = scope.clone();
        // Provisioning receipts remain readable when attachment is enabled.
        scope.mount_driver_uid = None;
        Ok(Plan {
            scope,
            original: intent.clone(),
        })
    }

    /// Store the exact volume request and storage identity before any API POST.
    pub async fn prepare(
        &self,
        intent: &KubernetesVolumeIntent,
    ) -> Result<KubernetesVolumeRecord, VolumeError> {
        let plan = self.plan(intent)?;
        self.commit(
            sqlx::query(
                "INSERT INTO goldenhoop_kube_volumes_v1(namespace_uid,volume_id,plan,phase)
             VALUES($1,$2,$3,'prepared') ON CONFLICT DO NOTHING",
            )
            .bind(plan.scope.namespace_uid)
            .bind(intent.volume_id)
            .bind(Json(&plan)),
        )
        .await?;
        self.read(&plan).await
    }

    pub async fn record(
        &self,
        intent: &KubernetesVolumeIntent,
    ) -> Result<KubernetesVolumeRecord, VolumeError> {
        self.read(&self.plan(intent)?).await
    }

    #[cfg(all(target_os = "linux", feature = "runtime"))]
    pub(crate) fn scope(&self) -> &KubernetesVolumeScope {
        self.native.scope()
    }

    #[cfg(all(target_os = "linux", feature = "runtime"))]
    pub(crate) async fn original(
        &self,
        intent: &KubernetesVolumeIntent,
    ) -> Result<Option<KubernetesVolumeRecord>, VolumeError> {
        self.lookup(&self.plan(intent)?).await
    }

    #[cfg(all(target_os = "linux", feature = "runtime"))]
    pub(crate) async fn pending_probes(
        &self,
        creation: Uuid,
    ) -> Result<Vec<KubernetesVolumeIntent>, VolumeError> {
        let scope = self.native.scope();
        let plans: Vec<Json<Plan>> = db(sqlx::query_scalar(
            "SELECT plan FROM goldenhoop_kube_volumes_v1
             WHERE namespace_uid=$1 AND plan#>>'{scope,installationId}'=$2
               AND plan#>>'{original,creation}'=$3 AND phase NOT IN ('withdrawn','collected')
             ORDER BY volume_id LIMIT 65",
        )
        .bind(scope.namespace_uid)
        .bind(scope.installation_id.to_string())
        .bind(creation.to_string())
        .fetch_all(&self.pool))
        .await?;
        if plans.len() > 64 {
            return Err(VolumeError::Conflict);
        }
        plans
            .into_iter()
            .map(|Json(plan)| {
                if plan.original.creation != creation || self.plan(&plan.original)? != plan {
                    return Err(VolumeError::Conflict);
                }
                Ok(plan.original)
            })
            .collect()
    }

    pub async fn prepare_mount(
        &self,
        intent: &KubernetesVolumeIntent,
        attachment_id: Uuid,
        mount_name: String,
        read_only: bool,
    ) -> Result<KubernetesVolumeMount, VolumeError> {
        if attachment_id.is_nil()
            || !goldenhoop_protocol::valid_volume_mount_name(&mount_name)
            || self.native.scope().mount_driver_uid.is_none()
        {
            return Err(VolumeError::Intent);
        }
        let record = self.record(intent).await?;
        let backing = record
            .backing
            .filter(|_| record.phase == KubernetesVolumePhase::Ready)
            .ok_or(VolumeError::Conflict)?;
        self.native.verify_namespace().await?;
        self.native.verify_ready(intent, &backing).await?;
        let csi_handle = self.native.csi_handle(intent, &backing).await?;
        Ok(KubernetesVolumeMount {
            attachment_id,
            volume: intent.clone(),
            claim_uid: backing.claim_uid,
            persistent_volume: backing.persistent_volume,
            persistent_volume_uid: backing.persistent_volume_uid,
            csi_handle,
            mount_name,
            read_only,
        })
    }

    /// Close the create gate even if no provider preparation reached PostgreSQL.
    /// If a create decision is already committed, preserve it for observation.
    pub async fn request_collection(
        &self,
        intent: &KubernetesVolumeIntent,
    ) -> Result<KubernetesVolumeRecord, VolumeError> {
        let plan = self.plan(intent)?;
        let changed = self.commit(sqlx::query(
            "INSERT INTO goldenhoop_kube_volumes_v1 AS v(namespace_uid,volume_id,plan,phase,stop_requested)
             VALUES($1,$2,$3,'withdrawn',true)
             ON CONFLICT(namespace_uid,volume_id) DO UPDATE SET stop_requested=true,
                phase=CASE v.phase WHEN 'prepared' THEN 'withdrawn' WHEN 'ready' THEN 'deleting' ELSE v.phase END
             WHERE v.plan=excluded.plan",
        ).bind(plan.scope.namespace_uid).bind(intent.volume_id).bind(Json(&plan))).await?;
        if changed != 1 {
            return Err(VolumeError::Conflict);
        }
        self.read(&plan).await
    }

    /// Advance from durable state using fresh observations. A successful
    /// collection record remains tied to the PVC and PV even after both leave.
    pub async fn reconcile(
        &self,
        intent: &KubernetesVolumeIntent,
    ) -> Result<KubernetesVolumeRecord, VolumeError> {
        use KubernetesVolumePhase as Phase;
        let plan = self.plan(intent)?;
        let row = self.read(&plan).await?;
        if matches!(row.phase, Phase::Withdrawn | Phase::Collected) {
            return Ok(row);
        }
        self.native.verify_namespace().await?;
        match row.phase {
            Phase::Prepared => {
                self.native.verify_create(intent).await?;
                if self.claim_dispatch(intent).await? {
                    self.native.submit(intent).await?;
                }
            }
            Phase::Dispatching => {
                if let Some((uid, _)) = self.native.observe_claim(intent, None, false).await? {
                    self.commit(sqlx::query(
                        "UPDATE goldenhoop_kube_volumes_v1 SET phase='binding',claim_uid=$4
                         WHERE namespace_uid=$1 AND volume_id=$2 AND plan=$3 AND phase='dispatching'",
                    ).bind(plan.scope.namespace_uid).bind(intent.volume_id).bind(Json(&plan)).bind(uid)).await?;
                }
            }
            Phase::Binding => {
                let uid = row.claim_uid.ok_or(VolumeError::Conflict)?;
                let (_, claim) = self
                    .native
                    .observe_claim(intent, Some(uid), false)
                    .await?
                    .ok_or(VolumeError::Ownership)?;
                if let Some(backing) = self.native.observe_backing(intent, uid, &claim).await? {
                    self.commit(sqlx::query(
                        "UPDATE goldenhoop_kube_volumes_v1 SET
                           phase=CASE WHEN stop_requested THEN 'deleting' ELSE 'ready' END, backing=$5
                         WHERE namespace_uid=$1 AND volume_id=$2 AND plan=$3 AND phase='binding'
                           AND claim_uid=$4",
                    ).bind(plan.scope.namespace_uid).bind(intent.volume_id).bind(Json(&plan))
                    .bind(uid).bind(Json(backing))).await?;
                }
            }
            Phase::Ready => {
                let backing = row.backing.as_ref().ok_or(VolumeError::Conflict)?;
                self.native.verify_ready(intent, backing).await?;
            }
            Phase::Deleting => {
                let backing = row.backing.as_ref().ok_or(VolumeError::Conflict)?;
                if self.native.collect(intent, backing).await? {
                    self.commit(sqlx::query(
                        "UPDATE goldenhoop_kube_volumes_v1 SET phase='collected'
                         WHERE namespace_uid=$1 AND volume_id=$2 AND plan=$3 AND phase='deleting' AND backing=$4",
                    ).bind(plan.scope.namespace_uid).bind(intent.volume_id).bind(Json(&plan))
                    .bind(Json(backing))).await?;
                }
            }
            Phase::Withdrawn | Phase::Collected => unreachable!("terminal phases returned above"),
        }
        self.read(&plan).await
    }

    pub(super) async fn claim_dispatch(
        &self,
        intent: &KubernetesVolumeIntent,
    ) -> Result<bool, VolumeError> {
        let plan = self.plan(intent)?;
        let changed = self.commit(sqlx::query(
            "UPDATE goldenhoop_kube_volumes_v1 SET phase='dispatching'
             WHERE namespace_uid=$1 AND volume_id=$2 AND plan=$3 AND phase='prepared' AND NOT stop_requested",
        ).bind(plan.scope.namespace_uid).bind(intent.volume_id).bind(Json(plan.clone()))).await?;
        Ok(changed == 1)
    }

    async fn read(&self, plan: &Plan) -> Result<KubernetesVolumeRecord, VolumeError> {
        self.lookup(plan).await?.ok_or(VolumeError::Conflict)
    }

    async fn lookup(&self, plan: &Plan) -> Result<Option<KubernetesVolumeRecord>, VolumeError> {
        let Some(row) = db(sqlx::query(
            "SELECT plan,phase,stop_requested,claim_uid,backing FROM goldenhoop_kube_volumes_v1
              WHERE namespace_uid=$1 AND volume_id=$2",
        )
        .bind(plan.scope.namespace_uid)
        .bind(plan.original.volume_id)
        .fetch_optional(&self.pool))
        .await?
        else {
            return Ok(None);
        };
        if row.try_get::<Json<Plan>, _>("plan")?.0 != *plan {
            return Err(VolumeError::Conflict);
        }
        let outcome = KubernetesVolumeRecord {
            phase: KubernetesVolumePhase::parse(row.try_get("phase")?)?,
            stop_requested: row.try_get("stop_requested")?,
            claim_uid: row.try_get("claim_uid")?,
            backing: row
                .try_get::<Option<Json<KubernetesVolumeBacking>>, _>("backing")?
                .map(|v| v.0),
        };
        if outcome.claim_uid.is_some_and(|uid| uid.is_nil())
            || outcome.backing.as_ref().is_some_and(|backing| {
                Some(backing.claim_uid) != outcome.claim_uid
                    || backing.persistent_volume_uid.is_nil()
                    || !dns_name(&backing.persistent_volume)
            })
        {
            return Err(VolumeError::Conflict);
        }
        Ok(Some(outcome))
    }

    async fn commit(&self, query: Query<'_, Postgres, PgArguments>) -> Result<u64, VolumeError> {
        db(async {
            let mut tx = self.pool.begin().await?;
            synchronous(&mut tx).await?;
            let rows = query.execute(&mut *tx).await?.rows_affected();
            tx.commit().await?;
            Ok(rows)
        })
        .await
    }
}

async fn synchronous(tx: &mut Transaction<'_, Postgres>) -> Result<(), sqlx::Error> {
    sqlx::query("SET LOCAL synchronous_commit = 'on'")
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn db<T>(future: impl Future<Output = Result<T, sqlx::Error>>) -> Result<T, VolumeError> {
    timeout(DB_BUDGET, future)
        .await
        .map_err(|_| VolumeError::Deadline)?
        .map_err(|error| {
            if error.as_database_error().and_then(|db| db.constraint())
                == Some("goldenhoop_kube_volume_one_holder")
            {
                VolumeError::Conflict
            } else {
                VolumeError::Database(error)
            }
        })
}
