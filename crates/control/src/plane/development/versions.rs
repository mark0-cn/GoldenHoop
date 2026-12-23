//! File histories are opaque archives. Only a new isolated workload may
//! unpack them. Clients may explicitly download and verify a saved revision.
use super::*;
use goldenhoop_protocol::CloneSandbox;

impl Unified {
    pub(super) async fn copy_project(
        &self,
        hub: &Hub,
        source: &str,
        req: Request<Body>,
    ) -> Result<Response, Fault> {
        self.dev_permit(true, Network::Offline)?;
        let owner = self.dev_actor();
        let source = Uuid::parse_str(source).map_err(|_| invalid())?;
        if req.headers().get_all("idempotency-key").iter().count() != 1 {
            return Err(invalid());
        }
        let key = goldenhoop_control::http::idempotency_key(req.headers())
            .map_err(|_| invalid())?
            .to_owned();
        let spec: CloneSandbox = presets::json_body(req, 4096).await?;
        if spec.version < 1
            || spec.sha256.len() != 64
            || !spec
                .sha256
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err(invalid());
        }
        let original = hub.read(owner, source).await?;
        let mut settings = original.settings;
        if settings.memory || settings.temporary || settings.machine {
            return Err(invalid());
        }
        settings.name = spec.name.clone();
        // A copied project is for review. It does not implicitly re-run the
        // source's initialization commands or get access to its credentials.
        settings.network = Network::Offline;
        settings.startup.clear();
        settings.connections.clear();
        self.check_environment(hub, &settings, original.space)
            .await?;
        let mut next = Workspace::new(owner, settings);
        next.space = original.space;
        next.retained_workspace_mib = original.retained_workspace_mib;
        next.version = 1;
        next.saved_at = Some(chrono::Utc::now().to_rfc3339());
        let id = self
            .store()?
            .clone_workspace(
                owner,
                source,
                next.id,
                &spec,
                &catalog::encode(&next)?,
                &key,
            )
            .await
            .map_err(presets::store_fault)?;
        let target = hub.read(owner, id).await?;
        let result = self.resolve_binding(hub, &target).await?;
        Ok((
            if next.id == id {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            },
            Json(result),
        )
            .into_response())
    }

    pub(super) async fn versions(
        &self,
        hub: &Hub,
        id: &str,
        rest: &[&str],
    ) -> Result<Response, Fault> {
        let id = Uuid::parse_str(id).map_err(|_| invalid())?;
        let mut w = hub.read(self.dev_actor(), id).await?;
        if w.settings.memory || w.settings.temporary {
            return Err(invalid());
        }
        let history = if let Some(db) = &hub.registry {
            let budget = db.budget().await.map_err(|_| internal())?;
            goldenhoop_protocol::capacity::limit(
                &budget.effective(w.owner, &w.charge_scope().template),
                goldenhoop_protocol::capacity::Metric::Versions,
                3,
            )
        } else {
            3
        };
        match rest {
            [] => Ok(
                Json(json!({"id":w.id,"version":w.version,"history":history,"max_archive_bytes":MAX_ARCHIVE,"items":hub.revisions(id).await?}))
                    .into_response(),
            ),
            [n] => {
                w.version = n
                    .parse::<i64>()
                    .ok()
                    .filter(|v| *v > 0)
                    .ok_or_else(invalid)?;
                let _slot = hub
                    .copies
                    .try_acquire()
                    .map_err(|_| Fault::conflict("Archive transfer busy"))?;
                let bytes = hub.archive(&w).await?;
                let sum = digest(&bytes);
                let len = bytes.len();
                let headers = [
                    (header::CONTENT_TYPE, "application/gzip".to_owned()),
                    (
                        header::CONTENT_DISPOSITION,
                        format!(
                            "attachment; filename=sandbox-{}-v{}.tar.gz",
                            w.id, w.version
                        ),
                    ),
                    (header::CONTENT_LENGTH, len.to_string()),
                    (header::ETAG, format!("\"{sum}\"")),
                ];
                Ok((headers, Body::from(bytes)).into_response())
            }
            _ => Err(missing()),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceRequest {
    sandbox_id: Uuid,
    generation: u64,
    action: String,
}

impl Unified {
    pub(super) async fn source_changes(
        &self,
        hub: &Hub,
        id: &str,
        req: Request<Body>,
    ) -> Result<Response, Fault> {
        let id = Uuid::parse_str(id).map_err(|_| invalid())?;
        let requested: SourceRequest = presets::json_body(req, 4096).await?;
        if !matches!(requested.action.as_str(), "baseline" | "inspect" | "export") {
            return Err(invalid());
        }
        let _lock = hub
            .workspace_lock(id)?
            .try_lock_owned()
            .map_err(|_| Fault::conflict("Sandbox busy. Wait for the pending operation"))?;
        let w = hub.read(self.dev_actor(), id).await?;
        self.dev_permit(true, w.settings.network)?;
        let sid = requested.sandbox_id;
        if w.settings.memory
            || w.settings.temporary
            || !w.ready
            || w.sandbox != Some(sid)
            || w.generation != requested.generation
        {
            return Err(Fault::conflict(
                "Sandbox generation changed. Refresh before acting",
            ));
        }
        let _slot = hub
            .copies
            .try_acquire()
            .map_err(|_| Fault::conflict("Archive transfer busy"))?;
        let member = self.dev_member()?;
        let output = format!("source-{}", Uuid::new_v4().simple());
        let path = format!("/v1/sandboxes/{sid}/files?path={output}");
        let params = [
            include_str!("workloads/source.py"),
            &requested.action,
            &output,
        ];
        let work = async {
            checkpoint::execute(
                member,
                sid,
                r#"exec /usr/bin/python3 -IBS -c "$1" "$2" "$3""#,
                &params,
            )
            .await?;
            let data = member.get(&format!("{path}&max_bytes=16777216")).await?;
            STANDARD
                .decode(data["data_base64"].as_str().ok_or_else(internal)?)
                .map_err(|_| internal())
        }
        .await;
        // Never delete a caller-supplied path. The output is a fresh server
        // nonce outside the source directory, scoped to the observed run.
        let cleanup: Result<Value, _> = member.exchange(Method::DELETE, &path, None).await;
        let content = work?;
        cleanup.map_err(Fault::from)?;
        if requested.action == "export" {
            let sum = digest(&content);
            let headers = [
                (header::CONTENT_TYPE, "application/zip".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=changes-{id}.zip"),
                ),
                (header::ETAG, format!("\"{sum}\"")),
            ];
            return Ok((headers, Body::from(content)).into_response());
        }
        let data: Value = serde_json::from_slice(&content).map_err(|_| invalid())?;
        let entries = data["files"]
            .as_object()
            .filter(|v| v.len() <= goldenhoop_protocol::capacity::PROJECT_FILES)
            .ok_or_else(invalid)?;
        if entries.iter().any(|(k, v)| {
            k.len() > 2048
                || !v
                    .as_str()
                    .is_some_and(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()))
        }) {
            return Err(invalid());
        }
        Ok(
            Json(json!({"id":id,"sandbox_id":sid,"generation":w.generation,"files":entries}))
                .into_response(),
        )
    }
}
