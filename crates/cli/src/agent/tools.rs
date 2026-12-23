//! Target-bound tools never accept an alternate service, local command, or
//! sandbox. Only sandbox_connect can follow an approved project across runs.
use super::*;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

fn tool(name: &str, description: &str, spec: Value) -> Value {
    let required: Vec<_> = spec
        .as_object()
        .into_iter()
        .flat_map(|s| s.keys())
        .collect();
    json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":spec,"required":required,"additionalProperties":false}})
}
fn response(value: Value) -> Value {
    json!({"content":[{"type":"text","text":value.to_string()}],"isError":value["success"]==false})
}
pub(super) async fn execute(
    client: &Client,
    info: &AgentConnection,
    argv: Vec<String>,
    key: &str,
    seconds: u64,
) -> CliResult<Value> {
    let sid = info.run_id()?;
    if argv.is_empty() || !(1..=1800).contains(&seconds) {
        return Err("Use a non-empty argv and a timeout of 1 to 1800 seconds".into());
    }
    let mut spec = CommandSpec::new(argv);
    spec.max_output_bytes = 384 * 1024;
    spec.timeout_seconds = seconds;
    let out = client.run_with_key(sid, &spec, key).await?;
    let success = out.execution.sandbox_id == sid
        && out.execution.state == ExecutionState::Succeeded
        && out.execution.exit_code == Some(0)
        && out.execution.cleanup == CleanupState::Complete;
    let mut value = json!({"success":success,"execution_id":out.execution.id,"sandbox_id":sid,"exit_code":out.execution.exit_code,
        "state":out.execution.state,"cleanup":out.execution.cleanup,"stdout":String::from_utf8_lossy(&out.stdout),
        "stderr":String::from_utf8_lossy(&out.stderr),"truncated":out.execution.output_truncated});
    if success && info.policy.auto_save {
        let checkpoint = hash(format!("run/{}", out.execution.id));
        // The execution key may be replayed after reconnecting. Confirm the
        // original save with its original precondition, never create a second
        // version just because the reply was lost.
        let mut expected = info.clone();
        if info.last_save_key_sha256.as_deref() == Some(hash(&checkpoint).as_str())
            && info.version > 0
        {
            expected.version -= 1;
        }
        match client.agent_save(&expected, &checkpoint).await {
            Ok(v) => value["saved_version"] = json!(v.version),
            Err(e) => {
                value["success"] = json!(false);
                value["save_error"] = json!(format!(
                    "Command completed. Do not repeat it. Reconcile save with expected version {} and key {checkpoint}: {e}",
                    expected.version
                ));
            }
        }
    }
    Ok(value)
}

pub(crate) struct AgentServer {
    profile: Option<String>,
    session: Option<(Profile, Client, AgentConnection)>,
    update: Option<Value>,
    checked: Option<std::time::Instant>,
    role: String,
}
impl AgentServer {
    pub(crate) fn new(profile: Option<String>) -> Self {
        Self {
            profile,
            session: None,
            update: None,
            checked: None,
            role: "mcp".into(),
        }
    }

    async fn resolve(&mut self, wake: bool) -> CliResult<()> {
        let name = selected(self.profile.as_deref())?;
        let profile = Profile::read(&name, false)?;
        if let Some((old, client, pin)) = &mut self.session {
            if profile.project != old.project
                || profile.installation != old.installation
                || profile.endpoint != old.endpoint
                || profile.agent != old.agent
            {
                return Err("Profile target changed. Start a fresh MCP connection.".into());
            }
            if old.key_id == profile.key_id && !wake {
                let sid = pin.run_id()?;
                let current = client
                    .agent_connect(
                        profile.project,
                        Some((sid, pin.binding.generation)),
                        false,
                        &self.role,
                    )
                    .await?;
                if current.agent_id != pin.agent_id
                    || current.key_id != pin.key_id
                    || current.run_id()? != sid
                {
                    return Err("Stale run binding".into());
                }
                // Keep write preconditions pinned. A different revision may
                // have been committed by another editor since sandbox_connect.
                pin.runs = current.runs;
                pin.remaining_runs = current.remaining_runs;
                if pin.version == current.version {
                    pin.last_save_key_sha256 = current.last_save_key_sha256;
                }
                return Ok(());
            }
            if old.key_id != profile.key_id && !wake {
                return Err("Credential rotated. Run sandbox_connect to verify it.".into());
            }
        }
        let client = profile.client()?;
        let state = profile.connect(&client, wake, &self.role).await?;
        if state.binding.state == "running" {
            self.session = Some((profile, client, state));
        } else {
            return Err("No active run. Use sandbox_connect with an approved wake grant.".into());
        }
        Ok(())
    }

