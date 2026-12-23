//! Claim logical sandboxes before issuing any runtime operations. A caller's
//! idempotency key stays consumed after deletion, so an old retry cannot create
//! another sandbox or start a new generation.
use super::*;

impl Store {
    /// Extend only a running KubeVirt VM whose deadline the control store
    /// owns. Never mutate an immutable Pod or a host watchdog's contract.
    /// Replaying the same expected deadline cannot extend the lease twice.
    pub async fn renew_vm(
        &self,
        scope: &crate::capacity::Scope,
        sid: Uuid,
        generation: u64,
        expected: chrono::DateTime<Utc>,
        seconds: u64,
        runtime_max: u64,
    ) -> Result<chrono::DateTime<Utc>, ApiError> {
        use goldenhoop_protocol::{
            capacity::{MAX_TTL, Metric, limit},
            qemu,
        };
        self.development_catalog()?;
        let changed = || ApiError::new(ErrorCode::Conflict, "Running desktop or deadline changed");
        if !(60..=MAX_TTL).contains(&seconds) || generation == 0 {
            return Err(changed());
        }
        let mut tx = self.begin_write().await?;
        let row = sqlx::query("SELECT * FROM sandboxes WHERE id=$1")
            .bind(sid.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?
            .ok_or_else(changed)?;
        let mut run = sandbox_row(&row)?.sandbox;
        let registered = crate::capacity::read::<crate::capacity::Scope>(
            &mut tx,
            &format!("capacity-run.{sid}"),
        )
        .await?;
        if registered.as_ref() != Some(scope)
            || qemu::version(&scope.template).is_none()
            || !matches!(run.profile.as_str(), qemu::CONSOLE | qemu::MANAGED)
            || run.id != sid
            || run.state != SandboxState::Running
            || run.desired_state != DesiredState::Running
            || run.cleanup != CleanupState::Pending
            || run.expires_at <= Utc::now() + chrono::Duration::seconds(5)
        {
            return Err(changed());
        }
        let target = expected
            .checked_add_signed(chrono::Duration::seconds(seconds as i64))
            .ok_or_else(changed)?;
        let raw: String = sqlx::query_scalar(
            "SELECT record FROM workspaces WHERE owner=$1 AND id=$2 AND sandbox=$3 FOR UPDATE",
        )
        .bind(scope.owner.to_string())
        .bind(scope.project.to_string())
        .bind(sid.to_string())
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?
        .ok_or_else(changed)?;
        let mut w: serde_json::Value = decode(&raw)?;
        if w["generation"].as_u64() != Some(generation)
            || w["ready"] != true
            || !w["retiring"].is_null()
            || w["id"] != scope.project.to_string()
            || w["owner"] != scope.owner.to_string()
            || w["sandbox"] != sid.to_string()
            || w["settings"]["environment"] != scope.template
            || !w["warm_pool"].is_null()
            || !w["pending_disk"].is_null()
        {
            return Err(changed());
        }
        if run.expires_at == target {
            return Ok(target);
        }
        if run.expires_at != expected {
            return Err(changed());
        }
        let budget = crate::capacity::budget(&mut tx).await?;
        let caps = budget.effective(scope.owner, &scope.template);
        let max = limit(&caps, Metric::TtlSeconds, MAX_TTL)
            .min(MAX_TTL)
            .min(runtime_max);
        if target > run.created_at + chrono::Duration::seconds(max as i64) {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "Maximum run lifetime reached",
            ));
        }
        run.expires_at = target;
        w["expires_at"] = serde_json::json!(target);
        if sqlx::query("UPDATE sandboxes SET payload=$1 WHERE id=$2 AND desired='running' AND state='running' AND cleanup='pending'")
            .bind(encode(&run)?).bind(sid.to_string()).execute(&mut *tx).await.map_err(db)?.rows_affected()!=1{return Err(changed())}
        if sqlx::query(
            "UPDATE workspaces SET record=$1 WHERE owner=$2 AND id=$3 AND sandbox=$4 AND record=$5",
        )
        .bind(encode(&w)?)
        .bind(scope.owner.to_string())
        .bind(scope.project.to_string())
        .bind(sid.to_string())
        .bind(raw)
        .execute(&mut *tx)
        .await
        .map_err(db)?
        .rows_affected()
            != 1
        {
            return Err(changed());
        }
        tx.commit().await.map_err(db)?;
        Ok(target)
    }
    /// Atomically create the durable identity and reserve one owner-scoped key.
    /// An exact replay returns the original ID even after its record is removed.
    /// No runtime or quota is acquired by this call.
    pub async fn claim_workspace(
        &self,
        owner: Uuid,
        id: Uuid,
        name: &str,
        record: &str,
        key: &str,
        digest: &str,
    ) -> Result<Uuid, ApiError> {
        self.development_catalog()?;
        let mut tx = self.begin_write().await?;
        if let Some(original) =
            reserve(&mut tx, &format!("launch:{owner}"), key, digest, id).await?
        {
            return Ok(original);
        }
        // Transient workspaces do not retain project revisions. Release only
        // their descriptors after the original sandbox confirms cleanup.
        sqlx::query(
            "DELETE FROM workspaces w WHERE owner=$1
            AND w.record::jsonb->'settings'->>'temporary'='true'
            AND (w.record::jsonb->>'expires_at')::timestamptz < clock_timestamp()-interval '2 minutes'
            AND EXISTS(SELECT 1 FROM sandboxes b WHERE b.id=w.sandbox AND b.cleanup='complete')",
        )
        .bind(owner.to_string())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        let template = crate::capacity::template_name(record)?;
        crate::capacity::check_project(&mut tx, owner, &template, true, 0, 0).await?;
        let inserted=sqlx::query("INSERT INTO workspaces(id,owner,name,record) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
            .bind(id.to_string()).bind(owner.to_string()).bind(name).bind(record)
            .execute(&mut *tx).await.map_err(db)?;
        if inserted.rows_affected() != 1 {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "sandbox name is already in use",
            ));
        }
        tx.commit().await.map_err(db)?;
        Ok(id)
    }
}

