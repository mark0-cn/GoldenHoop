//! Paired identities and access keys. A pairing ID never authorizes anything.
//! Only an administrator can turn a confirmed device verifier into a key.
use super::*;

/// A stable agent principal delegates a single project. Its rotating key is
/// additionally restricted to one actual running instance at a time.
#[derive(Clone, Serialize, Deserialize)]
pub struct AgentGrant {
    pub agent_id: Uuid,
    pub key_id: Uuid,
    pub owner: Uuid,
    pub name: String,
    pub logical_id: Uuid,
    pub sandbox_id: Option<Uuid>,
    pub generation: u64,
    pub policy: AgentPolicy,
    pub online: bool,
    pub expires_at: DateTime<Utc>,
    pub pair_until: DateTime<Utc>,
    pub replaces: Option<Uuid>,
    pub approved_at: Option<DateTime<Utc>>,
    pub last_seen: Option<DateTime<Utc>>,
    pub client: Option<String>,
    pub runs: u32,
}
#[derive(Serialize, Deserialize)]
struct Record {
    grant: AgentGrant,
    verifier: Option<[u8; 32]>,
    revision: u64,
}
fn name(id: Uuid) -> String {
    format!("agent-grant-v1.{id}")
}
fn stale() -> ApiError {
    ApiError::new(ErrorCode::Conflict, "Pairing or sandbox generation changed")
}
fn denied() -> ApiError {
    ApiError::new(
        ErrorCode::Forbidden,
        "Agent grant is not active for this project",
    )
}
fn confirmation(bytes: [u8; 32]) -> String {
    format!("{:x}", Sha256::digest(bytes))[..12].to_owned()
}
async fn load(tx: &mut MetadataTx<'_>, id: Uuid) -> Result<Record, ApiError> {
    let raw: String = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
        .bind(name(id))
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?
        .ok_or_else(denied)?;
    let record: Record = decode(&raw)?;
    if record.grant.key_id != id {
        return Err(internal());
    }
    Ok(record)
}
async fn put(tx: &mut MetadataTx<'_>, r: &mut Record) -> Result<(), ApiError> {
    r.revision = r.revision.checked_add(1).ok_or_else(internal)?;
    sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT(key) DO UPDATE SET value=excluded.value")
        .bind(name(r.grant.key_id)).bind(encode(r)?).execute(&mut **tx).await.map_err(db)?;
    Ok(())
}
async fn key(tx: &mut MetadataTx<'_>, id: Uuid) -> Result<ApiKey, ApiError> {
    let raw: String = sqlx::query_scalar("SELECT payload FROM api_keys WHERE id=$1")
        .bind(id.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?
        .ok_or_else(denied)?;
    let k: ApiKey = decode(&raw)?;
    if k.id != id || k.revoked_at.is_some() || k.expires_at <= Utc::now() {
        return Err(denied());
    }
    Ok(k)
}
async fn update_key(tx: &mut MetadataTx<'_>, k: &ApiKey) -> Result<(), ApiError> {
    sqlx::query("UPDATE api_keys SET payload=$1 WHERE id=$2")
        .bind(encode(k)?)
        .bind(k.id.to_string())
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    Ok(())
}
fn resources(sid: Option<Uuid>) -> KeyResources {
    KeyResources::Sandboxes(sid.into_iter().collect())
}

impl Store {
    /// Reserve a short-lived device request. Replacing a key retains the original
    /// identity, project, policy, expiration and budget until approval.
    pub async fn begin_agent_pair(&self, mut grant: AgentGrant) -> Result<AgentGrant, ApiError> {
        let now = Utc::now();
        if grant.owner.is_nil()
            || grant.logical_id.is_nil()
            || !grant.policy.valid()
            || grant.name.trim().is_empty()
            || grant.name.len() > 80
            || grant.name.chars().any(char::is_control)
            || grant.expires_at <= now
            || grant.expires_at > now + chrono::Duration::days(30)
        {
            return Err(stale());
        }
        let mut tx = self.begin_write().await?;
        grant.agent_id = Uuid::new_v4();
        grant.key_id = Uuid::new_v4();
        grant.approved_at = None;
        grant.last_seen = None;
        grant.client = None;
        grant.runs = 0;
        if let Some(id) = grant.replaces {
            let old = load(&mut tx, id).await?.grant;
            key(&mut tx, id).await?;
            if old.owner != grant.owner
                || old.logical_id != grant.logical_id
                || old.policy != grant.policy
                || old.sandbox_id != grant.sandbox_id
                || old.generation != grant.generation
                || old.online != grant.online
            {
                return Err(denied());
            }
            grant.agent_id = old.agent_id;
            grant.runs = old.runs;
            grant.expires_at = old.expires_at;
            grant.name = old.name;
        }
        grant.pair_until = (now + chrono::Duration::minutes(10)).min(grant.expires_at);
        let mut r = Record {
            grant,
            verifier: None,
            revision: 0,
        };
        put(&mut tx, &mut r).await?;
        tx.commit().await.map_err(db)?;
        Ok(r.grant)
    }

    /// Bind one verifier to a pending request. A repeated claim cannot replace
    /// the first device. Never expose this digest through a public read.
    pub async fn claim_agent_pair(&self, id: Uuid, verifier: [u8; 32]) -> Result<String, ApiError> {
        let mut tx = self.begin_write().await?;
        let mut r = load(&mut tx, id).await?;
        if r.grant.approved_at.is_some()
            || r.grant.pair_until <= Utc::now()
            || r.verifier.is_some_and(|v| v != verifier)
        {
            return Err(denied());
        }
        r.verifier = Some(verifier);
        put(&mut tx, &mut r).await?;
        tx.commit().await.map_err(db)?;
        Ok(confirmation(verifier))
    }

    /// Administrative inspection. Public pairing codes are for comparing the
    /// client and console screens. They cannot be exchanged for credentials.
    pub async fn agent_grants(
        &self,
        owner: Uuid,
    ) -> Result<Vec<(AgentGrant, Option<String>, bool)>, ApiError> {
        let rows:Vec<(String,Option<String>)>=sqlx::query_as(
            "SELECT m.value,k.payload FROM meta m LEFT JOIN api_keys k ON m.key='agent-grant-v1.' || k.id WHERE m.key LIKE 'agent-grant-v1.%'")
            .fetch_all(&self.pool).await.map_err(db)?;
        let mut result = vec![];
        for (raw, payload) in rows {
            let r: Record = decode(&raw)?;
            if r.grant.owner != owner
                || (r.grant.approved_at.is_none() && r.grant.pair_until <= Utc::now())
            {
                continue;
            }
            let revoked = match payload {
                Some(s) => decode::<ApiKey>(&s)?.revoked_at.is_some(),
                None => r.grant.approved_at.is_some(),
            };
            result.push((r.grant, r.verifier.map(confirmation), revoked));
        }
        result.sort_by_key(|(g, _, _)| std::cmp::Reverse(g.pair_until));
        Ok(result)
    }

    /// Recheck ownership and current generation at the caller before approval.
    /// Both sides of a credential rotation commit in one admission transaction.
    pub async fn approve_agent(
        &self,
        id: Uuid,
        owner: Uuid,
        code: &str,
        request: Uuid,
    ) -> Result<AgentGrant, ApiError> {
        let mut tx = self.begin_write().await?;
        let mut r = load(&mut tx, id).await?;
        let now = Utc::now();
        let verifier = r.verifier.take().ok_or_else(denied)?;
        let g = &mut r.grant;
        if g.owner != owner
            || g.approved_at.is_some()
            || g.pair_until <= now
            || confirmation(verifier) != code
        {
            return Err(denied());
        }
        if let Some(old) = g.replaces {
            let mut k = key(&mut tx, old).await?;
            let before = load(&mut tx, old).await?.grant;
            if before.agent_id != g.agent_id
                || before.owner != g.owner
                || before.logical_id != g.logical_id
                || before.sandbox_id != g.sandbox_id
                || before.generation != g.generation
                || before.policy != g.policy
            {
                return Err(stale());
            }
            g.runs = before.runs;
            k.revoked_at = Some(now);
            update_key(&mut tx, &k).await?;
            audit(&mut tx, &key_event(old, request, AuditPhase::Revoked)).await?;
        }
        g.approved_at = Some(now);
        let k = ApiKey {
            id,
            permissions: g.policy.permissions(g.online),
            resources: resources(g.sandbox_id),
            created_at: now,
            expires_at: g.expires_at,
            revoked_at: None,
        };
        sqlx::query("INSERT INTO api_keys(id,verifier,payload) VALUES($1,$2,$3)")
            .bind(id.to_string())
            .bind(verifier.as_slice())
            .bind(encode(&k)?)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        put(&mut tx, &mut r).await?;
        audit(&mut tx, &key_event(id, request, AuditPhase::Created)).await?;
        tx.commit().await.map_err(db)?;
        Ok(r.grant)
    }

    /// Cancel an invitation or revoke one approved client without affecting siblings.
    pub async fn disconnect_agent(&self, owner: Uuid, id: Uuid) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let r = load(&mut tx, id).await?;
        if r.grant.owner != owner {
            return Err(denied());
        }
        if r.grant.approved_at.is_none() {
            sqlx::query("DELETE FROM meta WHERE key=$1")
                .bind(name(id))
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        } else {
            let mut k = key(&mut tx, id).await?;
            k.revoked_at = Some(Utc::now());
            update_key(&mut tx, &k).await?;
            audit(&mut tx, &key_event(id, Uuid::new_v4(), AuditPhase::Revoked)).await?;
        }
        tx.commit().await.map_err(db)?;
        Ok(())
    }

    pub async fn agent_grant(&self, id: Uuid) -> Result<AgentGrant, ApiError> {
        let raw: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
            .bind(name(id))
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        let r: Record = decode(&raw.ok_or_else(denied)?)?;
        if r.grant.key_id != id || r.grant.approved_at.is_none() || r.grant.expires_at <= Utc::now()
        {
            return Err(denied());
        }
        let k = self.api_key(id).await?;
        if k.revoked_at.is_some()
            || k.expires_at <= Utc::now()
            || k.resources != resources(r.grant.sandbox_id)
        {
            return Err(denied());
        }
        Ok(r.grant)
    }

    /// Refresh the device observation. Only an explicit follow grant may move
    /// the existing key to a subsequent generation of the very same project.
    pub async fn touch_agent(
        &self,
        old: &AgentGrant,
        run: Option<Uuid>,
        generation: u64,
        client: &str,
    ) -> Result<AgentGrant, ApiError> {
        let mut tx = self.begin_write().await?;
        let mut r = load(&mut tx, old.key_id).await?;
        let g = &mut r.grant;
        let mut k = key(&mut tx, old.key_id).await?;
        if (g.generation, g.sandbox_id, g.logical_id, g.agent_id)
            != (old.generation, old.sandbox_id, old.logical_id, old.agent_id)
        {
            return Err(stale());
        }
        if (run, generation) != (g.sandbox_id, g.generation) {
            if !g.policy.wake
                || generation < g.generation
                || run.is_none()
                || (generation == g.generation && g.sandbox_id.is_some())
            {
                return Err(stale());
            }
            g.sandbox_id = run;
            g.generation = generation;
            k.resources = resources(run);
            update_key(&mut tx, &k).await?;
        }
        g.client = Some(client.to_owned());
        g.last_seen = Some(Utc::now());
        put(&mut tx, &mut r).await?;
        tx.commit().await.map_err(db)?;
        Ok(r.grant)
    }

    /// Charge distinct idempotency keys before accepting work. A replay does
    /// not consume a second unit and a failed attempt remains charged.
    pub async fn admit_agent_run(
        &self,
        id: Uuid,
        sid: Uuid,
        route: &str,
        request: &str,
    ) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let mut r = load(&mut tx, id).await?;
        key(&mut tx, id).await?;
        let g = &mut r.grant;
        if g.sandbox_id != Some(sid) || g.policy.role == AgentRole::Viewer {
            return Err(denied());
        }
        if g.policy.max_runs > 0 {
            if route == "jobs" {
                return Err(denied());
            }
            let label = format!(
                "agent-run-v1.{}.{:x}",
                g.agent_id,
                Sha256::digest(format!("{sid}/{route}/{request}"))
            );
            let added = sqlx::query(
                "INSERT INTO meta(key,value) VALUES($1,'1') ON CONFLICT(key) DO NOTHING",
            )
            .bind(label)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
            if added.rows_affected() > 0 {
                if g.runs >= g.policy.max_runs {
                    return Err(ApiError::new(
                        ErrorCode::QuotaExceeded,
                        "Agent command budget exhausted",
                    ));
                }
                g.runs += 1;
                put(&mut tx, &mut r).await?;
            }
        }
        tx.commit().await.map_err(db)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grant(owner: Uuid) -> AgentGrant {
        let now = Utc::now();
        AgentGrant {
            agent_id: Uuid::nil(),
            key_id: Uuid::nil(),
            owner,
            name: "pair".into(),
            logical_id: Uuid::new_v4(),
            sandbox_id: Some(Uuid::new_v4()),
            generation: 1,
            policy: AgentPolicy {
                role: AgentRole::Developer,
                save: true,
                auto_save: false,
                wake: true,
                power: false,
                network: false,
                delete: false,
                max_runs: 2,
            },
            online: false,
            expires_at: now + chrono::Duration::days(7),
            pair_until: now,
            replaces: None,
            approved_at: None,
            last_seen: None,
            client: None,
            runs: 0,
        }
    }
    fn secret(id: Uuid) -> String {
        format!(
            "gha_{}.{}{}",
            id.simple(),
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        )
    }

    #[tokio::test]
    async fn verifier_approval_replay_rotation_and_revocation_are_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test.db");
        let s = Store::open(&file).await.unwrap();
        let owner = s.installation_id();
        let p = s.begin_agent_pair(grant(owner)).await.unwrap();
        let token = secret(p.key_id);
        let hash = Sha256::digest(token.as_bytes()).into();
        let code = s.claim_agent_pair(p.key_id, hash).await.unwrap();
        assert!(s.claim_agent_pair(p.key_id, [7; 32]).await.is_err());
        assert!(s.authenticate_api_key(&token).await.is_err());
        assert!(
            s.approve_agent(p.key_id, Uuid::new_v4(), &code, Uuid::new_v4())
                .await
                .is_err()
        );
        assert!(
            s.approve_agent(p.key_id, owner, "bad", Uuid::new_v4())
                .await
                .is_err()
        );
        let a = s
            .approve_agent(p.key_id, owner, &code, Uuid::new_v4())
            .await
            .unwrap();
        assert!(
            s.approve_agent(p.key_id, owner, &code, Uuid::new_v4())
                .await
                .is_err()
        );
        let first = a.sandbox_id.unwrap();
        let k = s.authenticate_api_key(&token).await.unwrap();
        assert!(k.resources.permits(first) && !k.resources.permits(Uuid::new_v4()));
        assert!(!k.permissions.contains(&KeyPermission::Network));
        assert!(
            s.admit_agent_run(k.id, Uuid::new_v4(), "commands", "one")
                .await
                .is_err()
        );
        for _ in 0..2 {
            s.admit_agent_run(k.id, first, "commands", "one")
                .await
                .unwrap()
        }
        let next = Uuid::new_v4();
        assert!(s.touch_agent(&a, Some(next), 1, "mcp").await.is_err());
        let mut changed = s.touch_agent(&a, Some(next), 2, "mcp").await.unwrap();
        assert!(s.touch_agent(&a, Some(first), 3, "mcp").await.is_err());
        assert_eq!(changed.runs, 1);
        changed.replaces = Some(k.id);
        let replacement = s.begin_agent_pair(changed).await.unwrap();
        let second = secret(replacement.key_id);
        let code = s
            .claim_agent_pair(replacement.key_id, Sha256::digest(second.as_bytes()).into())
            .await
            .unwrap();
        assert!(s.authenticate_api_key(&token).await.is_ok());
        let active = s
            .approve_agent(replacement.key_id, owner, &code, Uuid::new_v4())
            .await
            .unwrap();
        assert_eq!(active.agent_id, a.agent_id);
        assert_eq!(active.expires_at, a.expires_at);
        s.close().await;
        let s = Store::open(&file).await.unwrap();
        assert!(s.authenticate_api_key(&token).await.is_err());
        let k = s.authenticate_api_key(&second).await.unwrap();
        assert!(!k.resources.permits(first) && k.resources.permits(next));
        s.admit_agent_run(k.id, next, "commands", "two")
            .await
            .unwrap();
        assert!(
            s.admit_agent_run(k.id, next, "commands", "three")
                .await
                .is_err()
        );
        assert!(s.disconnect_agent(Uuid::new_v4(), k.id).await.is_err());
        s.disconnect_agent(owner, k.id).await.unwrap();
        assert!(s.authenticate_api_key(&second).await.is_err());
        s.close().await;
    }
    #[tokio::test]
    async fn ordinary_key_rotation_preserves_owner_and_never_enlarges_scope() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("test.db")).await.unwrap();
        let old = s
            .issue_api_key(
                &CreateApiKey {
                    permissions: [KeyPermission::Read].into(),
                    resources: KeyResources::All,
                    expires_at: Utc::now() + chrono::Duration::hours(4),
                },
                Uuid::new_v4(),
            )
            .await
            .unwrap();
        let actor = s.workspace_principal(old.key.id).await.unwrap();
        assert_ne!(actor, old.key.id);
        let next = s
            .rotate_project_key(old.key.id, Uuid::new_v4())
            .await
            .unwrap();
        assert_eq!(s.workspace_principal(next.key.id).await.unwrap(), actor);
        assert_eq!(next.key.expires_at, old.key.expires_at);
        assert!(s.authenticate_api_key(&old.token).await.is_err());
        assert_eq!(
            s.authenticate_api_key(&next.token)
                .await
                .unwrap()
                .permissions,
            old.key.permissions
        );
        assert!(
            s.rotate_project_key(old.key.id, Uuid::new_v4())
                .await
                .is_err()
        );
        s.close().await;
    }
    #[tokio::test]
    async fn viewer_cannot_request_privileges_or_rebind() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("test.db")).await.unwrap();
        let mut spec = grant(s.installation_id());
        spec.policy.role = AgentRole::Viewer;
        assert!(s.begin_agent_pair(spec.clone()).await.is_err());
        spec.policy.save = false;
        spec.policy.wake = false;
        spec.policy.max_runs = 0;
        let p = s.begin_agent_pair(spec).await.unwrap();
        let secret = secret(p.key_id);
        let code = s
            .claim_agent_pair(p.key_id, Sha256::digest(secret.as_bytes()).into())
            .await
            .unwrap();
        let g = s
            .approve_agent(p.key_id, s.installation_id(), &code, Uuid::new_v4())
            .await
            .unwrap();
        assert!(
            s.touch_agent(&g, Some(Uuid::new_v4()), 2, "mcp")
                .await
                .is_err()
        );
        assert!(
            s.admit_agent_run(p.key_id, g.sandbox_id.unwrap(), "commands", "a")
                .await
                .is_err()
        );
        assert_eq!(
            s.authenticate_api_key(&secret).await.unwrap().permissions,
            [KeyPermission::Read].into()
        );
        s.close().await;
    }
}
