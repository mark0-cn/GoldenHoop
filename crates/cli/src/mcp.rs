//! A stdio MCP adapter. Only sandbox data crosses the tool boundary.
//! API credentials stay in the client and never enter tool schemas or results.
use super::*;
mod workflows;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
pub(super) use workflows::allowed;

const LIMIT: u64 = 1024 * 1024;
const VERSION: &str = "2025-11-25";

pub(super) fn tools() -> Vec<Value> {
    let specs = [
        (
            "project_spaces",
            "List permitted project spaces, current limits and links. Never select a different project without approval.",
            "",
        ),
        (
            "project_team",
            "Read this team's current role, policy and permitted version references. Never infer membership from a name.",
            "space_id",
        ),
        (
            "project_catalog",
            "List effective launch choices for this exact space. Use the same storage.space on launch.",
            "space_id",
        ),
        (
            "storage_list",
            "List files, build versions, reports, plans and runs in space_id. Set spec.after to the next UUID for pagination.",
            "space_id spec",
        ),
        (
            "storage_import",
            "Save a sandbox file into a project. spec: path, save_as, optional version and commit. Supply the same key on retry.",
            "space_id sandbox_id spec key",
        ),
        (
            "storage_distribute",
            "Send project files using spec.inputs and spec.targets. Each target is an owned sandbox or a permitted template. No local download.",
            "space_id spec key",
        ),
        (
            "build_publish",
            "Publish one project file as an immutable build. spec: file, path, version and optional commit.",
            "space_id spec key",
        ),
        (
            "test_plan_create",
            "Save a reviewed plan with name, targets, inputs, mode, argv, outputs and retention. Does not start work.",
            "space_id spec key",
        ),
        (
            "test_run",
            "Run one reviewed plan. spec.plan_id and optional replacement spec.inputs. Return the run id before polling.",
            "space_id spec key",
        ),
        (
            "test_submit",
            "After explicit approval, offer a reviewed manual or verification plan. spec.plan_id, spec.assignee and optional spec.inputs. The assignee must accept before launch.",
            "space_id spec key",
        ),
        (
            "test_retry_failed",
            "Retry only confirmed failed test targets. spec.run is the original run UUID.",
            "space_id spec key",
        ),
        (
            "test_results",
            "Read status, verified outputs and exit codes. spec.run and optional compare UUID. Check terminal before claiming success.",
            "space_id spec",
        ),
        (
            "test_decide",
            "After explicit user approval only: request cancellation, release, restore or record a human verdict. spec: run, step, decision, note.",
            "space_id spec key",
        ),
        ("profiles", "Inspect installed runtime profiles", ""),
        (
            "environment_list",
            "List approved environments. A QEMU version includes its exact name, OS, retention modes and agent support.",
            "",
        ),
        (
            "sandbox_allocate",
            "Allocate a catalog environment with spec.environment and explicit policies. QEMU console guests need desktop=true. Optional storage: space UUID, inputs, collect and snapshot. Reuse the key after interruption.",
            "spec key",
        ),
        (
            "sandbox_restart",
            "Request a soft reboot of this QEMU generation after the user confirms. Verify readiness again before sending work.",
            "logical_id sandbox_id generation",
        ),
        (
            "sandbox_release",
            "Release a file or retained-system sandbox while preserving data. Temporary environments require explicit removal in the console.",
            "logical_id sandbox_id generation",
        ),
        (
            "artifact_publish",
            "Keep an output in this sandbox's authenticated artifact store. No external publication.",
            "sandbox_id spec key",
        ),
        (
            "sandbox_catalog",
            "Discover approved sandbox environments and valid display, network and retention combinations.",
            "",
        ),
        (
            "sandbox_inventory",
            "List my saved projects, running and hibernated sandboxes, with their current run IDs and generations.",
            "",
        ),
        (
            "sandbox_launch",
            "Launch a reviewed environment such as Python or Rust. Pass spec.environment, optional desktop, persistence (files, temporary, memory, machine), network and non-secret variables. Reuse key on uncertain delivery.",
            "spec key",
        ),
        (
            "sandbox_binding",
            "Resolve a durable logical_id. Use the returned sandbox_id only for this generation.",
            "logical_id",
        ),
        (
            "sandbox_lifecycle",
            "Apply a reviewed transition: open, save, close, display, hibernate or resume. Pass the binding generation and sandbox_id in spec. Never assume completion until confirmed.",
            "logical_id spec",
        ),
        (
            "sandbox_variables",
            "Apply ordinary variables to future commands only. Pass generation, sandbox_id, expected_revision and variables in spec. Never provide tokens or service secrets.",
            "logical_id spec",
        ),
        (
            "sandbox_versions",
            "List file project revisions and checksums for one durable sandbox.",
            "logical_id",
        ),
        (
            "sandbox_clone",
            "Copy one reviewed file version with name, version and sha256. No network or credentials are inherited.",
            "logical_id spec key",
        ),
        (
            "sandbox_presets",
            "Inspect available personal and team presets before using a reviewed configuration.",
            "",
        ),
        (
            "capabilities",
            "Check the effective grant, available actions and registered environment names. No sandbox is created.",
            "",
        ),
        (
            "environment_create",
            "Create and wait for a named environment. Reuse the same key after uncertainty.",
            "environment key",
        ),
        (
            "dev_list",
            "List remote developer workspaces and active sessions.",
            "",
        ),
        (
            "dev_open",
            "Resume the saved workspace remotely. Return the active sandbox and current version.",
            "workspace_id",
        ),
        (
            "dev_run",
            "Run literal arguments in the remote project and checkpoint after collection. Reuse the key on uncertainty.",
            "workspace_id argv key",
        ),
        (
            "dev_read",
            "Read a UTF-8 file under the remote project directory.",
            "workspace_id path",
        ),
        (
            "dev_write",
            "Write and save one UTF-8 file under the remote project directory.",
            "workspace_id path text",
        ),
        (
            "dev_capacity",
            "Read actual and requested developer tmpfs capacity in MiB.",
            "workspace_id sandbox_id",
        ),
        (
            "dev_resize",
            "After explicit approval, increase the existing sandbox workspace in MiB and verify it without restart.",
            "workspace_id sandbox_id workspace_mib",
        ),
        (
            "dev_save",
            "Save the named workspace session, including dependency caches.",
            "workspace_id sandbox_id",
        ),
        (
            "dev_close",
            "Save and release this workspace session after operator approval.",
            "workspace_id sandbox_id",
        ),
        ("sandbox_list", "List recent authorized sandboxes.", ""),
        (
            "project_list",
            "Read saved volume-backed projects and their current sandbox IDs.",
            "",
        ),
        (
            "project_open",
            "Start a new lease for an existing project. Reuse the key after interrupted admission.",
            "volume_id key",
        ),
        (
            "job_list",
            "Inspect the latest task states and their execution IDs for one sandbox.",
            "sandbox_id",
        ),
        (
            "job_submit",
            "Schedule a literal command. Supply title, project, agent, command.argv, runs and optionally start_at and interval_seconds in spec.",
            "sandbox_id spec key",
        ),
        (
            "job_control",
            "Cancel or retry a job using action and expected_revision in spec. Approval stays with the human administrator.",
            "sandbox_id job_id spec key",
        ),
        (
            "preview_link",
            "Issue a read-only HTTP root page link. Share only with the intended recipient.",
            "sandbox_id port",
        ),
        (
            "preview_revoke",
            "Revoke one temporary document preview.",
            "sandbox_id link_id",
        ),
        (
            "sandbox_get",
            "Inspect this sandbox, expiration and cleanup.",
            "sandbox_id",
        ),
        (
            "sandbox_diagnostics",
            "Inspect runtime observations and failure reasons.",
            "sandbox_id",
        ),
        (
            "sandbox_pause",
            "Pause a running sandbox.",
            "sandbox_id key",
        ),
        (
            "sandbox_resume",
            "Resume a paused sandbox.",
            "sandbox_id key",
        ),
        (
            "operation_get",
            "Check a previously submitted operation.",
            "operation_id",
        ),
        (
            "execution_get",
            "Read the status, exit code and cleanup of a command.",
            "execution_id",
        ),
        (
            "execution_cancel",
            "Cancel this execution only.",
            "execution_id",
        ),
        (
            "file_list",
            "List files at a relative workspace path.",
            "sandbox_id path",
        ),
        (
            "file_upload",
            "Upload a binary file from the configured transfer directory, using a stable upload UUID.",
            "sandbox_id local_path path upload_id",
        ),
        (
            "file_download",
            "Verify a binary workspace file and save it under a new relative name in the configured transfer directory.",
            "sandbox_id path local_path",
        ),
        (
            "session_open",
            "Start a persistent shell in the sandbox. Reuse the key on retry.",
            "sandbox_id key",
        ),
        (
            "session_get",
            "Reconnect by session ID and inspect its current execution.",
            "session_id",
        ),
        (
            "session_write",
            "Send literal input including newline if desired. Use consecutive sequence numbers starting at one.",
            "session_id sequence text",
        ),
        (
            "session_read",
            "Read new events from a session. Use after=0 initially, then the returned cursor.",
            "session_id after",
        ),
        (
            "session_close",
            "Close shell input and observe the final execution.",
            "session_id sequence",
        ),
        (
            "desktop_list",
            "Find existing desktops and their stable workspace IDs.",
            "",
        ),
        (
            "desktop_state",
            "Check the current sandbox, generation and phase before controlling a desktop.",
            "workspace_id",
        ),
        (
            "desktop_launch",
            "Launch an approved application on a desktop.",
            "workspace_id app",
        ),
        (
            "desktop_scroll",
            "Scroll the focused window by signed steps.",
            "workspace_id steps",
        ),
        (
            "desktop_drag",
            "Drag between two pixels.",
            "workspace_id x y end_x end_y",
        ),
        (
            "desktop_double_click",
            "Double click a pixel.",
            "workspace_id x y",
        ),
        (
            "browser_text",
            "Read the text of a matching Chromium element.",
            "workspace_id selector",
        ),
        (
            "browser_screenshot",
            "Capture the active browser page.",
            "workspace_id",
        ),
        ("pool_list", "List prewarmed pools and availability.", ""),
        (
            "pool_claim",
            "Claim an available command sandbox. Returns the original receipt on replay.",
            "pool_id key",
        ),
        (
            "desktop_claim",
            "Claim and enroll a prewarmed desktop from a specified pool.",
            "pool_id key",
        ),
        (
            "snapshot_list",
            "Read saved snapshots. Use desktop_state to check whether a desktop can resume.",
            "",
        ),
        (
            "snapshot_create",
            "Capture a root filesystem snapshot of a specified sandbox.",
            "sandbox_id key",
        ),
        (
            "snapshot_get",
            "Inspect an existing snapshot.",
            "snapshot_id",
        ),
        (
            "snapshot_fork",
            "Clone a ready root filesystem into the supplied CreateSandbox target.",
            "snapshot_id spec key",
        ),
        ("template_list", "List authorized templates.", ""),
        (
            "template_allocate",
            "Allocate a published template version using AllocateTemplateVersion.",
            "template_id spec key",
        ),
        (
            "template_publish",
            "Publish an authorized template version using PublishTemplateVersion.",
            "template_id spec key",
        ),
        (
            "environment_batch",
            "Create 1 to 16 instances from a registered environment; inspect each member.",
            "environment replicas key",
        ),
        (
            "environment_pool",
            "Reserve 1 to 8 idle instances for a named environment when requested.",
            "environment replicas key",
        ),
        (
            "pool_retire",
            "Stop refilling this pool and collect unclaimed instances after explicit confirmation.",
            "pool_id key",
        ),
        (
            "batch_create",
            "Provision a CreateSandboxBatch with template and replicas. Verify each member.",
            "spec key",
        ),
        (
            "batch_get",
            "Read individual batch members and their outcomes.",
            "batch_id",
        ),
        (
            "batch_terminate",
            "Request cleanup for the specified batch.",
            "batch_id key",
        ),
        (
            "artifact_list",
            "List retained outputs of this sandbox.",
            "sandbox_id",
        ),
        (
            "artifact_create",
            "Retain a file with a CreateArtifact request.",
            "sandbox_id spec key",
        ),
        ("volume_list", "List managed persistent volumes.", ""),
        (
            "volume_create",
            "Provision persistent storage with CreateVolume.",
            "spec key",
        ),
        (
            "volume_get",
            "Check a volume before mounting it.",
            "volume_id",
        ),
        (
            "context_create",
            "Create a reusable language kernel with CodeContextSpec.",
            "sandbox_id spec key",
        ),
        (
            "context_run",
            "Submit CodeRunSpec to a kernel. Check the returned run ID.",
            "context_id spec key",
        ),
        ("context_get", "Inspect the language kernel.", "context_id"),
        ("code_status", "Observe one kernel run.", "run_id"),
        (
            "context_close",
            "Request closure of a language kernel.",
            "context_id key",
        ),
        (
            "quota",
            "Read this service's quota and current reservations.",
            "",
        ),
        (
            "nodes",
            "Inspect observed Kubernetes nodes, health and allocatable resources.",
            "",
        ),
        (
            "sandbox_create",
            "Create a sandbox. Use a unique key and keep it for retries.",
            "profile image key",
        ),
        (
            "sandbox_exec",
            "Run a literal argv array and wait for completion",
            "sandbox_id argv key",
        ),
        (
            "sandbox_destroy",
            "Terminate this sandbox and confirm collection",
            "sandbox_id key",
        ),
        (
            "file_read",
            "Read up to 512 KiB of UTF-8 workspace text",
            "sandbox_id path",
        ),
        (
            "file_write",
            "Write UTF-8 workspace text",
            "sandbox_id path text",
        ),
        (
            "desktop_create",
            "Create a hibernatable desktop and return its workspace ID",
            "key",
        ),
        (
            "desktop_screenshot",
            "Capture the current desktop as PNG",
            "workspace_id",
        ),
        (
            "desktop_click",
            "Click a pixel on the desktop",
            "workspace_id x y",
        ),
        (
            "desktop_type",
            "Type literal text on the desktop",
            "workspace_id text",
        ),
        (
            "desktop_press",
            "Send a key combination",
            "workspace_id chord",
        ),
        (
            "desktop_hibernate",
            "Wait until this workspace is hibernated",
            "workspace_id",
        ),
        (
            "desktop_resume",
            "Wake this workspace and return its new generation",
            "workspace_id",
        ),
        (
            "browser_goto",
            "Open a URL using Chromium in the desktop",
            "workspace_id url",
        ),
        (
            "browser_snapshot",
            "Read Chromium page text and controls",
            "workspace_id",
        ),
        (
            "browser_click",
            "Click one matching CSS selector",
            "workspace_id selector",
        ),
        (
            "browser_fill",
            "Fill a Chromium input using a CSS selector",
            "workspace_id selector value",
        ),
    ];
    specs
        .into_iter()
        .map(|(name, description, args)| {
            let required: Vec<_> = args.split_whitespace().collect();
            let mut properties = json!({});
            for &arg in &required {
                properties[arg] = match arg {
                    "workspace_mib"=>json!({"type":"integer","minimum":1,"maximum":goldenhoop_client::capacity::MAX_MEMORY_MIB}),
                    "replicas"=>json!({"type":"integer","minimum":1,"maximum":if name=="environment_pool"{goldenhoop_client::MAX_WORKBENCH_IDLE}else{goldenhoop_client::MAX_WORKBENCH_BATCH}}),
                    "port"=>json!({"type":"integer","minimum":1024,"maximum":65535}),
                    "sequence" | "generation" => json!({"type":"integer","minimum":1}),
                    "after" => json!({"type":"integer","minimum":0}),
                    "steps" => json!({"type":"integer","minimum":-100,"maximum":100}),
                    "app" => {
                        json!({"type":"string","enum":["xterm","mousepad","firefox","chromium"]})
                    }
                    "spec" => json!({"type":"object"}),
                    "x" | "y" | "end_x" | "end_y" => {
                        json!({"type":"integer","minimum":0,"maximum":1599})
                    }
                    "argv" => json!({"type":"array","minItems":1,"items":{"type":"string"}}),
                    field if field.ends_with("_id") => json!({"type":"string","format":"uuid"}),
                    _ => json!({"type":"string"}),
                };
            }
            json!({"name":name,"description":description,"inputSchema":{"type":"object",
            "properties":properties,"required":required,"additionalProperties":false}})
        })
        .collect()
}

