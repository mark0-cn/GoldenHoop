//! A bounded list for dashboards. Only public, uncollected roots and their visible children
//! participate. A state tab keeps its own top eight, so a rare failure stays discoverable.
use super::*;
use std::collections::BTreeMap;

impl Store {
    /// Read the indexed live set without walking collected history or idle pool slots.
    pub async fn sandbox_overview(&self) -> Result<SandboxOverview, ApiError> {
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
        result.trim();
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
