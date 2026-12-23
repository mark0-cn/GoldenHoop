//! Server-side file movement. Authenticate both ends, pin each incarnation,
//! and never use the browser, a user-controlled URL or a shared host path.
use super::*;
use goldenhoop_control::qemu::desktop::{self, Reply, Upload};
use goldenhoop_protocol::{Artifact, ArtifactState, WORKSPACE_FILE_LIMIT, qemu};
use library::Origin;

pub(super) fn file_url(sandbox: Uuid, path: &str) -> R<String> {
    if !valid_path(path) {
        return Err(bad("Select a relative workspace file"));
    }
    let q = reqwest::Url::parse_with_params("https://local.invalid/", [("path", path)])
        .map_err(|_| invalid())?;
    Ok(format!(
        "/v1/sandboxes/{sandbox}/files/content?{}",
        q.query().ok_or_else(invalid)?
    ))
}
fn status(s: StatusCode) -> Fault {
    match s {
        StatusCode::TOO_MANY_REQUESTS => quota(),
        StatusCode::NOT_FOUND => Fault(s, "Source file or sandbox not found"),
        StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
            bad("Check file path, size and runtime support")
        }
        FORBIDDEN | StatusCode::UNAUTHORIZED => denied(),
        CONFLICT => busy(),
        _ => Fault(UNAVAILABLE, "Sandbox transfer unavailable"),
    }
}
// A legacy agent reports an oversized stream as HTTP 429, just like a
// capacity denial. Choose chunk staging only for a verified regular file.
fn needs_parts(files: &[goldenhoop_protocol::FileInfo], path: &str) -> bool {
    files.iter().any(|f| {
        f.path == path
            && f.kind == goldenhoop_protocol::FileKind::File
            && f.size > WORKSPACE_FILE_LIMIT
    })
}
async fn large_source(m: &Member, sid: Uuid, path: &str) -> R<bool> {
    let parent = path.rsplit_once('/').map_or(".", |(p, _)| p);
    let query = reqwest::Url::parse_with_params("https://local.invalid/", [("path", parent)])
        .map_err(|_| invalid())?;
    let url = format!(
        "/v1/sandboxes/{sid}/directories?{}",
        query.query().ok_or_else(invalid)?
    );
    let items: Vec<goldenhoop_protocol::FileInfo> =
        m.exchange(Method::GET, &url, None).await.map_err(status)?;
    Ok(needs_parts(&items, path))
}
impl Context<'_> {
    pub(super) async fn runtime(&self, sid: Uuid) -> R<(Option<Workspace>, String)> {
        self.rights(false, true)?;
        let store = self.root.store()?;
        let ws = self.hub.attached(sid).await?;
        let stored = store.sandbox(sid).await.map_err(|_| gone())?;
        if stored.sandbox.id != sid || stored.sandbox.state != SandboxState::Running {
            return Err(bad("Sandbox is not running"));
        }
        if let Some(k) = &self.user.caller
            && (!k.resources.permits(sid)
                || !store.permits_private_run(k, sid).await.map_err(vm::fault)?)
        {
            return Err(denied());
        }
        if let Some(w) = ws.as_ref() {
            if w.sandbox != Some(sid) || !w.ready || (!self.bound() && w.owner != self.actor) {
                return Err(denied());
            }
            if self.bound() && stored.sandbox.profile == qemu::CONSOLE {
                return Err(denied());
            }
        } else if self.user.caller.is_some() && !self.bound() {
            return Err(denied());
        }
        Ok((ws, stored.sandbox.profile))
    }
    async fn transfer_in(&self, sid: Uuid, path: &str, origin: Origin) -> R<Entry> {
        if !valid_path(path) {
            return Err(invalid());
        }
        let (ws, profile) = self.runtime(sid).await?;
        let (body, expected) = if profile == qemu::CONSOLE {
            let w = ws.as_ref().ok_or_else(gone)?;
            let a = self.user.desktop_access(self.hub, w, sid).await?;
            if !a.windows || !desktop::export_name(path) {
                return Err(bad("Select one public Windows desktop file"));
            }
            let body = a
                .registry
                .export_file(a.target, path.to_owned())
                .await
                .map_err(|_| bad("Check the public desktop file name, guest agent and size"))?;
            (body, None)
        } else {
            let m = self.root.dev_member()?;
            if self.can_stage_linux(&profile, ws.as_ref()) && large_source(m, sid, path).await? {
                return self.import_large(sid, path, origin).await;
            }
            let req = m.request(Method::GET, &file_url(sid, path)?)?;
            let response = m.direct_request(req).await.map_err(status)?;
            if !response.status().is_success() {
                return Err(status(response.status()));
            }
            let hash = response
                .headers()
                .get("x-content-sha256")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(mismatch)?
                .to_owned();
            (response.into_body(), Some(hash))
        };
        self.write_body(origin, body, expected).await
    }
    pub(super) async fn import_drive(
        &self,
        id: Uuid,
        sid: Uuid,
        path: String,
        stamp: String,
        save_as: String,
    ) -> R<Value> {
        if !desktop::drive::valid_path(&path)
            || !desktop::drive::valid_stamp(&stamp)
            || !valid_path(&save_as)
            || self.bound()
        {
            return Err(invalid());
        }
        let _slot = self
            .hub
            .engine()?
            .inbound
            .try_acquire()
            .map_err(|_| busy())?;
        let (ws, profile) = self.runtime(sid).await?;
        let w = ws
            .as_ref()
            .filter(|_| profile == qemu::CONSOLE)
            .ok_or_else(gone)?;
        let _lock = self
            .hub
            .workspace_lock(w.id)?
            .try_lock_owned()
            .map_err(|_| busy())?;
        let w = self.hub.read(self.actor, w.id).await?;
        if w.space.is_some_and(|project| project != self.space) {
            return Err(denied());
        }
        let access = self.user.desktop_access(self.hub, &w, sid).await?;
        let serial = access.drive.ok_or_else(gone)?;
        let body = access
            .registry
            .export_drive(access.target, serial, path, stamp)
            .await
            .map_err(vm::fault)?;
        let origin = Origin::file(id, save_as, String::new(), String::new(), Some(sid));
        let file = self.write_body(origin, body, None).await?;
        self.event("collected", Some(file.id), &sid.to_string())
            .await?;
        Ok(json!(file))
    }
    pub(super) async fn import_file(
        &self,
        id: Uuid,
        sid: Uuid,
        path: &str,
        save_as: String,
        version: String,
        commit: String,
    ) -> R<Value> {
        let _slot = self
            .hub
            .engine()?
            .inbound
            .try_acquire()
            .map_err(|_| busy())?;
        let (ws, _) = self.runtime(sid).await?;
        let _lock = self
            .hub
            .workspace_lock(ws.as_ref().map_or(sid, |w| w.id))?
            .try_lock_owned()
            .map_err(|_| busy())?;
        let origin = Origin::file(id, save_as, version, commit, Some(sid));
        let file = self.transfer_in(sid, path, origin).await?;
        self.event("collected", Some(file.id), &sid.to_string())
            .await?;
        Ok(json!(file))
    }
    pub(super) async fn import_artifact(
        &self,
        id: Uuid,
        artifact: Uuid,
        path: String,
        version: String,
        commit: String,
    ) -> R<Value> {
        if !required_name(&version) {
            return Err(invalid());
        }
        let _slot = self
            .hub
            .engine()?
            .inbound
            .try_acquire()
            .map_err(|_| busy())?;
        // The existing artifact endpoint authorizes the source with the
        // caller's bearer, including artifacts whose original VM is gone.
        let member = self.user.dev_member()?;
        let url = format!("/v1/artifacts/{artifact}");
        let a: Artifact = member
            .exchange(Method::GET, &url, None)
            .await
            .map_err(status)?;
        if a.id != artifact || a.state != ArtifactState::Available {
            return Err(busy());
        }
        let req = member.request(Method::GET, &format!("{url}/content"))?;
        let response = member.direct_request(req).await.map_err(status)?;
        if !response.status().is_success() {
            return Err(status(response.status()));
        }
        let origin = Origin::file(id, path, version, commit, Some(artifact));
        let f = self
            .write_body(
                origin,
                response.into_body(),
                Some(a.sha256.ok_or_else(mismatch)?),
            )
            .await?;
        Ok(json!(f))
    }

    pub(super) async fn collect_output(
        &self,
        sid: Uuid,
        path: &str,
        run: Uuid,
        step: Uuid,
        attempt: u32,
    ) -> R<Entry> {
        let origin = Origin {
            id: fingerprint_id("output", step, &format!("{attempt}/{path}")),
            path: format!("results/{run}/{step}/{path}"),
            kind: FileKind::Result,
            source: Some(sid),
            run: Some(run),
            commit: String::new(),
            version: String::new(),
        };
        if path == "@screen.png" {
            let (ws, profile) = self.runtime(sid).await?;
            if profile != qemu::CONSOLE || self.bound() {
                return Err(denied());
            }
            let a = self
                .user
                .desktop_access(self.hub, ws.as_ref().ok_or_else(gone)?, sid)
                .await?;
            if !a.windows {
                return Err(denied());
            }
            let stored = self.root.store()?.sandbox(sid).await.map_err(vm::fault)?;
            let bytes = a
                .registry
                .workflow_frame(a.target, stored.handle.as_ref().ok_or_else(gone)?)
                .await
                .map_err(|_| bad("Cannot collect the approved desktop screenshot"))?;
            let expected = digest(&bytes);
            return self
                .write_body(origin, Body::from(bytes), Some(expected))
                .await;
        }
        self.transfer_in(sid, path, origin).await
    }
    pub(super) async fn send_file(&self, sid: Uuid, entry: &Entry, destination: &str) -> R<String> {
        let (workspace, profile) = self.runtime(sid).await?;
        let name = leaf(&entry.path);
        let stored = self.file_body(entry).await?;
        if profile == qemu::CONSOLE {
            if !destination.is_empty() && destination != "desktop" {
                return Err(bad(
                    "This Windows desktop only accepts public desktop files",
                ));
            }
            let a = self
                .user
                .desktop_access(self.hub, workspace.as_ref().ok_or_else(gone)?, sid)
                .await?;
            if !a.windows || !desktop::valid_file(name) || entry.size > a.registry.upload_limit() {
                return Err(bad("Unsupported desktop file or size"));
            }
            let reply = a
                .registry
                .transfer(
                    a.target,
                    Upload {
                        name: name.to_owned(),
                        bytes: entry.size,
                    },
                    stored,
                )
                .await
                .map_err(vm::fault)?;
            match reply {
                Reply::Uploaded {
                    name,
                    sha256,
                    bytes,
                } if sha256 == entry.sha256 && bytes == entry.size => Ok(name),
                Reply::Failure { reason } if reason == "guest" => {
                    Err(Fault(UNAVAILABLE, "Waiting for Windows file service"))
                }
                Reply::Failure { reason } if reason == "exists" => {
                    Err(bad("Desktop file already exists"))
                }
                Reply::Failure { reason } if reason == "filename" => {
                    Err(bad("Windows cannot preserve this file name"))
                }
                _ => Err(mismatch()),
            }
        } else {
            let dir = if destination.is_empty() {
                if workspace.as_ref().is_some_and(|w| !w.settings.memory) {
                    "project"
                } else {
                    ""
                }
            } else {
                destination
            };
            let path = if dir.is_empty() {
                name.to_owned()
            } else {
                format!("{dir}/{name}")
            };
            if entry.size > WORKSPACE_FILE_LIMIT {
                if !self.can_stage_linux(&profile, workspace.as_ref()) {
                    return Err(bad("Selected agent cannot stream this file size"));
                }
                self.send_large(sid, entry, &path).await?;
                return Ok(path);
            }
            let m = self.root.dev_member()?;
            let url = file_url(sid, &path)?;
            let check = m
                .direct_request(m.request(Method::GET, &url)?)
                .await
                .map_err(status)?;
            if check.status().is_success() {
                if check
                    .headers()
                    .get("x-content-sha256")
                    .is_some_and(|d| d.as_bytes() == entry.sha256.as_bytes())
                {
                    return Ok(path);
                }
                return Err(Fault::conflict("Destination exists with different content"));
            }
            if !matches!(check.status(), StatusCode::NOT_FOUND) {
                return Err(status(check.status()));
            }
            let mut req = m.request(Method::PUT, &url)?;
            req.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            );
            req.headers_mut()
                .insert(header::CONTENT_LENGTH, HeaderValue::from(entry.size));
            req.headers_mut().insert(
                "x-content-sha256",
                HeaderValue::from_str(&entry.sha256).map_err(|_| invalid())?,
            );
            *req.body_mut() = stored;
            let reply = m.direct_request(req).await.map_err(status)?;
            if !reply.status().is_success() {
                return Err(status(reply.status()));
            }
            if reply
                .headers()
                .get("x-content-sha256")
                .is_none_or(|s| s.as_bytes() != entry.sha256.as_bytes())
            {
                return Err(mismatch());
            }
            Ok(path)
        }
    }
}

