//! Operators can release a disabled member's resources without impersonating
//! that member or accessing their files, screens, credentials or variables.
use super::*;
use goldenhoop_control::qemu::CopyAction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reclaim {
    installation_id: Uuid,
    owner: Uuid,
    target: Uuid,
    action: Action,
    generation: u64,
    version: i64,
    confirm: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    DeleteProject,
    DeleteSnapshot,
    RetryCleanup,
}
fn unavailable<T>(_: T) -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "Account resource inventory unavailable",
    )
}
fn changed() -> ApiError {
    ApiError::new(
        ErrorCode::Conflict,
        "Account enabled, in use or resource changed",
    )
}

pub(super) async fn resource(
    hub: &development::Hub,
    store: &Store,
    owner: Uuid,
    req: Request<Body>,
) -> Result<Response, ApiError> {
    let pool = store.development_catalog()?;
    if owner == store.installation_id() || owner.is_nil() {
        return Err(changed());
    }
    if req.method() == Method::GET {
        if !accounts::recipients(store)
            .await?
            .iter()
            .any(|u| u["id"] == owner.to_string() && u["enabled"] == false)
        {
            return Err(changed());
        }
        let rows:Vec<(String,i64)>=sqlx::query_as(
            "SELECT w.record,CAST(COALESCE(SUM(length(r.archive)),0) AS BIGINT) FROM workspaces w LEFT JOIN revisions r ON r.id=w.id WHERE w.owner=$1 GROUP BY w.id")
            .bind(owner.to_string()).fetch_all(&pool).await.map_err(unavailable)?;
        let mut projects = Vec::new();
        for (v, bytes) in rows {
            let r: Value = serde_json::from_str(&v).map_err(unavailable)?;
            projects.push(json!({"id":r["id"],"environment":r["settings"]["environment"],"generation":r["generation"],"version":r["version"],
                "machine":r["settings"]["machine"],"archive_bytes":bytes,"released":r["sandbox"].is_null()&&r["retiring"].is_null()&&r["pending_disk"].is_null()}));
        }
        let mut points = Vec::new();
        if let Some(vm) = &hub.qemu {
            for v in vm.disk_tasks(owner)? {
                if v.action == CopyAction::Snapshot || v.pending() {
                    points.push(json!({"id":v.id,"project":v.project,"image":v.image,"action":v.action,
                     "bytes":v.bytes,"generation":v.generation,"ready":v.complete(),"retry_cleanup":v.cleanup_waiting()}));
                }
            }
        }
        return Ok(
            Json(json!({"owner":owner,"workspaces":projects,"snapshots":points})).into_response(),
        );
    }
    if req.method() != Method::POST
        || req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .and_then(|x| x.split(';').next())
            != Some("application/json")
    {
        return Err(bad("Expected a JSON resource action"));
    }
    let bytes = axum::body::to_bytes(req.into_body(), 4096)
        .await
        .map_err(|_| bad("Invalid request size"))?;
    let r: Reclaim = serde_json::from_slice(&bytes).map_err(|_| bad("Invalid resource action"))?;
    if r.installation_id != store.installation_id()
        || !r.confirm
        || r.owner != owner
        || r.target.is_nil()
    {
        return Err(bad("Confirm this resource in the current installation"));
    }
    let _guard = hub
        .workspace_lock(r.target)
        .map_err(unavailable)?
        .try_lock_owned()
        .map_err(|_| changed())?;
    let mut tx = pool.begin().await.map_err(unavailable)?;
    // Hold the same account lock through the final check and the irreversible
    // hand-off. A concurrent reactivation must either precede or follow it.
    sqlx::query("SELECT key FROM meta WHERE key='browser-write-v1' FOR UPDATE")
        .fetch_one(&mut *tx)
        .await
        .map_err(unavailable)?;
    let account: Option<String> =
        sqlx::query_scalar("SELECT value FROM meta WHERE key=$1 FOR UPDATE")
            .bind(format!("browser-user-v1.{owner}"))
            .fetch_optional(&mut *tx)
            .await
            .map_err(unavailable)?;
    let a: Value = serde_json::from_str(&account.ok_or_else(changed)?).map_err(unavailable)?;
    if a["id"] != owner.to_string() || a["enabled"] != false {
        return Err(changed());
    }
    let async_action = match r.action {
        Action::DeleteProject => {
            let v:Option<String>=sqlx::query_scalar("SELECT record FROM workspaces WHERE owner=$1 AND id=$2 AND sandbox IS NULL FOR UPDATE")
                .bind(owner.to_string()).bind(r.target.to_string()).fetch_optional(&mut *tx).await.map_err(unavailable)?;
            let record: Value =
                serde_json::from_str(&v.ok_or_else(changed)?).map_err(unavailable)?;
            if record["id"] != r.target.to_string()
                || record["owner"] != owner.to_string()
                || record["generation"] != r.generation
                || record["version"] != r.version
                || !record["sandbox"].is_null()
                || !record["retiring"].is_null()
                || !record["pending_disk"].is_null()
            {
                return Err(changed());
            }
            if record["settings"]["machine"] == true {
                tokio::time::timeout(
                    Duration::from_secs(12),
                    hub.qemu
                        .as_ref()
                        .ok_or_else(changed)?
                        .delete_system(r.target),
                )
                .await
                .map_err(unavailable)??;
            }
            let n =
                sqlx::query("DELETE FROM workspaces WHERE owner=$1 AND id=$2 AND sandbox IS NULL")
                    .bind(owner.to_string())
                    .bind(r.target.to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(unavailable)?
                    .rows_affected();
            if n != 1 {
                return Err(changed());
            }
            false
        }
        Action::DeleteSnapshot | Action::RetryCleanup => {
            let vm = hub.qemu.as_ref().ok_or_else(changed)?;
            let v = vm.task(owner, r.target)?.ok_or_else(changed)?;
            if v.generation != r.generation {
                return Err(changed());
            }
            if matches!(r.action, Action::DeleteSnapshot) {
                vm.delete_point(owner, r.target)?;
            } else if v.cleanup_waiting() {
                vm.retry_copy(owner, r.target)?;
            } else {
                return Err(changed());
            }
            vm.enqueue_disk(r.target).await?;
            true
        }
    };
    sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2)").bind(format!("reclaim-audit.{}",Uuid::new_v4())).bind(json!({
        "target":r.target,"owner":owner,"generation":r.generation,"version":r.version,"time":chrono::Utc::now(),"queued":async_action
    }).to_string()).execute(&mut *tx).await.map_err(unavailable)?;
    tx.commit().await.map_err(unavailable)?;
    Ok((
        if async_action {
            StatusCode::ACCEPTED
        } else {
            StatusCode::OK
        },
        Json(json!({"target":r.target,"queued":async_action})),
    )
        .into_response())
}