fn content(data: Value) -> Value {
    json!({"content":[{"type":"text","text":data.to_string()}]})
}

pub(super) async fn call(client: &Client, name: &str, args: &Value) -> CliResult<Value> {
    let string = |k: &str| args[k].as_str().ok_or("missing string argument");
    let id = |k: &str| -> CliResult<Uuid> { Ok(string(k)?.parse()?) };
    let coordinate = |k: &str| -> CliResult<u16> {
        Ok(args[k].as_u64().ok_or("missing coordinate")?.try_into()?)
    };
    let wait = Duration::from_secs(if matches!(name, "desktop_hibernate" | "desktop_resume") {
        420
    } else {
        180
    });
    if let Some(value) = Box::pin(workflows::call(client, name, args, wait)).await? {
        return Ok(content(value));
    }
    let result = match name {
        "profiles" => json!(client.profiles().await?),
        "dev_run" => {
            let data = dev::execute(
                client,
                id("workspace_id")?,
                serde_json::from_value(args["argv"].clone())?,
                string("key")?,
            )
            .await?;
            let failed = data["execution"]["state"] != "succeeded";
            let mut reply = content(data);
            reply["isError"] = json!(failed);
            return Ok(reply);
        }
        "sandbox_create" => {
            let spec = CreateSandbox::new(string("profile")?, string("image")?);
            let created = client.create(&spec, string("key")?).await?;
            client.wait_operation(created.operation.id, wait).await?;
            let sandbox = client.sandbox(created.sandbox.id).await?;
            if sandbox.state != SandboxState::Running {
                return Err("sandbox failed to start".into());
            }
            json!(sandbox)
        }
        "sandbox_exec" => {
            let argv: Vec<String> = serde_json::from_value(args["argv"].clone())?;
            let mut spec = CommandSpec::new(argv);
            spec.max_output_bytes = 512 * 1024;
            let run = client
                .run_with_key(id("sandbox_id")?, &spec, string("key")?)
                .await?;
            let mut response = content(json!({"execution":run.execution,
                "stdout":String::from_utf8_lossy(&run.stdout),"stderr":String::from_utf8_lossy(&run.stderr)}));
            response["isError"] = json!(run.execution.state != ExecutionState::Succeeded);
            return Ok(response);
        }
        "sandbox_destroy" => {
            let sandbox = id("sandbox_id")?;
            let op = client.terminate(sandbox, string("key")?).await?;
            client.wait_operation(op.id, wait).await?;
            let state = client.sandbox(sandbox).await?;
            if state.cleanup != CleanupState::Complete
                || !matches!(state.state, SandboxState::Terminated | SandboxState::Failed)
            {
                return Err("cleanup unconfirmed".into());
            }
            json!(state)
        }
        "file_read" => {
            let bytes = client
                .read_file(id("sandbox_id")?, string("path")?, 512 * 1024)
                .await?;
            json!({"text":String::from_utf8(bytes)?})
        }
        "file_write" => {
            client
                .write_file(
                    id("sandbox_id")?,
                    string("path")?,
                    string("text")?.as_bytes(),
                )
                .await?;
            json!({"written":true})
        }
        "desktop_create" => json!(client.create_workspace_desktop(string("key")?).await?),
        _ => {
            let wid = id("workspace_id")?;
            let mut desktop = Desktop::connect(client, wid).await?;
            match name {
                "desktop_screenshot" => {
                    let data = STANDARD.encode(desktop.screenshot().await?);
                    return Ok(
                        json!({"content":[{"type":"image","mimeType":"image/png","data":data}]}),
                    );
                }
                "desktop_launch" => desktop.launch(string("app")?).await?,
                "desktop_scroll" => {
                    desktop
                        .scroll(
                            args["steps"]
                                .as_i64()
                                .ok_or("invalid scroll amount")?
                                .try_into()?,
                        )
                        .await?
                }
                "desktop_drag" => {
                    desktop
                        .drag(
                            (coordinate("x")?, coordinate("y")?),
                            (coordinate("end_x")?, coordinate("end_y")?),
                        )
                        .await?
                }
                "desktop_double_click" => {
                    desktop
                        .double_click(coordinate("x")?, coordinate("y")?)
                        .await?
                }
                "browser_text" => {
                    return Ok(content(json!(
                        desktop.browser().text(string("selector")?).await?
                    )));
                }
                "browser_screenshot" => {
                    return Ok(
                        json!({"content":[{"type":"image","mimeType":"image/png","data":STANDARD.encode(desktop.browser().screenshot().await?)}]}),
                    );
                }
                "desktop_click" => desktop.click(coordinate("x")?, coordinate("y")?).await?,
                "desktop_type" => desktop.type_text(string("text")?).await?,
                "desktop_press" => desktop.press(string("chord")?).await?,
                "desktop_hibernate" => desktop.hibernate(wait).await?,
                "desktop_resume" => desktop.resume(wait).await?,
                "browser_goto" => {
                    return Ok(content(json!(
                        desktop.browser().goto(string("url")?).await?
                    )));
                }
                "browser_snapshot" => return Ok(content(desktop.browser().snapshot().await?)),
                "browser_click" => desktop.browser().click(string("selector")?).await?,
                "browser_fill" => {
                    desktop
                        .browser()
                        .fill(string("selector")?, string("value")?)
                        .await?
                }
                _ => return Err("unknown tool".into()),
            }
            json!(client.workspace_desktop_state(wid).await?)
        }
    };
    Ok(content(result))
}

