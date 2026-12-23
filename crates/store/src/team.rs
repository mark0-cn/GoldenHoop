//! Team grants are evaluated for one explicit project and immutable image.
//! A workspace's durable space is the authority. File mounts and project
//! selectors cannot grant a runtime access to another project's disks.
use super::*;
use sqlx::AnyConnection;

pub const USE: u8 = 1;
pub const SNAPSHOT: u8 = 2;
pub const MAINTAIN: u8 = 4;
pub const DELEGATE: u8 = 8;
pub const ALL: u8 = USE | SNAPSHOT | MAINTAIN | DELEGATE;

pub fn valid_rights(mask: u8) -> bool {
    mask & !ALL == 0 && (mask & SNAPSHOT == 0 || mask & USE != 0)
}
fn denied() -> ApiError {
    ApiError::new(ErrorCode::Forbidden, "Project access unavailable")
}

/// Return the immutable project recorded at creation, or the personal scope
/// for records written before projects had ownership.
pub fn scope(record: &serde_json::Value) -> Result<Option<Uuid>, ApiError> {
    match record.get("space") {
        Some(v) if !v.is_null() => Ok(Some(
            v.as_str()
                .and_then(|s| s.parse::<Uuid>().ok())
                .filter(|x| !x.is_nil())
                .ok_or_else(denied)?,
        )),
        _ => Ok(None),
    }
}

pub(crate) async fn workspace_space(
    conn: &mut AnyConnection,
    owner: Uuid,
    workspace: Uuid,
) -> Result<Option<Uuid>, ApiError> {
    let row: Option<String> =
        sqlx::query_scalar("SELECT record FROM workspaces WHERE id=$1 AND owner=$2")
            .bind(workspace.to_string())
            .bind(owner.to_string())
            .fetch_optional(conn)
            .await
            .map_err(db)?;
    scope(&decode(&row.ok_or_else(denied)?)?)
}

/// An explicit per-person restriction wins over any group membership.
/// All grants are capped by the administrator-approved version ceiling.
pub fn rights(allow: u8, deny: u8, ceiling: u8) -> u8 {
    let mut grant = allow & !deny & ceiling & ALL;
    if grant & USE == 0 {
        grant &= !SNAPSHOT;
    }
    grant
}
/// Current actions and the subset that may be delegated. Temporary
/// access cannot be turned into an indefinite grant for a third party.
#[derive(Default, Clone, Copy)]
pub struct ImageActions {
    pub current: u8,
    pub delegable: u8,
}

