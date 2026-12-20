//! A generation owns at most one hibernation capture and one restoration target.
//! The existing worker performs admission, capture and restore. Their database
//! commits also record the workspace transition, so a lost HTTP reply or a
//! worker restart never requires guessing whether a second operation is needed.
use super::*;

const PRIVATE_PREFIX: &str = "gh-desktop:";
const HIBERNATE: &str = "gh-desktop:hibernate:";
const RESUME: &str = "gh-desktop:resume:";
const DISCARD: &str = "gh-desktop:discard:";

/// Internal admission parameters; the idempotency key must stay off the public wire.
pub struct DesktopHibernatePlan {
    pub source_id: Uuid,
    pub idempotency_key: String,
}
pub struct DesktopResumePlan {
    pub source_id: Uuid,
    pub snapshot_id: Uuid,
    pub request: RestoreSnapshot,
    pub idempotency_key: String,
}

struct Current {
    state: DesktopLifecycleState,
    nonce: String,
    snapshot: Option<Uuid>,
    previous_managed: bool,
    restore_started: bool,
    request: CreateSandbox,
}
fn denied() -> ApiError {
    ApiError::new(
        ErrorCode::Forbidden,
        "desktop is outside the resource grant",
    )
}
fn uuid(s: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(s).map_err(|_| internal())
}