use goldenhoop_protocol::SandboxPreset;

impl Store {
    /// Read private and installation-wide presets without exposing another
    /// member's private namespace. With an ID, return retained versions latest first.
    pub async fn sandbox_presets(
        &self,
        owner: Uuid,
        id: Option<Uuid>,
    ) -> Result<Vec<SandboxPreset>, ApiError> {
        self.development_catalog()?;
        let rows:Vec<String>=match id {
            Some(id)=>sqlx::query_scalar("SELECT h.payload FROM sandbox_preset_history h
                JOIN sandbox_presets s ON s.id=h.id WHERE s.owner IN ($1,'team') AND h.id=$2
                ORDER BY h.version DESC")
                    .bind(owner.to_string()).bind(id.to_string()).fetch_all(&self.pool).await,
            None=>sqlx::query_scalar("SELECT payload FROM sandbox_presets WHERE owner IN ($1,'team') ORDER BY owner,name")
                    .bind(owner.to_string()).fetch_all(&self.pool).await,
        }.map_err(db)?;
        rows.iter().map(|value| decode(value)).collect()
    }

    /// Publish a checked, non-secret definition, with explicit authorization
    /// for team updates supplied by the caller. Retain revisions according to resource policy.
    pub async fn publish_sandbox_preset(
        &self,
        owner: Uuid,
        team_access: bool,
        preset: &SandboxPreset,
    ) -> Result<(), ApiError> {
        self.development_catalog()?;
        if preset.team && !team_access {
            return Err(ApiError::new(
                ErrorCode::Forbidden,
                "team template management requires template permission",
            ));
        }
        let payload = serde_json::to_string(preset).map_err(|_| internal())?;
        if preset.version <= 0
            || preset.id.is_nil()
            || !preset.definition.connections.is_empty()
            || payload.len() > 131072
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "invalid preset definition",
            ));
        }
        let namespace = if preset.team {
            "team".to_owned()
        } else {
            owner.to_string()
        };
        let id = preset.id.to_string();
        let mut tx = self.begin_write().await?;
        let keep = crate::capacity::check_preset(&mut tx, owner, &namespace, preset).await?;
        let updated = if preset.version == 1 {
            sqlx::query(
                "INSERT INTO sandbox_presets(id,owner,name,version,payload)
                VALUES($1,$2,$3,1,$4) ON CONFLICT DO NOTHING",
            )
            .bind(&id)
            .bind(&namespace)
            .bind(&preset.name)
            .bind(&payload)
            .execute(&mut *tx)
            .await
        } else {
            sqlx::query(
                "UPDATE sandbox_presets SET version=version+1,payload=$1
                WHERE owner=$2 AND id=$3 AND version=$4 AND name=$5",
            )
            .bind(&payload)
            .bind(&namespace)
            .bind(&id)
            .bind(preset.version - 1)
            .bind(&preset.name)
            .execute(&mut *tx)
            .await
        }
        .map_err(db)?;
        if updated.rows_affected() != 1 {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "name or version is no longer available",
            ));
        }
        sqlx::query("INSERT INTO sandbox_preset_history(id,version,payload) VALUES($1,$2,$3)")
            .bind(&id)
            .bind(preset.version)
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        sqlx::query("DELETE FROM sandbox_preset_history WHERE id=$1 AND version<=$2")
            .bind(id)
            .bind(preset.version - keep)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)
    }

    /// Delete the full version history only if the caller still has permission
    /// and the latest version has not changed since the review.
    pub async fn remove_sandbox_preset(
        &self,
        owner: Uuid,
        team_access: bool,
        id: Uuid,
        version: i64,
    ) -> Result<(), ApiError> {
        self.development_catalog()?;
        let mut tx = self.begin_write().await?;
        let result = sqlx::query(
            "DELETE FROM sandbox_presets WHERE id=$1 AND version=$2 AND owner IN ($3,$4)",
        )
        .bind(id.to_string())
        .bind(version)
        .bind(owner.to_string())
        .bind(if team_access { "team" } else { "" })
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        if result.rows_affected() != 1 {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "preset unavailable or version changed",
            ));
        }
        tx.commit().await.map_err(db)
    }
}