/// Explicit pre-stop hooks run under the existing workspace lock. A missing
/// output leaves the environment intact for recovery or a deliberate unlink.
pub(in crate::plane::development) async fn before_close(
    user: &Unified,
    hub: &Hub,
    w: &Workspace,
    sid: Uuid,
) -> R<()> {
    if hub.workflow.get().is_none() {
        return Ok(());
    }
    let link: Option<(String, String)> =
        sqlx::query_as("SELECT space,collect FROM flow_mounts WHERE actor=$1 AND workspace=$2")
            .bind(w.owner.to_string())
            .bind(w.id.to_string())
            .fetch_optional(&hub.db)
            .await?;
    let Some((space, raw)) = link else {
        return Ok(());
    };
    let paths: Vec<String> = decode(&raw)?;
    if paths.is_empty() {
        return Ok(());
    }
    if w.owner != user.dev_actor() {
        return Err(denied());
    }
    let ctx = Context::new(user, user, hub, uuid(&space)?);
    ctx.write(ctx.role().await?)?;
    for path in paths {
        let origin = Origin {
            id: fingerprint_id("prestop", sid, &path),
            path: format!("outputs/{sid}/{path}"),
            version: String::new(),
            commit: String::new(),
            source: Some(sid),
            run: None,
            kind: FileKind::Result,
        };
        let file = ctx.transfer_in(sid, &path, origin).await.map_err(|_| {
            Fault::conflict("Collect the linked output or unlink it before stopping")
        })?;
        ctx.event("before_stop", Some(file.id), &sid.to_string())
            .await?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use goldenhoop_protocol::{FileInfo, FileKind as Kind};
    #[test]
    fn only_stage_a_large_regular_file_on_the_exact_path() {
        let path = "project/big.zip";
        let mut f = FileInfo {
            path: path.into(),
            kind: Kind::File,
            size: WORKSPACE_FILE_LIMIT,
        };
        assert!(!needs_parts(std::slice::from_ref(&f), path));
        f.size += 1;
        assert!(needs_parts(std::slice::from_ref(&f), path));
        assert!(!needs_parts(std::slice::from_ref(&f), "other/big.zip"));
        f.kind = Kind::Symlink;
        assert!(!needs_parts(&[f], path));
    }
}
