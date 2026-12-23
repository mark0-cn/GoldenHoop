use super::*;
use goldenhoop_core::{expired, request_fingerprint, transition, validate_create};

mod scheduler;
pub use scheduler::WorkClass;

/// Operations awaiting a worker observation when the database was read.
/// A later request is picked up on the next reconciliation.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PendingLifecycleOperations {
    pub create: bool,
    pub pause: bool,
    pub resume: bool,
}

pub(super) async fn check_quota(
    tx: &mut crate::MetadataTx<'_>,
    extra: &ResourceLimits,
) -> Result<(), ApiError> {
    check_quota_many(tx, extra, 1).await
}

pub(super) async fn check_quota_many(
    tx: &mut crate::MetadataTx<'_>,
    extra: &ResourceLimits,
    replicas: u32,
) -> Result<(), ApiError> {
    super::quota::admit(tx, extra, replicas).await
}
pub(super) fn root_envelope(
    profile: &RuntimeProfile,
    request: &CreateSandbox,
) -> Result<ResourceLimits, ApiError> {
    validate_create(profile, request)?;
    if request.ttl_seconds > 86400 {
        return Err(ApiError::new(
            ErrorCode::QuotaExceeded,
            "installation lifetime quota exceeded",
        ));
    }
    goldenhoop_core::allocation_envelope(&request.resources, request.child_budget.as_ref())
}

pub(super) async fn insert_sandbox(
    tx: &mut crate::MetadataTx<'_>,
    id: Uuid,
    request: &CreateSandbox,
    now: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    charge: &ResourceLimits,
) -> Result<SandboxCreated, ApiError> {
    if !request.volumes.is_empty() {
        return Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "this sandbox allocation cannot accept ordinary volume mounts",
        ));
    }
    insert_sandbox_record(tx, id, request, now, expires_at, charge).await
}

// A request-supplied label is not an authorization. Require the authorized
// owner's unbound workspace, its current lease, and this transaction's newly
// reserved root submission. Pool slots and batches cannot supply that proof.
async fn validate_private_review(
    tx: &mut crate::MetadataTx<'_>,
    id: Uuid,
    request: &CreateSandbox,
) -> Result<(), ApiError> {
    use goldenhoop_protocol::qemu;
    let review = request.metadata.get(qemu::ADMIN_TRIAL);
    let web = request.metadata.get(qemu::WEB_WORKSPACE);
    let volume = request.metadata.get(qemu::WINDOWS_LAYER);
    let logical_id = volume
        .and_then(|id| id.split_once('/'))
        .map(|v| v.0.to_owned());
    let Some(logical) = review.or(web).or(logical_id.as_ref()) else {
        if volume.is_some() {
            return Err(ApiError::new(ErrorCode::Forbidden, "Missing Windows lease"));
        }
        return Ok(());
    };
    let denied = || {
        ApiError::new(
            ErrorCode::Forbidden,
            "The workspace is not authorized for this disk",
        )
    };
    if request.profile != qemu::CONSOLE
        || request.metadata.len()
            != usize::from(review.is_some())
                + usize::from(web.is_some())
                + usize::from(request.metadata.contains_key(qemu::DISK))
                + usize::from(volume.is_some())
        || (volume.is_some() && request.metadata.contains_key(qemu::DISK))
        || web.is_some_and(|owner| owner != logical)
        || logical.parse::<Uuid>().is_err()
        || request.network != NetworkPolicy::default()
    {
        return Err(denied());
    }
    let (env, digest) = request.image.split_once("@sha256:").ok_or_else(denied)?;
    if qemu::version(env).is_none() || !qemu::digest(digest) {
        return Err(denied());
    }
    let binding: Option<(String, String, String, String)> = sqlx::query_as(
        "SELECT w.record,i.client_key,w.owner,(SELECT CAST(installation_id AS TEXT) FROM metadata WHERE singleton) FROM workspaces w
         JOIN idempotency i ON i.resource_id=$1 AND i.scope='sandboxes:create'
         WHERE w.id=$2 AND w.sandbox IS NULL",
    )
    .bind(id.to_string())
    .bind(logical)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db)?;
    let (data, key, owner, installation) = binding.ok_or_else(denied)?;
    let record: serde_json::Value = decode(&data)?;
    let memory = record["settings"]["memory"] == true;
    let scope = crate::team::scope(&record)?;
    if review.is_some() && (owner != installation || scope.is_some()) {
        let grant = crate::team::grant(
            tx,
            scope,
            qemu::version(env).ok_or_else(denied)?,
            digest,
            owner.parse().map_err(|_| denied())?,
        )
        .await?
        .ok_or_else(denied)?;
        if !grant.can_use || volume.is_some() && memory && !grant.can_snapshot {
            return Err(denied());
        }
    }
    let lease = record["lease"]
        .as_str()
        .and_then(|v| v.parse::<Uuid>().ok())
        .ok_or_else(denied)?;
    if key != format!("dev-{logical}-{lease}")
        || record["id"].as_str() != Some(logical.as_str())
        || record["settings"]["environment"] != env
        || web.is_some()
            != (matches!(
                record["settings"]["network"].as_str(),
                Some("public" | "allowlist")
            ) || (volume.is_some()
                && memory
                && record["retained_nic"] == true
                && record["generation"].as_u64().is_some_and(|n| n > 0)))
        || match request.metadata.get(qemu::DISK) {
            Some(attachment) => {
                record["settings"]["temporary"] != false
                    || record["settings"]["machine"] != true
                    || attachment != &format!("{logical}/{lease}")
            }
            None if volume.is_some() => {
                let project = record["settings"]["project_mib"].as_u64();
                record["settings"]["temporary"] != false
                    || record["settings"]["machine"] == true
                    || volume != Some(&format!("{logical}/{lease}"))
                    || memory == project.is_some()
                    || project.is_some_and(|n| !(256..2097152).contains(&n))
                    || record["settings"]["display"].as_str().is_none()
            }
            None => {
                record["settings"]["temporary"] != true || record["settings"]["machine"] == true
            }
        }
    {
        return Err(denied());
    }
    if review.is_none() {
        return Ok(());
    }
    sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2)")
        .bind(format!("private-review-v1.{id}"))
        .bind(logical)
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    Ok(())
}