use goldenhoop_credentials::{Sealed, VaultKey};
use goldenhoop_protocol::SandboxConnection;
use zeroize::Zeroizing;
impl Store {
    /// Store an immutable personal service credential. An authenticated
    /// envelope includes the public target, owner, installation, and ID.
    /// Rotation creates a new ID and requires an explicit rebind.
    pub async fn add_sandbox_connection(
        &self,
        key: &VaultKey,
        owner: Uuid,
        record: &SandboxConnection,
        secret: &str,
    ) -> Result<(), ApiError> {
        self.development_catalog()?;
        self.verify_vault_key(key).await?;
        let plaintext =
            Zeroizing::new(serde_json::to_vec(&(record, secret)).map_err(|_| internal())?);
        let sealed = key.seal(self.installation_id(), owner, record.id, 1, &plaintext)?;
        let payload = serde_json::to_string(record).map_err(|_| internal())?;
        let sealed = serde_json::to_string(&sealed).map_err(|_| internal())?;
        if record.id.is_nil() || payload.len() > 8192 || sealed.len() > 65536 || secret.is_empty() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "invalid service connection",
            ));
        }
        let mut tx = self.begin_write().await?;
        crate::capacity::check_connection(&mut tx, owner).await?;
        let inserted=sqlx::query("INSERT INTO sandbox_connections(id,owner,name,metadata,sealed) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING")
            .bind(record.id.to_string()).bind(owner.to_string()).bind(&record.name).bind(payload)
            .bind(sealed).execute(&mut *tx).await.map_err(db)?;
        if inserted.rows_affected() != 1 {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "service connection already exists",
            ));
        }
        tx.commit().await.map_err(db)
    }

    /// List only display metadata. Even the bootstrap token cannot retrieve
    /// the stored value or enumerate connections owned by another key.
    pub async fn sandbox_connections(
        &self,
        owner: Uuid,
    ) -> Result<Vec<SandboxConnection>, ApiError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT metadata FROM sandbox_connections WHERE owner=$1 ORDER BY name",
        )
        .bind(owner.to_string())
        .fetch_all(&self.development_catalog()?)
        .await
        .map_err(db)?;
        rows.iter().map(|row| decode(row)).collect()
    }

    /// Recheck the public target and live network revision before dispatch
    /// and throughout streaming. Revocation does not rely on a process cache.
    pub async fn sandbox_connection_target(
        &self,
        owner: Uuid,
        sandbox: Uuid,
        id: Uuid,
    ) -> Result<(SandboxConnection, u64), ApiError> {
        let row=sqlx::query("SELECT c.metadata,COALESCE(w.record::jsonb->>'network_revision','0') AS revision
            FROM sandbox_connections c JOIN workspaces w ON w.owner=c.owner
            WHERE c.id=$1 AND c.owner=$2 AND w.sandbox=$3 AND w.record::jsonb->>'ready'='true'
            AND EXISTS (SELECT 1 FROM jsonb_each_text(w.record::jsonb->'settings'->'connections') t WHERE t.value=c.id)")
            .bind(id.to_string()).bind(owner.to_string()).bind(sandbox.to_string())
            .fetch_optional(&self.development_catalog()?).await.map_err(db)?
            .ok_or_else(||not_found("service connection"))?;
        let metadata: SandboxConnection = decode(row.try_get("metadata").map_err(db)?)?;
        let revision: &str = row.try_get("revision").map_err(db)?;
        if metadata.id != id {
            return Err(internal());
        }
        Ok((metadata, revision.parse().map_err(|_| internal())?))
    }

    /// Called only by the trusted proxy. The durable workspace itself must
    /// still authorize this reference for this exact running incarnation.
    pub async fn resolve_sandbox_connection(
        &self,
        key: &VaultKey,
        owner: Uuid,
        sandbox: Uuid,
        id: Uuid,
    ) -> Result<(SandboxConnection, Zeroizing<String>), ApiError> {
        let row=sqlx::query("SELECT c.metadata,c.sealed FROM sandbox_connections c
            JOIN workspaces w ON w.owner=c.owner WHERE c.id=$1 AND c.owner=$2 AND w.sandbox=$3
            AND w.record::jsonb->>'ready'='true'
            AND EXISTS (SELECT 1 FROM jsonb_each_text(w.record::jsonb->'settings'->'connections') t WHERE t.value=c.id)")
            .bind(id.to_string()).bind(owner.to_string()).bind(sandbox.to_string())
            .fetch_optional(&self.development_catalog()?).await.map_err(db)?
            .ok_or_else(||not_found("service connection"))?;
        let sealed: Sealed = decode(row.try_get("sealed").map_err(db)?)?;
        let public: SandboxConnection = decode(row.try_get("metadata").map_err(db)?)?;
        let bytes = key.unseal(self.installation_id(), owner, id, 1, &sealed)?;
        let (private, secret): (SandboxConnection, String) =
            serde_json::from_slice(&bytes).map_err(|_| internal())?;
        let secret = Zeroizing::new(secret);
        if private != public || private.id != id {
            return Err(ApiError::new(
                ErrorCode::Forbidden,
                "service connection target changed",
            ));
        }
        Ok((private, secret))
    }

    /// Remove a connection for all future requests, including commands already running.
    pub async fn revoke_sandbox_connection(&self, owner: Uuid, id: Uuid) -> Result<(), ApiError> {
        self.development_catalog()?;
        let mut tx = self.begin_write().await?;
        let deleted = sqlx::query("DELETE FROM sandbox_connections WHERE owner=$1 AND id=$2")
            .bind(owner.to_string())
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        if deleted.rows_affected() != 1 {
            return Err(not_found("service connection"));
        }
        tx.commit().await.map_err(db)
    }
}

impl Store {
    /// Copy an already saved and owned archive. Lock and revalidate the
    /// immutable digest, budget and destination in one transaction. Copy
    /// entirely inside PostgreSQL so a clone does not require another
    /// archive-sized allocation in the API.
    pub async fn clone_workspace(
        &self,
        owner: Uuid,
        source: Uuid,
        target: Uuid,
        spec: &goldenhoop_protocol::CloneSandbox,
        record: &str,
        key: &str,
    ) -> Result<Uuid, ApiError> {
        self.development_catalog()?;
        let mut tx = self.begin_write().await?;
        let signature = fingerprint(&(source, spec))?;
        if let Some(original) =
            reserve(&mut tx, &format!("clone:{owner}"), key, &signature, target).await?
        {
            return Ok(original);
        }
        let namespace = owner.to_string();
        sqlx::query("LOCK TABLE revisions IN SHARE ROW EXCLUSIVE MODE")
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let size:Option<i64>=sqlx::query_scalar("SELECT CAST(length(r.archive) AS BIGINT) FROM revisions r JOIN workspaces w ON r.id=w.id
            WHERE w.id=$1 AND w.owner=$2 AND r.version=$3 AND r.sha=$4 AND encode(sha256(r.archive),'hex')=r.sha")
            .bind(source.to_string()).bind(&namespace).bind(spec.version).bind(&spec.sha256).fetch_optional(&mut *tx).await.map_err(db)?;
        let size = size.ok_or_else(|| not_found("saved version"))?;
        let template = crate::capacity::template_name(record)?;
        crate::capacity::check_project(&mut tx, owner, &template, true, size as u64, 0).await?;
        let target_id = target.to_string();
        let inserted=sqlx::query("INSERT INTO workspaces(id,owner,name,record) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING")
            .bind(&target_id).bind(&namespace).bind(&spec.name).bind(record).execute(&mut *tx).await.map_err(db)?;
        if inserted.rows_affected() != 1 {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "sandbox name already used",
            ));
        }
        let copy=sqlx::query("INSERT INTO revisions(id,version,sha,created,archive)
            SELECT w.id,1,r.sha,w.record::jsonb->>'saved_at',r.archive FROM workspaces w, revisions r
            WHERE w.id=$1 AND r.id=$2 AND r.version=$3 AND r.sha=$4")
            .bind(target_id).bind(source.to_string()).bind(spec.version).bind(&spec.sha256).execute(&mut *tx).await.map_err(db)?;
        if copy.rows_affected() != 1 {
            return Err(internal());
        }
        tx.commit().await.map_err(db)?;
        Ok(target)
    }
}

/// Administrative changes to the development proxy are serialized with
/// other control mutations and audited before any live connection changes.
impl Store {
    /// Persist exact JSON selected by the caller after validating every
    /// hostname and verifying the input revision. A concurrent edit fails.
    pub async fn update_software_sources(
        &self,
        previous: u64,
        record: &str,
    ) -> Result<(), ApiError> {
        self.development_catalog()?;
        let mut tx = self.begin_write().await?;
        let current: Option<String> =
            sqlx::query_scalar("SELECT value FROM meta WHERE key='workbench.software-sources'")
                .fetch_optional(&mut *tx)
                .await
                .map_err(db)?;
        let expected = match current {
            None => 0,
            Some(old) => {
                serde_json::from_str::<serde_json::Value>(&old).map_err(|_| internal())?["revision"]
                    .as_u64()
                    .ok_or_else(internal)?
            }
        };
        if previous != expected {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "software source list changed",
            ));
        }
        let next = serde_json::from_str::<serde_json::Value>(record).map_err(|_| internal())?;
        if next["revision"].as_u64() != previous.checked_add(1) || previous == u64::MAX {
            return Err(internal());
        }
        sqlx::query("INSERT INTO meta(key,value) VALUES('workbench.software-sources',$1) ON CONFLICT(key) DO UPDATE SET value=excluded.value")
            .bind(record).execute(&mut *tx).await.map_err(db)?;
        let event = AuditEvent {
            actor: AuditActor::Bootstrap,
            key_id: None,
            request_id: Some(Uuid::new_v4()),
            target_id: Some(self.installation_id()),
            sandbox_id: None,
            action: AuditAction::Network,
            phase: AuditPhase::Observed,
            http_status: Some(200),
        };
        sqlx::query("INSERT INTO audit(event) VALUES($1)")
            .bind(encode(&event)?)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)
    }
}