/// Resolve all immutable versions together for a project page, or just
/// one version when verifying an operation.
pub async fn image_actions(
    conn: &mut AnyConnection,
    space: Uuid,
    user: Uuid,
    version: Option<Uuid>,
) -> Result<std::collections::BTreeMap<(Uuid, String), ImageActions>, ApiError> {
    if space.is_nil() || user.is_nil() || version.is_some_and(|id| id.is_nil()) {
        return Err(denied());
    }
    let rows:Vec<(String,String,i64,i64,i64,i64)>=sqlx::query_as(
      "SELECT i.image, i.sha, i.ceiling,
       CASE WHEN s.owner=$2 THEN i.ceiling ELSE coalesce(bit_or(g.allowed),0) END,
       coalesce(bit_or(g.denied),0),coalesce(bit_or(g.allowed) FILTER (WHERE g.expires IS NULL),0)
       FROM flow_images i JOIN flow_spaces s ON i.space=s.id
       LEFT JOIN flow_members m ON m.space=i.space AND m.subject=$2
       LEFT JOIN flow_image_permissions g ON g.space=i.space AND g.image=i.image
          AND (g.expires IS NULL OR g.expires>$4)
          AND (g.subject='user:'||$2 OR g.subject='role:'||coalesce(m.team_role,m.role)
            OR EXISTS(SELECT 1 FROM flow_group_members gm WHERE gm.space=i.space AND gm.subject=$2 AND g.subject='group:'||gm.group_id))
       WHERE i.space=$1 AND s.id<>s.owner AND s.lifecycle='active' AND ($3::text IS NULL OR i.image=$3)
         AND (s.owner=$2 OR m.role='editor')
       GROUP BY i.space,i.image,s.owner")
       .bind(space.to_string()).bind(user.to_string()).bind(version.map(|v|v.to_string()))
       .bind(Utc::now().timestamp_millis()).fetch_all(&mut *conn).await.map_err(db)?;
    rows.into_iter()
        .map(|(id, sha, max, allow, deny, permanent)| {
            let current = rights(allow as u8, deny as u8, max as u8);
            let stable = rights(permanent as u8, deny as u8, max as u8);
            let delegable = if stable & DELEGATE == 0 {
                0
            } else {
                stable & !DELEGATE
            };
            Ok((
                (id.parse().map_err(|_| denied())?, sha),
                ImageActions { current, delegable },
            ))
        })
        .collect()
}
/// Resolve current permissions for exactly one ID and digest.
pub async fn image_rights(
    conn: &mut AnyConnection,
    space: Uuid,
    user: Uuid,
    image: Uuid,
    sha: &str,
) -> Result<u8, ApiError> {
    if space.is_nil() || user.is_nil() || image.is_nil() || !qemu::digest(sha) {
        return Err(denied());
    }
    Ok(image_actions(conn, space, user, Some(image))
        .await?
        .get(&(image, sha.to_owned()))
        .map_or(0, |a| a.current))
}

pub(crate) async fn grant(
    conn: &mut AnyConnection,
    space: Option<Uuid>,
    id: Uuid,
    sha: &str,
    actor: Uuid,
) -> Result<Option<DiskGrant>, ApiError> {
    let Some(space) = space else {
        return crate::disk_access::grant(conn, id, sha, actor).await;
    };
    if !crate::disk_access::eligible(conn, actor).await? {
        let installation: String =
            sqlx::query_scalar("SELECT value FROM meta WHERE key='installation_id'")
                .fetch_one(&mut *conn)
                .await
                .map_err(db)?;
        if actor.to_string() != installation {
            return Ok(None);
        }
    }
    let mask = image_rights(conn, space, actor, id, sha).await?;
    Ok((mask & USE != 0).then_some(DiskGrant {
        user_id: actor,
        can_use: true,
        can_snapshot: mask & SNAPSHOT != 0,
    }))
}
impl Store {
    /// Project references survive archival and the recovery window. A
    /// platform operation must take the distribution lock before checking.
    pub async fn project_image_references(
        &self,
    ) -> Result<std::collections::BTreeMap<Uuid, Vec<serde_json::Value>>, ApiError> {
        let rows:Vec<(String,String,String,String)>=sqlx::query_as(
            "SELECT i.image,s.id,s.title,s.lifecycle FROM flow_images i JOIN flow_spaces s ON s.id=i.space
             WHERE s.id<>s.owner AND s.lifecycle<>'purged' ORDER BY s.title,s.id")
            .fetch_all(&self.pool).await.map_err(db)?;
        let mut out = std::collections::BTreeMap::<Uuid, Vec<serde_json::Value>>::new();
        for (image, id, name, state) in rows {
            out.entry(image.parse().map_err(|_| denied())?)
                .or_default()
                .push(serde_json::json!({"id":id,"name":name,"state":state}));
        }
        Ok(out)
    }

    /// Evaluate direct grants only in the personal scope. Project launches
    /// require an independent authorization, even for the same user.
    pub async fn project_disk_grant(
        &self,
        space: Option<Uuid>,
        id: Uuid,
        sha: &str,
        actor: Uuid,
    ) -> Result<Option<DiskGrant>, ApiError> {
        grant(
            &mut *self.pool.acquire().await.map_err(db)?,
            space,
            id,
            sha,
            actor,
        )
        .await
    }
    /// Saving a new version from a team's offline disk requires a current
    /// usage, snapshot and maintenance grant. The new version is restricted
    /// to the platform reviewer. No project automatically inherits it.
    pub async fn can_prepare_version(
        &self,
        space: Option<Uuid>,
        image: Uuid,
        sha: &str,
        actor: Uuid,
    ) -> Result<bool, ApiError> {
        let Some(space) = space else {
            return Ok(actor == self.installation_id());
        };
        let mut db = self.pool.acquire().await.map_err(db)?;
        if actor != self.installation_id() && !crate::disk_access::eligible(&mut db, actor).await? {
            return Ok(false);
        }
        let required = USE | SNAPSHOT | MAINTAIN;
        Ok(image_rights(&mut db, space, actor, image, sha).await? & required == required)
    }

    /// Reconcile a queued copy against both its original scope and the
    /// current workspace. Detaching a workspace cannot convert a team
    /// request into a personal request (or vice versa).
    pub async fn copy_allowed(
        &self,
        workspace: Uuid,
        expected: Option<Uuid>,
        image: Uuid,
        sha: &str,
        actor: Uuid,
        version: bool,
    ) -> Result<bool, ApiError> {
        let mut db = self.pool.acquire().await.map_err(db)?;
        let actual = workspace_space(&mut db, actor, workspace).await?;
        if actual != expected {
            return Ok(false);
        }
        if actor == self.installation_id() && actual.is_none() {
            return Ok(true);
        }
        if actor != self.installation_id() && !crate::disk_access::eligible(&mut db, actor).await? {
            return Ok(false);
        }
        if let Some(id) = actual {
            let required = USE | SNAPSHOT | if version { MAINTAIN } else { 0 };
            return Ok(image_rights(&mut db, id, actor, image, sha).await? & required == required);
        }
        Ok(!version
            && grant(&mut db, None, image, sha, actor)
                .await?
                .is_some_and(|g| g.can_use && g.can_snapshot))
    }
}

/// Reserve project concurrency in the same metadata writer transaction as
/// ordinary allocation. Count uncollected runs, including pending starts.
pub(crate) async fn admission(
    tx: &mut MetadataTx<'_>,
    record: &str,
    actor: Uuid,
    id: Uuid,
) -> Result<(), ApiError> {
    let Some(space) = scope(&decode(record)?)? else {
        return Ok(());
    };
    let limit:Option<(Option<i64>,)>=sqlx::query_as("SELECT s.run_quota FROM flow_spaces s WHERE s.id=$1 AND s.owner<>s.id
         AND s.lifecycle='active' AND (s.owner=$2 OR EXISTS(SELECT 1 FROM flow_members m WHERE m.space=s.id AND m.subject=$2 AND m.role='editor')) FOR SHARE")
         .bind(space.to_string()).bind(actor.to_string()).fetch_optional(&mut **tx).await.map_err(db)?;
    let (ceiling,) = limit.ok_or_else(denied)?;
    if let Some(ceiling) = ceiling {
        let live:i64=sqlx::query_scalar("SELECT count(*) FROM sandboxes s JOIN meta p ON p.key='project-run.v1.'||s.id AND p.value=$1
            WHERE s.cleanup<>'complete' AND s.id<>$2")
            .bind(space.to_string()).bind(id.to_string()).fetch_one(&mut **tx).await.map_err(db)?;
        if live >= ceiling {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "Project sandbox limit reached",
            ));
        }
    }
    sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT DO NOTHING")
        .bind(format!("project-run.v1.{id}"))
        .bind(space.to_string())
        .execute(&mut **tx)
        .await
        .map_err(db)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_actions_never_outgrow_the_version_or_explicit_denial() {
        assert_eq!(rights(ALL, 0, USE), USE);
        assert_eq!(rights(USE | SNAPSHOT, USE, ALL), 0);
        assert_eq!(rights(ALL, MAINTAIN | SNAPSHOT, ALL), USE | DELEGATE);
        assert!(!valid_rights(SNAPSHOT));
        assert!(valid_rights(ALL));
    }
}