pub(super) async fn insert_sandbox_record(
    tx: &mut crate::MetadataTx<'_>,
    id: Uuid,
    request: &CreateSandbox,
    now: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    charge: &ResourceLimits,
) -> Result<SandboxCreated, ApiError> {
    validate_private_review(tx, id, request).await?;
    if charge.cpu_millis > 0 {
        let scope = crate::capacity::charged(tx, id).await?;
        crate::capacity::charge(tx, id, scope.as_ref(), request, charge, false).await?;
    }
    let created = pending_sandbox(id, request, now, expires_at);
    let SandboxCreated { sandbox, operation } = &created;
    sqlx::query("INSERT INTO sandboxes(id,desired,state,cleanup,payload,request,cpu_millis,memory_bytes,pids,create_operation) VALUES($1,'running','pending','pending',$2,$3,$4,$5,$6,$7)")
        .bind(id.to_string()).bind(encode(sandbox)?).bind(encode(request)?)
        .bind(i64::from(charge.cpu_millis)).bind(charge.memory_bytes as i64).bind(i64::from(charge.pids)).bind(operation.id.to_string())
        .execute(&mut **tx).await.map_err(db)?;
    sqlx::query("INSERT INTO operations(id,resource_id,kind,state,payload) VALUES($1,$2,'create','pending',$3)")
        .bind(operation.id.to_string()).bind(id.to_string()).bind(encode(operation)?).execute(&mut **tx).await.map_err(db)?;
    Ok(created)
}

