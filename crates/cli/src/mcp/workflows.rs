//! Agent tool policy and SDK orchestration. All task data stays inside the
//! caller's explicit workspace or a dedicated transfer directory.
use super::*;
use sha2::{Digest, Sha256};

const MAX: usize = 16 * 1024 * 1024;
fn transfer_root() -> Option<cap_std::fs::Dir> {
    let path = PathBuf::from(std::env::var_os("GOLDENHOOP_TRANSFER_DIR")?);
    if !path.is_absolute() || path.parent().is_none() {
        return None;
    }
    cap_std::fs::Dir::open_ambient_dir(path, cap_std::ambient_authority()).ok()
}
fn transfer_path(path: &str) -> CliResult<&std::path::Path> {
    let p = std::path::Path::new(path);
    if path.is_empty()
        || path.contains(['\\', ':'])
        || p.components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err("use a relative file under GOLDENHOOP_TRANSFER_DIR".into());
    }
    Ok(p)
}

fn enabled(name: &str, report: &AgentCapabilities, transfer: bool) -> bool {
    let supported = |id: &str| {
        report
            .action(id)
            .is_some_and(|a| a.authorized && a.ready && !a.profiles.is_empty())
    };
    let global = report.global_access;
    let access = |permission| report.permissions.contains(&permission);
    let has = |feature| {
        report
            .runtimes
            .iter()
            .any(|p| p.ready && p.capabilities.contains(&feature))
    };
    match name {
        "project_team" | "project_catalog" => global && supported("storage_list"),
        "test_submit" => global && supported("test_workflows"),
        "project_spaces" | "storage_list" | "test_results" => supported("storage_list"),
        "build_publish" => supported("project_files"),
        "storage_import" | "storage_distribute" => supported("storage_distribute"),
        "test_plan_create" | "test_run" | "test_retry_failed" | "test_decide" => {
            supported("test_workflows")
        }
        "profiles" | "capabilities" | "operation_get" | "sandbox_get" | "execution_get" => true,
        "nodes" | "quota" | "sandbox_list" | "batch_get" => global,
        "sandbox_diagnostics" => has(Capability::Diagnostics),
        "sandbox_binding" => {
            access(KeyPermission::Read) && report.action("sandbox_launch").is_some()
        }
        "sandbox_catalog" | "environment_list" | "sandbox_inventory" | "sandbox_presets" => {
            global && access(KeyPermission::Read) && report.action("sandbox_launch").is_some()
        }
        "sandbox_lifecycle" | "sandbox_allocate" | "sandbox_release" => {
            global && supported("sandbox_launch")
        }
        "sandbox_restart" => {
            global
                && supported("sandbox_launch")
                && report
                    .runtimes
                    .iter()
                    .any(|p| p.ready && qemu::profile(&p.profile))
        }
        "sandbox_versions" | "sandbox_clone" => supported("workspace_versions"),
        "sandbox_variables" => supported("workspace_variables"),
        n if n.starts_with("dev_") => supported("dev_workspace"),
        "preview_revoke" => supported("preview_link"),
        "sandbox_destroy" => supported("sandbox_terminate"),
        "sandbox_pause" | "sandbox_resume" => {
            has(Capability::Pause) && access(KeyPermission::Write)
        }
        "execution_cancel" => supported("sandbox_exec"),
        "file_upload" => transfer && supported("file_write"),
        "file_download" => transfer && supported("file_read"),
        "file_list" => supported("file_read"),
        "desktop_list" => global && has(Capability::MemorySnapshot),
        "desktop_state" => has(Capability::MemorySnapshot),
        "desktop_claim" => supported("desktop_control") && supported("pool_claim"),
        "desktop_create" | "desktop_hibernate" | "desktop_resume" => supported(name),
        "snapshot_get" | "snapshot_list" => {
            global
                && (has(Capability::MemorySnapshot)
                    || has(Capability::RootfsSnapshot)
                    || has(Capability::VolumeSnapshot))
        }
        "snapshot_fork" => global && supported("snapshot"),
        "snapshot_create" => supported("snapshot"),
        "template_list" => supported("template_publish"),
        "template_allocate" => supported("template_use"),
        "batch_create" => supported("batch"),
        "batch_terminate" => global && supported("sandbox_terminate"),
        "environment_batch" => supported("batch") && supported("environment_create"),
        "environment_pool" => supported("pool_claim") && supported("environment_create"),
        "pool_retire" => supported("pool_claim"),
        "artifact_list" => has(Capability::Artifacts),
        "artifact_create" | "artifact_publish" => supported("artifacts"),
        "volume_list" | "volume_get" => has(Capability::ManagedVolumes) && global,
        "volume_create" => supported("volume"),
        n if n.starts_with("session_") => supported("session"),
        n if n.starts_with("desktop_") || n.starts_with("browser_") => supported("desktop_control"),
        n if n.starts_with("context_") || n == "code_status" => supported("code_context"),
        n => supported(n),
    }
}

