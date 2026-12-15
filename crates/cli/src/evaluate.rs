//! Agent evaluation over a bounded JSON-lines tool channel. The trusted host
//! adapter is supplied explicitly on the CLI, never selected by task data.
use super::*;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{process::Stdio, time::Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[derive(clap::Args)]
pub(super) struct Options {
    task: PathBuf,
    /// Trusted local adapter executable. Its stdin receives one task and then tool replies.
    #[arg(long, required = true)]
    agent: Vec<PathBuf>,
    #[arg(long)]
    output: PathBuf,
    #[arg(long,default_value_t=1,value_parser=clap::value_parser!(u8).range(1..=50))]
    repeat: u8,
    /// Maximum number of concurrent isolated trials. Set according to runtime quota.
    #[arg(long,default_value_t=1,value_parser=clap::value_parser!(u8).range(1..=16))]
    parallel: u8,
    /// Request the installed server's named environment (including Kubernetes) instead of a local image.
    #[arg(long)]
    scheduled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    name: String,
    task: String,
    template: Option<String>,
    sandbox: Option<CreateSandbox>,
    timeout: u64,
    verify: Verify,
    #[serde(default)]
    variants: Vec<Variant>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Variant {
    #[serde(default)]
    model: String,
    #[serde(default)]
    prompt: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Verify {
    file_exists: String,
    text_equals: Option<String>,
    sha256: Option<String>,
    expected_total: Option<f64>,
    cell: Option<String>,
}

impl Task {
    fn spec(&self) -> CliResult<Option<CreateSandbox>> {
        if !(1..=1000).contains(&self.timeout)
            || self.name.is_empty()
            || self.task.is_empty()
            || self.variants.len() > 32
            || self.verify.file_exists.is_empty()
        {
            return Err("invalid task, timeout, variant count or output file".into());
        }
        match (&self.template, &self.sandbox) {
            (Some(name), None) if name == "desktop" => Ok(None),
            (Some(name), None) => Ok(Some(environment(name)?)),
            (None, Some(spec)) if spec.ttl_seconds >= self.timeout => Ok(Some(spec.clone())),
            _ => Err("choose a template or one explicit sandbox covering the trial timeout".into()),
        }
    }
}

fn allowed(name: &str, desktop: bool) -> bool {
    matches!(name, "sandbox_exec" | "file_read" | "file_write")
        || desktop
            && matches!(
                name,
                "desktop_screenshot"
                    | "desktop_click"
                    | "desktop_type"
                    | "desktop_press"
                    | "browser_goto"
                    | "browser_snapshot"
                    | "browser_click"
                    | "browser_fill"
            )
}

struct Trial<'a> {
    client: &'a Client,
    task: &'a Task,
    sandbox: Uuid,
    desktop: bool,
    output: PathBuf,
    start: Instant,
    steps: Vec<Value>,
}

impl Trial<'_> {
    async fn drive(&mut self, agent: &std::path::Path, variant: &Variant) -> CliResult<()> {
        let mut proc = tokio::process::Command::new(agent)
            .env_remove("GOLDENHOOP_API_TOKEN")
            .env_remove("GOLDENHOOP_ENDPOINT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut writer = proc.stdin.take().ok_or("missing adapter stdin")?;
        let mut reader = BufReader::new(proc.stdout.take().ok_or("missing adapter stdout")?);
        let tools: Vec<_> = mcp::tools()
            .into_iter()
            .filter(|t| allowed(t["name"].as_str().unwrap_or_default(), self.desktop))
            .collect();
        let init = json!({"task":self.task.task,"model":variant.model,"prompt":variant.prompt,
            "sandbox_id":self.sandbox,"workspace_id":self.desktop.then_some(self.sandbox),"tools":tools});
        writer.write_all(format!("{init}\n").as_bytes()).await?;
        for index in 1..=512 {
            let mut line = Vec::new();
            let n = (&mut reader)
                .take(1048577)
                .read_until(b'\n', &mut line)
                .await?;
            if n == 0 || n > 1048576 {
                return Err("adapter stopped early or exceeded the frame limit".into());
            }
            let msg: Value = serde_json::from_slice(&line)?;
            if msg["done"] == true {
                drop(writer);
                if proc.wait().await?.success() {
                    return Ok(());
                }
                return Err("adapter exited unsuccessfully".into());
            }
            let name = msg["name"].as_str().ok_or("missing tool name")?;
            if !allowed(name, self.desktop) {
                return Err("tool outside the trial scope".into());
            }
            let mut args = msg.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if !args.is_object() {
                return Err("expected tool arguments".into());
            }
            args["sandbox_id"] = json!(self.sandbox);
            args["workspace_id"] = json!(self.sandbox);
            args["key"] = json!(format!("trial-{}-{index}", self.sandbox));
            let reply = match mcp::call(self.client, name, &args).await {
                Ok(data) => data,
                Err(e) => json!({"isError":true,"content":[{"type":"text","text":e.to_string()}]}),
            };
            self.steps.push(
                json!({"tool":name,"step":index,"elapsed_ms":self.start.elapsed().as_millis(),
                "ok":reply["isError"]!=true}),
            );
            writer.write_all(format!("{reply}\n").as_bytes()).await?;
        }
        Err("trial exceeded 512 tool calls".into())
    }

    async fn verify(&self) -> CliResult<String> {
        let verify = &self.task.verify;
        let path = verify
            .file_exists
            .strip_prefix("/workspace/")
            .unwrap_or(&verify.file_exists);
        let file = self
            .client
            .read_file(self.sandbox, path, 16 * 1024 * 1024)
            .await?;
        let digest = format!("{:x}", Sha256::digest(&file));
        std::fs::write(self.output.join("result.bin"), &file)?;
        if verify
            .text_equals
            .as_ref()
            .is_some_and(|s| s.as_bytes() != file)
            || verify.sha256.as_ref().is_some_and(|s| s != &digest)
        {
            return Err("output content mismatch".into());
        }
        if let Some(total) = verify.expected_total {
            let actual = if path.ends_with(".xlsx") {
                // Parse an untrusted workbook in the sandbox. Verify its exact
                // hash before reading a cached numeric cell in sheet one.
                let script = r#"import hashlib,io,sys,zipfile,xml.etree.ElementTree as xml
data=open(sys.argv[1],'rb').read(16777217)
if hashlib.sha256(data).hexdigest()!=sys.argv[2]: raise ValueError('file changed')
with zipfile.ZipFile(io.BytesIO(data)) as book:
    part=book.getinfo('xl/worksheets/sheet1.xml')
    if part.file_size>16777216: raise ValueError('worksheet too large')
    cells=[c for c in xml.fromstring(book.read(part)).iterfind('.//{*}c') if c.get('t','n')=='n']
    if sys.argv[3]: cells=[c for c in cells if c.get('r')==sys.argv[3]]
    print(float(cells[-1].findtext('{*}v')))"#;
                let mut command = CommandSpec::new([
                    "python3",
                    "-I",
                    "-c",
                    script,
                    path,
                    &digest,
                    verify.cell.as_deref().unwrap_or(""),
                ]);
                command.timeout_seconds = 15;
                command.max_output_bytes = 1024;
                let output = self.client.run(self.sandbox, &command).await?;
                if output.execution.state != ExecutionState::Succeeded
                    || output.execution.output_truncated
                {
                    return Err("worksheet verification failed".into());
                }
                std::str::from_utf8(&output.stdout)?.trim().parse::<f64>()?
            } else {
                std::str::from_utf8(&file)?.trim().parse::<f64>()?
            };
            if !actual.is_finite() || !total.is_finite() || (actual - total).abs() > 1e-8 {
                return Err("numeric output mismatch".into());
            }
        }
        Ok(digest)
    }
}

async fn trial(
    client: &Client,
    task: &Task,
    agent: &std::path::Path,
    variant: &Variant,
    path: PathBuf,
    scheduled: bool,
) -> CliResult<Value> {
    std::fs::create_dir(&path)?;
    let key = key(None);
    std::fs::write(path.join("request-key"), &key)?;
    let mut lease = match task.spec()? {
        Some(_) if scheduled => Some(
            client
                .lease_environment(
                    task.template
                        .as_deref()
                        .ok_or("scheduled trials require a named environment")?,
                    &key,
                )
                .await?,
        ),
        Some(spec) => Some(client.lease_with_key(&spec, &key).await?),
        None => None,
    };
    if let Some(handle) = &lease
        && !handle.is_owned()
    {
        return Err(format!(
            "unconfirmed lease ownership for {}, trial was not started",
            handle.id()
        )
        .into());
    }
    let sandbox = match &lease {
        Some(l) => l.id(),
        None => client.create_workspace_desktop(&key).await?.sandbox_id,
    };
    let mut trial = Trial {
        client,
        task,
        sandbox,
        desktop: lease.is_none(),
        output: path,
        start: Instant::now(),
        steps: Vec::new(),
    };
    let result = tokio::time::timeout(Duration::from_secs(task.timeout), async {
        trial.drive(agent, variant).await?;
        trial.verify().await
    })
    .await
    .unwrap_or_else(|_| Err("trial deadline reached".into()));
    let duration = trial.start.elapsed().as_millis();
    let cleanup = if let Some(l) = &mut lease {
        l.close().await.map_err(|e| e.to_string())
    } else {
        mcp::call(
            client,
            "sandbox_destroy",
            &json!({"sandbox_id":sandbox,"key":format!("{key}-end")}),
        )
        .await
        .map(drop)
        .map_err(|e| e.to_string())
    };
    let entry = json!({"sandbox_id":sandbox,"model":variant.model,"success":result.is_ok() && cleanup.is_ok(),
        "elapsed_ms":duration,"operations":trial.steps.len(),"steps":trial.steps,
        "sha256":result.as_ref().ok(),"error":result.err().map(|e|e.to_string()),
        "cleanup_complete":cleanup.is_ok(),"cleanup_error":cleanup.err()});
    std::fs::write(
        trial.output.join("trace.json"),
        serde_json::to_vec_pretty(&entry)?,
    )?;
    Ok(entry)
}

pub(super) async fn run(client: &Client, options: Options) -> CliResult<u8> {
    let data = std::fs::read(&options.task)?;
    if data.len() > 1048576 {
        return Err("task exceeds 1 MiB".into());
    }
    let mut task: Task = serde_yaml_ng::from_slice(&data)?;
    task.spec()?;
    if task.variants.is_empty() {
        task.variants.push(Variant::default());
    }
    let count = task.variants.len() * options.agent.len() * options.repeat as usize;
    if count > 256 {
        return Err("suite exceeds 256 trials".into());
    }
    std::fs::create_dir(&options.output)?;
    let mut work = Vec::with_capacity(count);
    for agent in &options.agent {
        for (index, variant) in task.variants.iter().enumerate() {
            for _ in 0..options.repeat {
                work.push((work.len() + 1, agent, index, variant));
            }
        }
    }
    let mut rows=futures_util::stream::iter(work)
        .map(|(sequence,agent,index,variant)|{
            let folder=format!("trial-{sequence:04}");
            let path=options.output.join(&folder);
            let task=&task;
            let scheduled=options.scheduled;
            async move{
                let mut row=trial(client,task,agent,variant,path,scheduled).await
                    .unwrap_or_else(|e|json!({"success":false,"setup_error":e.to_string(),"cleanup_complete":false}));
                row["agent"]=json!(agent.file_name().unwrap_or_default().to_string_lossy());
                row["variant"]=json!(index);
                row["directory"]=json!(folder);
                row["model"]=json!(variant.model);
                row["reward"]=json!(u8::from(row["success"]==true && row["cleanup_complete"]==true));
                row
            }
        }).buffer_unordered(usize::from(options.parallel)).collect::<Vec<_>>().await;
    rows.sort_by(|a, b| a["directory"].as_str().cmp(&b["directory"].as_str()));
    let mut export = std::fs::File::create_new(options.output.join("training.jsonl"))?;
    for row in &rows {
        let index = row["variant"].as_u64().ok_or("missing trial variant")? as usize;
        let record = json!({"version":1,"task":task.name,"agent":row["agent"],"model":row["model"],
             "variant":index,"prompt_sha256":format!("{:x}",Sha256::digest(task.variants[index].prompt.as_bytes())),
             "reward":row["reward"],"success":row["success"],"cleanup_complete":row["cleanup_complete"],
             "elapsed_ms":row["elapsed_ms"],"steps":row["steps"],"result_sha256":row["sha256"]});
        serde_json::to_writer(&mut export, &record)?;
        writeln!(export)?;
    }
    export.sync_all()?;
    let passed = rows.iter().filter(|r| r["success"] == true).count();
    let report = json!({"task":task.name,"trials":rows,"passed":passed,"total":count,
        "success_rate":passed as f64/count as f64});
    std::fs::write(
        options.output.join("report.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    print_json(&report)?;
    Ok(u8::from(count != passed))
}
