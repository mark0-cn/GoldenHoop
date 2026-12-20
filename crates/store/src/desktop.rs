//! The first sandbox is the workspace's authorization anchor. Its successors
//! can only come from the existing single-target memory restoration protocol.
use super::*;
use std::num::NonZeroU64;

pub(super) mod lifecycle;
pub(super) mod policy;

fn unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::InvalidState,
        "desktop sandbox is not accepting connections",
    )
}

fn stale() -> ApiError {
    ApiError::new(
        ErrorCode::Conflict,
        "desktop workspace generation has changed",
    )
}

fn generation(row: &MetadataRow) -> Result<NonZeroU64, ApiError> {
    u64::try_from(row.try_get::<i64, _>("generation").map_err(db)?)
        .ok()
        .and_then(NonZeroU64::new)
        .ok_or_else(internal)
}

fn target_ok(stored: &StoredSandbox, id: Uuid, active_display: bool) -> Result<(), ApiError> {
    let sandbox = &stored.sandbox;
    let container = sandbox.profile == "kubernetes-gvisor" && active_display;
    let vm = goldenhoop_protocol::qemu::profile(&sandbox.profile);
    if (!container && !vm && sandbox.profile != "local-firecracker")
        || (vm && stored.request.feature_limit.is_some())
        || stored.request.profile != sandbox.profile
        || stored.request.network != NetworkPolicy::default()
        || !stored.request.volumes.is_empty()
    {
        return Err(ApiError::new(
            ErrorCode::UnsupportedCapability,
            "desktop requires a verified native or graphical sandbox without guest networking or volumes",
        ));
    }
    if stored
        .request
        .feature_limit
        .as_ref()
        .is_some_and(|allowed| {
            [
                Capability::Commands,
                Capability::Files,
                if container {
                    Capability::ShellSessions
                } else {
                    Capability::MemorySnapshot
                },
            ]
            .iter()
            .any(|required| !allowed.contains(required))
        })
    {
        return Err(ApiError::new(
            ErrorCode::Forbidden,
            "desktop exceeds the sandbox feature ceiling",
        ));
    }
    if sandbox.id != id
        || sandbox.state != SandboxState::Running
        || sandbox.desired_state != DesiredState::Running
        || sandbox.cleanup != CleanupState::Pending
        || !stored.ever_running
        || goldenhoop_core::expired(sandbox, Utc::now())
        || stored.handle.as_ref().is_none_or(|h| {
            h.sandbox_id != id || h.profile != sandbox.profile || h.backend_ref.is_empty()
        })
    {
        return Err(unavailable());
    }
    Ok(())
}

// Read the entire route in one database snapshot. A freeze or GC can still
// happen after this result; the transport must recheck before admitting I/O.
async fn live<'e>(
    executor: impl sqlx::Executor<'e, Database = MetadataDb>,
    workspace_id: Uuid,
    resources: &KeyResources,
) -> Result<WorkspaceDesktop, ApiError> {
    let denied = || {
        ApiError::new(
            ErrorCode::Forbidden,
            "desktop is outside the resource grant",
        )
    };
    if !resources.permits(workspace_id) {
        return Err(denied());
    }
    let row = sqlx::query(
        "SELECT g.generation,b.*,
            EXISTS(SELECT 1 FROM meta m JOIN executions e ON e.id=m.value
                    JOIN sessions se ON se.execution_id=e.id WHERE m.key='workbench.display.'||b.id
                    AND e.sandbox_id=b.id AND e.state='running' AND e.cancel_requested=0) AS active_display,
            EXISTS(SELECT 1 FROM snapshots s WHERE s.source_sandbox_id=b.id AND s.source_fenced=1) AS fenced,
            (g.generation>1 AND NOT EXISTS(SELECT 1 FROM snapshot_restorations r
                WHERE r.snapshot_id=g.snapshot_id AND r.target_id=b.id AND r.active=1
                  AND r.collected=0 AND r.runtime_handle=b.handle)) AS lost_restore
         FROM desktop_workspace_generations g JOIN sandboxes b ON b.id=g.sandbox_id
         WHERE g.workspace_id=$1 ORDER BY g.generation DESC LIMIT 1"
    ).bind(workspace_id.to_string()).fetch_optional(executor).await.map_err(db)?
        .ok_or_else(|| not_found("desktop workspace"))?;
    let sandbox_id = Uuid::parse_str(row.try_get("id").map_err(db)?).map_err(|_| internal())?;
    if !resources.permits(sandbox_id) {
        return Err(denied());
    }
    target_ok(
        &sandbox_row(&row)?,
        sandbox_id,
        row.try_get::<DbFlag, _>("active_display").map_err(db)?.0,
    )?;
    if row.try_get::<DbFlag, _>("fenced").map_err(db)?.0
        || row.try_get::<DbFlag, _>("lost_restore").map_err(db)?.0
    {
        return Err(unavailable());
    }
    Ok(WorkspaceDesktop {
        workspace_id,
        sandbox_id,
        generation: generation(&row)?,
        transport: DesktopTransport::Novnc,
    })
}