pub(crate) fn allowed(report: &AgentCapabilities) -> Vec<Value> {
    let transfer = transfer_root().is_some();
    tools()
        .into_iter()
        .filter(|t| enabled(t["name"].as_str().unwrap_or_default(), report, transfer))
        .collect()
}

pub(super) async fn discover(client: &Client) -> Vec<Value> {
    match tokio::time::timeout(Duration::from_secs(8), client.capabilities()).await {
        Ok(Ok(report)) => allowed(&report),
        _ => {
            eprintln!(
                "GoldenHoop capability discovery unavailable. Check the endpoint, grant and service health."
            );
            tools()
                .into_iter()
                .filter(|t| matches!(t["name"].as_str(), Some("profiles" | "capabilities")))
                .collect()
        }
    }
}

pub(super) async fn read_events(client: &Client, id: Uuid, mut after: u64) -> CliResult<Value> {
    let mut stream = client.events(id, Some(after)).await?;
    let mut events = Vec::new();
    let mut size = 0;
    for _ in 0..64 {
        let ms = if events.is_empty() { 1800 } else { 150 };
        let Ok(Some(event)) = tokio::time::timeout(Duration::from_millis(ms), stream.next()).await
        else {
            break;
        };
        let event = event?;
        if event.execution_id != id
            || event.sequence != after.checked_add(1).ok_or("invalid cursor")?
        {
            return Err("event cursor mismatch".into());
        }
        let mut row = json!({"sequence":event.sequence,"kind":event.kind});
        if matches!(event.kind, EventKind::Stdout | EventKind::Stderr) {
            let data = STANDARD.decode(event.data["data"].as_str().ok_or("invalid event")?)?;
            size += data.len();
            row["text"] = json!(String::from_utf8_lossy(&data));
        }
        after = event.sequence;
        events.push(row);
        if size >= 256 * 1024 {
            break;
        }
    }
    Ok(json!({"after":after,"events":events,"execution":client.execution(id).await?}))
}