impl Store {
    async fn desktop_current(&self, id: Uuid, scope: &KeyResources) -> Result<Current, ApiError> {
        if !scope.permits(id) {
            return Err(denied());
        }
        let row = sqlx::query(
            "SELECT b.*,g.generation,g.lifecycle_nonce,g.hibernate_snapshot_id,g.resume_sandbox_id,
                EXISTS(SELECT 1 FROM meta m JOIN executions e ON e.id=m.value
                    JOIN sessions se ON se.execution_id=e.id WHERE m.key='workbench.display.'||b.id
                    AND e.sandbox_id=b.id AND e.state='running' AND e.cancel_requested=0) AS active_display,
                s.state AS capture_state,op.state AS restore_state,g.discard_operation_id,
                gc.state AS discard_state,
                CASE WHEN s.state='unknown' AND s.source_sandbox_id=b.id AND s.dispatched=1
                     AND json_extract(s.request,'$.kind')='memory_and_disk'
                     AND s.capture_refusal IS NULL AND s.collect_operation IS NULL AND s.runtime_reference IS NULL
                     AND ((s.source_fenced=1 AND s.source_collected=0 AND s.source_handle=b.handle)
                       OR (s.source_fenced=0 AND s.source_collected=1 AND b.cleanup='complete'))
                     AND EXISTS(SELECT 1 FROM operations cap WHERE cap.id=s.create_operation
                         AND cap.resource_id=s.id AND cap.kind='snapshot_capture' AND cap.state='running')
                   THEN json_extract(s.payload,'$.error') END AS capture_observation_error,
                (s.runtime_reference IS NULL AND json_extract(s.payload,'$.cleanup')='complete') AS reclaimed,
                EXISTS(SELECT 1 FROM snapshots f WHERE f.source_sandbox_id=b.id AND f.source_fenced=1) AS fenced,
                (g.generation=1 OR EXISTS(SELECT 1 FROM snapshot_restorations restored
                  WHERE restored.snapshot_id=g.snapshot_id AND restored.target_id=b.id AND restored.active=1
                    AND restored.collected=0 AND restored.runtime_handle=b.handle)) AS bound,
                EXISTS(SELECT 1 FROM desktop_workspace_generations prev
                   WHERE prev.workspace_id=g.workspace_id AND prev.generation=g.generation-1
                    AND prev.hibernate_snapshot_id=g.snapshot_id AND prev.resume_sandbox_id=g.sandbox_id) AS previous_managed,
                EXISTS(SELECT 1 FROM snapshots snap JOIN operations cap ON cap.id=snap.create_operation
                   WHERE snap.id=g.hibernate_snapshot_id AND snap.source_sandbox_id=b.id
                     AND snap.state='ready' AND snap.source_collected=1 AND snap.source_fenced=0
                     AND snap.runtime_reference IS NOT NULL AND cap.kind='snapshot_capture'
                     AND cap.resource_id=snap.id AND cap.state='succeeded'
                     AND b.state='terminated' AND b.desired='terminated' AND b.cleanup='complete') AS collected
             FROM desktop_workspace_generations g JOIN sandboxes b ON b.id=g.sandbox_id
             LEFT JOIN snapshots s ON s.id=g.hibernate_snapshot_id
             LEFT JOIN operations gc ON gc.id=g.discard_operation_id AND gc.id=s.collect_operation
                  AND gc.resource_id=s.id AND gc.kind='snapshot_collect'
             LEFT JOIN snapshot_restorations r ON r.snapshot_id=s.id AND r.target_id=g.resume_sandbox_id
             LEFT JOIN operations op ON op.id=r.operation_id
             WHERE g.workspace_id=$1 ORDER BY g.generation DESC LIMIT 1"
        )
    .bind(id.to_string())
    .fetch_optional(&self.pool)
    .await.map_err(db)?
         .ok_or_else(|| not_found("desktop workspace"))?;
        let sandbox_id = uuid(row.try_get("id").map_err(db)?)?;
        if !scope.permits(sandbox_id) {
            return Err(denied());
        }
        let stored = sandbox_row(&row)?;
        let flag = |name: &str| row.try_get::<DbFlag, _>(name).map(|v| v.0).map_err(db);
        let snapshot = row
            .try_get::<Option<&str>, _>("hibernate_snapshot_id")
            .map_err(db)?
            .map(uuid)
            .transpose()?;
        let capture: Option<&str> = row.try_get("capture_state").map_err(db)?;
        let restore: Option<&str> = row.try_get("restore_state").map_err(db)?;
        let target: Option<&str> = row.try_get("resume_sandbox_id").map_err(db)?;
        let phase = if row
            .try_get::<Option<&str>, _>("discard_operation_id")
            .map_err(db)?
            .is_some()
        {
            match (
                capture,
                row.try_get::<Option<&str>, _>("discard_state")
                    .map_err(db)?,
            ) {
                (Some("collected"), Some("succeeded")) if flag("reclaimed")? => {
                    DesktopPhase::Discarded
                }
                (Some("collecting"), Some("pending" | "running")) => DesktopPhase::Discarding,
                _ => DesktopPhase::Unavailable,
            }
        } else {
            match (snapshot, capture, target, restore) {
                (None, None, None, None)
                    if target_ok(&stored, sandbox_id, flag("active_display")?).is_ok()
                        && flag("bound")?
                        && !flag("fenced")? =>
                {
                    DesktopPhase::Active
                }
                (Some(_), Some("failed" | "collected" | "collecting"), _, _)
                | (_, _, Some(_), Some("failed" | "cancelled")) => DesktopPhase::Failed,
                (Some(_), Some("ready"), Some(_), Some("pending" | "running")) => {
                    DesktopPhase::Resuming
                }
                (Some(_), Some("ready"), None, None) if flag("collected")? => {
                    DesktopPhase::Hibernated
                }
                (Some(_), Some("pending" | "capturing" | "ready"), None, None) => {
                    DesktopPhase::Hibernating
                }
                (Some(_), Some("unknown"), None, None) => {
                    // The worker still inspects this exact dispatch; it has no permission
                    // to capture again. A missed observation is not proof of hibernation.
                    let error = row
                        .try_get::<Option<&str>, _>("capture_observation_error")
                        .map_err(db)?
                        .map(decode::<ApiError>)
                        .transpose()?;
                    if error.is_some_and(|e| e.code == ErrorCode::BackendUnavailable && e.retryable)
                    {
                        DesktopPhase::Hibernating
                    } else {
                        DesktopPhase::Unavailable
                    }
                }
                _ => DesktopPhase::Unavailable,
            }
        };
        Ok(Current {
            state: DesktopLifecycleState {
                workspace_id: id,
                sandbox_id,
                generation: generation(&row)?,
                phase,
            },
            nonce: row.try_get("lifecycle_nonce").map_err(db)?,
            snapshot,
            previous_managed: flag("previous_managed")?,
            restore_started: target.is_some(),
            request: stored.request,
        })
    }

