//! One wire contract for project storage, distribution and matrix tests.
//! All paths are relative to the pinned API origin, including binary streams.
use super::*;
use serde_json::Value;
use sha2::{Digest, Sha256};
use workflow::{CHUNK_BYTES, Command as Action, Entry, Plan, UploadSpec};

fn valid(id: Uuid) -> Result<Uuid> {
    if id.is_nil() {
        return Err(Error::Protocol("empty project identity"));
    }
    Ok(id)
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Client {
    /// List just the caller's project spaces, linked workspaces and live limits.
    pub async fn project_spaces(&self) -> Result<Value> {
        let v: Value = self.get("v1/workflow").await?;
        if !v["spaces"].is_array() || v["chunk_bytes"].as_u64() != Some(CHUNK_BYTES as u64) {
            return Err(Error::Protocol("incompatible project storage"));
        }
        Ok(v)
    }
    /// Read an explicit team scope, including the caller's current grants.
    pub async fn project_team(&self, space: Uuid) -> Result<Value> {
        let reply: Value = self
            .get(&format!("v1/workflow/{}/team", valid(space)?))
            .await?;
        if reply["id"] != space.to_string()
            || reply["revision"].as_i64().is_none_or(|n| n < 0)
            || !reply["state"].is_string()
        {
            return Err(Error::Protocol("team identity mismatch"));
        }
        Ok(reply)
    }
    /// List the environments the caller can start within this project.
    pub async fn project_catalog(&self, space: Uuid) -> Result<Value> {
        let reply: Value = self
            .get(&format!("v1/sandboxes/catalog?space={}", valid(space)?))
            .await?;
        if reply["space"] != space.to_string() || !reply["environments"].is_array() {
            return Err(Error::Protocol("catalog scope mismatch"));
        }
        Ok(reply)
    }
    /// Apply a single optimistic edit. Retry exactly the same input and key
    /// on transport failure. Re-read the team on a revision conflict.
    pub async fn team_change(
        &self,
        space: Uuid,
        input: &workflow::team::Revision,
        key: &str,
    ) -> Result<Value> {
        let rev = input
            .revision
            .checked_add(1)
            .filter(|n| *n > 0)
            .ok_or(Error::Protocol("invalid team revision"))?;
        let path = format!("v1/workflow/{}/team", valid(space)?);
        let body =
            serde_json::to_value(input).map_err(|_| Error::Protocol("invalid team action"))?;
        let reply: Value = Self::json(
            self.send(Method::POST, &path, Some(body), Some(key))
                .await?,
        )
        .await?;
        if reply["space"] != space.to_string() || reply["revision"] != rev {
            return Err(Error::Protocol("team update identity mismatch"));
        }
        Ok(reply)
    }
    /// Assign a reviewed verification plan. A receipt means pending pickup.
    pub async fn test_submit(
        &self,
        space: Uuid,
        plan_id: Uuid,
        assignee: Uuid,
        inputs: Option<Vec<Uuid>>,
        key: &str,
    ) -> Result<Value> {
        let reply = self
            .workflow(
                space,
                &Action::TestSubmit {
                    plan_id: valid(plan_id)?,
                    assignee: valid(assignee)?,
                    inputs,
                },
                Some(key),
            )
            .await?;
        if reply["assignee"] != assignee.to_string()
            || reply["awaiting"] != true
            || reply["run"]
                .as_str()
                .and_then(|s| s.parse::<Uuid>().ok())
                .is_none_or(|v| v.is_nil())
        {
            return Err(Error::Protocol("invalid test submission receipt"));
        }
        Ok(reply)
    }
    /// Apply an action within a single project. Supply a stable request key
    /// for writes. A run ID means submitted, not necessarily successful.
    pub async fn workflow(&self, space: Uuid, action: &Action, key: Option<&str>) -> Result<Value> {
        if !action.read_only() && key.is_none() {
            return Err(Error::Protocol("workflow writes require a request key"));
        }
        let path = format!("v1/workflow/{}", valid(space)?);
        let body =
            serde_json::to_value(action).map_err(|_| Error::Protocol("invalid workflow action"))?;
        let value: Value =
            Self::json(self.send(Method::POST, &path, Some(body), key).await?).await?;
        if !value.is_object() {
            return Err(Error::Protocol("invalid workflow receipt"));
        }
        if let Action::TestResults { run, .. } = action
            && (value["run"] != run.to_string()
                || !value["steps"].is_array()
                || !value["terminal"].is_boolean())
        {
            return Err(Error::Protocol("test result identity mismatch"));
        }
        Ok(value)
    }
    /// Read one catalog page. Use the returned next UUID to resume.
    pub async fn storage_list(&self, space: Uuid, after: Option<Uuid>) -> Result<Value> {
        let page = self
            .workflow(space, &Action::StorageList { after }, None)
            .await?;
        if page["space"] != space.to_string() || !page["items"].is_array() {
            return Err(Error::Protocol("storage page identity mismatch"));
        }
        Ok(page)
    }
    /// Upload verified chunks. Reuse the same key after a network interruption.
    /// Returns only after the server reads back every chunk and the full digest matches.
    pub async fn storage_upload(
        &self,
        space: Uuid,
        path: &str,
        data: &[u8],
        key: &str,
    ) -> Result<Entry> {
        if key.len() > 118 {
            return Err(Error::Protocol("project upload key too long"));
        }
        let digest = hash(data);
        let spec = UploadSpec {
            path: path.into(),
            size: data.len() as u64,
            sha256: Some(digest.clone()),
            chunks: data.chunks(CHUNK_BYTES).map(hash).collect(),
            version: String::new(),
            commit: String::new(),
        };
        let start = self
            .workflow(space, &Action::UploadStart { spec }, Some(key))
            .await?;
        let id = valid(
            serde_json::from_value(start["upload"].clone())
                .map_err(|_| Error::Protocol("missing upload identity"))?,
        )?;
        let missing: Vec<usize> = serde_json::from_value(start["missing"].clone())
            .map_err(|_| Error::Protocol("invalid chunk manifest"))?;
        let mut previous = None;
        for i in missing {
            if i >= data.len().div_ceil(CHUNK_BYTES) || previous.is_some_and(|p| p >= i) {
                return Err(Error::Protocol("unexpected upload chunk"));
            }
            previous = Some(i);
            let block = &data[i * CHUNK_BYTES..data.len().min((i + 1) * CHUNK_BYTES)];
            let url = self.url(&format!("v1/workflow/{space}/uploads/{id}/{i}"))?;
            let r = self
                .0
                .development
                .put(url)
                .header("content-type", "application/octet-stream")
                .body(block.to_vec())
                .timeout(Duration::from_secs(240))
                .send()
                .await
                .map_err(|_| Error::Transport)?;
            if Self::checked(r).await?.status().as_u16() != 204 {
                return Err(Error::Protocol("unconfirmed chunk upload"));
            }
        }
        let end = self
            .workflow(
                space,
                &Action::UploadFinish { upload: id },
                Some(&format!("{key}-commit")),
            )
            .await?;
        let file: Entry = serde_json::from_value(end)
            .map_err(|_| Error::Protocol("invalid project file receipt"))?;
        if file.id != id
            || file.space != space
            || file.size != data.len() as u64
            || file.sha256 != digest
        {
            return Err(Error::Protocol("project upload verification failed"));
        }
        Ok(file)
    }
    /// Download a previously listed version. Enforce the caller's memory limit
    /// before reading and check the full SHA-256 against the catalog.
    pub async fn storage_download(&self, file: &Entry, max: usize) -> Result<Vec<u8>> {
        if file.size > max as u64 {
            return Err(Error::Protocol("project file exceeds download budget"));
        }
        let path = format!(
            "v1/workflow/{}/files/{}",
            valid(file.space)?,
            valid(file.id)?
        );
        let r = self.send(Method::GET, &path, None, None).await?;
        let bytes = Self::body(r, file.size as usize).await?;
        if bytes.len() as u64 != file.size || hash(&bytes) != file.sha256 {
            return Err(Error::Protocol("project download checksum mismatch"));
        }
        Ok(bytes)
    }
    /// Import one exact file from the active sandbox. Display-only Windows
    /// desktops accept a public-desktop leaf name.
    pub async fn storage_import(
        &self,
        space: Uuid,
        sandbox_id: Uuid,
        path: &str,
        save_as: &str,
        key: &str,
    ) -> Result<Value> {
        self.workflow(
            space,
            &Action::StorageImport {
                sandbox_id,
                path: path.into(),
                save_as: save_as.into(),
                version: String::new(),
                commit: String::new(),
            },
            Some(key),
        )
        .await
    }
    /// Queue server-side delivery. Existing user sandboxes are never released.
    pub async fn storage_distribute(&self, space: Uuid, plan: Plan, key: &str) -> Result<Value> {
        self.workflow(space, &Action::StorageDistribute { plan }, Some(key))
            .await
    }
    /// Publish a build from an immutable project file without copying its bytes.
    pub async fn artifact_publish(
        &self,
        space: Uuid,
        file: Uuid,
        path: &str,
        version: &str,
        commit: &str,
        key: &str,
    ) -> Result<Value> {
        self.workflow(
            space,
            &Action::ArtifactPublish {
                file,
                path: path.into(),
                version: version.into(),
                commit: commit.into(),
            },
            Some(key),
        )
        .await
    }
    /// Validate and save a reusable plan without launching anything.
    pub async fn test_plan_create(&self, space: Uuid, plan: Plan, key: &str) -> Result<Value> {
        self.workflow(space, &Action::TestPlanCreate { plan }, Some(key))
            .await
    }
    /// Submit a plan with optional replacement input versions.
    pub async fn test_run(
        &self,
        space: Uuid,
        plan_id: Uuid,
        inputs: Option<Vec<Uuid>>,
        key: &str,
    ) -> Result<Value> {
        self.workflow(space, &Action::TestRun { plan_id, inputs }, Some(key))
            .await
    }
    /// Retry confirmed failures only, under a new run ID.
    pub async fn test_retry_failed(&self, space: Uuid, run: Uuid, key: &str) -> Result<Value> {
        self.workflow(space, &Action::TestRetryFailed { run }, Some(key))
            .await
    }
    /// Read a run's per-target outcomes and optionally compare an earlier run.
    pub async fn test_results(
        &self,
        space: Uuid,
        run: Uuid,
        compare: Option<Uuid>,
    ) -> Result<Value> {
        self.workflow(space, &Action::TestResults { run, compare }, None)
            .await
    }
}