async fn transfer(
    client: &Client,
    sid: Uuid,
    path: &str,
    local: &str,
    upload: Option<Uuid>,
) -> CliResult<Value> {
    let root =
        transfer_root().ok_or("set GOLDENHOOP_TRANSFER_DIR to a dedicated transfer folder")?;
    let local = transfer_path(local)?;
    let mut bytes = Vec::new();
    if let Some(key) = upload {
        let file = root.open(local)?;
        if !file.metadata()?.is_file() {
            return Err("expected a regular file".into());
        }
        file.take(MAX as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > MAX {
            return Err("transfer exceeds 16 MiB".into());
        }
        client.upload_resumable(sid, path, &bytes, key).await?;
    } else {
        client
            .download_file(sid, path, MAX as u64, &mut bytes)
            .await?;
        // Complete digest verification before reserving a new local filename.
        let mut out = root.open_with(
            local,
            cap_std::fs::OpenOptions::new().create_new(true).write(true),
        )?;
        if let Err(e) = out.write_all(&bytes).and_then(|_| out.sync_all()) {
            drop(out);
            let _ = root.remove_file(local);
            return Err(e.into());
        }
    }
    Ok(json!({"path":path,"bytes":bytes.len(),"sha256":format!("{:x}",Sha256::digest(&bytes))}))
}

pub(super) async fn call(
    client: &Client,
    name: &str,
    args: &Value,
    wait: Duration,
) -> CliResult<Option<Value>> {
    let string = |k: &str| args[k].as_str().ok_or("missing string argument");
    let id = |k: &str| -> CliResult<Uuid> { Ok(string(k)?.parse()?) };
    let sid = || id("sandbox_id");
    let key = || string("key");
    let number = |k: &str| args[k].as_u64().ok_or("invalid sequence or cursor");
    let spec = || args["spec"].clone();
    let v = match name {
        "project_spaces" => client.project_spaces().await?,
        "project_team" => {
            let scope = client.project_team(id("space_id")?).await?;
            let versions=scope["images"].as_array().into_iter().flatten().map(|image|
                json!({"id":image["id"],"title":image["title"],"available":image["available"],"version":image["version"],"rights":image["rights"]})).collect::<Vec<_>>();
            json!({"space":scope["id"],"revision":scope["revision"],"role":scope["role"],"state":scope["state"],"abilities":scope["abilities"],"images":versions})
        }
        "project_catalog" => client.project_catalog(id("space_id")?).await?,
        "test_submit" => {
            let plan = spec();
            client
                .test_submit(
                    id("space_id")?,
                    serde_json::from_value(plan["plan_id"].clone())?,
                    serde_json::from_value(plan["assignee"].clone())?,
                    serde_json::from_value(plan["inputs"].clone())?,
                    key()?,
                )
                .await?
        }
        "storage_list" | "test_results" | "build_publish" | "storage_import" | "test_run"
        | "test_retry_failed" | "test_decide" => {
            let mut cmd = spec();
            if !cmd.is_object() {
                return Err("expected a workflow object".into());
            }
            cmd["action"] = json!(if name == "build_publish" {
                "artifact_publish"
            } else {
                name
            });
            if name == "storage_import" {
                cmd["sandbox_id"] = json!(sid()?)
            }
            let action: workflow::Command = serde_json::from_value(cmd)?;
            let request_key = if action.read_only() {
                None
            } else {
                Some(key()?)
            };
            client
                .workflow(id("space_id")?, &action, request_key)
                .await?
        }
        "storage_distribute" => {
            client
                .storage_distribute(id("space_id")?, serde_json::from_value(spec())?, key()?)
                .await?
        }
        "test_plan_create" => {
            client
                .test_plan_create(id("space_id")?, serde_json::from_value(spec())?, key()?)
                .await?
        }
        "capabilities" => json!(client.capabilities().await?),
        "sandbox_catalog" | "environment_list" => client.sandbox_catalog().await?,
        "sandbox_inventory" => client.sandbox_inventory().await?,
        "sandbox_presets" => client.sandbox_presets(None).await?,
        "sandbox_versions" => client.sandbox_versions(id("logical_id")?).await?,
        "sandbox_clone" => json!(
            client
                .clone_sandbox(id("logical_id")?, &serde_json::from_value(spec())?, key()?)
                .await?
        ),
        "sandbox_release" | "sandbox_restart" => {
            let logical = id("logical_id")?;
            let binding = client.sandbox_binding(logical).await?;
            if binding.state != "running"
                || binding.sandbox_id != Some(sid()?)
                || Some(binding.generation) != args["generation"].as_u64()
            {
                return Err("Refresh the sandbox binding before a lifecycle operation".into());
            }
            let action = if name == "sandbox_restart" {
                if qemu::version(&binding.environment).is_none() {
                    return Err("Restart requires a QEMU allocation".into());
                }
                "restart"
            } else {
                match binding.persistence {
                    SandboxPersistence::Files | SandboxPersistence::Machine => "close",
                    SandboxPersistence::Memory => "hibernate",
                    SandboxPersistence::Temporary => {
                        return Err(
                            "Use the console to confirm discarding a temporary sandbox".into()
                        );
                    }
                }
            };
            json!(
                client
                    .sandbox_action(logical, &binding.action(action))
                    .await?
            )
        }
        "sandbox_launch" | "sandbox_allocate" => {
            let mut value = spec();
            let storage = value
                .as_object_mut()
                .ok_or("expected launch configuration")?
                .remove("storage")
                .map(serde_json::from_value::<workflow::LaunchFiles>)
                .transpose()?;
            let input: LaunchSandbox =
                serde_json::from_value(value).map_err(|_| "invalid launch spec")?;
            if !input.connections.is_empty() {
                return Err("bind service credentials from the console".into());
            }
            json!(
                client
                    .launch_with_storage(&input, storage.as_ref(), key()?)
                    .await?
            )
        }
        "sandbox_binding" => {
            let binding = client.sandbox_binding(id("logical_id")?).await?;
            if args.get("sandbox_id").is_some() && binding.sandbox_id != Some(sid()?) {
                return Err("Binding no longer resolves to the pinned sandbox".into());
            }
            json!(binding)
        }
        "sandbox_lifecycle" => {
            let change: SandboxAction =
                serde_json::from_value(spec()).map_err(|_| "invalid lifecycle change")?;
            if !matches!(
                change.action.as_str(),
                "open" | "display" | "save" | "close" | "hibernate" | "resume"
            ) || change.discard_unsaved
            {
                return Err("use the console to confirm destructive transitions".into());
            }
            json!(client.sandbox_action(id("logical_id")?, &change).await?)
        }
        "sandbox_variables" => {
            let change: SandboxVariables =
                serde_json::from_value(spec()).map_err(|_| "invalid environment change")?;
            if change.connections.is_some() {
                return Err("bind service credentials from the console".into());
            }
            client
                .set_sandbox_variables(id("logical_id")?, &change)
                .await?
        }
        "dev_list" => client.dev_workspaces().await?,
        "dev_open" => json!(client.open_dev_workspace(id("workspace_id")?).await?),
        "dev_capacity" | "dev_resize" => {
            let target = if name == "dev_resize" {
                Some(number("workspace_mib")?.try_into()?)
            } else {
                None
            };
            json!(dev::capacity(client, id("workspace_id")?, sid()?, target).await?)
        }
        "dev_save" | "dev_close" => {
            client
                .save_dev_workspace(id("workspace_id")?, sid()?, name == "dev_close")
                .await?
        }
        "dev_read" | "dev_write" => {
            let path = dev::relative(string("path")?)?;
            let w = client.open_dev_workspace(id("workspace_id")?).await?;
            if name == "dev_read" {
                json!({"text":String::from_utf8(client.read_file(w.sandbox_id,&path,512*1024).await?)?})
            } else {
                client
                    .write_file(w.sandbox_id, &path, string("text")?.as_bytes())
                    .await?;
                client
                    .save_dev_workspace(w.workspace_id, w.sandbox_id, false)
                    .await?
            }
        }
        "project_list" => json!(client.projects(None).await?),
        "project_open" => {
            let made = client.open_project(id("volume_id")?, key()?).await?;
            let sid = made.sandbox.id;
            client
                .wait_operation(made.operation.id, wait)
                .await
                .map_err(|e| {
                    format!("project sandbox {sid} operation {}: {e}", made.operation.id)
                })?;
            let box_state = client.sandbox(sid).await?;
            if box_state.state != SandboxState::Running {
                return Err(format!("project sandbox {sid} is not running").into());
            }
            json!(box_state)
        }
        "job_list" => json!(client.jobs(Some(sid()?), None).await?),
        "job_submit" => json!(
            client
                .submit_job(sid()?, &serde_json::from_value(spec())?, key()?)
                .await?
        ),
        "job_control" => {
            let change: JobControl = serde_json::from_value(spec())?;
            if change.action == JobAction::Approve {
                return Err("approval requires an operator in the console".into());
            }
            json!(
                client
                    .control_job(sid()?, id("job_id")?, &change, key()?)
                    .await?
            )
        }
        "preview_link" => json!(
            client
                .preview_link(sid()?, number("port")?.try_into()?, 600)
                .await?
        ),
        "preview_revoke" => {
            client.revoke_preview(sid()?, id("link_id")?).await?;
            json!({"revoked":true})
        }
        "environment_create" => {
            let made = client
                .create_environment(string("environment")?, key()?)
                .await?;
            let sandbox = made.sandbox.id;
            let op = made.operation.id;
            if let Err(err) = client.wait_operation(op, wait).await {
                return Err(format!("environment operation {op}, sandbox {sandbox}: {err}").into());
            }
            let b = client.sandbox(sandbox).await?;
            if b.state != SandboxState::Running
                || b.image != made.sandbox.image
                || b.profile != made.sandbox.profile
            {
                return Err("sandbox did not match environment receipt".into());
            }
            json!(b)
        }
        "file_download" | "file_upload" => {
            transfer(
                client,
                sid()?,
                string("path")?,
                string("local_path")?,
                if name == "file_upload" {
                    Some(id("upload_id")?)
                } else {
                    None
                },
            )
            .await?
        }
        "session_read" => read_events(client, id("session_id")?, number("after")?).await?,
        "session_write" | "session_close" => {
            let session = id("session_id")?;
            let sequence = number("sequence")?;
            let action = if name == "session_write" {
                SessionAction::Write {
                    data_base64: STANDARD.encode(string("text")?),
                }
            } else {
                SessionAction::CloseInput
            };
            client
                .session_control(session, &SessionControl { sequence, action })
                .await?;
            let receipt = client
                .wait_session_control(session, sequence, Duration::from_secs(15))
                .await?;
            if receipt.state != SessionControlState::Applied {
                return Err(
                    "terminal control not confirmed; inspect the sequence before retrying".into(),
                );
            }
            if name == "session_close" {
                json!(
                    client
                        .wait_execution(session, Duration::from_secs(20))
                        .await?
                )
            } else {
                json!(receipt)
            }
        }
        "environment_batch" => json!(
            client
                .environment_batch(
                    string("environment")?,
                    number("replicas")?.try_into()?,
                    key()?
                )
                .await?
        ),
        "environment_pool" => json!(
            client
                .environment_pool(
                    string("environment")?,
                    number("replicas")?.try_into()?,
                    key()?
                )
                .await?
        ),
        "pool_retire" => json!(client.retire_pool(id("pool_id")?, key()?).await?),
        "pool_claim" => {
            let pool = id("pool_id")?;
            if client.pool(pool).await?.spec.template.profile == "local-firecracker" {
                return Err("use desktop_claim for a desktop pool".into());
            }
            json!(client.claim_pool(pool, key()?).await?)
        }
        "sandbox_list" => json!(client.list(None, 50).await?),
        "sandbox_get" => json!(client.sandbox(sid()?).await?),
        "sandbox_diagnostics" => json!(client.diagnostics(sid()?).await?),
        "sandbox_pause" => json!(client.pause(sid()?, key()?).await?),
        "sandbox_resume" => json!(client.resume(sid()?, key()?).await?),
        "operation_get" => json!(client.operation(id("operation_id")?).await?),
        "execution_get" => json!(client.execution(id("execution_id")?).await?),
        "execution_cancel" => json!(client.cancel(id("execution_id")?).await?),
        "file_list" => json!(client.list_files(sid()?, string("path")?).await?),
        "session_open" => json!(
            client
                .create_session(sid()?, &SessionSpec::shell(), key()?)
                .await?
        ),
        "session_get" => json!(client.session(id("session_id")?).await?),
        "desktop_list" => json!(client.desktops(None).await?),
        "desktop_state" => json!(client.workspace_desktop_state(id("workspace_id")?).await?),
        "desktop_claim" => json!(
            client
                .claim_workspace_desktop(id("pool_id")?, key()?)
                .await?
        ),
        "pool_list" => json!(client.pools(None, 50).await?),
        "snapshot_list" => json!(client.list_snapshots(None, None, 50).await?),
        "snapshot_get" => json!(client.snapshot(id("snapshot_id")?).await?),
        "snapshot_create" => json!(
            client
                .create_snapshot(
                    sid()?,
                    &CreateSnapshot {
                        kind: SnapshotKind::Rootfs
                    },
                    key()?
                )
                .await?
        ),
        "snapshot_fork" => json!(
            client
                .fork(id("snapshot_id")?, serde_json::from_value(spec())?, key()?)
                .await?
        ),
        "template_list" => json!(client.list_templates(None, 50).await?),
        "template_allocate" => json!(
            client
                .allocate_template_version(
                    id("template_id")?,
                    &serde_json::from_value(spec())?,
                    key()?
                )
                .await?
        ),
        "template_publish" => json!(
            client
                .publish_template_version(
                    id("template_id")?,
                    &serde_json::from_value(spec())?,
                    key()?
                )
                .await?
        ),
        "batch_create" => json!(
            client
                .create_batch(&serde_json::from_value(spec())?, key()?)
                .await?
        ),
        "batch_get" => json!(client.batch(id("batch_id")?).await?),
        "batch_terminate" => json!(client.terminate_batch(id("batch_id")?, key()?).await?),
        "artifact_list" => json!(client.list_artifacts(Some(sid()?), None, 50).await?),
        "artifact_create" | "artifact_publish" => json!(
            client
                .create_artifact(sid()?, &serde_json::from_value(spec())?, key()?)
                .await?
        ),
        "volume_create" => json!(
            client
                .create_volume(&serde_json::from_value(spec())?, key()?)
                .await?
        ),
        "volume_list" => json!(client.volumes(None, 50).await?),
        "volume_get" => json!(client.volume(id("volume_id")?).await?),
        "context_create" => json!(
            client
                .create_code_context(sid()?, &serde_json::from_value(spec())?, key()?)
                .await?
        ),
        "context_run" => json!(
            client
                .start_code(id("context_id")?, &serde_json::from_value(spec())?, key()?)
                .await?
        ),
        "context_get" => json!(client.code_context(id("context_id")?).await?),
        "context_close" => json!(client.close_code_context(id("context_id")?, key()?).await?),
        "code_status" => json!(client.code_run(id("run_id")?).await?),
        "nodes" => json!(client.nodes().await?),
        "quota" => json!(client.quota_report().await?),
        _ => return Ok(None),
    };
    Ok(Some(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_names_are_unique_and_transfers_need_separate_client_consent() {
        let mut report = AgentCapabilities::new(Uuid::new_v4(), None, "test");
        report.add(&serde_json::from_value(json!({"id":"kubernetes-gvisor","placement":"kubernetes","isolation":"gvisor","availability":"available",
         "capabilities":["files","commands","warm_pool"],"max_resources":{"pids":256,"cpu_millis":1000,"memory_bytes":1073741824},"max_ttl_seconds":1200,"reason":null})).unwrap(),None,&["python".into()]);
        let report = report.finish(false);
        assert!(enabled("environment_create", &report, false));
        assert!(!enabled("desktop_create", &report, true));
        assert!(!enabled("file_upload", &report, false));
        assert!(enabled("file_upload", &report, true));
        let mut exhausted = report.clone();
        for action in &mut exhausted.actions {
            if matches!(
                action.id.as_str(),
                "batch" | "environment_create" | "sandbox_create"
            ) {
                action.ready = false;
                action.reason = Some("quota_full".into());
            }
        }
        assert!(!enabled("environment_create", &exhausted, false));
        assert!(!enabled("batch_create", &exhausted, false));
        assert!(enabled("batch_terminate", &exhausted, false));
        assert!(enabled("sandbox_destroy", &exhausted, false));
        let tools = tools();
        let mut names = std::collections::HashSet::new();
        for item in &tools {
            assert!(names.insert(item["name"].as_str().unwrap()));
            assert!(!item.to_string().contains("API_TOKEN"));
        }
        for path in [
            "",
            "../private",
            "/absolute",
            "C:/private",
            "a/../secret",
            "invalid:stream",
        ] {
            assert!(transfer_path(path).is_err());
        }
        assert!(transfer_path("reports/charts.xlsx").is_ok());
    }
}