    /// List enrolled anchors, including sleeping workspaces whose VM is gone.
    /// Collection access requires installation-wide read permission at the API.
    pub async fn desktop_page(
        &self,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<DesktopPage, ApiError> {
        self.visible_desktops(after, limit, true).await
    }

    /// Hide private image trials before paginating a non-administrator's
    /// desktop list so that even the cursor cannot identify a private run.
    pub async fn visible_desktops(
        &self,
        after: Option<Uuid>,
        limit: u32,
        administrator: bool,
    ) -> Result<DesktopPage, ApiError> {
        if !(1..=100).contains(&limit) {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "workspace page limit must be 1..100",
            ));
        }
        let anchors: Vec<String> = sqlx::query_scalar(
            "SELECT workspace_id FROM desktop_workspace_generations
             WHERE generation=1 AND workspace_id>$1 AND ($2=1 OR NOT EXISTS
               (SELECT 1 FROM meta WHERE key='private-review-v1.' || workspace_id))
             ORDER BY workspace_id LIMIT $3",
        )
        .bind(after.map(|id| id.to_string()).unwrap_or_default())
        .bind(i32::from(administrator))
        .bind(i64::from(limit) + 1)
        .fetch_all(&self.pool)
        .await
        .map_err(db)?;
        let mut items = Vec::with_capacity(anchors.len());
        for anchor in anchors.iter().take(limit as usize) {
            items.push(
                self.scoped_desktop_state(uuid(anchor)?, &KeyResources::All)
                    .await?,
            );
        }
        let next_cursor = if anchors.len() > limit as usize {
            items.last().map(|item| item.workspace_id)
        } else {
            None
        };
        Ok(DesktopPage { items, next_cursor })
    }

    /// Most recent command creation on this sandbox. Used to detect short SDK
    /// actions that both started and finished between worker scans.
    pub async fn desktop_activity(&self, sandbox: Uuid) -> Result<Option<Uuid>, ApiError> {
        let last: Option<String> = sqlx::query_scalar(LAST_ACTION)
            .bind(sandbox.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(db)?;
        last.as_deref().map(uuid).transpose()
    }

    /// Expire only an opt-in checkpoint after its full retention period. Always
    /// resolve under the current anchor and recheck generation during collection.
    pub async fn expire_desktop_checkpoint(
        &self,
        desktop: DesktopLifecycleState,
        seconds: u32,
    ) -> Result<(), ApiError> {
        let current = self
            .desktop_current(desktop.workspace_id, &KeyResources::All)
            .await?;
        if current.state != desktop || desktop.phase != DesktopPhase::Hibernated || seconds == 0 {
            return Err(stale());
        }
        let snapshot = self
            .snapshot(current.snapshot.ok_or_else(internal)?)
            .await?
            .snapshot;
        let since = snapshot.observed_at.ok_or_else(unavailable)?;
        if Utc::now().signed_duration_since(since).num_seconds() >= i64::from(seconds) {
            self.discard_desktop(desktop.workspace_id, desktop.generation, &KeyResources::All)
                .await?;
        }
        Ok(())
    }

    pub async fn scoped_desktop_state(
        &self,
        id: Uuid,
        scope: &KeyResources,
    ) -> Result<DesktopLifecycleState, ApiError> {
        Ok(self.desktop_current(id, scope).await?.state)
    }
    pub async fn desktop_hibernate_plan(
        &self,
        id: Uuid,
        generation: NonZeroU64,
        scope: &KeyResources,
    ) -> Result<Option<DesktopHibernatePlan>, ApiError> {
        let c = self.desktop_current(id, scope).await?;
        if c.state.generation != generation {
            return Err(stale());
        }
        if c.request.profile != "local-firecracker" {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "This sandbox supports project saves, not memory capture",
            ));
        }
        if c.snapshot.is_some() {
            return Ok(None);
        }
        if c.state.phase != DesktopPhase::Active {
            return Err(unavailable());
        }
        Ok(Some(DesktopHibernatePlan {
            source_id: c.state.sandbox_id,
            idempotency_key: format!("{HIBERNATE}{}", c.nonce),
        }))
    }
    pub async fn desktop_resume_plan(
        &self,
        id: Uuid,
        generation: NonZeroU64,
        scope: &KeyResources,
    ) -> Result<Option<DesktopResumePlan>, ApiError> {
        if !matches!(scope, KeyResources::All) {
            return Err(denied());
        }
        let c = self.desktop_current(id, scope).await?;
        if c.state.generation != generation {
            return if generation.get().checked_add(1) == Some(c.state.generation.get())
                && c.previous_managed
            {
                Ok(None)
            } else {
                Err(stale())
            };
        }
        if c.restore_started {
            return Ok(None);
        }
        if c.state.phase != DesktopPhase::Hibernated {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "workspace has no ready memory snapshot with confirmed source collection",
            ));
        }
        let mut target = c.request;
        target.metadata.remove(MEMORY_FORK_METADATA);
        Ok(Some(DesktopResumePlan {
            source_id: c.state.sandbox_id,
            snapshot_id: c.snapshot.ok_or_else(internal)?,
            request: RestoreSnapshot { target },
            idempotency_key: format!("{RESUME}{}", c.nonce),
        }))
    }

    /// Permanently retire a hibernated generation without starting a VM. Retry the
    /// same generation after a lost reply; Discarded requires native collection.
    pub async fn discard_desktop(
        &self,
        id: Uuid,
        generation: NonZeroU64,
        scope: &KeyResources,
    ) -> Result<DesktopLifecycleState, ApiError> {
        let current = self.desktop_current(id, scope).await?;
        if current.state.generation != generation {
            return Err(stale());
        }
        match current.state.phase {
            DesktopPhase::Discarded | DesktopPhase::Discarding => return Ok(current.state),
            DesktopPhase::Hibernated => (),
            _ => {
                return Err(ApiError::new(
                    ErrorCode::InvalidState,
                    "only a fully hibernated desktop can be discarded",
                ));
            }
        }
        self.delete_snapshot(
            current.snapshot.ok_or_else(internal)?,
            &format!("{DISCARD}{}", current.nonce),
        )
        .await?;
        self.scoped_desktop_state(id, scope).await
    }
}

