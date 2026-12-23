use super::*;
mod agents;

// Browser sessions persist an empty set, never an installation-wide grant.
// Resolve current runs at authorization time, including a desktop's original
// ticket anchor and its latest generation. A missing binding grants nothing.
pub(crate) async fn browser_scope(
    conn: &mut sqlx::AnyConnection,
    key: &mut ApiKey,
) -> Result<(), ApiError> {
    let KeyResources::Sandboxes(ids) = &mut key.resources else {
        return Ok(());
    };
    if !ids.is_empty() {
        return Ok(());
    }
    let owner: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
        .bind(format!("browser-session-v1.{}", key.id))
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?;
    let Some(owner) = owner else { return Ok(()) };
    let rows: Vec<(String,String,String)> = sqlx::query_as(
        "SELECT visible.sid,visible.project,CASE WHEN m.key IS NOT NULL AND m.value=visible.project THEN s.request
                                  WHEN m.key IS NOT NULL THEN 'denied' ELSE '' END
         FROM (SELECT w.sandbox AS sid,w.id AS project FROM workspaces w WHERE w.owner=$1 AND w.sandbox IS NOT NULL
         UNION SELECT d.sandbox_id,w.id FROM desktop_workspace_generations d
         JOIN workspaces w ON w.sandbox=d.workspace_id WHERE w.owner=$1
         AND NOT EXISTS (SELECT 1 FROM desktop_workspace_generations newer
                         WHERE newer.workspace_id=d.workspace_id AND newer.generation>d.generation)) AS visible
         LEFT JOIN meta m ON m.key='private-review-v1.' || visible.sid
         LEFT JOIN sandboxes s ON s.id=visible.sid"
    ).bind(&owner).fetch_all(&mut *conn).await.map_err(db)?;
    for (id, project, private) in rows {
        if !private.is_empty() {
            if private == "denied" {
                continue;
            }
            let r: CreateSandbox = decode(&private)?;
            let (env, sha) = r.image.split_once("@sha256:").ok_or_else(internal)?;
            let image = qemu::version(env).ok_or_else(internal)?;
            let actor = owner.parse().map_err(|_| internal())?;
            let space =
                crate::team::workspace_space(conn, actor, project.parse().map_err(|_| internal())?)
                    .await?;
            if crate::team::grant(conn, space, image, sha, actor)
                .await?
                .is_none()
            {
                continue;
            }
        }
        ids.insert(Uuid::parse_str(&id).map_err(|_| internal())?);
    }
    Ok(())
}

impl Store {
    /// Check the durable session association. Only these keys have a dynamic
    /// resource list which may change while unrelated runs remain connected.
    pub async fn browser_session(&self, id: Uuid) -> Result<bool, ApiError> {
        let owner: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
            .bind(format!("browser-session-v1.{id}"))
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        Ok(owner.is_some_and(|v| v.parse::<Uuid>().is_ok_and(|id| !id.is_nil())))
    }
    async fn resolve_browser_scope(&self, mut key: ApiKey) -> Result<ApiKey, ApiError> {
        if matches!(&key.resources, KeyResources::Sandboxes(ids) if ids.is_empty()) {
            let mut conn = self.pool.acquire().await.map_err(db)?;
            browser_scope(&mut conn, &mut key).await?;
        }
        Ok(key)
    }
}
pub use agents::AgentGrant;
use subtle::ConstantTimeEq;
type ConsoleSeal<'a> = dyn Fn(&ApiKeyIssued) -> Result<String, ApiError> + Sync + 'a;

async fn audit(tx: &mut crate::MetadataTx<'_>, event: &AuditEvent) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO audit(event) VALUES($1)")
        .bind(encode(event)?)
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    Ok(())
}

fn key_event(id: Uuid, request: Uuid, phase: AuditPhase) -> AuditEvent {
    AuditEvent {
        actor: AuditActor::Bootstrap,
        key_id: None,
        request_id: Some(request),
        target_id: Some(id),
        sandbox_id: None,
        action: if phase == AuditPhase::Created {
            AuditAction::KeyCreate
        } else {
            AuditAction::KeyRevoke
        },
        phase,
        http_status: None,
    }
}

