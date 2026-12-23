//! Per-version distribution. The immutable image ID and digest name a single
//! disk, never a family of future versions. Browser account IDs (not email
//! addresses, CLI keys or workspace names) identify recipients.
use super::*;
use std::collections::BTreeSet;
mod personal;
#[cfg(feature = "postgres")]
pub(super) use personal::migrate;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiskGrant {
    pub user_id: Uuid,
    pub can_use: bool,
    pub can_snapshot: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiskAccess {
    pub sha256: String,
    pub revision: u64,
    pub grants: Vec<DiskGrant>,
}

#[derive(Deserialize)]
struct Recipient {
    id: Uuid,
    activated: bool,
    enabled: bool,
    role: String,
}
fn policy_key(id: Uuid) -> String {
    format!("qemu-access-v1.{id}")
}
fn stale() -> ApiError {
    ApiError::new(
        ErrorCode::Conflict,
        "Disk version or permissions changed. Refresh and retry",
    )
}
fn invalid() -> ApiError {
    ApiError::new(
        ErrorCode::InvalidRequest,
        "Select active developer accounts. Snapshots require use permission",
    )
}
async fn entry<T: DeserializeOwned>(
    conn: &mut sqlx::AnyConnection,
    key: &str,
) -> Result<Option<T>, ApiError> {
    let raw: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
        .bind(key)
        .fetch_optional(conn)
        .await
        .map_err(db)?;
    raw.as_deref().map(decode).transpose()
}
pub(crate) async fn eligible(conn: &mut sqlx::AnyConnection, id: Uuid) -> Result<bool, ApiError> {
    Ok(entry::<Recipient>(conn, &format!("browser-user-v1.{id}"))
        .await?
        .is_some_and(|a| a.id == id && a.enabled && a.activated && a.role == "developer"))
}
async fn policy(
    conn: &mut sqlx::AnyConnection,
    id: Uuid,
    sha: &str,
) -> Result<DiskAccess, ApiError> {
    if id.is_nil() || !qemu::digest(sha) {
        return Err(stale());
    }
    let p = if conn.backend_name().eq_ignore_ascii_case("sqlite") {
        entry::<DiskAccess>(conn, &policy_key(id)).await?
    } else {
        personal::read(conn, id).await?
    }
    .unwrap_or_else(|| DiskAccess {
        sha256: sha.to_owned(),
        revision: 0,
        grants: vec![],
    });
    if p.sha256 != sha {
        return Err(stale());
    }
    Ok(p)
}
pub(crate) async fn grant(
    conn: &mut sqlx::AnyConnection,
    id: Uuid,
    sha: &str,
    owner: Uuid,
) -> Result<Option<DiskGrant>, ApiError> {
    let p = policy(conn, id, sha).await?;
    let found = p
        .grants
        .into_iter()
        .find(|g| g.user_id == owner && g.can_use);
    if found.is_some() && eligible(conn, owner).await? {
        return Ok(found);
    }
    Ok(None)
}

impl Store {
    /// Called under the browser identity writer lock in the account update
    /// transaction. Restoring an account must not re-grant old images.
    pub async fn revoke_disk_assignments(
        tx: &mut sqlx::Transaction<'_, sqlx::Any>,
        account: Uuid,
    ) -> Result<u64, ApiError> {
        // Standalone SQLite has no project tables. Its identity service
        // may still need to remove legacy personal records on deactivation.
        if tx.backend_name().eq_ignore_ascii_case("sqlite") {
            let policies: Vec<(String, String)> =
                sqlx::query_as("SELECT key,value FROM meta WHERE key LIKE 'qemu-access-v1.%'")
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(db)?;
            let mut changed = 0;
            for (key, raw) in policies {
                let mut a: DiskAccess = decode(&raw)?;
                let before = a.grants.len();
                a.grants.retain(|g| g.user_id != account);
                if before != a.grants.len() {
                    a.revision = a.revision.checked_add(1).ok_or_else(stale)?;
                    if sqlx::query("UPDATE meta SET value=$1 WHERE key=$2 AND value=$3")
                        .bind(encode(&a)?)
                        .bind(key)
                        .bind(raw)
                        .execute(&mut **tx)
                        .await
                        .map_err(db)?
                        .rows_affected()
                        != 1
                    {
                        return Err(stale());
                    }
                    changed += 1;
                }
            }
            return Ok(changed);
        }
        let images:Vec<String>=sqlx::query_scalar("SELECT image FROM flow_image_permissions WHERE space=(SELECT value FROM meta WHERE key='installation_id') AND subject=$1")
            .bind(format!("user:{account}")).fetch_all(&mut **tx).await.map_err(db)?;
        let mut changed = 0;
        for image in images {
            let image = image.parse().map_err(|_| stale())?;
            let mut a = personal::read(tx, image).await?.ok_or_else(stale)?;
            let before = a.grants.len();
            a.grants.retain(|g| g.user_id != account);
            if a.grants.len() == before {
                continue;
            }
            a.revision = a.revision.checked_add(1).ok_or_else(internal)?;
            personal::replace(tx, image, &a).await?;
            changed += 1;
        }
        Ok(changed)
    }
    /// Only the administrator handler may read the full roster for a verified disk.
    pub async fn disk_access(&self, image: Uuid, sha: &str) -> Result<DiskAccess, ApiError> {
        policy(&mut *self.pool.acquire().await.map_err(db)?, image, sha).await
    }
    /// Replace a single immutable version's entire allowlist. An empty list revokes
    /// all access. Conflicting writes fail instead of accidentally restoring a grant.
    pub async fn replace_disk_access(
        &self,
        image: Uuid,
        sha: &str,
        mut next: DiskAccess,
    ) -> Result<DiskAccess, ApiError> {
        let mut tx = self.development_catalog()?.begin().await.map_err(db)?;
        // Same lock and order as account role changes and session revocation.
        sqlx::query("INSERT INTO meta(key,value) VALUES('browser-write-v1','1') ON CONFLICT(key) DO UPDATE SET value=excluded.value")
            .execute(&mut *tx).await.map_err(db)?;
        let current = policy(&mut tx, image, sha).await?;
        if next.revision != current.revision || next.sha256 != sha {
            return Err(stale());
        }
        let mut seen = BTreeSet::new();
        let budget = crate::capacity::budget(&mut tx).await?;
        let effective = budget.effective(Uuid::nil(), &qemu::environment(image));
        let ceiling = goldenhoop_protocol::capacity::limit(
            &effective,
            goldenhoop_protocol::capacity::Metric::Recipients,
            u64::MAX,
        );
        if next.grants.len() as u64 > ceiling
            && next
                .grants
                .iter()
                .any(|g| !current.grants.iter().any(|v| v.user_id == g.user_id))
        {
            return Err(crate::capacity::exceeded(
                "effective",
                goldenhoop_protocol::capacity::Metric::Recipients,
                0,
                next.grants.len() as u64,
                ceiling,
            ));
        }
        for g in &next.grants {
            if g.user_id.is_nil()
                || !seen.insert(g.user_id)
                || !g.can_use
                || !eligible(&mut tx, g.user_id).await?
            {
                return Err(invalid());
            }
        }
        next.grants.sort_by_key(|g| g.user_id);
        if next.grants != current.grants {
            next.revision = current.revision.checked_add(1).ok_or_else(internal)?;
            personal::replace(&mut tx, image, &next).await?;
        }
        tx.commit().await.map_err(db)?;
        Ok(next)
    }
    /// Only browser accounts with current developer rights can use an assigned version.
    pub async fn disk_grant(
        &self,
        image: Uuid,
        sha: &str,
        owner: Uuid,
    ) -> Result<Option<DiskGrant>, ApiError> {
        grant(
            &mut *self.pool.acquire().await.map_err(db)?,
            image,
            sha,
            owner,
        )
        .await
    }

    /// A delegated installation key never unlocks a private desktop. Browser
    /// sessions get a fresh scope check even when a connection ticket is replayed.
    pub async fn permits_private_run(&self, key: &ApiKey, id: Uuid) -> Result<bool, ApiError> {
        if !self.private_review(id).await? {
            return Ok(true);
        }
        if !matches!(&key.resources,KeyResources::Sandboxes(ids) if ids.contains(&id)) {
            return Ok(false);
        }
        let mut refreshed = key.clone();
        refreshed.resources = KeyResources::Sandboxes(Default::default());
        super::security::browser_scope(
            &mut *self.pool.acquire().await.map_err(db)?,
            &mut refreshed,
        )
        .await?;
        Ok(matches!(refreshed.resources,KeyResources::Sandboxes(ids) if ids.contains(&id)))
    }
}
