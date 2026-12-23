//! Existing per-user grants are rows in the same version/subject tables as
//! project grants. They belong only to the installation's personal space.
//! The old metadata payload is a write-through rollback projection. It is
//! compared at startup but is never consulted when authorizing a request.
use super::*;
use sqlx::AnyConnection;

pub(super) async fn read(
    conn: &mut AnyConnection,
    image: Uuid,
) -> Result<Option<DiskAccess>, ApiError> {
    let raw:Option<String>=sqlx::query_scalar(
        "SELECT json_build_object('sha256',i.sha,'revision',i.personal_revision,'grants',
          coalesce(json_agg(json_build_object('user_id',substr(g.subject,6),'can_use',(g.allowed&1)=1,
          'can_snapshot',(g.allowed&2)=2) ORDER BY g.subject) FILTER (WHERE g.subject IS NOT NULL),'[]'))::text
          FROM flow_images i LEFT JOIN flow_image_permissions g ON g.space=i.space AND g.image=i.image
          WHERE i.image=$1 AND i.space=(SELECT value FROM meta WHERE key='installation_id')
          GROUP BY i.space,i.image")
        .bind(image.to_string()).fetch_optional(conn).await.map_err(db)?;
    raw.as_deref().map(decode).transpose()
}

async fn put(conn: &mut AnyConnection, image: Uuid, a: &DiskAccess) -> Result<(), ApiError> {
    let id = image.to_string();
    let revision = i64::try_from(a.revision).map_err(|_| stale())?;
    if !qemu::digest(&a.sha256)
        || image.is_nil()
        || a.grants.iter().any(|g| !g.can_use || g.user_id.is_nil())
    {
        return Err(stale());
    }
    let inserted=sqlx::query("INSERT INTO flow_images(space,image,sha,label,ceiling,personal_revision)
          SELECT value,$1,$2,'',3,$3 FROM meta WHERE key='installation_id'
          ON CONFLICT(space,image) DO UPDATE SET personal_revision=excluded.personal_revision
          WHERE flow_images.sha=excluded.sha AND flow_images.personal_revision<excluded.personal_revision")
        .bind(&id).bind(&a.sha256).bind(revision).execute(&mut *conn).await.map_err(db)?;
    if inserted.rows_affected() != 1 {
        return Err(stale());
    }
    sqlx::query("DELETE FROM flow_image_permissions WHERE image=$1 AND space=(SELECT value FROM meta WHERE key='installation_id')")
       .bind(&id).execute(&mut *conn).await.map_err(db)?;
    sqlx::query("INSERT INTO flow_image_permissions(space,image,subject,allowed,denied)
        SELECT m.value,$1,'user:'||(v->>'user_id'),CASE WHEN (v->>'can_snapshot')::boolean THEN 3 ELSE 1 END,0
        FROM meta m CROSS JOIN jsonb_array_elements($2::jsonb) v WHERE m.key='installation_id'")
        .bind(&id).bind(encode(&a.grants)?).execute(&mut *conn).await.map_err(db)?;
    if read(conn, image).await?.as_ref() != Some(a) {
        return Err(stale());
    }
    Ok(())
}

/// Create the forward-compatible projection inside the caller's writer
/// transaction. Older nodes can safely read it during an authorized rollback.
pub(super) async fn replace(
    conn: &mut AnyConnection,
    image: Uuid,
    a: &DiskAccess,
) -> Result<(), ApiError> {
    put(conn, image, a).await?;
    sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT(key) DO UPDATE SET value=excluded.value")
        .bind(policy_key(image)).bind(encode(a)?).execute(conn).await.map_err(db)?;
    Ok(())
}

#[cfg(feature = "postgres")]
pub(crate) async fn migrate(store: &Store) -> Result<(), ApiError> {
    let mut tx = store.pool.begin().await.map_err(db)?;
    sqlx::query("INSERT INTO meta(key,value) VALUES('browser-write-v1','1') ON CONFLICT(key) DO UPDATE SET value=excluded.value")
        .execute(&mut *tx).await.map_err(db)?;
    let sid = store.installation_id().to_string();
    sqlx::query("INSERT INTO flow_spaces(id,owner,title,created) VALUES($1,$1,'',$2) ON CONFLICT(id) DO NOTHING")
        .bind(&sid).bind(Utc::now().timestamp_millis()).execute(&mut *tx).await.map_err(db)?;
    let owner: String = sqlx::query_scalar("SELECT owner FROM flow_spaces WHERE id=$1")
        .bind(&sid)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
    if owner != sid {
        return Err(stale());
    }
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT key,value FROM meta WHERE key LIKE 'qemu-access-v1.%' ORDER BY key")
            .fetch_all(&mut *tx)
            .await
            .map_err(db)?;
    for (key, raw) in rows {
        let image = key
            .strip_prefix("qemu-access-v1.")
            .and_then(|s| s.parse().ok())
            .ok_or_else(stale)?;
        let old: DiskAccess = decode(&raw)?;
        match read(&mut tx, image).await? {
            Some(current) if current == old => (),
            // An older installation may have written a strictly newer
            // revision during a rollback. Same-revision drift is never OK.
            Some(current) if current.revision >= old.revision => return Err(stale()),
            _ => put(&mut tx, image, &old).await?,
        }
    }
    tx.commit().await.map_err(db)
}