fn queue_key(group: Uuid, member: Uuid, id: Uuid) -> String {
    format!("grant-revoke-v1.{group}.{member}.{id}")
}

async fn enqueue(
    tx: &mut crate::MetadataTx<'_>,
    group: Uuid,
    children: &[(Uuid, Uuid)],
) -> Result<(), ApiError> {
    for &(member, id) in children {
        sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT(key) DO NOTHING")
            .bind(queue_key(group, member, id))
            .bind(encode(&(group, member, id))?)
            .execute(&mut **tx)
            .await
            .map_err(db)?;
    }
    Ok(())
}

impl Store {
    /// Only the bootstrap administrator's route calls this method. Scoped keys
    /// cannot delegate or acquire key-management authority.
    pub async fn issue_api_key(
        &self,
        spec: &CreateApiKey,
        request_id: Uuid,
    ) -> Result<ApiKeyIssued, ApiError> {
        self.issue_key(spec, request_id, None, None, None).await
    }

    /// Use a gateway-reserved identifier. No caller-provided secret is accepted.
    pub async fn issue_member_key(
        &self,
        spec: &CreateApiKey,
        request: Uuid,
        id: Uuid,
    ) -> Result<ApiKeyIssued, ApiError> {
        self.issue_key(spec, request, None, Some(id), None).await
    }

    /// Commit one gateway key and the encrypted member credentials in the
    /// same transaction. Only use after all owning APIs have validated their
    /// respective subsets of the grant. Their sandbox IDs are not local rows.
    pub async fn issue_console_key(
        &self,
        spec: &CreateApiKey,
        request_id: Uuid,
        sealed: &ConsoleSeal<'_>,
    ) -> Result<ApiKeyIssued, ApiError> {
        self.issue_key(spec, request_id, Some(sealed), None, None)
            .await
    }

    /// Publish the encrypted binding and remove the compensation intent atomically.
    pub async fn commit_console_key(
        &self,
        spec: &CreateApiKey,
        stage: Uuid,
        sealed: &ConsoleSeal<'_>,
    ) -> Result<ApiKeyIssued, ApiError> {
        self.issue_key(spec, stage, Some(sealed), None, Some(stage))
            .await
    }

