//! Durable placement for the optional multi-installation gateway. A creation
//! is pinned before any network I/O. Object owners are immutable and are
//! committed together before returning a successful upstream response.
use super::*;

const CREATES: &str = "fleet:create:v1";

#[derive(Clone, Copy, Debug)]
pub enum FleetResource {
    Sandbox,
    Execution,
    Operation,
}

impl FleetResource {
    fn scope(self) -> &'static str {
        match self {
            Self::Sandbox => "fleet:sandbox:v1",
            Self::Execution => "fleet:execution:v1",
            Self::Operation => "fleet:operation:v1",
        }
    }
}

impl Store {
    /// Recover the exact resolved request. A competing writer must use the first commit.
    /// Caller scope and the external idempotency key are hashed by the gateway.
    pub async fn environment_plan(
        &self,
        scope: &str,
        digest: &str,
        proposal: Option<(Uuid, CreateSandbox)>,
    ) -> Result<Option<(Uuid, CreateSandbox)>, ApiError> {
        let key = format!("fleet-environment-v1.{scope}");
        if let Some((owner, spec)) = proposal {
            let mut tx = self.begin_write().await?;
            sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT(key) DO NOTHING")
                .bind(&key)
                .bind(encode(&(digest, owner, spec))?)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)?;
        }
        let row: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        let Some(raw) = row else { return Ok(None) };
        let (saved, owner, spec): (String, Uuid, CreateSandbox) = decode(&raw)?;
        if saved != digest {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "environment request content changed",
            ));
        }
        Ok(Some((owner, spec)))
    }

    /// Look up an existing assignment, even if its worker is currently down.
    pub async fn fleet_assignment(
        &self,
        key: &str,
        digest: &str,
    ) -> Result<Option<Uuid>, ApiError> {
        self.idempotent_resource(CREATES, key, digest).await
    }

    /// Concurrent gateways must all use the winner's assignment. Losing a
    /// response is not permission to issue the same request on another host.
    pub async fn assign_fleet_worker(
        &self,
        key: &str,
        digest: &str,
        proposal: Uuid,
    ) -> Result<Uuid, ApiError> {
        let mut tx = self.begin_write().await?;
        let owner = reserve(&mut tx, CREATES, key, digest, proposal)
            .await?
            .unwrap_or(proposal);
        tx.commit().await.map_err(db)?;
        Ok(owner)
    }

    /// Record only resource IDs returned by the worker that accepted the request.
    pub async fn bind_fleet_resources(
        &self,
        owner: Uuid,
        resources: &[(FleetResource, Uuid)],
    ) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        for &(kind, id) in resources {
            if id.is_nil() || owner.is_nil() {
                return Err(internal());
            }
            let prior = reserve(&mut tx, kind.scope(), &id.to_string(), "owner", owner).await?;
            if prior.is_some_and(|existing| existing != owner) {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "resource belongs to a different installation",
                ));
            }
        }
        tx.commit().await.map_err(db)
    }

    pub async fn fleet_owner(&self, kind: FleetResource, id: Uuid) -> Result<Uuid, ApiError> {
        self.idempotent_resource(kind.scope(), &id.to_string(), "owner")
            .await?
            .ok_or_else(|| not_found("fleet resource"))
    }

    /// Page through only sandboxes created via this gateway, in UUID order.
    pub async fn fleet_sandboxes(
        &self,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<Vec<(Uuid, Uuid)>, ApiError> {
        if !(1..=1001).contains(&limit) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "invalid fleet page size",
            ));
        }
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT client_key,resource_id FROM idempotency WHERE scope=$1 AND client_key>$2 ORDER BY client_key LIMIT $3")
            .bind(FleetResource::Sandbox.scope())
            .bind(after.unwrap_or_default().to_string())
            .bind(i64::from(limit)).fetch_all(&self.pool).await.map_err(db)?;
        rows.into_iter()
            .map(|(id, owner)| {
                Ok((
                    Uuid::parse_str(&id).map_err(|_| internal())?,
                    Uuid::parse_str(&owner).map_err(|_| internal())?,
                ))
            })
            .collect()
    }
}

