//! Account identifiers outlive browser sessions. Password changes, policy
//! changes and session revocations commit together in the installation store.
use super::*;
use std::collections::BTreeSet;

pub(super) async fn put(tx: &mut Tx<'_>, key: &str, v: &impl Serialize) -> Result<()> {
    sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT(key) DO UPDATE SET value=excluded.value")
        .bind(key).bind(serde_json::to_string(v).map_err(|_|unavailable())?)
        .execute(&mut **tx).await?;
    Ok(())
}

pub(super) async fn lookup<T: DeserializeOwned>(
    conn: &mut sqlx::AnyConnection,
    key: &str,
) -> Result<Option<T>> {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
        .bind(key)
        .fetch_optional(conn)
        .await?;
    raw.map(|v| serde_json::from_str(&v).map_err(|_| unavailable()))
        .transpose()
}

pub(super) async fn event(tx: &mut Tx<'_>, action: &str, account: &str) -> Result<()> {
    record(tx, json!({"at":Utc::now(),"action":action,"email":account})).await
}

pub(super) async fn record(tx: &mut Tx<'_>, item: Value) -> Result<()> {
    let mut recent: Vec<Value> = lookup(tx, "browser-events-v1").await?.unwrap_or_default();
    recent.truncate(99);
    recent.insert(0, item);
    put(tx, "browser-events-v1", &recent).await
}

