//! Recurring jobs and temporary read-only service previews.
use super::*;

impl Client {
    /// List project volumes and their observed compute assignments.
    pub async fn projects(&self, after: Option<Uuid>) -> Result<ProjectPage> {
        let mut path = "v1/projects?limit=50".to_owned();
        if let Some(after) = after {
            path.push_str(&format!("&after={after}"));
        }
        self.get(&path).await
    }

    /// Bind one ready volume to a stable name and pinned environment.
    pub async fn register_project(&self, volume: Uuid, spec: &ProjectSpec) -> Result<Project> {
        let body =
            serde_json::to_value(spec).map_err(|_| Error::Protocol("invalid project spec"))?;
        let result: Project = Self::json(
            self.send(
                Method::POST,
                &format!("v1/volumes/{volume}/project"),
                Some(body),
                None,
            )
            .await?,
        )
        .await?;
        if result.id != volume || result.spec != *spec {
            return Err(Error::Protocol("project definition mismatch"));
        }
        Ok(result)
    }

    /// Submit a fresh compute lease. Reuse the key until this exact lease is confirmed.
    pub async fn open_project(&self, volume: Uuid, key: &str) -> Result<SandboxCreated> {
        let result: SandboxCreated = Self::json(
            self.send(
                Method::POST,
                &format!("v1/volumes/{volume}/open"),
                None,
                Some(key),
            )
            .await?,
        )
        .await?;
        if result.operation.resource_id != result.sandbox.id
            || result.sandbox.metadata.get("goldenhoop.project") != Some(&volume.to_string())
        {
            return Err(Error::Protocol("project receipt mismatch"));
        }
        Ok(result)
    }
    /// Read a bounded page of jobs, optionally restricted to one sandbox.
    pub async fn jobs(&self, sandbox: Option<Uuid>, after: Option<Uuid>) -> Result<JobPage> {
        let mut path = sandbox.map_or_else(
            || "v1/jobs?limit=50".into(),
            |id| format!("v1/sandboxes/{id}/jobs?limit=50"),
        );
        if let Some(id) = after {
            path.push_str(&format!("&after={id}"));
        }
        let page: JobPage = self.get(&path).await?;
        if page
            .items
            .iter()
            .any(|j| sandbox.is_some_and(|s| s != j.sandbox_id))
        {
            return Err(Error::Protocol("unexpected job scope"));
        }
        Ok(page)
    }

    /// Submit a job for a running sandbox. Reuse the key and spec on transport failure.
    pub async fn submit_job(&self, sandbox: Uuid, spec: &JobSpec, key: &str) -> Result<Job> {
        let body = serde_json::to_value(spec).map_err(|_| Error::Protocol("invalid job spec"))?;
        let j: Job = Self::json(
            self.send(
                Method::POST,
                &format!("v1/sandboxes/{sandbox}/jobs"),
                Some(body),
                Some(key),
            )
            .await?,
        )
        .await?;
        if j.sandbox_id != sandbox || j.id.is_nil() {
            return Err(Error::Protocol("unexpected job receipt"));
        }
        Ok(j)
    }

    /// Check what will run before granting approval.
    pub async fn job_command(&self, sandbox: Uuid, job: Uuid) -> Result<CommandSpec> {
        self.get(&format!("v1/sandboxes/{sandbox}/jobs/{job}"))
            .await
    }

    /// Change the observed revision. A cancel request may still require polling.
    pub async fn control_job(
        &self,
        sandbox: Uuid,
        job: Uuid,
        request: &JobControl,
        key: &str,
    ) -> Result<Job> {
        let body =
            serde_json::to_value(request).map_err(|_| Error::Protocol("invalid job control"))?;
        let j: Job = Self::json(
            self.send(
                Method::POST,
                &format!("v1/sandboxes/{sandbox}/jobs/{job}"),
                Some(body),
                Some(key),
            )
            .await?,
        )
        .await?;
        if j.sandbox_id != sandbox || j.id != job {
            return Err(Error::Protocol("unexpected job control receipt"));
        }
        Ok(j)
    }

    /// Open a live app in a new browser origin. Treat the URL as a secret.
    pub async fn open_interactive_preview(
        &self,
        sandbox: Uuid,
        port: u16,
        ttl_seconds: u32,
    ) -> Result<InteractivePreview> {
        Self::json(
            self.send(
                Method::POST,
                &format!("v1/sandboxes/{sandbox}/interactive-previews"),
                Some(serde_json::json!({"port":port,"ttl_seconds":ttl_seconds})),
                None,
            )
            .await?,
        )
        .await
    }
    pub async fn interactive_previews(&self, sandbox: Uuid) -> Result<Vec<PreviewAccess>> {
        Self::json(
            self.send(
                Method::GET,
                &format!("v1/sandboxes/{sandbox}/interactive-previews"),
                None,
                None,
            )
            .await?,
        )
        .await
    }
    pub async fn close_interactive_preview(&self, sandbox: Uuid, id: Uuid) -> Result<()> {
        self.send(
            Method::DELETE,
            &format!("v1/sandboxes/{sandbox}/interactive-previews/{id}"),
            None,
            None,
        )
        .await?;
        Ok(())
    }
    /// Return a temporary URL relative to the service root. Keep it private.
    pub async fn preview_link(
        &self,
        sandbox: Uuid,
        port: u16,
        ttl_seconds: u32,
    ) -> Result<PreviewLink> {
        Self::json(
            self.send(
                Method::POST,
                &format!("v1/sandboxes/{sandbox}/preview-links"),
                Some(serde_json::json!({"port":port,"ttl_seconds":ttl_seconds})),
                None,
            )
            .await?,
        )
        .await
    }

    /// Stop serving a previously shared preview immediately.
    pub async fn revoke_preview(&self, sandbox: Uuid, id: Uuid) -> Result<()> {
        self.send(
            Method::DELETE,
            &format!("v1/sandboxes/{sandbox}/preview-links/{id}"),
            None,
            None,
        )
        .await?;
        Ok(())
    }
}