pub(crate) const LAST_ACTION: &str = "SELECT id FROM executions WHERE sandbox_id=$1
    ORDER BY json_extract(payload,'$.created_at') DESC, id DESC LIMIT 1";

/// Called inside the original capture's admission transaction, after its rows
/// are inserted. Invalid or stale private requests roll back the entire intent.
pub(crate) async fn admitted_capture(
    tx: &mut MetadataTx<'_>,
    source: Uuid,
    kind: SnapshotKind,
    key: &str,
    id: Uuid,
) -> Result<(), ApiError> {
    if !key.starts_with(PRIVATE_PREFIX) {
        return Ok(());
    }
    let nonce = key.strip_prefix(HIBERNATE).ok_or_else(stale)?;
    if kind != SnapshotKind::MemoryAndDisk {
        return Err(stale());
    }
    let matched = sqlx::query(
        "UPDATE desktop_workspace_generations SET hibernate_snapshot_id=$1
        WHERE sandbox_id=$2 AND lifecycle_nonce=$3 AND hibernate_snapshot_id IS NULL AND NOT EXISTS(
        SELECT 1 FROM desktop_workspace_generations n WHERE n.workspace_id=desktop_workspace_generations.workspace_id
               AND n.generation>desktop_workspace_generations.generation)",
    )
    .bind(id.to_string())
    .bind(source.to_string())
    .bind(nonce)
    .execute(&mut **tx)
    .await.map_err(db)?.rows_affected();
    if matched != 1 {
        return Err(stale());
    }
    Ok(())
}