    async fn issue_key(
        &self,
        spec: &CreateApiKey,
        request_id: Uuid,
        sealed: Option<&ConsoleSeal<'_>>,
        reserved: Option<Uuid>,
        stage: Option<Uuid>,
    ) -> Result<ApiKeyIssued, ApiError> {
        let now = Utc::now();
        if spec.permissions.is_empty()
            || spec.expires_at <= now
            || spec.expires_at > now + chrono::Duration::days(366)
            || matches!(&spec.resources, KeyResources::Sandboxes(ids) if ids.is_empty() || ids.len()>256)
        {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "invalid key grant or lifetime",
            ));
        }
        let key = ApiKey {
            id: reserved.unwrap_or_else(Uuid::new_v4),
            permissions: spec.permissions.clone(),
            resources: spec.resources.clone(),
            created_at: now,
            expires_at: spec.expires_at,
            revoked_at: None,
        };
        // Two independent v4 UUIDs provide 244 random bits; the public ID is not
        // counted as secret entropy. Only a verifier reaches persistent storage.
        let token = format!(
            "ghk_{}.{}{}",
            key.id.simple(),
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        );
        let verifier = Sha256::digest(token.as_bytes());
        let mut tx = self.begin_write().await?;
        if let Some(stage) = stage {
            let deleted = sqlx::query("DELETE FROM meta WHERE key=$1")
                .bind(format!("grant-stage-v1.{stage}"))
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            if deleted.rows_affected() != 1 {
                return Err(internal());
            }
        }
        if let Some(id) = reserved {
            // A late POST must not resurrect an issuance already compensated after a timeout.
            let crate::DbFlag(cancelled) =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM meta WHERE key=$1)")
                    .bind(format!("grant-cancelled-v1.{id}"))
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(db)?;
            if cancelled || id.is_nil() {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "member key was cancelled",
                ));
            }
        }
        if sealed.is_none()
            && let KeyResources::Sandboxes(ids) = &key.resources
        {
            for id in ids {
                let crate::DbFlag(exists) = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sandboxes s WHERE s.id=$1
                    AND NOT EXISTS(SELECT 1 FROM sandbox_pool_slots p WHERE p.sandbox_id=s.id AND p.claimed_at IS NULL)
                    AND NOT EXISTS(SELECT 1 FROM meta m WHERE m.key='private-review-v1.' || s.id))")
                        .bind(id.to_string())
                        .fetch_one(&mut *tx)
                        .await
                        .map_err(db)?;
                if !exists {
                    return Err(not_found("sandbox"));
                }
            }
        }
        sqlx::query("INSERT INTO api_keys(id,verifier,payload) VALUES($1,$2,$3)")
            .bind(key.id.to_string())
            .bind(verifier.as_slice())
            .bind(encode(&key)?)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        if sealed.is_none() && reserved.is_none() && key.resources == KeyResources::All {
            // The owner survives credential rotation. Existing projects keep
            // their original owner identifier when a legacy key is rotated.
            sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2)")
                .bind(format!("workspace-principal-v1.{}", key.id))
                .bind(Uuid::new_v4().to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        audit(&mut tx, &key_event(key.id, request_id, AuditPhase::Created)).await?;
        let issued = ApiKeyIssued { key, token };
        if let Some(seal) = sealed {
            let payload = seal(&issued)?;
            sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2)")
                .bind(format!("console-key-v1.{}", issued.key.id))
                .bind(payload)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        tx.commit().await.map_err(db)?;
        Ok(issued)
    }

    /// Return only the authenticated ciphertext associated with a console key.
    pub async fn console_bindings(&self, id: Uuid) -> Result<Option<String>, ApiError> {
        sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
            .bind(format!("console-key-v1.{id}"))
            .fetch_optional(&self.pool)
            .await
            .map_err(db)
    }

    /// Return per-installation encrypted bindings to the local gateway so
    /// audit entries can identify the logical key without exposing its tokens.
    pub async fn console_key_aliases(&self) -> Result<Vec<(Uuid, String)>, ApiError> {
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT key,value FROM meta WHERE key LIKE 'console-key-v1.%'")
                .fetch_all(&self.pool)
                .await
                .map_err(db)?;
        rows.into_iter()
            .map(|(k, v)| {
                Ok((
                    Uuid::parse_str(k.trim_start_matches("console-key-v1."))
                        .map_err(|_| internal())?,
                    v,
                ))
            })
            .collect()
    }

    /// Recent unified key metadata for the administrator, never verifier bytes.
    pub async fn console_keys(&self) -> Result<Vec<ApiKey>, ApiError> {
        let keys:Vec<String>=sqlx::query_scalar("SELECT payload FROM api_keys WHERE EXISTS(SELECT 1 FROM meta WHERE key='console-key-v1.' || api_keys.id) ORDER BY id")
            .fetch_all(&self.pool).await.map_err(db)?;
        keys.iter().map(|s| decode(s)).collect()
    }

    /// Look up the principal separate from the credential. Older installations
    /// retain the original key ID as the immutable owner of existing records.
    pub async fn workspace_principal(&self, key: Uuid) -> Result<Uuid, ApiError> {
        let value: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
            .bind(format!("workspace-principal-v1.{key}"))
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        value
            .map(|s| Uuid::parse_str(&s).map_err(|_| internal()))
            .transpose()
            .map(|v| v.unwrap_or(key))
    }

    /// Rotate a shared, installation-wide API key with the same permissions
    /// and expiry. Pairing and federated keys have their own issuance flows.
    pub async fn rotate_project_key(
        &self,
        id: Uuid,
        request: Uuid,
    ) -> Result<ApiKeyIssued, ApiError> {
        let subject = self.workspace_principal(id).await?;
        let mut tx = self.begin_write().await?;
        let payload:String=sqlx::query_scalar("SELECT payload FROM api_keys WHERE id=$1 AND NOT EXISTS (SELECT 1 FROM meta WHERE key='console-key-v1.' || api_keys.id)")
            .bind(id.to_string()).fetch_optional(&mut *tx).await.map_err(db)?.ok_or_else(||not_found("key"))?;
        let mut previous: ApiKey = decode(&payload)?;
        let now = Utc::now();
        if previous.resources != KeyResources::All
            || previous.revoked_at.is_some()
            || previous.expires_at <= now
            || previous.id != id
        {
            return Err(ApiError::new(
                ErrorCode::Forbidden,
                "Use a current project owner key",
            ));
        }
        let mut next = previous.clone();
        next.id = Uuid::new_v4();
        next.created_at = now;
        previous.revoked_at = Some(now);
        let token = format!(
            "ghk_{}.{}{}",
            next.id.simple(),
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        );
        sqlx::query("INSERT INTO api_keys(id,verifier,payload) VALUES($1,$2,$3)")
            .bind(next.id.to_string())
            .bind(Sha256::digest(token.as_bytes()).as_slice())
            .bind(encode(&next)?)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2)")
            .bind(format!("workspace-principal-v1.{}", next.id))
            .bind(subject.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        sqlx::query("UPDATE api_keys SET payload=$1 WHERE id=$2")
            .bind(encode(&previous)?)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        audit(
            &mut tx,
            &key_event(previous.id, request, AuditPhase::Revoked),
        )
        .await?;
        audit(&mut tx, &key_event(next.id, request, AuditPhase::Created)).await?;
        tx.commit().await.map_err(db)?;
        Ok(ApiKeyIssued { key: next, token })
    }

    pub async fn api_key(&self, id: Uuid) -> Result<ApiKey, ApiError> {
        let payload: String = sqlx::query_scalar("SELECT payload FROM api_keys WHERE id=$1")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?
            .ok_or_else(|| not_found("API key"))?;
        self.resolve_browser_scope(decode(&payload)?).await
    }

    pub async fn authenticate_api_key(&self, token: &str) -> Result<ApiKey, ApiError> {
        let invalid = || {
            ApiError::new(
                ErrorCode::Unauthorized,
                "valid bearer authentication is required",
            )
        };
        let id = token
            .strip_prefix("ghk_")
            .or_else(|| token.strip_prefix("gha_"))
            .or_else(|| token.strip_prefix("ghs_"))
            .and_then(|v| v.split_once('.'))
            .filter(|(id, secret)| {
                id.len() == 32
                    && secret.len() == 64
                    && secret.bytes().all(|v| v.is_ascii_hexdigit())
            })
            .and_then(|(id, _)| Uuid::parse_str(id).ok())
            .ok_or_else(invalid)?;
        let row = sqlx::query("SELECT verifier,payload,(SELECT key FROM meta WHERE key='agent-grant-v1.' || api_keys.id) AS paired FROM api_keys WHERE id=$1")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?
            .ok_or_else(invalid)?;
        if token.starts_with("gha_")
            != row
                .try_get::<Option<String>, _>("paired")
                .map_err(db)?
                .is_some()
        {
            return Err(invalid());
        }
        let verifier: Vec<u8> = row.try_get("verifier").map_err(db)?;
        let supplied = Sha256::digest(token.as_bytes());
        if !bool::from(verifier.as_slice().ct_eq(supplied.as_slice())) {
            return Err(invalid());
        }
        let key: ApiKey = decode(row.try_get("payload").map_err(db)?)?;
        if key.revoked_at.is_some() || key.expires_at <= Utc::now() {
            return Err(invalid());
        }
        if token.starts_with("ghs_")
            && !matches!(&key.resources, KeyResources::Sandboxes(ids) if ids.is_empty())
        {
            return Err(invalid());
        }
        self.resolve_browser_scope(key).await
    }

    pub async fn revoke_api_key(&self, id: Uuid, request_id: Uuid) -> Result<ApiKey, ApiError> {
        self.revoke_console_key(id, request_id, &[]).await
    }

    /// Queue child revocations in the same transaction as disabling the external key.
    pub async fn revoke_console_key(
        &self,
        id: Uuid,
        request_id: Uuid,
        children: &[(Uuid, Uuid)],
    ) -> Result<ApiKey, ApiError> {
        let mut tx = self.begin_write().await?;
        let payload: String = sqlx::query_scalar("SELECT payload FROM api_keys WHERE id=$1")
            .bind(id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?
            .ok_or_else(|| not_found("API key"))?;
        let mut key: ApiKey = decode(&payload)?;
        if !children.is_empty() {
            enqueue(&mut tx, id, children).await?;
        }
        if key.revoked_at.is_none() {
            key.revoked_at = Some(Utc::now());
            sqlx::query("UPDATE api_keys SET payload=$1 WHERE id=$2")
                .bind(encode(&key)?)
                .bind(id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            audit(&mut tx, &key_event(id, request_id, AuditPhase::Revoked)).await?;
        }
        tx.commit().await.map_err(db)?;
        Ok(key)
    }

    /// Persist only public identifiers before issuing any member credential.
    pub async fn stage_grants(
        &self,
        stage: Uuid,
        children: &[(Uuid, Uuid)],
    ) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2)")
            .bind(format!("grant-stage-v1.{stage}"))
            .bind(encode(&(Utc::now().timestamp(), children))?)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)
    }

    /// Transfer an abandoned issuance to the retry queue unless publication won the race.
    pub async fn abandon_grants(&self, stage: Uuid) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        let raw: Option<String> =
            sqlx::query_scalar("DELETE FROM meta WHERE key=$1 RETURNING value")
                .bind(format!("grant-stage-v1.{stage}"))
                .fetch_optional(&mut *tx)
                .await
                .map_err(db)?;
        if let Some(raw) = raw {
            let (_, targets): (i64, Vec<(Uuid, Uuid)>) = decode(&raw)?;
            enqueue(&mut tx, stage, &targets).await?;
        }
        tx.commit().await.map_err(db)
    }

    /// Atomically fence a child issuance that may still be in flight.
    pub async fn cancel_member_key(
        &self,
        id: Uuid,
        request: Uuid,
    ) -> Result<Option<ApiKey>, ApiError> {
        let mut tx = self.begin_write().await?;
        let crate::DbFlag(issued) =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_keys WHERE id=$1)")
                .bind(id.to_string())
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?;
        if !issued {
            sqlx::query(
                "INSERT INTO meta(key,value) VALUES($1,'cancelled') ON CONFLICT(key) DO NOTHING",
            )
            .bind(format!("grant-cancelled-v1.{id}"))
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        }
        tx.commit().await.map_err(db)?;
        if issued {
            self.revoke_api_key(id, request).await.map(Some)
        } else {
            Ok(None)
        }
    }

    /// Expired staging records cannot be committed after this transaction succeeds.
    pub async fn pending_grants(
        &self,
        age_seconds: i64,
    ) -> Result<Vec<(Uuid, Uuid, Uuid)>, ApiError> {
        let stages: Vec<(String, String)> =
            sqlx::query_as("SELECT key,value FROM meta WHERE key LIKE 'grant-stage-v1.%'")
                .fetch_all(&self.pool)
                .await
                .map_err(db)?;
        for (key, raw) in stages {
            let (started, _): (i64, Vec<(Uuid, Uuid)>) = decode(&raw)?;
            if started <= Utc::now().timestamp().saturating_sub(age_seconds) {
                self.abandon_grants(
                    Uuid::parse_str(key.trim_start_matches("grant-stage-v1."))
                        .map_err(|_| internal())?,
                )
                .await?;
            }
        }
        self.grant_queue().await
    }

    /// Each tuple holds the operation, installation and child key IDs. No tokens are stored.
    pub async fn grant_queue(&self) -> Result<Vec<(Uuid, Uuid, Uuid)>, ApiError> {
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT value FROM meta WHERE key LIKE 'grant-revoke-v1.%'")
                .fetch_all(&self.pool)
                .await
                .map_err(db)?;
        rows.iter().map(|s| decode(s)).collect()
    }

    /// Acknowledge only the child whose revocation was observed.
    pub async fn finish_grant(&self, group: Uuid, member: Uuid, id: Uuid) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        sqlx::query("DELETE FROM meta WHERE key=$1")
            .bind(queue_key(group, member, id))
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)
    }

    pub async fn append_audit(&self, event: &AuditEvent) -> Result<(), ApiError> {
        let mut tx = self.begin_write().await?;
        audit(&mut tx, event).await?;
        tx.commit().await.map_err(db)
    }

    pub async fn audit_page(&self, after: u64, limit: u32) -> Result<AuditPage, ApiError> {
        self.audit_page_through(after, limit, None).await
    }

    pub async fn audit_page_through(
        &self,
        after: u64,
        limit: u32,
        through: Option<u64>,
    ) -> Result<AuditPage, ApiError> {
        if !(1..=1000).contains(&limit) || after > i64::MAX as u64 {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "invalid audit page",
            ));
        }
        let maximum: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(sequence),0) FROM audit")
            .fetch_one(&self.pool)
            .await
            .map_err(db)?;
        let through_sequence = through.unwrap_or(maximum as u64);
        if through_sequence > maximum as u64 || after > through_sequence {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "invalid audit snapshot",
            ));
        }
        let rows = sqlx::query(
            "SELECT * FROM audit WHERE sequence>$1 AND sequence<=$2 ORDER BY sequence LIMIT $3",
        )
        .bind(after as i64)
        .bind(through_sequence as i64)
        .bind(i64::from(limit) + 1)
        .fetch_all(&self.pool)
        .await
        .map_err(db)?;
        let mut items = Vec::new();
        let more = rows.len() > limit as usize;
        for row in rows.into_iter().take(limit as usize) {
            let observation: Option<String> = row.try_get("observation").map_err(db)?;
            items.push(AuditRecord {
                sequence: row
                    .try_get::<i64, _>("sequence")
                    .map_err(db)?
                    .try_into()
                    .map_err(|_| internal())?,
                timestamp: row
                    .try_get::<&str, _>("timestamp")
                    .map_err(db)?
                    .parse()
                    .map_err(|_| internal())?,
                event: decode(row.try_get("event").map_err(db)?)?,
                observation: observation.as_deref().map(decode).transpose()?,
            });
        }
        let next_after = more.then(|| items.last().expect("nonempty page").sequence);
        Ok(AuditPage {
            items,
            next_after,
            through_sequence,
        })
    }
}