fn registry() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("HOME"))
        .map(|dir| PathBuf::from(dir).join(".goldenhoop").join("mcp"))
}

fn register(info: &Value) -> CliResult<tempfile::NamedTempFile> {
    let dir = registry().ok_or("client registry unavailable")?;
    std::fs::create_dir_all(&dir)?;
    let mut file = tempfile::Builder::new()
        .prefix("client-")
        .tempfile_in(dir)?;
    let name = info["name"]
        .as_str()
        .unwrap_or("unknown")
        .chars()
        .take(80)
        .collect::<String>();
    serde_json::to_writer(
        &mut file,
        &json!({"pid":std::process::id(),"name":name,"started":chrono::Utc::now()}),
    )?;
    file.flush()?;
    file.as_file().lock_shared()?;
    Ok(file)
}

pub(super) fn clients() -> CliResult<Vec<Value>> {
    let mut clients = Vec::new();
    let Some(dir) = registry().filter(|d| d.is_dir()) else {
        return Ok(clients);
    };
    for entry in std::fs::read_dir(dir)?.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("client-")
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        if let Ok(file) = std::fs::File::options()
            .read(true)
            .write(true)
            .open(entry.path())
            && matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
            && let Ok(data) = serde_json::from_reader(file.take(2048))
        {
            clients.push(data);
        }
    }
    Ok(clients)
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

