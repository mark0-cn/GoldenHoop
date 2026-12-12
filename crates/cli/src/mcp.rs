//! A stdio MCP adapter. Only sandbox data crosses the tool boundary.
//! API credentials stay in the client and never enter tool schemas or results.
use super::*;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

const LIMIT: u64 = 1024 * 1024;
const VERSION: &str = "2025-11-25";

pub(super) fn tools() -> Vec<Value> {
    let specs = [
        ("profiles", "Inspect installed runtime profiles", ""),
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
                    "x" | "y" => json!({"type":"integer","minimum":0,"maximum":1599}),
                    "argv" => json!({"type":"array","minItems":1,"items":{"type":"string"}}),
                    "sandbox_id" | "workspace_id" => json!({"type":"string","format":"uuid"}),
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
    let wait = Duration::from_secs(180);
    let result = match name {
        "profiles" => json!(client.profiles().await?),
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

pub(super) async fn serve(client: &Client) -> CliResult<()> {
    let mut reader = BufReader::new(tokio::io::stdin());
    let mut _registration = None;
    let mut initialized = false;
    loop {
        let mut line = Vec::new();
        let n = (&mut reader)
            .take(LIMIT + 1)
            .read_until(b'\n', &mut line)
            .await?;
        if n == 0 {
            return Ok(());
        }
        if n as u64 > LIMIT {
            return Err("MCP input exceeds 1 MiB".into());
        }
        let Ok(msg) = serde_json::from_slice::<Value>(&line) else {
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
                json!({"protocolVersion":version,"capabilities":{"tools":{}},
                    "serverInfo":{"name":"goldenhoop","version":env!("CARGO_PKG_VERSION")}})
            }
            "ping" => json!({}),
            _ if !initialized => {
                println!("{}", error(id, -32600, "Initialize first"));
                continue;
            }
            "tools/list" => json!({"tools":tools()}),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or_default();
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let list = tools();
                if !list.iter().any(|t| {
                    t["name"] == name
                        && args.as_object().is_some_and(|values| {
                            let schema = &t["inputSchema"]["properties"];
                            values.len() == schema.as_object().map_or(0, |s| s.len())
                                && values.keys().all(|k| schema.get(k).is_some())
                        })
                }) {
                    println!(
                        "{}",
                        error(id, -32602, "Unknown tool or unexpected arguments")
                    );
                    continue;
                }
                match call(client, name, &args).await {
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
