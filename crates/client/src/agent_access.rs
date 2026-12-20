//! Project-scoped agent connections. Every write carries a verified run
//! identity and version. Reconnecting is an explicit decision by the caller.
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentConnection {
    pub agent_id: Uuid,
    pub key_id: Uuid,
    pub name: String,
    pub binding: SandboxBinding,
    pub policy: AgentPolicy,
    pub expires_at: chrono::DateTime<chrono::Utc>,
    pub version: i64,
    pub network_revision: u64,
    pub project_root: String,
    pub online: bool,
    #[serde(default)]
    pub os: Option<String>,
    pub runs: u32,
    pub remaining_runs: Option<u32>,
    #[serde(default)]
    pub last_save_key_sha256: Option<String>,
}
impl AgentConnection {
    pub fn run_id(&self) -> Result<Uuid> {
        self.binding
            .sandbox_id
            .filter(|_| self.binding.state == "running")
            .ok_or(Error::Protocol("project is not running"))
    }
    fn matches(&self, logical: Uuid, expected: Option<(Uuid, u64)>) -> Result<()> {
        let b = &self.binding;
        if b.id != logical
            || logical.is_nil()
            || self.agent_id.is_nil()
            || self.key_id.is_nil()
            || !self.policy.valid()
            || self.expires_at <= chrono::Utc::now()
            || self.version < 0
            || b.state.is_empty()
            || b.sandbox_id
                .is_some_and(|id| id.is_nil() || b.generation == 0)
            || (b.state == "running" && b.sandbox_id.is_none())
            || expected.is_some_and(|(sid, g)| b.sandbox_id != Some(sid) || b.generation != g)
            || !matches!(
                self.project_root.as_str(),
                "/workspace" | "/workspace/project"
            )
        {
            return Err(Error::Protocol("agent target or authorization mismatch"));
        }
        Ok(())
    }
}
impl Client {
    /// Discover an approved project using a paired credential. Set wake only
    /// for a project grant explicitly allowed to follow a new generation.
    pub async fn agent_connect(
        &self,
        logical: Uuid,
        expected: Option<(Uuid, u64)>,
        wake: bool,
        client: &str,
    ) -> Result<AgentConnection> {
        if logical.is_nil() || wake && expected.is_some() {
            return Err(Error::Protocol("invalid agent connection request"));
        }
        let body = json!({"logical_id":logical,"sandbox_id":expected.map(|x|x.0),"generation":expected.map(|x|x.1),"wake":wake,"client":client});
        let data: AgentConnection = Self::json(
            self.send(Method::POST, "v1/agent/connect", Some(body), None)
                .await?,
        )
        .await?;
        data.matches(logical, expected)?;
        Ok(data)
    }
    /// Save the selected run once, rejecting concurrent revision changes.
    /// Reuse the exact key and original receipt to reconcile a lost response.
    pub async fn agent_save(
        &self,
        current: &AgentConnection,
        key: &str,
    ) -> Result<AgentConnection> {
        let b = &current.binding;
        let sid = current.run_id()?;
        if !current.policy.save {
            return Err(Error::Protocol("this grant cannot save versions"));
        }
        let body = json!({"logical_id":b.id,"sandbox_id":sid,"generation":b.generation,"expected_version":current.version});
        let saved: AgentConnection = Self::json(
            self.send(Method::POST, "v1/agent/save", Some(body), Some(key))
                .await?,
        )
        .await?;
        saved.matches(b.id, Some((sid, b.generation)))?;
        if saved.agent_id != current.agent_id
            || saved.key_id != current.key_id
            || current.version.checked_add(1) != Some(saved.version)
        {
            return Err(Error::Protocol("saved project version mismatch"));
        }
        Ok(saved)
    }
    /// Update only this project's allowlist, using its observed policy revision.
    pub async fn agent_allowlist(
        &self,
        current: &AgentConnection,
        add: &[String],
        remove: &[String],
    ) -> Result<Value> {
        let b = &current.binding;
        let data = json!({"logical_id":b.id,"sandbox_id":b.sandbox_id,"generation":b.generation,
            "policy":{"expected_revision":current.network_revision,"add":add,"remove":remove}});
        Self::json(
            self.send(Method::PUT, "v1/agent/allowlist", Some(data), None)
                .await?,
        )
        .await
    }
    /// Release a retained VM or request a soft reboot of the verified generation.
    /// No automatic retry: reconcile after a lost reply before submitting again.
    pub async fn agent_power(
        &self,
        current: &AgentConnection,
        restart: bool,
    ) -> Result<SandboxBinding> {
        let sid = current.run_id()?;
        let b = &current.binding;
        if !current.policy.power || !current.policy.wake || qemu::version(&b.environment).is_none()
        {
            return Err(Error::Protocol("QEMU power operations were not delegated"));
        }
        let op = if restart { "restart" } else { "release" };
        let input = json!({"logical_id":b.id,"generation":b.generation,"sandbox_id":sid,"expected_version":current.version});
        let result: SandboxBinding = Self::json(
            self.send(Method::POST, &format!("v1/agent/{op}"), Some(input), None)
                .await?,
        )
        .await?;
        let state_ok = if restart {
            result.sandbox_id == Some(sid) && result.state == "restarting"
        } else {
            result.sandbox_id.is_none() && result.state == "stopped"
        };
        if result.id != b.id
            || result.generation != b.generation
            || result.environment != b.environment
            || !state_ok
        {
            return Err(Error::Protocol("power operation receipt mismatch"));
        }
        Ok(result)
    }
    /// Permanently delete a stopped, explicitly delegated project.
    pub async fn agent_delete(&self, current: &AgentConnection, confirm: Uuid) -> Result<()> {
        let b = &current.binding;
        if b.id != confirm || !current.policy.delete || b.state == "running" {
            return Err(Error::Protocol(
                "deletion requires the authorized stopped project ID",
            ));
        }
        let data = json!({"logical_id":b.id,"sandbox_id":b.sandbox_id,"generation":b.generation,"confirm_delete":true});
        let r = self
            .send(Method::POST, "v1/agent/delete", Some(data), None)
            .await?;
        if r.status().as_u16() != 204 {
            return Err(Error::Protocol("deletion unconfirmed"));
        }
        Ok(())
    }
}