pub(crate) async fn capture_ready(
    tx: &mut MetadataTx<'_>,
    capture: &StoredSnapshot,
) -> Result<(), ApiError> {
    let nonce: Option<String> = sqlx::query_scalar(
        "SELECT lifecycle_nonce FROM desktop_workspace_generations WHERE hibernate_snapshot_id=$1 AND sandbox_id=$2",
    )
    .bind(capture.snapshot.id.to_string())
    .bind(capture.snapshot.source_sandbox_id.to_string())
    .fetch_optional(&mut **tx)
    .await.map_err(db)?;
    if let Some(nonce) = nonce {
        // Ready, its positive backend proof, and the termination intent commit together.
        if capture.snapshot.kind != SnapshotKind::MemoryAndDisk {
            return Err(internal());
        }
        if !capture.source_collected {
            Store::set_desired_tx(
                tx,
                capture.snapshot.source_sandbox_id,
                DesiredState::Terminated,
                &format!("{PRIVATE_PREFIX}collect:{nonce}"),
                None,
            )
            .await?;
        }
    }
    Ok(())
}

pub(crate) async fn admitted_restore(
    tx: &mut MetadataTx<'_>,
    snapshot: Uuid,
    target: Uuid,
    request: &RestoreSnapshot,
    key: &str,
) -> Result<(), ApiError> {
    let record = sqlx::query(
        "SELECT sandbox_id,lifecycle_nonce FROM desktop_workspace_generations WHERE hibernate_snapshot_id=$1",
    )
    .bind(snapshot.to_string())
    .fetch_optional(&mut **tx)
    .await.map_err(db)?;
    let Some(r) = record else {
        return if key.starts_with(PRIVATE_PREFIX) {
            Err(stale())
        } else {
            Ok(())
        };
    };
    if memory_fork(&request.target) {
        let DbFlag(active)=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM desktop_workspace_generations g WHERE g.hibernate_snapshot_id=$1 AND g.resume_sandbox_id IS NULL AND g.discard_operation_id IS NULL AND NOT EXISTS(SELECT 1 FROM desktop_workspace_generations n WHERE n.workspace_id=g.workspace_id AND n.generation>g.generation))")
            .bind(snapshot.to_string()).fetch_one(&mut **tx).await.map_err(db)?;
        if !active || key.starts_with(PRIVATE_PREFIX) {
            return Err(stale());
        }
        // A branch does not advance the original desktop's generation or steal its resume nonce.
        return Ok(());
    }
    let nonce: &str = r.try_get("lifecycle_nonce").map_err(db)?;
    if key.strip_prefix(RESUME) != Some(nonce) {
        return Err(ApiError::new(
            ErrorCode::InvalidState,
            "restore a hibernated desktop through its workspace",
        ));
    }
    let mut source = isolated::source(tx, uuid(r.try_get("sandbox_id").map_err(db)?)?).await?;
    source.request.metadata.remove(MEMORY_FORK_METADATA);
    if encode(&request.target)? != encode(&source.request)?
        || source.sandbox.state != SandboxState::Terminated
        || source.sandbox.cleanup != CleanupState::Complete
    {
        return Err(stale());
    }
    let matched = sqlx::query(
        "UPDATE desktop_workspace_generations SET resume_sandbox_id=$1
        WHERE hibernate_snapshot_id=$2 AND resume_sandbox_id IS NULL AND discard_operation_id IS NULL AND NOT EXISTS(
        SELECT 1 FROM desktop_workspace_generations n WHERE n.workspace_id=desktop_workspace_generations.workspace_id
               AND n.generation>desktop_workspace_generations.generation)",
    )
    .bind(target.to_string())
    .bind(snapshot.to_string())
    .execute(&mut **tx)
    .await.map_err(db)?.rows_affected();
    if matched != 1 {
        return Err(stale());
    }
    Ok(())
}