    pub(crate) async fn catalog(&mut self) -> Vec<Value> {
        let mut tools = vec![tool(
            "sandbox_connect",
            "Verify the saved target. Wake it only if the owner granted permission. Returns identity, revision, expiry and tool policy.",
            json!({}),
        )];
        if self.resolve(false).await.is_err() {
            return tools;
        }
        let Some((_, client, info)) = &self.session else {
            return tools;
        };
        let Ok(report) = client.capabilities().await else {
            return tools;
        };
        if !report.permissions.contains(&KeyPermission::Read) {
            return tools;
        }
        let path = json!({"type":"string","maxLength":512});
        let key = json!({"type":"string","minLength":1,"maxLength":128});
        let id = json!({"type":"string","format":"uuid"});
        let seq = json!({"type":"integer","minimum":0});
        tools.extend([
            tool(
                "files_list",
                "List the current remote project. Use . at the root.",
                json!({"path":path}),
            ),
            tool(
                "files_read_batch",
                "Read up to 64 remote text files, relative to the project root.",
                json!({"paths":{"type":"array","items":path,"maxItems":64}}),
            ),
            tool(
                "execution_events",
                "Continue a verified command event stream after the given sequence. Start at zero.",
                json!({"execution_id":id,"after":seq}),
            ),
        ]);
        if qemu::version(&info.binding.environment).is_some() {
            tools.push(tool(
                "environment_list",
                "Return the one project and version authorized by this grant.",
                json!({}),
            ));
            if info.policy.power {
                tools.push(tool("sandbox_release","Stop this project after preserving files or the system disk. Requires the observed generation.",json!({"generation":seq})));
                tools.push(tool("sandbox_restart","Request reboot of this exact VM after user confirmation. Verify readiness before more work.",json!({"generation":seq})));
            }
        }
        if info.policy.role == AgentRole::Viewer {
            return tools;
        }
        if info.policy.save {
            tools.push(tool("workspace_save","Save the verified current project once. Reuse the key and expected revision after an uncertain result.",json!({"key":key,"expected_version":seq})))
        }
        tools.push(tool("files_write_batch","Write project-relative UTF-8 files. Supply base_sha256 to detect conflicts. Read-back verified per file.",json!({"files":{"type":"array","minItems":1,"maxItems":64,"items":{"type":"object","properties":{"path":path,"text":{"type":"string"},"base_sha256":{"type":"string"}},"required":["path","text"],"additionalProperties":false}}})));
        if info.remaining_runs != Some(0) {
            tools.push(tool("sandbox_exec","Run argv remotely and return output, exit, cleanup, and any automatic save receipt. Use a unique request key.",json!({"argv":{"type":"array","items":{"type":"string"},"minItems":1},"key":key})));
            tools.push(tool("execution_start","Start one recoverable command. Resume with execution_events using the returned ID.",json!({"argv":{"type":"array","items":{"type":"string"},"minItems":1},"key":key})));
        }
        if info.policy.network {
            tools.push(tool(
                "workspace_allowlist",
                "Edit only the current project's allowed domains after owner approval.",
                json!({"add":{"type":"array","items":path},"remove":{"type":"array","items":path}}),
            ))
        }
        if info.binding.desktop {
            tools.push(tool(
                "desktop_open",
                "Return the private console entry for this verified desktop.",
                json!({}),
            ))
        }
        if report
            .action("interactive_preview")
            .is_some_and(|a| a.ready)
        {
            tools.push(tool(
                "preview_open",
                "Open an authorized short-lived interactive preview. Keep its one-use URL private.",
                json!({"port":{"type":"integer","minimum":1024,"maximum":65535}}),
            ));
            tools.push(tool(
                "preview_close",
                "Revoke this run's interactive preview.",
                json!({"preview_id":id}),
            ));
        }
        for mut t in mcp::allowed(&report) {
            let Some(name) = t["name"].as_str() else {
                continue;
            };
            if matches!(
                name,
                "project_spaces"
                    | "storage_list"
                    | "storage_import"
                    | "build_publish"
                    | "storage_distribute"
                    | "test_results"
                    | "session_open"
                    | "session_read"
                    | "session_write"
                    | "session_get"
                    | "session_close"
                    | "sandbox_diagnostics"
                    | "artifact_list"
                    | "artifact_create"
                    | "artifact_publish"
                    | "execution_get"
                    | "execution_cancel"
            ) {
                if name == "session_open" && info.remaining_runs == Some(0) {
                    continue;
                }
                if let Some(props) = t["inputSchema"]["properties"].as_object_mut() {
                    props.remove("sandbox_id");
                }
                if let Some(items) = t["inputSchema"]["required"].as_array_mut() {
                    items.retain(|v| v != "sandbox_id");
                }
                tools.push(t);
            }
        }
        tools
    }

