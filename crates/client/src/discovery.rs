//! Discovery and environment creation against the caller's configured service.
use super::*;

/// Optional overrides only. The service owns the image, placement and PID limit.
#[derive(Debug, Default, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_millis: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttl_seconds: Option<u64>,
}

fn environment_path(name: &str, resource: &str) -> Result<String> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
    {
        return Err(Error::Protocol("invalid environment name"));
    }
    Ok(format!("v1/environments/{name}/{resource}"))
}

impl Client {
    /// Allocate independent members of a server-selected environment. Verify each operation.
    pub async fn environment_batch(
        &self,
        name: &str,
        replicas: u32,
        key: &str,
    ) -> Result<SandboxBatch> {
        let path = environment_path(name, "sandbox-batches")?;
        let data = Self::json(
            self.send(
                Method::POST,
                &path,
                Some(serde_json::json!({"replicas":replicas})),
                Some(key),
            )
            .await?,
        )
        .await?;
        let batch = super::batches::check_batch(data, None, false)?;
        if batch.members.len() != replicas as usize {
            return Err(Error::Protocol("unexpected batch size"));
        }
        Ok(batch)
    }
    /// Reserve an idle target with a pinned image. Admission does not indicate that it is warm.
    pub async fn environment_pool(
        &self,
        name: &str,
        replicas: u32,
        key: &str,
    ) -> Result<SandboxPool> {
        let path = environment_path(name, "sandbox-pools")?;
        let data = Self::json(
            self.send(
                Method::POST,
                &path,
                Some(serde_json::json!({"replicas":replicas})),
                Some(key),
            )
            .await?,
        )
        .await?;
        let pool = super::pools::check_pool(data, None, false)?;
        if pool.spec.idle_replicas != replicas {
            return Err(Error::Protocol("unexpected pool size"));
        }
        Ok(pool)
    }
    /// Return the installation or unified budget, preserving per-version fields.
    pub async fn quota_summary(&self) -> Result<serde_json::Value> {
        self.get("v1/quota").await
    }
    /// Read sanitized Kubernetes data with an installation-wide read grant.
    pub async fn nodes(&self) -> Result<serde_json::Value> {
        self.get("v1/nodes").await
    }
    /// Read quota and machine reports from the scheduled gateway.
    pub async fn overview(&self) -> Result<serde_json::Value> {
        self.get("v1/overview").await
    }
    /// Read a paginated slice of the administrator's unified activity log.
    pub async fn activity(&self, before: Option<&str>) -> Result<serde_json::Value> {
        let mut url = self.url("v1/activity")?;
        if let Some(cursor) = before {
            url.query_pairs_mut().append_pair("before", cursor);
        }
        self.get(url.as_str()).await
    }
    /// Read the effective grant and live runtime inventory without allocating resources.
    pub async fn capabilities(&self) -> Result<AgentCapabilities> {
        let report: AgentCapabilities = self.get("v1/capabilities").await?;
        if report.schema_version != 1 || report.installation_id.is_nil() {
            return Err(Error::Protocol(
                "unsupported discovery contract or installation",
            ));
        }
        Ok(report)
    }

    /// Submit a named environment with server defaults. Reuse the key after uncertainty.
    pub async fn create_environment(&self, name: &str, key: &str) -> Result<SandboxCreated> {
        self.create_environment_with(name, EnvironmentOptions::default(), key)
            .await
    }

    /// The receipt confirms admission. Wait for the operation before using the sandbox.
    pub async fn create_environment_with(
        &self,
        name: &str,
        options: EnvironmentOptions,
        key: &str,
    ) -> Result<SandboxCreated> {
        self.environment_receipt(name, options, key)
            .await
            .map(|(created, _)| created)
    }
    async fn environment_receipt(
        &self,
        name: &str,
        options: EnvironmentOptions,
        key: &str,
    ) -> Result<(SandboxCreated, bool)> {
        let path = environment_path(name, "sandboxes")?;
        let payload =
            serde_json::to_value(options).map_err(|_| Error::Protocol("environment options"))?;
        let response = self
            .send(Method::POST, &path, Some(payload), Some(key))
            .await
            .map_err(|err| match err {
                Error::Transport => Error::UncertainRequest(key.into()),
                other => other,
            })?;
        let fresh = fresh_admission(&response)?;
        let created: SandboxCreated = Self::json(response).await?;
        let sandbox = &created.sandbox;
        if sandbox.id.is_nil()
            || created.operation.resource_id != sandbox.id
            || created.operation.id.is_nil()
            || !matches!(
                sandbox.profile.as_str(),
                "kubernetes-gvisor" | "local-gvisor"
            )
            || options
                .cpu_millis
                .is_some_and(|v| v != sandbox.resources.cpu_millis)
            || options
                .memory_bytes
                .is_some_and(|v| v != sandbox.resources.memory_bytes)
        {
            return Err(Error::Protocol("environment receipt mismatch"));
        }
        Ok((created, fresh))
    }

    /// Only a fresh admission owns cleanup. Replayed receipts borrow the sandbox.
    pub async fn lease_environment(&self, name: &str, key: &str) -> Result<SandboxLease> {
        let (created, fresh) = self
            .environment_receipt(name, EnvironmentOptions::default(), key)
            .await?;
        self.lease_created(created, fresh, key).await
    }

    /// Read a managed volume without accepting a mismatched identity.
    pub async fn volume(&self, id: Uuid) -> Result<Volume> {
        let volume: Volume = self.get(&format!("v1/volumes/{id}")).await?;
        if volume.id != id {
            return Err(Error::Protocol("volume identity mismatch"));
        }
        Ok(volume)
    }

    /// Request persistent storage. Inspect its state before mounting.
    pub async fn create_volume(&self, spec: &CreateVolume, key: &str) -> Result<Volume> {
        spec.validate().map_err(Error::Api)?;
        let body = serde_json::to_value(spec).map_err(|_| Error::Protocol("volume request"))?;
        let v: Volume = Self::json(
            self.send(Method::POST, "v1/volumes", Some(body), Some(key))
                .await?,
        )
        .await?;
        if v.id.is_nil() || v.profile != spec.profile || v.capacity_bytes != spec.capacity_bytes {
            return Err(Error::Protocol("volume receipt mismatch"));
        }
        Ok(v)
    }

    /// Return a page of managed volumes from the selected installation.
    pub async fn volumes(&self, after: Option<Uuid>, limit: u32) -> Result<VolumePage> {
        let mut path = format!("v1/volumes?limit={limit}");
        if let Some(cursor) = after {
            path.push_str(&format!("&after={cursor}"));
        }
        self.get(&path).await
    }

    /// Request deletion. Confirm cleanup separately before releasing external resources.
    pub async fn delete_volume(&self, id: Uuid) -> Result<Volume> {
        let v: Volume = Self::json(
            self.send(Method::DELETE, &format!("v1/volumes/{id}"), None, None)
                .await?,
        )
        .await?;
        if v.id != id {
            return Err(Error::Protocol("volume identity mismatch"));
        }
        Ok(v)
    }
}