/// Only the internal discard key can release this pin. The row, idempotency
/// reservation and native collection operation commit in the same transaction.
pub(crate) async fn admitted_discard(
    tx: &mut MetadataTx<'_>,
    s: &StoredSnapshot,
    key: &str,
    operation: Uuid,
) -> Result<(), ApiError> {
    if !key.starts_with(PRIVATE_PREFIX) {
        return Ok(());
    }
    let nonce = key.strip_prefix(DISCARD).ok_or_else(stale)?;
    if s.snapshot.kind != SnapshotKind::MemoryAndDisk
        || s.snapshot.state != SnapshotState::Ready
        || s.snapshot.cleanup != CleanupState::Pending
        || !s.dispatched
        || !s.source_collected
        || s.source_fenced
        || s.collect_operation.is_some()
        || s.runtime_reference.is_none()
    {
        return Err(stale());
    }
    let matched = sqlx::query("UPDATE desktop_workspace_generations SET discard_operation_id=$1
       WHERE hibernate_snapshot_id=$2 AND sandbox_id=$3 AND lifecycle_nonce=$4
         AND resume_sandbox_id IS NULL AND discard_operation_id IS NULL
         AND EXISTS (SELECT 1 FROM sandboxes b JOIN operations c ON c.id=$5
                     WHERE b.id=$3 AND b.state='terminated' AND b.desired='terminated' AND b.cleanup='complete'
                       AND c.kind='snapshot_capture' AND c.resource_id=$2 AND c.state='succeeded')
         AND NOT EXISTS (SELECT 1 FROM desktop_workspace_generations n
                    WHERE n.workspace_id=desktop_workspace_generations.workspace_id
                      AND n.generation>desktop_workspace_generations.generation)")
         .bind(operation.to_string()).bind(s.snapshot.id.to_string()).bind(s.snapshot.source_sandbox_id.to_string())
         .bind(nonce).bind(s.create_operation.to_string()).execute(&mut **tx).await.map_err(db)?;
    if matched.rows_affected() != 1 {
        return Err(stale());
    }
    Ok(())
}
pub(crate) async fn restore_active(
    tx: &mut MetadataTx<'_>,
    r: &StoredRestoration,
) -> Result<(), ApiError> {
    if r.target
        .metadata
        .get(MEMORY_FORK_METADATA)
        .is_some_and(|s| s == MEMORY_FORK_VERSION)
    {
        // Only a previously enrolled desktop can confer desktop identity on a new branch.
        sqlx::query("INSERT INTO desktop_workspace_generations(workspace_id,generation,sandbox_id,lifecycle_nonce)
            SELECT $1,1,$1,$2 WHERE EXISTS (SELECT 1 FROM desktop_workspace_generations g
              JOIN snapshot_restorations r ON r.snapshot_id=g.hibernate_snapshot_id
              WHERE g.hibernate_snapshot_id=$3 AND r.target_id=$1 AND r.forked=1 AND r.active=1 AND r.collected=0)
            ON CONFLICT(workspace_id,generation) DO NOTHING")
            .bind(r.target.id.to_string()).bind(Uuid::new_v4().to_string()).bind(r.snapshot_id.to_string())
            .execute(&mut **tx).await.map_err(db)?;
        return Ok(());
    }
    let generation_row = sqlx::query(
        "SELECT workspace_id,generation,sandbox_id FROM desktop_workspace_generations WHERE hibernate_snapshot_id=$1 AND resume_sandbox_id=$2",
    )
    .bind(r.snapshot_id.to_string())
    .bind(r.target.id.to_string())
    .fetch_optional(&mut **tx)
    .await.map_err(db)?;
    if let Some(row) = generation_row {
        let workspace_id = uuid(row.try_get("workspace_id").map_err(db)?)?;
        let source_id = uuid(row.try_get("sandbox_id").map_err(db)?)?;
        Store::advance_desktop_tx(
            tx,
            workspace_id,
            generation(&row)?,
            source_id,
            r.snapshot_id,
            r.target.id,
        )
        .await?;
    }
    Ok(())
}
pub(crate) async fn require_releasable(
    tx: &mut MetadataTx<'_>,
    snapshot: Uuid,
) -> Result<(), ApiError> {
    let DbFlag(held) = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM desktop_workspace_generations g
         JOIN snapshots s ON s.id=g.hibernate_snapshot_id
         WHERE s.id=$1 AND g.discard_operation_id IS NULL AND s.state NOT IN('failed','collected') AND NOT EXISTS(
           SELECT 1 FROM desktop_workspace_generations n WHERE n.workspace_id=g.workspace_id AND n.generation>g.generation))",
    )
    .bind(snapshot.to_string())
    .fetch_one(&mut **tx)
    .await.map_err(db)?;
    if held {
        return Err(ApiError::new(
            ErrorCode::InvalidState,
            "snapshot is retained by its current desktop workspace",
        ));
    }
    Ok(())
}