    pub(crate) async fn invoke(&mut self, name: &str, args: &Value) -> CliResult<Value> {
        if name == "sandbox_connect" {
            self.resolve(true).await?;
            let (_, _, info) = self.session.as_ref().ok_or("No agent session")?;
            let mut state = summary(info);
            if self
                .checked
                .is_none_or(|i| i.elapsed() > Duration::from_secs(60))
            {
                self.update = install::background_check().await;
                self.checked = Some(std::time::Instant::now());
            }
            state["updates"] = json!(self.update);
            return Ok(response(state));
        }
        let (profile, c, info) = self.session.as_mut().ok_or("Run sandbox_connect first")?;
        let sid = info.run_id()?;
        let string = |k: &str| args[k].as_str().ok_or("Missing argument");
        let id = |k: &str| -> CliResult<Uuid> { Ok(string(k)?.parse()?) };
        let result = match name {
            "project_spaces" | "storage_list" | "test_results" | "build_publish" => {
                return Box::pin(mcp::call(c, name, args)).await;
            }
            "storage_import" => {
                let mut data = args.clone();
                let path = args["spec"]["path"]
                    .as_str()
                    .ok_or("Select a project file")?;
                data["spec"]["path"] = json!(sync::remote(info, path, false)?);
                data["sandbox_id"] = json!(sid);
                return Box::pin(mcp::call(c, name, &data)).await;
            }
            "storage_distribute" => {
                let mut data = args.clone();
                if !data["spec"].is_object() {
                    return Err("Expected a delivery plan".into());
                }
                data["spec"]["targets"] = json!([{"kind":"sandbox","sandbox_id":sid}]);
                data["spec"]["destination"] = json!(if info.project_root == "/workspace/project" {
                    "project"
                } else {
                    ""
                });
                return Box::pin(mcp::call(c, name, &data)).await;
            }
            "environment_list" => {
                json!({"environments":[{"name":info.binding.environment,"os":info.os,"desktop":info.binding.desktop,"persistence":info.binding.persistence}]})
            }
            "sandbox_release" | "sandbox_restart" => {
                if args["generation"].as_u64() != Some(info.binding.generation) {
                    return Err("The observed VM generation no longer matches".into());
                }
                let result = c.agent_power(info, name == "sandbox_restart").await?;
                self.session = None;
                return Ok(response(json!(result)));
            }
            "files_list" => json!(
                c.list_files(sid, &sync::remote(info, string("path")?, true)?)
                    .await?
            ),
            "files_read_batch" => {
                sync::read_batch(c, info, serde_json::from_value(args["paths"].clone())?).await?
            }
            "files_write_batch" => {
                sync::write_batch(c, info, serde_json::from_value(args["files"].clone())?).await?
            }
            "workspace_save" => {
                let mut expected = info.clone();
                expected.version = args["expected_version"]
                    .as_i64()
                    .ok_or("Missing project version")?;
                *info = c.agent_save(&expected, string("key")?).await?;
                summary(info)
            }
            "workspace_allowlist" => {
                c.agent_allowlist(
                    info,
                    &serde_json::from_value::<Vec<String>>(args["add"].clone())?,
                    &serde_json::from_value::<Vec<String>>(args["remove"].clone())?,
                )
                .await?
            }
            "sandbox_exec" => {
                let out = execute(
                    c,
                    info,
                    serde_json::from_value(args["argv"].clone())?,
                    string("key")?,
                    180,
                )
                .await?;
                if let Some(version) = out["saved_version"].as_i64() {
                    info.version = version;
                    info.last_save_key_sha256 = out["execution_id"]
                        .as_str()
                        .map(|id| hash(hash(format!("run/{id}"))));
                }
                out
            }
            "execution_start" => {
                let cmd =
                    CommandSpec::new(serde_json::from_value::<Vec<String>>(args["argv"].clone())?);
                json!(c.start(sid, &cmd, string("key")?).await?)
            }
            "execution_events" => {
                let execution = id("execution_id")?;
                if c.execution(execution).await?.sandbox_id != sid {
                    return Err("Execution is outside this project".into());
                }
                mcp::events(
                    c,
                    execution,
                    args["after"].as_u64().ok_or("Missing cursor")?,
                )
                .await?
            }
            "desktop_open" => {
                json!({"url":format!("{}/console/#sandbox/{}/desktop",profile.endpoint,info.binding.id)})
            }
            "preview_open" => json!(
                c.open_interactive_preview(sid, serde_json::from_value(args["port"].clone())?, 600)
                    .await?
            ),
            "preview_close" => {
                c.close_interactive_preview(sid, id("preview_id")?).await?;
                json!({"revoked":true})
            }
            _ => {
                let mut data = args.clone();
                if name.starts_with("session_") && name != "session_open" {
                    if !mcp::in_sandbox(c, sid, &data).await {
                        return Err("Session belongs to a different sandbox".into());
                    }
                } else if name.starts_with("execution_") {
                    if c.execution(id("execution_id")?).await?.sandbox_id != sid {
                        return Err("Wrong execution target".into());
                    }
                } else {
                    data["sandbox_id"] = json!(sid)
                }
                return Box::pin(mcp::call(c, name, &data)).await;
            }
        };
        Ok(response(result))
    }
}

/// A minimal client surface for an external orchestrator with no local tools.
/// Reject unknown tools or arguments before dispatch. Never run a local shell.
pub(super) async fn remote_only(profile: Option<&str>) -> CliResult<u8> {
    let mut server = AgentServer::new(profile.map(str::to_owned));
    server.role = "remote-only".into();
    let mut reader = BufReader::new(tokio::io::stdin());
    let mut line = String::new();
    loop {
        line.clear();
        if (&mut reader)
            .take(1024 * 1024 + 1)
            .read_line(&mut line)
            .await?
            == 0
        {
            break;
        }
        if line.len() > 1024 * 1024 {
            return Err("Agent request too large".into());
        }
        let req: Value = serde_json::from_str(&line)?;
        let name = req["tool"].as_str().ok_or("Missing tool name")?;
        let args = req.get("arguments").cloned().unwrap_or_else(|| json!({}));
        let list = server.catalog().await;
        if !mcp::matches_tool(&list, name, &args) {
            return Err("Unknown or unauthorized remote tool or argument".into());
        }
        let reply = server.invoke(name, &args).await?;
        print_json(&reply)?;
        if reply["isError"] == true {
            return Ok(1);
        }
    }
    Ok(0)
}