impl Store {
    /// Resolve an explicitly provisioned workspace to its currently attachable
    /// generation. Paused, expired, fenced and collected sandboxes cannot be attached.
    pub async fn desktop_binding(&self, workspace_id: Uuid) -> Result<WorkspaceDesktop, ApiError> {
        self.scoped_desktop_binding(workspace_id, &KeyResources::All)
            .await
    }

    /// For a resource-scoped request, check the anchor and resolved target
    /// before exposing its identity or liveness. The gateway checks permissions separately.
    pub async fn scoped_desktop_binding(
        &self,
        workspace_id: Uuid,
        resources: &KeyResources,
    ) -> Result<WorkspaceDesktop, ApiError> {
        live(&self.pool, workspace_id, resources).await
    }

    /// Called by the trusted desktop provisioner after verifying the guest.
    /// Metadata on an ordinary sandbox is not enrollment. Repeating enrollment
    /// cannot replace an existing generation or turn a restore target into a new anchor.
    pub async fn register_verified_desktop_binding(
        &self,
        sandbox_id: Uuid,
        verified_handle: &RuntimeHandle,
    ) -> Result<WorkspaceDesktop, ApiError> {
        let mut tx = self.begin_write().await?;
        let stored = isolated::source(&mut tx, sandbox_id).await?;
        let container = if stored.sandbox.profile == "kubernetes-gvisor" {
            active_display(&mut *tx, sandbox_id).await?
        } else {
            false
        };
        target_ok(&stored, sandbox_id, container)?;
        if stored.handle.as_ref() != Some(verified_handle) {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "desktop runtime identity changed after verification",
            ));
        }
        // The claim row survives retirement for replay. Only an unclaimed
        // standby is private to the pool and ineligible for enrollment.
        let DbFlag(root) = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sandboxes b JOIN sandbox_scopes s ON s.sandbox_id=b.id
              JOIN operations o ON o.id=b.create_operation AND o.resource_id=b.id
              WHERE b.id=$1 AND s.parent_id IS NULL AND o.state='succeeded'
              AND (o.kind='create' OR (o.kind='snapshot_restore' AND EXISTS(
                SELECT 1 FROM snapshot_restorations r WHERE r.target_id=b.id AND r.operation_id=o.id
                AND r.forked=1 AND r.active=1 AND r.collected=0 AND r.runtime_handle=b.handle)))
              AND NOT EXISTS(SELECT 1 FROM sandbox_pool_slots p
                             WHERE p.sandbox_id=b.id AND p.claimed_at IS NULL))",
        )
        .bind(sandbox_id.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
        if !root {
            return Err(unavailable());
        }
        sqlx::query(
            "INSERT INTO desktop_workspace_generations(workspace_id,generation,sandbox_id,lifecycle_nonce)
                     VALUES($1,1,$1,$2) ON CONFLICT(workspace_id,generation) DO NOTHING",
        )
        .bind(sandbox_id.to_string())
        .bind(Uuid::new_v4().to_string())
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        let bound = live(&mut *tx, sandbox_id, &KeyResources::All).await?;
        if bound.sandbox_id != sandbox_id {
            return Err(stale());
        }
        tx.commit().await.map_err(db)?;
        Ok(bound)
    }

    /// Advance only from the expected generation, after capture, collection and
    /// restore have all been proved by their existing durable records. Replaying
    /// the same transition returns its still-live generation; a stale transition
    /// never exposes or replaces a later one.
    pub async fn advance_desktop_binding(
        &self,
        workspace_id: Uuid,
        expected_generation: NonZeroU64,
        source_id: Uuid,
        snapshot_id: Uuid,
        target_id: Uuid,
    ) -> Result<WorkspaceDesktop, ApiError> {
        let mut tx = self.begin_write().await?;
        let bound = Self::advance_desktop_tx(
            &mut tx,
            workspace_id,
            expected_generation,
            source_id,
            snapshot_id,
            target_id,
        )
        .await?;
        tx.commit().await.map_err(db)?;
        Ok(bound)
    }

    async fn advance_desktop_tx(
        tx: &mut MetadataTx<'_>,
        workspace_id: Uuid,
        expected_generation: NonZeroU64,
        source_id: Uuid,
        snapshot_id: Uuid,
        target_id: Uuid,
    ) -> Result<WorkspaceDesktop, ApiError> {
        let expected = i64::try_from(expected_generation.get()).map_err(|_| stale())?;
        let next = expected.checked_add(1).ok_or_else(stale)?;
        let current: i64 = sqlx::query_scalar(
            "SELECT generation FROM desktop_workspace_generations WHERE workspace_id=$1
             ORDER BY generation DESC LIMIT 1",
        )
        .bind(workspace_id.to_string())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db)?
        .ok_or_else(|| not_found("desktop workspace"))?;
        if current != expected && current != next {
            return Err(stale());
        }
        let DbFlag(proven) = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM desktop_workspace_generations g
             JOIN sandboxes src ON src.id=g.sandbox_id
             JOIN snapshots s ON s.source_sandbox_id=src.id
             JOIN operations cap ON cap.id=s.create_operation AND cap.resource_id=s.id
             JOIN snapshot_restorations r ON r.snapshot_id=s.id AND r.forked=0
             JOIN sandboxes dst ON dst.id=r.target_id AND dst.handle=r.runtime_handle
             JOIN operations op ON op.id=r.operation_id AND op.id=dst.create_operation AND op.resource_id=dst.id
             WHERE g.workspace_id=$1 AND g.generation=$2 AND src.id=$3 AND s.id=$4 AND dst.id=$5
               AND (g.hibernate_snapshot_id IS NULL OR (g.hibernate_snapshot_id=s.id AND g.resume_sandbox_id=dst.id))
               AND src.desired='terminated' AND src.state='terminated' AND src.cleanup='complete'
               AND s.state='ready' AND s.source_collected=1 AND s.source_fenced=0 AND s.dispatched=1
               AND json_extract(s.payload,'$.kind')='memory_and_disk' AND s.runtime_reference IS NOT NULL
               AND cap.kind='snapshot_capture' AND cap.state='succeeded'
               AND r.dispatched=1 AND r.active=1 AND r.collected=0
               AND op.kind='snapshot_restore' AND op.state='succeeded')"
        ).bind(workspace_id.to_string()).bind(expected).bind(source_id.to_string())
         .bind(snapshot_id.to_string()).bind(target_id.to_string())
         .fetch_one(&mut **tx).await.map_err(db)?;
        if !proven {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "no matching completed desktop continuation",
            ));
        }
        if current == expected {
            // begin_write serializes all lifecycle writers on both backends.
            sqlx::query("INSERT INTO desktop_workspace_generations(workspace_id,generation,sandbox_id,snapshot_id,lifecycle_nonce)
                         VALUES($1,$2,$3,$4,$5)")
                .bind(workspace_id.to_string()).bind(next).bind(target_id.to_string()).bind(snapshot_id.to_string()).bind(Uuid::new_v4().to_string())
                .execute(&mut **tx).await.map_err(db)?;
        }
        let bound = live(&mut **tx, workspace_id, &KeyResources::All).await?;
        if bound.sandbox_id != target_id || bound.generation.get() != next as u64 {
            return Err(stale());
        }
        Ok(bound)
    }
}

