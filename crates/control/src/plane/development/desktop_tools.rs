//! Desktop tools require the browser owner's current run, a live disk
//! assignment, and a verified launcher. A viewer ticket alone grants neither.
use super::*;
use goldenhoop_control::qemu::{
    Registry,
    desktop::{self, Operation, Reply, Target, Upload},
};
use goldenhoop_protocol::{
    AuditAction, AuditActor, AuditEvent, AuditPhase, SandboxState, qemu::Guest,
};

fn failed(reason: &str) -> Fault {
    match reason {
        "busy" => Fault::conflict("Desktop operation in progress or changed"),
        "changed" => Fault::conflict("Desktop instance changed"),
        "exists" => Fault::conflict("Desktop file already exists"),
        "drive" => Fault(UNAVAILABLE, "Windows data disk not mounted"),
        "non_empty" => Fault::conflict("Data disk folder not empty"),
        "file_busy" => Fault::conflict("Windows data disk file busy"),
        "stale" => Fault::conflict("Windows data disk file changed"),
        "filename" => Fault(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Windows cannot preserve this file name",
        ),
        "listing" => Fault(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Windows desktop listing unavailable",
        ),
        "invalid" => invalid(),
        "unsupported" => Fault(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Native desktop operation unavailable",
        ),
        "verification" => Fault(UNAVAILABLE, "Guest file verification failed"),
        "guest" => Fault(UNAVAILABLE, "Windows guest file service unavailable"),
        "capacity" => Fault(
            StatusCode::INSUFFICIENT_STORAGE,
            "Insufficient desktop node space",
        ),
        _ => Fault(UNAVAILABLE, "Unable to confirm desktop operation"),
    }
}

fn file_info(headers: &HeaderMap, limit: u64) -> Result<Upload, Fault> {
    let field = |key: &str| {
        let mut items = headers.get_all(key).iter();
        items
            .next()
            .and_then(|s| s.to_str().ok())
            .filter(|_| items.next().is_none())
            .ok_or_else(invalid)
    };
    if field("content-type")? != "application/octet-stream"
        || headers.contains_key(header::CONTENT_ENCODING)
    {
        return Err(invalid());
    }
    let bytes: u64 = field("x-gh-file-size")?.parse().map_err(|_| invalid())?;
    if limit == 0 || bytes > limit {
        return Err(Fault(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Desktop file size limit exceeded",
        ));
    }
    if headers.contains_key(header::CONTENT_LENGTH) && field("content-length")? != bytes.to_string()
    {
        return Err(invalid());
    }
    let name = String::from_utf8(
        STANDARD
            .decode(field("x-gh-file-name")?)
            .map_err(|_| invalid())?,
    )
    .map_err(|_| invalid())?;
    if !desktop::valid_file(&name) {
        return Err(invalid());
    }
    Ok(Upload { name, bytes })
}

pub(super) struct Access<'a> {
    pub(super) registry: &'a Registry,
    pub(super) target: Target,
    image: Uuid,
    actor: Uuid,
    memory_mib: u64,
    pub(super) snapshot: bool,
    snapshot_reason: Option<&'static str>,
    pub(super) windows: bool,
    pub(super) drive: Option<Uuid>,
}