#[cfg(test)]
mod grant_tests {
    use super::*;
    #[tokio::test]
    async fn unfinished_grants_survive_restart_and_cancel_late_issue() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grants.db");
        let (stage, m, a, b) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let spec = CreateApiKey {
            permissions: std::collections::BTreeSet::from([KeyPermission::Read]),
            resources: KeyResources::All,
            expires_at: Utc::now() + chrono::Duration::hours(1),
        };
        let token = {
            let store = Store::open(&path).await.unwrap();
            store.stage_grants(stage, &[(m, a), (m, b)]).await.unwrap();
            store.issue_member_key(&spec, stage, a).await.unwrap().token
        };
        let db = Store::open(&path).await.unwrap();
        assert_eq!(db.pending_grants(0).await.unwrap().len(), 2);
        assert!(
            db.commit_console_key(&spec, stage, &|_| Ok("[]".into()))
                .await
                .is_err()
        );
        db.cancel_member_key(a, stage).await.unwrap();
        db.finish_grant(stage, m, a).await.unwrap();
        assert!(db.authenticate_api_key(&token).await.is_err());
        assert_eq!(db.grant_queue().await.unwrap(), vec![(stage, m, b)]);
        assert!(db.cancel_member_key(b, stage).await.unwrap().is_none());
        assert!(db.issue_member_key(&spec, stage, b).await.is_err());
        db.finish_grant(stage, m, b).await.unwrap();
        let stage = Uuid::new_v4();
        db.stage_grants(stage, &[(m, a)]).await.unwrap();
        let key = db
            .commit_console_key(&spec, stage, &|_| Ok("[]".into()))
            .await
            .unwrap();
        assert!(db.pending_grants(0).await.unwrap().is_empty());
        db.revoke_console_key(key.key.id, stage, &[(m, a)])
            .await
            .unwrap();
        assert!(db.authenticate_api_key(&key.token).await.is_err());
        assert_eq!(db.grant_queue().await.unwrap(), vec![(key.key.id, m, a)]);
    }
}