pub(super) fn pending_sandbox(
    id: Uuid,
    request: &CreateSandbox,
    now: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> SandboxCreated {
    let sandbox = Sandbox {
        gpu_count: request.gpu_count,
        id,
        profile: request.profile.clone(),
        image: request.image.clone(),
        state: SandboxState::Pending,
        desired_state: DesiredState::Running,
        cleanup: CleanupState::Pending,
        created_at: now,
        expires_at,
        observed_at: None,
        resources: request.resources.clone(),
        metadata: request.metadata.clone(),
        reason: None,
    };
    let operation = Operation {
        id: Uuid::new_v4(),
        resource_id: id,
        state: OperationState::Pending,
        created_at: now,
        finished_at: None,
        error: None,
    };
    SandboxCreated { sandbox, operation }
}

impl Store {
    /// Return bounded successful operation timings for the global console.
    /// Exclude internal readiness probes. Durations end at the committed result.
    pub async fn startup_samples(&self) -> Result<Vec<(String, String, u64)>, ApiError> {
        let rows: Vec<(String,String,String)> = sqlx::query_as(
            "SELECT b.payload,o.kind,o.payload FROM sandboxes b
             JOIN operations o ON o.id=b.create_operation
             JOIN sandbox_scopes s ON s.sandbox_id=b.id
             WHERE o.state='succeeded' AND o.kind IN ('create','snapshot_restore')
             AND NOT EXISTS (SELECT 1 FROM operations p WHERE p.resource_id=s.root_id AND p.kind='network_profile_probe')
             ORDER BY json_extract(o.payload,'$.finished_at') DESC,b.id LIMIT 512"
        ).fetch_all(&self.pool).await.map_err(db)?;
        let mut samples = Vec::with_capacity(rows.len());
        for (record, kind, payload) in rows {
            let sandbox: Sandbox = decode(&record)?;
            let operation: Operation = decode(&payload)?;
            if let Some(end) = operation.finished_at
                && operation.resource_id == sandbox.id
                && let Ok(ms) = (end - operation.created_at).num_milliseconds().try_into()
            {
                samples.push((sandbox.profile, kind, ms));
            }
        }
        Ok(samples)
    }

    pub async fn sandbox(&self, id: Uuid) -> Result<StoredSandbox, ApiError> {
        let row = sqlx::query("SELECT * FROM sandboxes WHERE id=$1")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?
            .ok_or_else(|| not_found("sandbox"))?;
        sandbox_row(&row)
    }

    pub async fn created(&self, id: Uuid) -> Result<SandboxCreated, ApiError> {
        let stored = self.sandbox(id).await?;
        Ok(SandboxCreated {
            sandbox: stored.sandbox,
            operation: self.operation(stored.create_operation).await?,
        })
    }

    pub async fn operation(&self, id: Uuid) -> Result<Operation, ApiError> {
        let value: Option<String> =
            sqlx::query_scalar("SELECT payload FROM operations WHERE id=$1")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await
                .map_err(db)?;
        decode(&value.ok_or_else(|| not_found("operation"))?)
    }

    pub async fn create_sandbox(
        &self,
        profile: &RuntimeProfile,
        request: &CreateSandbox,
        key: &str,
    ) -> Result<SandboxCreated, ApiError> {
        self.admit_sandbox(profile, request, key)
            .await
            .map(|(created, _)| created)
    }

    /// The flag is true only for the transaction that inserted this sandbox.
    pub async fn admit_sandbox(
        &self,
        profile: &RuntimeProfile,
        request: &CreateSandbox,
        key: &str,
    ) -> Result<(SandboxCreated, bool), ApiError> {
        self.create_root(profile, request, key, false, None).await
    }

    /// Host-owned availability probe. Its marker commits before any external
    /// write, so a replacement worker can collect it instead of adopting it.
    pub async fn create_network_profile_probe(
        &self,
        profile: &RuntimeProfile,
        request: &CreateSandbox,
        key: &str,
    ) -> Result<SandboxCreated, ApiError> {
        goldenhoop_core::require_capability(profile, Capability::NetworkPolicy)?;
        self.create_root(profile, request, key, true, None)
            .await
            .map(|(created, _)| created)
    }

    /// Bind workspace identity in the same transaction that reserves capacity.
    pub async fn admit_scoped(
        &self,
        profile: &RuntimeProfile,
        request: &CreateSandbox,
        key: &str,
        scope: Option<&crate::capacity::Scope>,
    ) -> Result<(SandboxCreated, bool), ApiError> {
        self.create_root(profile, request, key, false, scope).await
    }
    async fn create_root(
        &self,
        profile: &RuntimeProfile,
        request: &CreateSandbox,
        key: &str,
        probe: bool,
        scope: Option<&crate::capacity::Scope>,
    ) -> Result<(SandboxCreated, bool), ApiError> {
        let id = Uuid::new_v4();
        let mut tx = self.begin_write().await?;
        if let Some(existing) = reserve(
            &mut tx,
            if probe {
                "network-profile-probe"
            } else {
                "sandboxes:create"
            },
            key,
            &request_fingerprint(request)?,
            id,
        )
        .await?
        {
            tx.commit().await.map_err(db)?;
            return Ok((self.created(existing).await?, false));
        }
        let envelope = root_envelope(profile, request)?;
        check_quota(&mut tx, &envelope).await?;
        let now = Utc::now();
        let expiry = now + chrono::Duration::seconds(request.ttl_seconds as i64);
        if let Some(scope) = scope {
            crate::capacity::attach(&mut tx, id, scope).await?;
        }
        let created = if probe {
            insert_sandbox(&mut tx, id, request, now, expiry, &envelope).await?
        } else {
            let created =
                insert_sandbox_record(&mut tx, id, request, now, expiry, &envelope).await?;
            self.plan_sandbox_volume_mounts(&mut tx, id, &request.volumes)
                .await?;
            created
        };
        if probe {
            sqlx::query("UPDATE operations SET kind='network_profile_probe' WHERE id=$1")
                .bind(created.operation.id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        super::isolated::insert_scope(&mut tx, id, None, request).await?;
        tx.commit().await.map_err(db)?;
        Ok((created, true))
    }

    /// Resolve the private review marker written atomically with a sandbox.
    /// This marker survives retirement or subsequent publication.
    pub async fn private_review(&self, id: Uuid) -> Result<bool, ApiError> {
        let flag: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
            .bind(format!("private-review-v1.{id}"))
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        Ok(flag.is_some())
    }

    pub async fn list_sandboxes(
        &self,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<SandboxPage, ApiError> {
        if !(1..=1000).contains(&limit) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "page limit must be 1..1000",
            ));
        }
        let rows = sqlx::query("SELECT b.* FROM sandboxes b JOIN sandbox_scopes s ON s.sandbox_id=b.id WHERE b.id>$1 AND NOT EXISTS(SELECT 1 FROM operations o WHERE o.resource_id=s.root_id AND o.kind='network_profile_probe') AND NOT EXISTS(SELECT 1 FROM sandbox_pool_slots p WHERE p.sandbox_id=s.root_id AND p.claimed_at IS NULL) ORDER BY b.id LIMIT $2")
            .bind(after.map(|id| id.to_string()).unwrap_or_default())
            .bind(i64::from(limit) + 1)
            .fetch_all(&self.pool)
            .await
            .map_err(db)?;
        let more = rows.len() > limit as usize;
        let items = rows
            .iter()
            .take(limit as usize)
            .map(|row| sandbox_row(row).map(|stored| stored.sandbox))
            .collect::<Result<Vec<_>, _>>()?;
        let next_cursor = if more {
            items.last().map(|sandbox| sandbox.id)
        } else {
            None
        };
        Ok(SandboxPage { items, next_cursor })
    }

    pub async fn work(&self) -> Result<Vec<StoredSandbox>, ApiError> {
        // Collection and lifecycle acknowledgement are separate durable writes.
        // A restart between them must still settle the existing operation.
        sqlx::query("SELECT b.* FROM sandboxes b WHERE b.cleanup<>'complete' OR EXISTS(SELECT 1 FROM executions e WHERE e.sandbox_id=b.id AND e.state NOT IN('succeeded','failed','cancelled','timed_out')) OR EXISTS(SELECT 1 FROM code_contexts c WHERE c.sandbox_id=b.id AND c.cleanup!='complete') OR EXISTS(SELECT 1 FROM network_controllers c WHERE c.sandbox_id=b.id AND c.phase<>'collected') OR b.id IN(SELECT resource_id FROM operations WHERE kind IN('create','snapshot_restore','pause','resume','terminate') AND state IN('pending','running')) ORDER BY b.id")
            .fetch_all(&self.pool)
            .await
            .map_err(db)?
            .iter()
            .map(sandbox_row)
            .collect()
    }

    pub async fn network_profile_probes(&self) -> Result<Vec<StoredSandbox>, ApiError> {
        sqlx::query("SELECT b.* FROM sandboxes b JOIN operations o ON o.id=b.create_operation WHERE o.kind='network_profile_probe' AND (b.cleanup<>'complete' OR o.state IN('pending','running')) ORDER BY b.id")
            .fetch_all(&self.pool).await.map_err(db)?.iter().map(sandbox_row).collect()
    }

    /// Update only observed state. A concurrent API desired-state update is preserved.
    pub async fn observe(&self, mut stored: StoredSandbox) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let row = sqlx::query("SELECT * FROM sandboxes WHERE id=$1")
            .bind(stored.sandbox.id.to_string())
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
        let previous = sandbox_row(&row)?;
        if previous.sandbox.state != stored.sandbox.state {
            transition(previous.sandbox.state, stored.sandbox.state)?;
        }
        if stored.sandbox.cleanup == CleanupState::Complete
            && !matches!(
                stored.sandbox.state,
                SandboxState::Terminated | SandboxState::Failed
            )
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "a live sandbox cannot have completed cleanup",
            ));
        }
        if stored.sandbox.state == SandboxState::Terminated
            && stored.sandbox.cleanup != CleanupState::Complete
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "termination requires confirmed cleanup",
            ));
        }
        if stored.sandbox.cleanup == CleanupState::Complete {
            super::networks::require_collected(&mut tx, stored.sandbox.id).await?;
            super::isolated::confirm_children_absent(&mut tx, stored.sandbox.id).await?;
            // Destruction of the original runtime also destroys its event buffers.
            sqlx::query("DELETE FROM execution_output_acks WHERE sandbox_id=$1")
                .bind(stored.sandbox.id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        self.require_sandbox_volume_state(&mut tx, &previous, &stored.sandbox)
            .await?;
        super::snapshots::observe_source(&mut tx, &previous, &stored).await?;
        super::restorations::observe(&mut tx, &stored).await?;
        self.observe_volume_restoration(&mut tx, &previous, &stored)
            .await?;
        // The worker only supplies observations; request identity and absolute TTL
        // remain the values committed by the API, even when its snapshot is stale.
        let reported = stored.sandbox;
        stored.sandbox = previous.sandbox;
        stored.sandbox.state = reported.state;
        stored.sandbox.cleanup = reported.cleanup;
        stored.sandbox.observed_at = reported.observed_at;
        stored.sandbox.reason = reported.reason;
        if stored.handle.as_ref().is_some_and(|handle| {
            handle.sandbox_id != stored.sandbox.id || handle.profile != stored.sandbox.profile
        }) {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "runtime handle has a different sandbox identity",
            ));
        }
        let ever_running = previous.ever_running || stored.sandbox.state == SandboxState::Running;
        sqlx::query(
            "UPDATE sandboxes SET state=$1,cleanup=$2,payload=$3,handle=$4,ever_running=$5 WHERE id=$6",
        )
        .bind(tag(&stored.sandbox.state)?)
        .bind(tag(&stored.sandbox.cleanup)?)
        .bind(encode(&stored.sandbox)?)
        .bind(stored.handle.as_ref().map(encode).transpose()?)
        .bind(i64::from(ever_running))
        .bind(stored.sandbox.id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        if matches!(
            stored.sandbox.state,
            SandboxState::Stopping | SandboxState::Failed | SandboxState::Terminated
        ) {
            super::isolated::terminate_descendants(&mut tx, stored.sandbox.id).await?;
        }
        tx.commit().await.map_err(db)?;
        Ok(())
    }

    pub async fn set_desired(
        &self,
        id: Uuid,
        desired: DesiredState,
        key: &str,
    ) -> Result<Operation, ApiError> {
        let mut tx = self.begin_write().await?;
        let operation = Self::set_desired_tx(&mut tx, id, desired, key, None).await?;
        tx.commit().await.map_err(db)?;
        Ok(operation)
    }

    /// The batch writer uses the same lifecycle rules inside its atomic
    /// group transaction, under a separate idempotency namespace.
    pub(super) async fn set_desired_tx(
        tx: &mut crate::MetadataTx<'_>,
        id: Uuid,
        desired: DesiredState,
        key: &str,
        batch: Option<Uuid>,
    ) -> Result<Operation, ApiError> {
        let kind = match desired {
            DesiredState::Running => "resume",
            DesiredState::Paused => "pause",
            DesiredState::Terminated => "terminate",
        };
        let scope = match batch {
            Some(batch) => format!("sandbox-batches:{batch}:{id}:{kind}"),
            None => format!("sandboxes:{id}:{kind}"),
        };
        let operation_id = Uuid::new_v4();
        if let Some(existing) =
            reserve(tx, &scope, key, &fingerprint(&desired)?, operation_id).await?
        {
            let payload: String = sqlx::query_scalar("SELECT payload FROM operations WHERE id=$1")
                .bind(existing.to_string())
                .fetch_optional(&mut **tx)
                .await
                .map_err(db)?
                .ok_or_else(|| not_found("operation"))?;
            return decode(&payload);
        }
        let row = sqlx::query("SELECT * FROM sandboxes WHERE id=$1")
            .bind(id.to_string())
            .fetch_optional(&mut **tx)
            .await
            .map_err(db)?
            .ok_or_else(|| not_found("sandbox"))?;
        let mut stored = sandbox_row(&row)?;
        if desired != DesiredState::Terminated {
            super::snapshots::require_dispatch(tx, id).await?;
            super::isolated::require_feature_limit(tx, id, Capability::Pause).await?;
        }
        if stored.sandbox.desired_state == desired {
            let pending: Option<String> = sqlx::query_scalar("SELECT payload FROM operations WHERE resource_id=$1 AND kind=$2 AND state IN('pending','running') LIMIT 1")
                .bind(id.to_string()).bind(kind).fetch_optional(&mut **tx).await.map_err(db)?;
            if let Some(payload) = pending {
                let operation: Operation = decode(&payload)?;
                sqlx::query(
                    "UPDATE idempotency SET resource_id=$1 WHERE scope=$2 AND client_key=$3",
                )
                .bind(operation.id.to_string())
                .bind(&scope)
                .bind(key)
                .execute(&mut **tx)
                .await
                .map_err(db)?;
                return Ok(operation);
            }
        }
        if desired != DesiredState::Terminated
            && (stored.sandbox.desired_state == DesiredState::Terminated
                || matches!(
                    stored.sandbox.state,
                    SandboxState::Pending
                        | SandboxState::Starting
                        | SandboxState::Stopping
                        | SandboxState::Failed
                        | SandboxState::Terminated
                        | SandboxState::Unknown
                )
                || expired(&stored.sandbox, Utc::now()))
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "sandbox cannot change to requested live state",
            ));
        }
        let mut satisfied = match desired {
            DesiredState::Running => {
                stored.sandbox.desired_state == desired
                    && stored.sandbox.state == SandboxState::Running
            }
            DesiredState::Paused => {
                stored.sandbox.desired_state == desired
                    && stored.sandbox.state == SandboxState::Paused
            }
            DesiredState::Terminated => stored.sandbox.cleanup == CleanupState::Complete,
        };
        if satisfied && desired != DesiredState::Terminated {
            satisfied = super::isolated::subtree_settled(tx, id).await?;
        }
        let now = Utc::now();
        let operation = Operation {
            id: operation_id,
            resource_id: id,
            state: if satisfied {
                OperationState::Succeeded
            } else {
                OperationState::Pending
            },
            created_at: now,
            finished_at: satisfied.then_some(now),
            error: None,
        };
        // Desired lifecycle supersession must not cancel independent policy
        // intent. Its own source-version/native-confirmation path settles it.
        let pending = sqlx::query("SELECT id,kind,payload FROM operations WHERE resource_id=$1 AND kind IN('create','snapshot_restore','pause','resume','terminate') AND state IN('pending','running')").bind(id.to_string()).fetch_all(&mut **tx).await.map_err(db)?;
        for row in pending {
            if row.try_get::<&str, _>("kind").map_err(db)? == "create"
                && desired != DesiredState::Terminated
            {
                continue;
            }
            let mut previous: Operation = decode(row.try_get("payload").map_err(db)?)?;
            previous.state = OperationState::Cancelled;
            previous.finished_at = Some(now);
            previous.error = Some(ApiError::new(
                ErrorCode::Conflict,
                "operation superseded by desired-state request",
            ));
            sqlx::query("UPDATE operations SET state='cancelled',payload=$1 WHERE id=$2")
                .bind(encode(&previous)?)
                .bind(previous.id.to_string())
                .execute(&mut **tx)
                .await
                .map_err(db)?;
        }
        stored.sandbox.desired_state = desired;
        sqlx::query("UPDATE sandboxes SET desired=$1,payload=$2 WHERE id=$3")
            .bind(tag(&desired)?)
            .bind(encode(&stored.sandbox)?)
            .bind(id.to_string())
            .execute(&mut **tx)
            .await
            .map_err(db)?;
        if desired == DesiredState::Terminated {
            // Permanent ancestor closure is a durable subtree intent. Pauses
            // are inherited separately so a child's own pause is preserved.
            super::isolated::terminate_descendants(tx, id).await?;
        }
        sqlx::query(
            "INSERT INTO operations(id,resource_id,kind,state,payload) VALUES($1,$2,$3,$4,$5)",
        )
        .bind(operation.id.to_string())
        .bind(id.to_string())
        .bind(kind)
        .bind(tag(&operation.state)?)
        .bind(encode(&operation)?)
        .execute(&mut **tx)
        .await
        .map_err(db)?;
        Ok(operation)
    }

    /// Reads the indexed operation ledger without taking its write lock.
    /// A positive result is a hint; completion still validates the observation
    /// and reads the live operations again inside the write transaction.
    pub async fn pending_lifecycle_operations(
        &self,
        id: Uuid,
    ) -> Result<PendingLifecycleOperations, ApiError> {
        Ok(self.pending_lifecycle_with_warm_slot(id).await?.0)
    }

    /// Include the private standby marker in the same indexed read so a
    /// normal running sandbox never needs a pool heartbeat write.
    pub async fn pending_lifecycle_with_warm_slot(
        &self,
        id: Uuid,
    ) -> Result<(PendingLifecycleOperations, bool), ApiError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        #[cfg(feature = "postgres")]
        if let MetadataBackend::PostgresWorker(observer) = &self.backend {
            observer.verify_owner_on(&mut conn).await?;
        }
        let kinds = sqlx::query_scalar::<_, String>(
            "SELECT DISTINCT kind FROM operations WHERE resource_id=$1
             AND kind IN ('create','pause','resume') AND state IN ('pending','running')
             UNION ALL SELECT 'standby' FROM sandbox_pool_slots
             WHERE sandbox_id=$1 AND claimed_at IS NULL",
        )
        .bind(id.to_string())
        .fetch_all(&mut *conn)
        .await
        .map_err(db)?;
        let mut pending = PendingLifecycleOperations::default();
        let mut standby = false;
        for kind in kinds {
            match kind.as_str() {
                "create" => pending.create = true,
                "pause" => pending.pause = true,
                "resume" => pending.resume = true,
                "standby" => standby = true,
                _ => return Err(internal()),
            }
        }
        Ok((pending, standby))
    }

    pub async fn finish_operations(
        &self,
        id: Uuid,
        kind: &str,
        state: OperationState,
        error: Option<ApiError>,
    ) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let stored = sandbox_row(
            &sqlx::query("SELECT * FROM sandboxes WHERE id=$1")
                .bind(id.to_string())
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?,
        )?;
        let sandbox = &stored.sandbox;
        if state == OperationState::Succeeded
            && !match kind {
                "create" => {
                    stored.ever_running
                        && matches!(sandbox.state, SandboxState::Running | SandboxState::Paused)
                }
                "resume" => sandbox.state == SandboxState::Running,
                "pause" => sandbox.state == SandboxState::Paused,
                "terminate" => sandbox.cleanup == CleanupState::Complete,
                "network_profile_probe" => {
                    stored.ever_running
                        && sandbox.state == SandboxState::Terminated
                        && sandbox.cleanup == CleanupState::Complete
                }
                _ => false,
            }
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "operation success lacks the required observation",
            ));
        }
        let rows = sqlx::query("SELECT payload FROM operations WHERE resource_id=$1 AND kind=$2 AND state IN('pending','running')").bind(id.to_string()).bind(kind).fetch_all(&mut *tx).await.map_err(db)?;
        for row in rows {
            let mut operation: Operation = decode(row.try_get("payload").map_err(db)?)?;
            operation.state = state;
            operation.error = error.clone();
            operation.finished_at = state.is_terminal().then(Utc::now);
            sqlx::query("UPDATE operations SET state=$1,payload=$2 WHERE id=$3")
                .bind(tag(&state)?)
                .bind(encode(&operation)?)
                .bind(operation.id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        tx.commit().await.map_err(db)?;
        Ok(())
    }
}