impl Access<'_> {
    pub(super) async fn perform(&self, req: Request<Body>, verb: &str) -> Result<Response, Fault> {
        let r = self.registry;
        let t = self.target;
        let result = match verb {
            "status" => r.invoke(t, desktop::Request::Inspect).await,
            "drive" | "drive_upload" if self.windows && r.upload_limit() > 0 => {
                let serial = self.drive.ok_or_else(|| failed("drive"))?;
                if verb == "drive_upload" {
                    let file = file_info(req.headers(), r.upload_limit())?;
                    let mut fields = req.headers().get_all("x-gh-folder").iter();
                    let raw = fields.next().ok_or_else(invalid)?;
                    let folder =
                        String::from_utf8(STANDARD.decode(raw.as_bytes()).map_err(|_| invalid())?)
                            .map_err(|_| invalid())?;
                    if fields.next().is_some() || !desktop::drive::valid_folder(&folder) {
                        return Err(invalid());
                    }
                    r.transfer_drive(t, serial, folder, file, req.into_body())
                        .await
                } else {
                    let op: desktop::DriveOp = presets::json_body(req, 4096).await?;
                    if !op.valid() {
                        return Err(invalid());
                    }
                    if let desktop::DriveOp::Download { path, stamp } = op {
                        let stream = r
                            .export_drive(t, serial, path, stamp)
                            .await
                            .map_err(vm::fault)?;
                        return Ok((
                            [
                                (header::CONTENT_TYPE, "application/octet-stream"),
                                (header::CACHE_CONTROL, "no-store"),
                                (header::CONTENT_DISPOSITION, "attachment"),
                                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                            ],
                            stream,
                        )
                            .into_response());
                    }
                    r.invoke(t, desktop::Request::Drive { serial, op }).await
                }
            }
            "list" if self.windows && r.upload_limit() > 0 => {
                r.invoke(t, desktop::Request::ListFiles).await
            }
            "files" if self.windows => {
                let file = file_info(req.headers(), r.upload_limit())?;
                r.transfer(t, file, req.into_body()).await
            }
            "snapshots" if self.snapshot => {
                if req
                    .headers()
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    != Some("application/json")
                {
                    return Err(invalid());
                }
                let b = axum::body::to_bytes(req.into_body(), 2048)
                    .await
                    .map_err(|_| invalid())?;
                let action: desktop::Action = serde_json::from_slice(&b).map_err(|_| invalid())?;
                if !action.valid() {
                    return Err(invalid());
                }
                if action.operation == Operation::Save {
                    // A stale tab or interrupted previous request must not
                    // strand reservations. Reconcile before charging the next
                    // save, and let QEMU recheck the previous job under lock.
                    let view = match r
                        .invoke(t, desktop::Request::Inspect)
                        .await
                        .map_err(vm::fault)?
                    {
                        Reply::Status(v) if v.native => v,
                        Reply::Failure { reason } => return Err(failed(&reason)),
                        _ => return Err(failed("unsupported")),
                    };
                    if let Some(job) = view.job
                        && job.id == action.id
                    {
                        if job.operation != Operation::Save
                            || job.target != action.id
                            || view
                                .points
                                .iter()
                                .any(|p| p.id == action.id && Some(&p.name) != action.name.as_ref())
                        {
                            return Err(failed("changed"));
                        }
                        return Ok((StatusCode::ACCEPTED, Json(job)).into_response());
                    }
                    if view
                        .job
                        .is_some_and(|job| job.phase == desktop::Phase::Pending)
                        || view.job.map(|job| job.id) != action.previous
                        || view.points.iter().any(|p| p.id == action.id)
                    {
                        return Err(failed("busy"));
                    }
                    r.reconcile_native(&t, &view).map_err(vm::fault)?;
                    r.reserve_native(&t, self.actor, self.image, self.memory_mib, action.id)
                        .map_err(vm::fault)?;
                }
                r.invoke(t, desktop::Request::Snapshot(action)).await
            }
            _ => return Err(Fault(FORBIDDEN, "Desktop operation not permitted")),
        }
        .map_err(vm::fault)?;
        match result {
            Reply::Status(mut view) if verb == "status" => {
                if self.snapshot {
                    r.reconcile_native(&t, &view).map_err(vm::fault)?
                } else {
                    view.points.clear();
                    view.native = false;
                    view.job = None;
                }
                view.upload &= self.windows && r.upload_limit() > 0;
                Ok(Json(
                    json!({"sandbox_id":t.sandbox,"upload_limit":r.upload_limit(),
                 "can_snapshot":self.snapshot, "snapshot_reason":self.snapshot_reason, "windows":self.windows, "view":view}),
                )
                .into_response())
            }
            Reply::Started { job } if verb == "snapshots" => {
                Ok((StatusCode::ACCEPTED, Json(job)).into_response())
            }
            res @ Reply::Uploaded { .. } if matches!(verb, "files" | "drive_upload") => {
                Ok(Json(res).into_response())
            }
            Reply::Directory(list)
                if verb == "drive"
                    && desktop::drive::valid_drive(&list.drive)
                    && list.entries.iter().all(|e| {
                        desktop::drive::valid_leaf(&e.name) && desktop::drive::valid_stamp(&e.stamp)
                    }) =>
            {
                Ok(Json(
                    json!({"sandbox_id":t.sandbox,"upload_limit":r.upload_limit(),"volume":list}),
                )
                .into_response())
            }
            Reply::Changed if verb == "drive" => {
                Ok(Json(json!({"sandbox_id":t.sandbox,"changed":true})).into_response())
            }
            Reply::Files { names }
                if verb == "list" && names.iter().all(|name| desktop::export_name(name)) =>
            {
                Ok(Json(json!({"sandbox_id":t.sandbox,"names":names})).into_response())
            }
            Reply::Failure { reason } => Err(failed(&reason)),
            _ => Err(failed("operation")),
        }
    }
}

