//! The shared control API distinguishes a durable sandbox ID from the
//! current runtime ID. Never silently follow a replacement on mutation.
use super::*;
use serde_json::Value;

fn valid_binding(b: &SandboxBinding, expected: Option<Uuid>) -> Result<()> {
    if b.id.is_nil()
        || expected.is_some_and(|id| id != b.id)
        || b.sandbox_id
            .is_some_and(|id| id.is_nil() || b.generation == 0)
        || (b.state == "running" && b.sandbox_id.is_none())
        || b.desktop_workspace_id
            .is_some_and(|id| id.is_nil() || !b.desktop)
        || (b.persistence == SandboxPersistence::Memory && !b.desktop)
        || b.environment.is_empty()
        || b.state.is_empty()
    {
        return Err(Error::Protocol("sandbox binding mismatch"));
    }
    Ok(())
}

impl Client {
    /// Return the actual environment, network and display choices of this installation.
    pub async fn sandbox_catalog(&self) -> Result<Value> {
        self.get("v1/sandboxes/catalog").await
    }

    /// Inspect the installation's scoped resource policy as an administrator.
    /// For a member's launch choices use Self::sandbox_catalog instead.
    pub async fn resource_policy(&self) -> Result<Value> {
        let reply: Value = self.get("v1/resource-policy").await?;
        let installed = reply["installation_id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok());
        if installed.is_none_or(|id| id.is_nil())
            || reply["revision"].as_u64().is_none()
            || !reply["policy"].is_object()
        {
            return Err(Error::Protocol("invalid capacity response"));
        }
        Ok(reply)
    }
    /// Replace all administrator ceilings with compare-and-set semantics.
    /// A conflict requires a fresh read. Retrying the exact request is safe.
    pub async fn update_resource_policy(
        &self,
        installation_id: Uuid,
        expected_revision: u64,
        policy: &capacity::Policy,
    ) -> Result<Value> {
        if installation_id.is_nil() || !policy.valid() {
            return Err(Error::Protocol("invalid capacity policy"));
        }
        let revision = expected_revision
            .checked_add(1)
            .ok_or(Error::Protocol("invalid policy revision"))?;
        let body = serde_json::json!({"installation_id":installation_id,"expected_revision":expected_revision,"policy":policy});
        let r = self
            .send(Method::PUT, "v1/resource-policy", Some(body), None)
            .await?;
        let changed: Value = Self::json(r).await?;
        if changed["installation_id"] != installation_id.to_string()
            || changed["revision"] != revision
            || changed["policy"] != serde_json::json!(policy)
        {
            return Err(Error::Protocol("unconfirmed resource policy"));
        }
        Ok(changed)
    }
    /// List durable sandbox records visible to this credential, including stopped projects.
    pub async fn sandbox_inventory(&self) -> Result<Value> {
        let response: Value = self.get("v1/sandbox-inventory").await?;
        let mut seen = std::collections::BTreeSet::new();
        for row in response["items"]
            .as_array()
            .ok_or(Error::Protocol("sandbox inventory missing"))?
        {
            let b: SandboxBinding = serde_json::from_value(row["binding"].clone())
                .map_err(|_| Error::Protocol("invalid sandbox binding"))?;
            valid_binding(&b, None)?;
            if !seen.insert(b.id) {
                return Err(Error::Protocol("duplicate sandbox binding"));
            }
        }
        Ok(response)
    }

    /// Submit one launch intent. Reuse the same key and spec on transport
    /// failure. A replay resolves the current binding and never creates another run.
    pub async fn launch_sandbox(&self, spec: &LaunchSandbox, key: &str) -> Result<SandboxBinding> {
        self.launch_with_storage(spec, None, key).await
    }

    /// Bind a project and stage immutable files on first launch. The returned
    /// binding confirms the sandbox only. Check the project's delivery run
    /// before using the inputs. Reuse the exact request key after interruption.
    pub async fn launch_with_storage(
        &self,
        spec: &LaunchSandbox,
        files: Option<&workflow::LaunchFiles>,
        key: &str,
    ) -> Result<SandboxBinding> {
        let mut value = serde_json::to_value(spec)
            .map_err(|_| Error::Protocol("invalid launch configuration"))?;
        if let Some(storage) = files {
            value["storage"] = serde_json::to_value(storage)
                .map_err(|_| Error::Protocol("invalid project attachment"))?;
        }
        let binding: SandboxBinding = Self::json(
            self.send(Method::POST, "v1/sandboxes/launch", Some(value), Some(key))
                .await?,
        )
        .await?;
        valid_binding(&binding, None)?;
        if binding.environment != spec.environment
            || binding.persistence != spec.persistence
            || (!spec.name.is_empty() && binding.name != spec.name)
            || (spec.desktop && !binding.desktop)
        {
            return Err(Error::Protocol("unexpected launch result"));
        }
        Ok(binding)
    }

    /// Resolve a durable ID. Check state and sandbox_id before operating on a run.
    pub async fn sandbox_binding(&self, id: Uuid) -> Result<SandboxBinding> {
        let b = self.get(&format!("v1/sandboxes/{id}/binding")).await?;
        valid_binding(&b, Some(id))?;
        Ok(b)
    }

    /// Submit an action fenced to a previously read binding. A 204 response
    /// confirms removal. For asynchronous transitions poll sandbox_binding.
    /// On uncertain delivery read back before making another decision.
    pub async fn sandbox_action(
        &self,
        id: Uuid,
        change: &SandboxAction,
    ) -> Result<Option<SandboxBinding>> {
        let body =
            serde_json::to_value(change).map_err(|_| Error::Protocol("invalid sandbox action"))?;
        let response = self
            .send(
                Method::POST,
                &format!("v1/sandboxes/{id}/lifecycle"),
                Some(body),
                None,
            )
            .await?;
        if response.status().as_u16() == 204 {
            return if change.discard_unsaved
                && (matches!(change.action.as_str(), "delete" | "terminate" | "abandon")
                    || change.action == "discard" && change.sandbox_id.is_none())
            {
                Ok(None)
            } else {
                Err(Error::Protocol("unexpected sandbox removal"))
            };
        }
        let b: SandboxBinding = Self::json(response).await?;
        valid_binding(&b, Some(id))?;
        if b.generation < change.generation
            || (b.generation == change.generation
                && b.sandbox_id.is_some()
                && change.sandbox_id.is_some()
                && b.sandbox_id != change.sandbox_id)
        {
            return Err(Error::Protocol("stale sandbox generation"));
        }
        Ok(Some(b))
    }

    /// Update defaults for future processes. Already running commands and
    /// already submitted tasks keep their original variables.
    pub async fn set_sandbox_variables(
        &self,
        id: Uuid,
        change: &SandboxVariables,
    ) -> Result<Value> {
        let data = serde_json::to_value(change)
            .map_err(|_| Error::Protocol("invalid sandbox variables"))?;
        let saved: Value = Self::json(
            self.send(
                Method::PUT,
                &format!("v1/sandboxes/{id}/variables"),
                Some(data),
                None,
            )
            .await?,
        )
        .await?;
        if saved["id"] != id.to_string()
            || saved["generation"] != change.generation
            || saved["sandbox_id"] != serde_json::json!(change.sandbox_id)
            || saved["variables"] != serde_json::json!(change.variables)
            || !matches!(saved["settings_revision"].as_u64(),Some(n) if n==change.expected_revision || change.expected_revision.checked_add(1)==Some(n))
        {
            return Err(Error::Protocol("sandbox variable response mismatch"));
        }
        Ok(saved)
    }

    /// Return the file releases and SHA-256 values that can be downloaded or copied.
    pub async fn sandbox_versions(&self, id: Uuid) -> Result<Value> {
        let page: Value = self.get(&format!("v1/sandboxes/{id}/versions")).await?;
        if page["id"] != id.to_string() || !page["items"].is_array() {
            return Err(Error::Protocol("version inventory mismatch"));
        }
        Ok(page)
    }

    /// Create a separately owned stopped project. A replay may resolve a
    /// later run of that same copy. It never reuses the source's credentials.
    pub async fn clone_sandbox(
        &self,
        id: Uuid,
        spec: &CloneSandbox,
        key: &str,
    ) -> Result<SandboxBinding> {
        let response = self
            .send(
                Method::POST,
                &format!("v1/sandboxes/{id}/clone"),
                Some(serde_json::json!(spec)),
                Some(key),
            )
            .await?;
        let fresh = response.status().as_u16() == 201;
        let target: SandboxBinding = Self::json(response).await?;
        valid_binding(&target, None)?;
        if target.name != spec.name
            || target.id == id
            || target.persistence != SandboxPersistence::Files
            || (fresh && (target.sandbox_id.is_some() || target.state != "stopped"))
        {
            return Err(Error::Protocol("sandbox copy mismatch"));
        }
        Ok(target)
    }

    /// List visible personal and team presets, or the retained revisions of one preset.
    pub async fn sandbox_presets(&self, id: Option<Uuid>) -> Result<Value> {
        let path = id.map_or_else(
            || "v1/sandbox-presets".into(),
            |id| format!("v1/sandbox-presets/{id}"),
        );
        self.get(&path).await
    }

    /// Publish one reviewed version. No files or service references are copied.
    pub async fn publish_sandbox_preset(
        &self,
        id: Uuid,
        definition: &PublishSandboxPreset,
    ) -> Result<SandboxPreset> {
        let body = serde_json::to_value(definition)
            .map_err(|_| Error::Protocol("invalid sandbox preset"))?;
        let saved: SandboxPreset = Self::json(
            self.send(
                Method::PUT,
                &format!("v1/sandbox-presets/{id}"),
                Some(body),
                None,
            )
            .await?,
        )
        .await?;
        if saved.id != id
            || Some(saved.version) != definition.expected_version.checked_add(1)
            || saved.team != definition.team
            || saved.name != definition.name
        {
            return Err(Error::Protocol("preset publication response mismatch"));
        }
        Ok(saved)
    }

    /// Delete only a known latest version and its history.
    pub async fn remove_sandbox_preset(&self, id: Uuid, version: i64) -> Result<()> {
        let r = self
            .send(
                Method::DELETE,
                &format!("v1/sandbox-presets/{id}/{version}"),
                None,
                None,
            )
            .await?;
        if r.status().as_u16() != 204 {
            return Err(Error::Protocol("preset removal unconfirmed"));
        }
        Ok(())
    }

    /// List references this caller can use. Does not expose service credentials.
    pub async fn sandbox_connections(&self) -> Result<Value> {
        self.get("v1/sandbox-connections").await
    }
}