/// Bound MCP clients expose no local transfers, general execution or other project operations.
pub(super) fn bound_tools(
    mut tools: Vec<Value>,
    workspace: Option<Uuid>,
    sandbox: Option<Uuid>,
) -> Vec<Value> {
    if let Some(id) = sandbox {
        tools.retain(|t| {
            matches!(
                t["name"].as_str(),
                Some(
                    "sandbox_get"
                        | "sandbox_binding"
                        | "sandbox_exec"
                        | "sandbox_diagnostics"
                        | "file_read"
                        | "file_write"
                        | "file_list"
                        | "job_list"
                        | "job_submit"
                        | "job_control"
                        | "session_open"
                        | "session_get"
                        | "session_write"
                        | "session_read"
                        | "session_close"
                        | "preview_link"
                        | "preview_revoke"
                        | "artifact_list"
                        | "artifact_create"
                        | "artifact_publish"
                )
            )
        });
        for t in &mut tools {
            if t["name"] == "sandbox_binding" {
                t["inputSchema"]["required"] = json!(["logical_id", "sandbox_id"]);
                t["inputSchema"]["properties"]["sandbox_id"] = json!({"type":"string"});
            }
            let props = &mut t["inputSchema"]["properties"];
            if props.get("sandbox_id").is_some() {
                props["sandbox_id"] = json!({"type":"string","const":id.to_string()});
            }
        }
    }
    if let Some(id) = workspace {
        tools.retain(|t| {
            matches!(
                t["name"].as_str(),
                Some(
                    "dev_open"
                        | "dev_run"
                        | "dev_read"
                        | "dev_write"
                        | "dev_save"
                        | "dev_close"
                        | "dev_capacity"
                        | "dev_resize"
                )
            )
        });
        for tool in &mut tools {
            tool["inputSchema"]["properties"]["workspace_id"] =
                json!({"type":"string","const":id.to_string()});
        }
    }
    tools
}
// Enforce the target here as well as in the advertised schema. Session tools
// carry only a session ID, so check the server's immutable owner first.
pub(super) async fn in_sandbox(client: &Client, target: Uuid, args: &Value) -> bool {
    if let Some(raw) = args.get("sandbox_id") {
        return *raw == target.to_string();
    }
    let Some(session) = args["session_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
    else {
        return false;
    };
    client
        .session(session)
        .await
        .is_ok_and(|s| s.execution.id == session && s.execution.sandbox_id == target)
}
pub(super) async fn events(client: &Client, id: Uuid, after: u64) -> CliResult<Value> {
    workflows::read_events(client, id, after).await
}
pub(super) fn matches_tool(list: &[Value], name: &str, args: &Value) -> bool {
    list.iter().any(|t| {
        t["name"] == name
            && args.as_object().is_some_and(|values| {
                let schema = &t["inputSchema"]["properties"];
                values.len() == schema.as_object().map_or(0, |s| s.len())
                    && values.keys().all(|k| schema.get(k).is_some())
            })
    })
}
pub(super) async fn serve(
    client: &Client,
    workspace: Option<Uuid>,
    sandbox: Option<Uuid>,
) -> CliResult<()> {
    serve_inner(Some(client), workspace, sandbox, None).await
}
pub(super) async fn serve_paired(agent: agent::AgentServer) -> CliResult<()> {
    serve_inner(None, None, None, Some(agent)).await
}

async fn discover_tools(
    client: Option<&Client>,
    workspace: Option<Uuid>,
    sandbox: Option<Uuid>,
    agent: &mut Option<agent::AgentServer>,
) -> Vec<Value> {
    if let Some(agent) = agent {
        return agent.catalog().await;
    }
    match client {
        Some(client) => bound_tools(workflows::discover(client).await, workspace, sandbox),
        None => vec![],
    }
}

async fn serve_inner(
    client: Option<&Client>,
    workspace: Option<Uuid>,
    sandbox: Option<Uuid>,
    mut paired: Option<agent::AgentServer>,
) -> CliResult<()> {
    let mut reader = BufReader::new(tokio::io::stdin());
    let mut _registration = None;
    let mut initialized = false;
    let mut listed: Option<Vec<Value>> = None;
    // One connection owns exactly one client and grant. Reuse discovery only for an
    // immediate burst of calls. All operations are still authorized by the server.
    let mut observed = None::<tokio::time::Instant>;
    let mut interval = tokio::time::interval(Duration::from_secs(30));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval.tick().await;
    let mut line = Vec::new();
    loop {
        let mut bounded = (&mut reader).take(LIMIT + 1 - line.len() as u64);
        let n = tokio::select! {
            result=bounded.read_until(b'\n',&mut line)=>result?,
            _=interval.tick(),if listed.is_some()=>{
                let next=discover_tools(client,workspace,sandbox,&mut paired).await;
                observed=Some(tokio::time::Instant::now());
                if listed.as_ref()!=Some(&next) {
                    listed=Some(next);
                    println!("{}",json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}));
                    std::io::stdout().flush()?;
                }
                continue;
            }
        };
        if n == 0 {
            return Ok(());
        }
        if line.len() as u64 > LIMIT {
            return Err("MCP input exceeds 1 MiB".into());
        }
        let Ok(msg) = serde_json::from_slice::<Value>(&std::mem::take(&mut line)) else {
            println!("{}", error(Value::Null, -32700, "Parse error"));
            continue;
        };
        let id = msg["id"].clone();
        let params = &msg["params"];
        if msg["jsonrpc"] != "2.0" || !msg["method"].is_string() {
            println!("{}", error(id, -32600, "Invalid request"));
            continue;
        }
        if msg.get("id").is_none() {
            continue;
        }
        let result = match msg["method"].as_str().unwrap_or_default() {
            "initialize" => {
                initialized = true;
                _registration = register(&params["clientInfo"]).ok();
                let version = match params["protocolVersion"].as_str() {
                    Some(v @ ("2025-06-18" | "2025-03-26" | "2024-11-05")) => v,
                    _ => VERSION,
                };
                json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":true}},
                    "serverInfo":{"name":"goldenhoop","version":env!("CARGO_PKG_VERSION")}})
            }
            "ping" => json!({}),
            _ if !initialized => {
                println!("{}", error(id, -32600, "Initialize first"));
                continue;
            }
            "tools/list" => {
                listed = Some(discover_tools(client, workspace, sandbox, &mut paired).await);
                observed = Some(tokio::time::Instant::now());
                json!({"tools":listed})
            }
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or_default();
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if observed.is_none_or(|at| at.elapsed() >= Duration::from_secs(2))
                    || !listed
                        .as_ref()
                        .is_some_and(|list| list.iter().any(|t| t["name"] == name))
                {
                    let current = discover_tools(client, workspace, sandbox, &mut paired).await;
                    if listed.as_ref().is_some_and(|previous| previous != &current) {
                        println!(
                            "{}",
                            json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"})
                        );
                    }
                    listed = Some(current);
                    observed = Some(tokio::time::Instant::now());
                }
                if let Some(bound) = workspace
                    && args["workspace_id"] != bound.to_string()
                {
                    println!(
                        "{}",
                        error(
                            id,
                            -32602,
                            "This client is bound to another development workspace"
                        )
                    );
                    continue;
                }
                let list = listed.as_deref().unwrap_or_default();
                if !matches_tool(list, name, &args) {
                    println!(
                        "{}",
                        error(id, -32602, "Unknown tool or unexpected arguments")
                    );
                    continue;
                }
                if let (Some(target), Some(client)) = (sandbox, client)
                    && !in_sandbox(client, target, &args).await
                {
                    println!(
                        "{}",
                        error(id, -32602, "This client is bound to a different sandbox")
                    );
                    continue;
                }
                if !matches!(
                    name,
                    "profiles"
                        | "capabilities"
                        | "sandbox_list"
                        | "sandbox_get"
                        | "operation_get"
                        | "execution_get"
                        | "desktop_state"
                        | "quota"
                        | "nodes"
                        | "file_list"
                ) {
                    observed = None;
                }
                let called = if let Some(agent) = &mut paired {
                    Box::pin(agent.invoke(name, &args)).await
                } else {
                    call(client.ok_or("MCP client missing")?, name, &args).await
                };
                match called {
                    Ok(data) => data,
                    Err(e) => {
                        json!({"isError":true,"content":[{"type":"text","text":e.to_string()}]})
                    }
                }
            }
            _ => {
                println!("{}", error(id, -32601, "Method not found"));
                continue;
            }
        };
        println!("{}", json!({"jsonrpc":"2.0","id":id,"result":result}));
        std::io::stdout().flush()?;
    }
}

#[cfg(test)]
mod binding_tests {
    use super::*;
    #[test]
    fn bounded_sessions_have_no_general_or_transfer_tools() {
        let id = Uuid::new_v4();
        let scoped = bound_tools(tools(), None, Some(id));
        assert!(scoped.iter().any(|v| v["name"] == "sandbox_exec"));
        let logical = Uuid::new_v4();
        assert!(matches_tool(
            &scoped,
            "sandbox_binding",
            &json!({"logical_id":logical,"sandbox_id":id})
        ));
        assert!(!matches_tool(
            &scoped,
            "sandbox_binding",
            &json!({"logical_id":logical})
        ));
        assert!(scoped.iter().any(|v| v["name"] == "session_read"));
        for v in scoped {
            let props = &v["inputSchema"]["properties"];
            assert!(
                props["sandbox_id"]["const"] == id.to_string() || props.get("session_id").is_some()
            );
            assert!(props.get("local_path").is_none());
            assert!(props.get("workspace_id").is_none());
        }
    }
}
