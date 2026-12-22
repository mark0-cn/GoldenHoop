//! The dashboard and the administrator's workbench share the live-set
//! selection. Only the dashboard trims its result to recent examples.
use super::*;
use std::collections::BTreeMap;

impl Store {
    /// Read the indexed live set without walking collected history or idle pool slots.
    pub async fn sandbox_overview(&self) -> Result<SandboxOverview, ApiError> {
        self.live_overview(true).await
    }

    /// Administrator-only inventory for the shared console. Do not expose
    /// these rows to account or API-key callers. A collected source can still
    /// own a live hibernation point, even when no VM is currently running.
    pub async fn current_workbench(
        &self,
    ) -> Result<(Vec<Sandbox>, Vec<DesktopLifecycleState>), ApiError> {
        let mut boxes = Vec::new();
        let mut desktops = BTreeMap::new();
        for entry in self.live_overview(false).await?.items {
            boxes.push(entry.sandbox);
            if let Some(d) = entry.desktop {
                desktops.insert(d.workspace_id, d);
            }
        }
        // Do not reconstitute the state machine in SQL. Only skip completed
        // generations with no capture and those superseded by a later run.
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT g.workspace_id FROM desktop_workspace_generations g
              JOIN sandboxes b ON b.id=g.sandbox_id
              WHERE g.hibernate_snapshot_id IS NOT NULL AND b.cleanup='complete'
                AND NOT EXISTS (SELECT 1 FROM desktop_workspace_generations n
                  WHERE n.workspace_id=g.workspace_id AND n.generation>g.generation)",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(db)?;
        for raw in ids {
            let id = Uuid::parse_str(&raw).map_err(|_| internal())?;
            if desktops.contains_key(&id) {
                continue;
            }
            let state = self.scoped_desktop_state(id, &KeyResources::All).await?;
            if !matches!(
                state.phase,
                DesktopPhase::Discarded | DesktopPhase::Unavailable
            ) {
                desktops.insert(id, state);
            }
        }
        Ok((boxes, desktops.into_values().collect()))
    }

    async fn live_overview(&self, bounded: bool) -> Result<SandboxOverview, ApiError> {
        let rows=sqlx::query("SELECT b.*,g.workspace_id FROM sandboxes b
            JOIN sandbox_scopes s ON s.sandbox_id=b.id
            LEFT JOIN desktop_workspace_generations g ON g.sandbox_id=b.id
            WHERE b.cleanup <> 'complete'
            AND NOT EXISTS(SELECT 1 FROM operations o WHERE o.resource_id=s.root_id AND o.kind='network_profile_probe')
            AND NOT EXISTS(SELECT 1 FROM sandbox_pool_slots p WHERE p.sandbox_id=s.root_id AND p.claimed_at IS NULL)")
            .fetch_all(&self.pool).await.map_err(db)?;
        let mut result = SandboxOverview::default();
        let mut workspaces = BTreeMap::new();
        for row in rows {
            let sandbox = sandbox_row(&row)?.sandbox;
            result.active += 1;
            match sandbox.state {
                SandboxState::Running => result.running += 1,
                SandboxState::Failed | SandboxState::Unknown => result.attention += 1,
                SandboxState::Pending | SandboxState::Starting | SandboxState::Resuming => {
                    result.pending += 1
                }
                _ => {}
            }
            if let Some(workspace) = row.try_get::<Option<&str>, _>("workspace_id").map_err(db)? {
                workspaces.insert(
                    sandbox.id,
                    Uuid::parse_str(workspace).map_err(|_| internal())?,
                );
            }
            result.items.push(RecentSandbox {
                sandbox,
                desktop: None,
            });
        }
        if bounded {
            result.trim();
        }
        for entry in &mut result.items {
            self.redact_template_sandbox(&mut entry.sandbox).await?;
            if let Some(id) = workspaces.get(&entry.sandbox.id) {
                let current = self.scoped_desktop_state(*id, &KeyResources::All).await?;
                if current.sandbox_id == entry.sandbox.id {
                    entry.desktop = Some(current);
                }
            }
        }
        Ok(result)
    }
}