// The local Firecracker manager and Kubernetes do not share a transaction.
// Persist the submission nonce before creating a Pod and bind its UID before
// dispatch. A different API object cannot take over a live VM reservation.
#[cfg(target_os = "linux")]
impl Store {
    /// Read or record one immutable scheduling identifier. Identical retries
    /// receive the committed value, even across worker restarts.
    pub async fn vm_schedule_id(
        &self,
        sandbox: Uuid,
        pod: bool,
        digest: &str,
        candidate: Option<Uuid>,
    ) -> Result<Option<Uuid>, ApiError> {
        let scope = if pod {
            "desktop:kube:pod:v1"
        } else {
            "desktop:kube:submission:v1"
        };
        let key = sandbox.to_string();
        let Some(id) = candidate else {
            return self.idempotent_resource(scope, &key, digest).await;
        };
        if sandbox.is_nil() || id.is_nil() {
            return Err(internal());
        }
        let mut tx = self.begin_write().await?;
        let writer = reserve(&mut tx, scope, &key, digest, id)
            .await?
            .unwrap_or(id);
        tx.commit().await.map_err(db)?;
        Ok(Some(writer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn desktop_submission_and_pod_survive_reopening_without_rebinding() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("placement.db");
        let first = Store::open(&path).await.unwrap();
        let sandbox = Uuid::new_v4();
        let nonce = Uuid::new_v4();
        let original = Uuid::new_v4();
        assert_eq!(
            first
                .vm_schedule_id(sandbox, false, "scope", Some(nonce))
                .await
                .unwrap(),
            Some(nonce)
        );
        assert_eq!(
            first
                .vm_schedule_id(sandbox, true, "binding", None)
                .await
                .unwrap(),
            None
        );
        first
            .vm_schedule_id(sandbox, true, "binding", Some(original))
            .await
            .unwrap();
        first.close().await;
        let second = Store::open(&path).await.unwrap();
        assert_eq!(
            second
                .vm_schedule_id(sandbox, true, "binding", Some(Uuid::new_v4()))
                .await
                .unwrap(),
            Some(original)
        );
        assert_eq!(
            second
                .vm_schedule_id(sandbox, false, "scope", None)
                .await
                .unwrap(),
            Some(nonce)
        );
        assert!(
            second
                .vm_schedule_id(sandbox, true, "wrong", None)
                .await
                .is_err()
        );
        second.close().await;
    }

    #[tokio::test]
    async fn one_owner_survives_racing_gateways_and_reopening() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("fleet.db");
        let first = Store::open(&path).await.unwrap();
        let second = Store::open(&path).await.unwrap();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let (left, right) = tokio::join!(
            first.assign_fleet_worker("key", "first", a),
            second.assign_fleet_worker("key", "first", b),
        );
        let owner = left.unwrap();
        assert_eq!(owner, right.unwrap());
        let other = if owner == a { b } else { a };
        assert_eq!(
            first
                .assign_fleet_worker("key", "new", other)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        let sandbox = Uuid::new_v4();
        let operation = Uuid::new_v4();
        first
            .bind_fleet_resources(owner, &[(FleetResource::Sandbox, sandbox)])
            .await
            .unwrap();
        assert!(
            second
                .bind_fleet_resources(
                    other,
                    &[
                        (FleetResource::Operation, operation),
                        (FleetResource::Sandbox, sandbox)
                    ]
                )
                .await
                .is_err()
        );
        first.close().await;
        second.close().await;
        let store = Store::open(&path).await.unwrap();
        assert_eq!(
            store.fleet_assignment("key", "first").await.unwrap(),
            Some(owner)
        );
        assert_eq!(
            store.fleet_sandboxes(None, 2).await.unwrap(),
            vec![(sandbox, owner)]
        );
        assert_eq!(
            store
                .fleet_owner(FleetResource::Operation, operation)
                .await
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        store.close().await;
    }
}
