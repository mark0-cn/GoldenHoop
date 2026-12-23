//! Remote developer sessions. No host process or file access is used by this client.
use super::*;
use serde_json::{Value, json};

/// A verified, running development session. File APIs use paths under project/.
#[derive(Clone, Debug, serde::Serialize)]
pub struct DevSession {
    pub workspace_id: Uuid,
    pub sandbox_id: Uuid,
    pub version: u64,
    pub settings: Value,
}
impl Client {
    /// Read only the development workspaces visible to the current grant.
    pub async fn dev_workspaces(&self) -> Result<Value> {
        self.get("v1/dev-workspaces").await
    }
    /// Register a new project. Reusing the same name and configuration is safe.
    pub async fn create_dev_workspace(&self, settings: &Value) -> Result<Value> {
        Self::json(
            self.send(
                Method::POST,
                "v1/dev-workspaces",
                Some(settings.clone()),
                None,
            )
            .await?,
        )
        .await
    }
    /// Open the current revision and confirm the sandbox is running before returning.
    pub async fn open_dev_workspace(&self, id: Uuid) -> Result<DevSession> {
        let w: Value = Self::json(
            self.send(
                Method::POST,
                &format!("v1/dev-workspaces/{id}/open"),
                Some(json!({})),
                None,
            )
            .await?,
        )
        .await?;
        if w["id"] != id.to_string() || w["ready"] != true {
            return Err(Error::Protocol("workspace identity mismatch"));
        }
        let sid = Uuid::parse_str(w["sandbox"].as_str().unwrap_or_default())
            .map_err(|_| Error::Protocol("sandbox ID missing"))?;
        let live = self.sandbox(sid).await?;
        if live.id != sid
            || live.state != SandboxState::Running
            || live.profile != "kubernetes-gvisor"
        {
            return Err(Error::Protocol(
                "workspace is not running in the selected cluster",
            ));
        }
        Ok(DevSession {
            workspace_id: id,
            sandbox_id: sid,
            version: w["version"]
                .as_u64()
                .ok_or(Error::Protocol("workspace version missing"))?,
            settings: w["settings"].clone(),
        })
    }
    /// Observe a live tmpfs or request a larger capacity without replacing
    /// the sandbox. When the two sizes differ, poll again with `None`.
    pub async fn dev_workspace_capacity(
        &self,
        id: Uuid,
        sid: Uuid,
        target: Option<u32>,
    ) -> Result<WorkspaceCapacity> {
        let state: WorkspaceCapacity = Self::json(
            self.send(
                Method::POST,
                &format!("v1/dev-workspaces/{id}/resize"),
                Some(json!({"sandbox_id":sid,"workspace_mib":target})),
                None,
            )
            .await?,
        )
        .await?;
        if state.sandbox_id != sid
            || state.workspace_mib == 0
            || state.workspace_mib > state.requested_mib
            || state.requested_mib > state.maximum_mib
            || u64::from(state.maximum_mib) > goldenhoop_protocol::capacity::MAX_MEMORY_MIB
            || target.is_some_and(|wanted| wanted != state.requested_mib)
        {
            return Err(Error::Protocol("workspace capacity receipt mismatch"));
        }
        Ok(state)
    }
    /// Commit the named session only. A close waits for actual compute collection.
    pub async fn save_dev_workspace(&self, id: Uuid, sid: Uuid, close: bool) -> Result<Value> {
        let action = if close { "close" } else { "save" };
        let state: Value = Self::json(
            self.send(
                Method::POST,
                &format!("v1/dev-workspaces/{id}/{action}"),
                Some(json!({"sandbox_id":sid})),
                None,
            )
            .await?,
        )
        .await?;
        if state["id"] != id.to_string()
            || state["version"].as_u64().unwrap_or(0) == 0
            || (if close {
                !state["sandbox"].is_null()
                    || self.sandbox(sid).await?.cleanup != CleanupState::Complete
            } else {
                state["sandbox"] != sid.to_string()
            })
        {
            return Err(Error::Protocol("workspace checkpoint not confirmed"));
        }
        Ok(state)
    }
}