impl Accounts {
    // All identity writers take the same short row lock. Expensive hashing,
    // DNS and SMTP always run outside it. The lock also serializes two pods
    // briefly overlapping while ownership changes.
    pub(super) async fn write(&self) -> Result<Tx<'_>> {
        let mut tx = self.db.begin().await?;
        put(&mut tx, "browser-write-v1", &1).await?;
        Ok(tx)
    }

    pub(super) async fn account(&self, email: &str) -> Result<Option<Account>> {
        let mut c = self.db.acquire().await?;
        let Some(id) = lookup::<Uuid>(&mut c, &index(email)).await? else {
            return Ok(None);
        };
        let account: Account = lookup(&mut c, &user(id)).await?.ok_or_else(unavailable)?;
        if account.email != email || account.id != id {
            return Err(unavailable());
        }
        Ok(Some(account))
    }

    pub(super) async fn dashboard(&self) -> Result<Value> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT value FROM meta WHERE key LIKE 'browser-user-v1.%' ORDER BY key",
        )
        .fetch_all(&self.db)
        .await?;
        let mut items = rows
            .into_iter()
            .map(|s| serde_json::from_str::<Account>(&s).map_err(|_| unavailable()))
            .collect::<Result<Vec<_>>>()?;
        items.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        let events: Vec<Value> = lookup(&mut *self.db.acquire().await?, "browser-events-v1")
            .await?
            .unwrap_or_default();
        let cfg = self.settings().await?;
        Ok(
            json!({"users":items.iter().map(Account::view).collect::<Vec<_>>(),
            "settings":cfg.view(),"can_configure_mail":self.vault.is_some(),"events":events,
            "templates":self.mail_previews(&cfg)}),
        )
    }

    pub(super) async fn login(&self, input: Login) -> Result<Value> {
        self.issue_session(input, Uuid::new_v4(), nonce()).await
    }

    pub(super) async fn issue_session(
        &self,
        input: Login,
        id: Uuid,
        secret: String,
    ) -> Result<Value> {
        let address = email(&input.email)?;
        self.throttle("login", &address, 8).await?;
        let old = self.account(&address).await?;
        // Spend the password verification budget even for unknown addresses.
        let Some(prior) = old else {
            self.digest(nonce(), None).await?;
            return Err(unauthenticated());
        };
        if input.new_password.as_ref() == Some(&input.password) {
            return Err(Failure(StatusCode::BAD_REQUEST, "password_reused"));
        }
        self.digest(input.password, Some(prior.hash.clone()))
            .await?;
        if !prior.enabled
            || !prior.activated
            || prior.temporary_until.is_some_and(|d| d <= Utc::now())
        {
            return Err(unauthenticated());
        }
        let replacement = if prior.temporary_until.is_some() {
            let Some(next) = input.new_password else {
                return Ok(json!({"requires_password_change":true}));
            };
            Some(self.digest(next, None).await?)
        } else {
            None
        };
        let mut tx = self.write().await?;
        let mut account = unchanged(&mut tx, &prior).await?;
        if let Some(hash) = replacement {
            replace_password(&mut tx, &mut account, hash).await?;
        }
        let now = Utc::now();
        account.last_login = Some(now);
        put(&mut tx, &user(account.id), &account).await?;
        let token = format!("ghs_{}.{}", id.simple(), secret);
        let mut permissions = BTreeSet::from([KeyPermission::Read]);
        if account.role == Role::Developer {
            permissions.extend([KeyPermission::Write, KeyPermission::Execute]);
        }
        let key = ApiKey {
            id,
            created_at: now,
            expires_at: now + chrono::Duration::hours(8),
            revoked_at: None,
            permissions,
            resources: KeyResources::Sandboxes(BTreeSet::new()),
        };
        let sessions:Vec<(String,String)>=sqlx::query_as(
            "SELECT k.id,k.payload FROM api_keys k JOIN meta m ON m.key='browser-session-v1.' || k.id
             WHERE m.value=$1").bind(account.id.to_string()).fetch_all(&mut *tx).await?;
        let mut sessions = sessions
            .into_iter()
            .map(|(id, v)| {
                let k = serde_json::from_str::<ApiKey>(&v).map_err(|_| unavailable())?;
                if id != k.id.to_string() {
                    return Err(unavailable());
                }
                Ok(k)
            })
            .collect::<Result<Vec<_>>>()?;
        sessions.sort_by_key(|k| std::cmp::Reverse(k.created_at));
        for (n, k) in sessions.iter().enumerate() {
            if n >= 7 || k.expires_at <= now || k.revoked_at.is_some() {
                remove_session(&mut tx, k.id).await?;
            }
        }
        sqlx::query("INSERT INTO api_keys(id,verifier,payload) VALUES($1,$2,$3)")
            .bind(id.to_string())
            .bind(Sha256::digest(token.as_bytes()).to_vec())
            .bind(serde_json::to_string(&key).map_err(|_| unavailable())?)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2)")
            .bind(session(id))
            .bind(account.id.to_string())
            .execute(&mut *tx)
            .await?;
        event(&mut tx, "login", &address).await?;
        tx.commit().await?;
        Ok(json!({"session":token,"expires_at":key.expires_at,"user":account.view()}))
    }

    pub(super) async fn current(&self, headers: &HeaderMap) -> Result<Account> {
        let key = self.session_key(headers).await?;
        self.session_owner(&key).await
    }

    pub(super) async fn session_owner(&self, key: &ApiKey) -> Result<Account> {
        let id = owner(&self.db, key.id).await?;
        let a: Account = lookup(&mut *self.db.acquire().await?, &user(id))
            .await?
            .ok_or_else(unauthenticated)?;
        if !a.enabled || !a.activated || a.id != id || a.temporary_until.is_some() {
            return Err(unauthenticated());
        }
        Ok(a)
    }

    async fn session_key(&self, headers: &HeaderMap) -> Result<ApiKey> {
        let raw = keys::bearer(headers)
            .filter(|s| s.starts_with("ghs_"))
            .ok_or_else(unauthenticated)?;
        self.store
            .authenticate_api_key(raw)
            .await
            .map_err(|_| unauthenticated())
    }

    pub(super) async fn logout(&self, headers: &HeaderMap) -> Result<Value> {
        let key = self.session_key(headers).await?;
        let mut tx = self.write().await?;
        remove_session(&mut tx, key.id).await?;
        tx.commit().await?;
        Ok(json!({"signed_out":true}))
    }

    pub(super) async fn change_password(&self, headers: &HeaderMap, req: Login) -> Result<Value> {
        let old = self.current(headers).await?;
        self.throttle("login", &old.email, 8).await?;
        let next = req.new_password.ok_or_else(invalid)?;
        if next == req.password {
            return Err(Failure(StatusCode::BAD_REQUEST, "password_reused"));
        }
        self.digest(req.password, Some(old.hash.clone())).await?;
        let hash = self.digest(next, None).await?;
        let mut tx = self.write().await?;
        let mut a = unchanged(&mut tx, &old).await?;
        replace_password(&mut tx, &mut a, hash).await?;
        event(&mut tx, "password_changed", &a.email).await?;
        tx.commit().await?;
        Ok(json!({"signed_out":true}))
    }

    pub(super) async fn create(&self, req: Address) -> Result<Value> {
        let address = email(&req.email)?;
        let secret = Uuid::new_v4().simple().to_string();
        let hash = self.digest(secret.clone(), None).await?;
        let mut tx = self.write().await?;
        let cfg = mail::settings(&mut tx).await?;
        cfg.permit(&address)?;
        let mut a = Account::new(address, hash);
        a.activated = true;
        a.temporary_until = Some(Utc::now() + chrono::Duration::hours(24));
        insert(&mut tx, &a).await?;
        event(&mut tx, "created", &a.email).await?;
        tx.commit().await?;
        Ok(json!({"user":a.view(),"temporary_password":secret}))
    }

    pub(super) async fn update(&self, req: Update) -> Result<Value> {
        let mut tx = self.write().await?;
        let mut a: Account = lookup(&mut tx, &user(req.id)).await?.ok_or_else(invalid)?;
        let web = req.network_limit.unwrap_or(a.network_limit);
        let web_changed = web != a.network_limit;
        if a.role != req.role || a.enabled != req.enabled || web_changed {
            if (!req.enabled || req.role == Role::Viewer)
                && Store::revoke_disk_assignments(&mut tx, a.id)
                    .await
                    .map_err(|_| unavailable())?
                    > 0
            {
                event(&mut tx, "disk_grants_revoked", &a.email).await?;
            }
            a.role = req.role;
            a.network_limit = web;
            a.enabled = req.enabled;
            a.revision += 1;
            revoke_all(&mut tx, a.id).await?;
            put(&mut tx, &user(a.id), &a).await?;
            event(
                &mut tx,
                if !a.enabled {
                    "disabled"
                } else if web_changed {
                    "network_limit"
                } else if a.role == Role::Developer {
                    "developer"
                } else {
                    "viewer"
                },
                &a.email,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(a.view())
    }

    pub(super) async fn temporary(&self, req: Target) -> Result<Value> {
        let secret = Uuid::new_v4().simple().to_string();
        let hash = self.digest(secret.clone(), None).await?;
        let mut tx = self.write().await?;
        let mut a: Account = lookup(&mut tx, &user(req.id)).await?.ok_or_else(invalid)?;
        if !a.enabled || !a.activated {
            return Err(denied());
        }
        a.hash = hash;
        a.temporary_until = Some(Utc::now() + chrono::Duration::hours(24));
        a.revision += 1;
        revoke_all(&mut tx, a.id).await?;
        put(&mut tx, &user(a.id), &a).await?;
        event(&mut tx, "temporary", &a.email).await?;
        tx.commit().await?;
        Ok(json!({"user":a.view(),"temporary_password":secret}))
    }
}

pub(super) async fn owner(db: &AnyPool, key: Uuid) -> Result<Uuid> {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
        .bind(session(key))
        .fetch_optional(db)
        .await?;
    raw.and_then(|v| v.parse().ok()).ok_or_else(unauthenticated)
}
pub(super) fn user(id: Uuid) -> String {
    format!("browser-user-v1.{id}")
}
pub(super) fn index(email: &str) -> String {
    format!("browser-index-v1.{}", fingerprint(email))
}
fn session(id: Uuid) -> String {
    format!("browser-session-v1.{id}")
}

pub(super) async fn insert(tx: &mut Tx<'_>, account: &Account) -> Result<()> {
    if lookup::<Uuid>(tx, &index(&account.email)).await?.is_some() {
        return Err(Failure(StatusCode::CONFLICT, "account_exists"));
    }
    put(tx, &index(&account.email), &account.id).await?;
    put(tx, &user(account.id), account).await
}

async fn unchanged(tx: &mut Tx<'_>, prior: &Account) -> Result<Account> {
    let a: Account = lookup(tx, &user(prior.id))
        .await?
        .ok_or_else(unauthenticated)?;
    if a.revision != prior.revision
        || !a.activated
        || !a.enabled
        || a.temporary_until.is_some_and(|v| v <= Utc::now())
    {
        return Err(unauthenticated());
    }
    Ok(a)
}

pub(super) async fn replace_password(tx: &mut Tx<'_>, a: &mut Account, hash: String) -> Result<()> {
    a.revision += 1;
    a.hash = hash;
    a.temporary_until = None;
    revoke_all(tx, a.id).await?;
    put(tx, &user(a.id), a).await
}

async fn remove_session(tx: &mut Tx<'_>, id: Uuid) -> Result<()> {
    let deleted = sqlx::query("DELETE FROM meta WHERE key=$1")
        .bind(session(id))
        .execute(&mut **tx)
        .await?;
    if deleted.rows_affected() == 1 {
        sqlx::query("DELETE FROM api_keys WHERE id=$1")
            .bind(id.to_string())
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

async fn revoke_all(tx: &mut Tx<'_>, owner: Uuid) -> Result<()> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT key FROM meta WHERE key LIKE 'browser-session-v1.%' AND value=$1",
    )
    .bind(owner.to_string())
    .fetch_all(&mut **tx)
    .await?;
    for k in ids {
        let id = k
            .trim_start_matches("browser-session-v1.")
            .parse()
            .map_err(|_| unavailable())?;
        remove_session(tx, id).await?;
    }
    Ok(())
}