async fn active_display<'e>(
    executor: impl sqlx::Executor<'e, Database = MetadataDb>,
    sid: Uuid,
) -> Result<bool, ApiError> {
    let DbFlag(active)=sqlx::query_scalar("SELECT EXISTS(
        SELECT 1 FROM meta m JOIN executions e ON e.id=m.value JOIN sessions s ON s.execution_id=e.id
        WHERE m.key='workbench.display.'||$1 AND e.sandbox_id=$1
        AND e.state='running' AND e.cancel_requested=0)")
        .bind(sid.to_string()).fetch_one(executor).await.map_err(db)?;
    Ok(active)
}

impl Store {
    /// Allow attachment only to a running display process launched by the
    /// control plane from the operator's exact image. This does not authorize
    /// hibernation and does not replace the worker's RFB handshake.
    pub async fn bind_display_session(
        &self,
        sid: Uuid,
        execution: Uuid,
        image: &str,
    ) -> Result<(), ApiError> {
        self.development_catalog()?;
        let mut tx = self.begin_write().await?;
        let stored = isolated::source(&mut tx, sid).await?;
        if stored.sandbox.profile != "kubernetes-gvisor" || stored.sandbox.image != image {
            return Err(unavailable());
        }
        target_ok(&stored, sid, true)?;
        let spec:String=sqlx::query_scalar(
            "SELECT s.spec FROM sessions s JOIN executions e ON s.execution_id=e.id WHERE e.id=$1 AND e.sandbox_id=$2
             AND e.state='running' AND e.cancel_requested=0"
        ).bind(execution.to_string()).bind(sid.to_string()).fetch_optional(&mut *tx).await.map_err(db)?.ok_or_else(unavailable)?;
        let spec: SessionSpec = decode(&spec)?;
        if !matches!(spec.command.argv.as_slice(),[..,exe,serve,size,res] if exe=="/usr/local/bin/goldenhoop-desktop" && serve=="serve" && size=="--size" && matches!(res.as_str(),"1024x768"|"1280x720"|"1600x900"))
        {
            return Err(unavailable());
        }
        let key = format!("workbench.display.{sid}");
        sqlx::query("INSERT INTO meta(key,value) VALUES($1,$2) ON CONFLICT(key) DO NOTHING")
            .bind(&key)
            .bind(execution.to_string())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let original: String = sqlx::query_scalar("SELECT value FROM meta WHERE key=$1")
            .bind(key)
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
        if original != execution.to_string() {
            return Err(stale());
        }
        tx.commit().await.map_err(db)
    }

    /// Require the currently active, uncancelled graphical session before
    /// opening a loopback display stream from a container.
    pub async fn require_display_session(&self, sid: Uuid) -> Result<(), ApiError> {
        if !active_display(&self.pool, sid).await? {
            return Err(unavailable());
        }
        Ok(())
    }
}