impl Unified {
    /// Called under the workspace lock, including during pre-stop collection.
    pub(super) async fn desktop_access<'a>(
        &self,
        hub: &'a Hub,
        w: &Workspace,
        sid: Uuid,
    ) -> Result<Access<'a>, Fault> {
        let actor = self.dev_actor();
        if w.owner != actor
            || !w.ready
            || w.sandbox != Some(sid)
            || !w.settings.vm()
            || w.settings.display.is_none()
        {
            return Err(missing());
        }
        if self.caller.as_ref().is_some_and(|k| {
            self.principal.is_none()
                || !matches!(&k.resources,KeyResources::Sandboxes(ids) if ids.contains(&sid))
        }) {
            return Err(Fault(
                FORBIDDEN,
                "Use your own browser account for desktop tools",
            ));
        }
        self.dev_permit(true, Network::Offline)?;
        let registry = hub
            .qemu
            .as_ref()
            .filter(|r| r.desktop_enabled())
            .ok_or_else(missing)?;
        let image = hub.approved_vm(&w.settings, true)?;
        if image.spec.managed {
            return Err(missing());
        }
        let rights = self.disk_permissions(&image, w.space).await?;
        if image.admin_only && !rights.as_ref().is_some_and(|g| g.can_use) {
            return Err(missing());
        }
        let snapshot_reason = if !rights.is_some_and(|g| g.can_snapshot && g.can_use) {
            Some("permission")
        } else if !registry.native_enabled() {
            Some("disabled")
        } else if w.settings.project_mib.is_some() {
            Some("project_disk")
        } else if w.settings.machine {
            Some("working_disk")
        } else if !w.settings.temporary {
            Some("retained")
        } else {
            None
        };
        let snapshot = snapshot_reason.is_none();
        let store = self.store()?;
        let stored = store.sandbox(sid).await.map_err(vm::fault)?;
        if stored.sandbox.state != SandboxState::Running
            || stored.sandbox.image != image.reference().map_err(vm::fault)?
        {
            return Err(failed("changed"));
        }
        let handle = stored
            .handle
            .as_ref()
            .filter(|h| h.sandbox_id == sid)
            .ok_or_else(missing)?;
        let target = registry.desktop_target(handle).await.map_err(vm::fault)?;
        Ok(Access {
            registry,
            target,
            image: image.id,
            actor,
            memory_mib: stored.request.resources.memory_bytes.div_ceil(1 << 20),
            snapshot,
            snapshot_reason,
            windows: image.spec.os == Guest::Windows,
            drive: if w.settings.project_mib.is_some() && image.spec.os == Guest::Windows {
                registry
                    .drive_serial(w.id, actor, sid, &stored.request)
                    .ok()
            } else {
                None
            },
        })
    }

    pub(super) async fn desktop_tools(
        &self,
        hub: &Hub,
        req: Request<Body>,
        rest: &[&str],
    ) -> Result<Response, Fault> {
        let (raw, verb) = match (req.method(), rest) {
            (&Method::GET, [id]) => (*id, "status"),
            (&Method::GET, [id, "files"]) => (*id, "list"),
            (&Method::POST, [id, "snapshots"]) => (*id, "snapshots"),
            (&Method::PUT, [id, "files"]) => (*id, "files"),
            (&Method::POST, [id, "drive"]) => (*id, "drive"),
            (&Method::PUT, [id, "drive"]) => (*id, "drive_upload"),
            _ => return Err(invalid()),
        };
        let sid = Uuid::parse_str(raw).map_err(|_| invalid())?;
        if sid.is_nil() || sid.to_string() != raw || req.uri().query().is_some() {
            return Err(invalid());
        }
        if self.caller.as_ref().is_some_and(|k| {
            self.principal.is_none()
                || !matches!(&k.resources,KeyResources::Sandboxes(ids) if ids.contains(&sid))
        }) {
            return Err(Fault(
                FORBIDDEN,
                "Use your own browser account for desktop tools",
            ));
        }
        self.dev_permit(true, Network::Offline)?;
        let actor = self.dev_actor();
        let id = hub
            .attached(sid)
            .await?
            .filter(|w| w.owner == actor && w.sandbox == Some(sid))
            .ok_or_else(missing)?
            .id;
        let guard = hub.workspace_lock(id)?;
        let _lock = guard.try_lock().map_err(|_| failed("busy"))?;
        let w = hub.read(actor, id).await?;
        if !w.ready || w.sandbox != Some(sid) || !w.settings.vm() || w.settings.display.is_none() {
            return Err(missing());
        }
        let access = self.desktop_access(hub, &w, sid).await?;
        let store = self.store()?;
        if verb == "status" {
            return tokio::time::timeout(Duration::from_secs(45), access.perform(req, verb))
                .await
                .map_err(|_| failed("operation"))?;
        }
        let audit = AuditEvent {
            actor: if self.caller.is_none() {
                AuditActor::Bootstrap
            } else {
                AuditActor::ApiKey
            },
            key_id: self.caller.as_ref().map(|k| k.id),
            request_id: Some(Uuid::new_v4()),
            target_id: Some(id),
            sandbox_id: Some(sid),
            action: if verb == "list" {
                AuditAction::Read
            } else if matches!(verb, "drive" | "drive_upload" | "files") {
                AuditAction::Write
            } else {
                AuditAction::Sandbox
            },
            phase: AuditPhase::RequestStarted,
            http_status: None,
        };
        store.append_audit(&audit).await.map_err(vm::fault)?;
        let limit = Duration::from_secs(if matches!(verb, "drive_upload" | "files") {
            1800
        } else {
            90
        });
        let result = tokio::time::timeout(limit, access.perform(req, verb))
            .await
            .unwrap_or_else(|_| Err(failed("operation")));
        store
            .append_audit(&AuditEvent {
                phase: AuditPhase::HttpReturned,
                http_status: Some(
                    result
                        .as_ref()
                        .map_or_else(|e| e.0.as_u16(), |r| r.status().as_u16()),
                ),
                ..audit
            })
            .await
            .map_err(vm::fault)?;
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_body_is_bound_to_one_name_and_an_exact_length() {
        let mut h = HeaderMap::new();
        h.insert("content-type", "application/octet-stream".parse().unwrap());
        h.insert(
            "x-gh-file-name",
            STANDARD.encode("说明.txt").parse().unwrap(),
        );
        h.insert("x-gh-file-size", "8".parse().unwrap());
        assert_eq!(file_info(&h, 8).unwrap().name, "说明.txt");
        assert!(file_info(&h, 7).is_err());
        h.insert("content-length", "10".parse().unwrap());
        assert!(file_info(&h, 15).is_err());
        h.remove("content-length");
        h.insert(
            "x-gh-file-name",
            STANDARD.encode("../demo").parse().unwrap(),
        );
        assert!(file_info(&h, 8).is_err());
    }
}
