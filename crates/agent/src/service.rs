use std::collections::{HashMap, VecDeque};
#[cfg(target_os = "linux")]
use std::os::{fd::AsRawFd, unix::fs::PermissionsExt};
#[cfg(target_os = "linux")]
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::Utc;
use goldenhoop_core::validate_session;
use goldenhoop_protocol::*;
use serde_json::json;
#[cfg(target_os = "linux")]
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
#[cfg(target_os = "linux")]
use tokio::net::{UnixListener, UnixStream};
#[cfg(target_os = "linux")]
use tokio::process::Command;
use tokio::sync::{Mutex, Semaphore, oneshot};
use uuid::Uuid;

use crate::filesystem::Workspace;

#[cfg(target_os = "linux")]
mod contexts;
mod interactive;
mod preview;
#[cfg(target_os = "linux")]
mod process;
#[cfg(target_os = "linux")]
mod session_users;
#[cfg(target_os = "linux")]
mod tasks;
#[cfg(target_os = "linux")]
mod terminal;
#[cfg(windows)]
mod win;
use interactive::{InputSink, SessionInput};
#[cfg(windows)]
use win::terminal;
#[cfg(windows)]
pub use win::windows_guest;

#[cfg(target_os = "linux")]
const MAX_FRAME: u64 = AGENT_RPC_FRAME_LIMIT as u64;
const MAX_BUFFERED_EVENTS: usize = 16 * 1024 * 1024;
#[cfg(target_os = "linux")]
const WORKLOAD_UID: u32 = 1000;

struct EventBuffer {
    next: u64,
    events: VecDeque<(ExecutionEvent, usize)>,
}
struct Job {
    // Store a content fingerprint for idempotent retries; do not retain
    // serialized commands and their environment in an idle guest.
    spec: [u8; 32],
    record: Mutex<Execution>,
    events: Mutex<EventBuffer>,
    cancel: Mutex<Option<oneshot::Sender<()>>>,
    output_used: AtomicU64,
    truncated: AtomicBool,
    input: Option<Mutex<SessionInput>>,
}
struct Agent {
    preview: preview::Streams,
    workspace: Workspace,
    jobs: Mutex<HashMap<Uuid, Arc<Job>>>,
    pending: Arc<Semaphore>,
    // Legacy container commands serialize for UID-scoped collection. The guest
    // explicitly supplies per-task ownership before admitting parallel commands.
    commands: Arc<Semaphore>,
    #[cfg(target_os = "linux")]
    session_users: Option<session_users::SessionUsers>,
    #[cfg(target_os = "linux")]
    task_groups: Option<tasks::TaskGroups>,
    guest_task_limit: Option<u32>,
    buffered: AtomicUsize,
    #[cfg(target_os = "linux")]
    contexts: contexts::Contexts,
}

impl Agent {
    fn has_cgroups(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.task_groups.is_some()
        }
        #[cfg(windows)]
        {
            false
        }
    }
    async fn push(&self, job: &Job, kind: EventKind, data: serde_json::Value) {
        let size = data.to_string().len() + 256;
        let mut buffer = job.events.lock().await;
        let id = job.record.lock().await.id;
        let event = ExecutionEvent {
            sequence: buffer.next,
            execution_id: id,
            timestamp: Utc::now(),
            kind,
            data,
        };
        buffer.next += 1;
        buffer.events.push_back((event, size));
        self.buffered.fetch_add(size, Ordering::Relaxed);
    }

    async fn output(&self, job: &Job, kind: EventKind, bytes: &[u8], limit: u64) {
        let mut taken = job.output_used.load(Ordering::Relaxed);
        loop {
            let next = taken.saturating_add(bytes.len() as u64).min(limit);
            match job.output_used.compare_exchange_weak(
                taken,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(observed) => taken = observed,
            }
        }
        let keep = (limit.saturating_sub(taken) as usize).min(bytes.len());
        let buffered_full = self.buffered.load(Ordering::Relaxed) >= MAX_BUFFERED_EVENTS;
        if keep > 0 && !buffered_full {
            self.push(
                job,
                kind,
                json!({"encoding":"base64","data":STANDARD.encode(&bytes[..keep])}),
            )
            .await;
        }
        if (keep < bytes.len() || buffered_full) && !job.truncated.swap(true, Ordering::Relaxed) {
            self.push(
                job,
                EventKind::OutputTruncated,
                json!({"reason":"output_or_buffer_limit"}),
            )
            .await;
        }
    }

    async fn finish(
        &self,
        job: &Job,
        state: ExecutionState,
        exit_code: Option<i32>,
        cleanup: CleanupState,
        reason: Option<String>,
    ) {
        let mut result = job.record.lock().await.clone();
        result.state = state;
        result.exit_code = exit_code;
        result.cleanup = cleanup;
        result.reason = reason;
        result.finished_at = Some(Utc::now());
        result.output_truncated = job.truncated.load(Ordering::Relaxed);
        self.push(job, EventKind::Completed, json!(result)).await;
        *job.record.lock().await = result;
    }

    async fn request(self: &Arc<Self>, request: AgentRequest) -> Result<AgentResponse, ApiError> {
        // This guest policy counts one workload UID. Requests that create
        // separately attributed context users are outside that contract.
        if self.guest_task_limit.is_some()
            && !matches!(
                request,
                AgentRequest::Ping
                    | AgentRequest::TaskOwnership {}
                    | AgentRequest::Start { .. }
                    | AgentRequest::Inspect { .. }
                    | AgentRequest::Events { .. }
                    | AgentRequest::Cancel { .. }
                    | AgentRequest::WriteFile { .. }
                    | AgentRequest::Transfer { .. }
                    | AgentRequest::ReadFile { .. }
                    | AgentRequest::ListFiles { .. }
                    | AgentRequest::RemoveFile { .. }
            )
        {
            return Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "request exceeds the guest task policy",
            ));
        }
        match request {
            AgentRequest::Preview { request } => self
                .preview
                .handle(
                    request,
                    #[cfg(target_os = "linux")]
                    self.session_users.as_ref(),
                )
                .await
                .map(AgentResponse::Preview),
            AgentRequest::Ping => Ok(AgentResponse::Pong {
                version: AGENT_WIRE_ID.into(),
            }),
            AgentRequest::TaskOwnership {} => Ok(AgentResponse::TaskOwnership(TaskOwnershipInfo {
                protocol: 1,
                rooted_cgroup2: self.has_cgroups(),
                max_parallel_commands: if self.has_cgroups() { 4 } else { 1 },
            })),
            AgentRequest::Start { id, command } => {
                self.start_job(
                    id,
                    SessionSpec {
                        command,
                        terminal: None,
                    },
                    false,
                )
                .await
            }
            AgentRequest::StartSession { id, session } => self.start_job(id, session, true).await,
            AgentRequest::SessionControl { id, control } => self.control(id, control).await,
            AgentRequest::SessionControlStatus { id, sequence } => {
                self.control_status(id, sequence).await
            }
            AgentRequest::Inspect { id } => Ok(AgentResponse::Execution(
                self.job(id).await?.record.lock().await.clone(),
            )),
            AgentRequest::Cancel { id } => {
                let job = self.job(id).await?;
                if let Some(send) = job.cancel.lock().await.take() {
                    let _ = send.send(());
                }
                let record = job.record.lock().await.clone();
                Ok(AgentResponse::Execution(record))
            }
            AgentRequest::Events { id, after } => {
                let job = self.job(id).await?;
                let mut buffer = job.events.lock().await;
                // An internal worker cursor acknowledges events already persisted outside
                // the sandbox. Public replay is served from the control-plane event store.
                while buffer
                    .events
                    .front()
                    .is_some_and(|(e, _)| e.sequence <= after)
                {
                    if let Some((_, size)) = buffer.events.pop_front() {
                        self.buffered.fetch_sub(size, Ordering::Relaxed);
                    }
                }
                Ok(AgentResponse::Events(
                    buffer
                        .events
                        .iter()
                        .take(256)
                        .map(|(e, _)| e.clone())
                        .collect(),
                ))
            }
            #[cfg(target_os = "linux")]
            AgentRequest::CodeContextCreate { id, spec } => self.create_context(id, spec).await,
            #[cfg(target_os = "linux")]
            AgentRequest::CodeContextGet { id } => Ok(AgentResponse::CodeContext(
                self.context(id).await?.record.lock().await.clone(),
            )),
            #[cfg(target_os = "linux")]
            AgentRequest::CodeContextClose { id } => {
                self.close_context(id, "context close requested").await
            }
            #[cfg(target_os = "linux")]
            AgentRequest::CodeContextEvents { id, after } => self.context_events(id, after).await,
            #[cfg(target_os = "linux")]
            AgentRequest::CodeRunStart {
                context_id,
                id,
                spec,
            } => self.start_code(context_id, id, spec).await,
            #[cfg(target_os = "linux")]
            AgentRequest::CodeRunGet { context_id, id } => Ok(AgentResponse::CodeRun(
                self.code_job(context_id, id)
                    .await?
                    .record
                    .lock()
                    .await
                    .clone(),
            )),
            #[cfg(target_os = "linux")]
            AgentRequest::CodeRunCancel { context_id, id } => {
                let job = self.code_job(context_id, id).await?;
                if !job.record.lock().await.state.is_terminal() {
                    self.close_context(context_id, "code cancellation closes the entire context and discards interpreter state").await?;
                }
                Ok(AgentResponse::CodeRun(job.record.lock().await.clone()))
            }
            #[cfg(windows)]
            AgentRequest::CodeContextCreate { .. }
            | AgentRequest::CodeContextGet { .. }
            | AgentRequest::CodeContextClose { .. }
            | AgentRequest::CodeContextEvents { .. }
            | AgentRequest::CodeRunStart { .. }
            | AgentRequest::CodeRunGet { .. }
            | AgentRequest::CodeRunCancel { .. } => Err(ApiError::new(
                ErrorCode::UnsupportedCapability,
                "Interpreter contexts are unavailable in this guest",
            )),
            AgentRequest::Transfer { id, request } => {
                let agent = self.clone();
                tokio::task::spawn_blocking(move || agent.workspace.transfer(id, request))
                    .await
                    .map_err(internal)?
            }
            AgentRequest::WriteFile { path, data_base64 } => {
                self.workspace.write(&path, &data_base64)?;
                Ok(AgentResponse::Ok)
            }
            AgentRequest::ReadFile { path, max_bytes } => Ok(AgentResponse::File {
                data_base64: self.workspace.read(&path, max_bytes)?,
            }),
            AgentRequest::ListFiles { path } => {
                Ok(AgentResponse::Files(self.workspace.list(&path)?))
            }
            AgentRequest::RemoveFile { path } => {
                self.workspace.remove(&path)?;
                Ok(AgentResponse::Ok)
            }
        }
    }

    async fn start_job(
        self: &Arc<Self>,
        id: Uuid,
        session: SessionSpec,
        interactive: bool,
    ) -> Result<AgentResponse, ApiError> {
        validate_session(&session)?;
        if id.is_nil() {
            return Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "execution UUID must not be nil",
            ));
        }
        self.workspace.cwd_handle(&session.command.cwd)?;
        use sha2::{Digest, Sha256};
        let spec: [u8; 32] =
            Sha256::digest(serde_json::to_vec(&(interactive, &session)).map_err(internal)?).into();
        let mut jobs = self.jobs.lock().await;
        if let Some(job) = jobs.get(&id) {
            if job.spec != spec {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    "execution ID has different process content",
                ));
            }
            return Ok(AgentResponse::Execution(job.record.lock().await.clone()));
        }
        // A terminal receipt is still replayable, but must not permanently
        // consume a concurrent command slot. Drop also covers task abort.
        let permit =
            self.pending.clone().try_acquire_owned().map_err(|_| {
                ApiError::new(ErrorCode::QuotaExceeded, "guest command queue is full")
            })?;
        let record = Execution {
            id,
            sandbox_id: Uuid::nil(),
            state: ExecutionState::Pending,
            exit_code: None,
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
            output_truncated: false,
            cleanup: CleanupState::NotRequired,
            reason: None,
        };
        let (send, receive) = oneshot::channel();
        let job = Arc::new(Job {
            spec,
            record: Mutex::new(record.clone()),
            events: Mutex::new(EventBuffer {
                next: 1,
                events: VecDeque::new(),
            }),
            cancel: Mutex::new(Some(send)),
            output_used: AtomicU64::new(0),
            truncated: AtomicBool::new(false),
            input: interactive.then(|| Mutex::new(SessionInput::default())),
        });
        jobs.insert(id, job.clone());
        let agent = self.clone();
        tokio::spawn(async move {
            let _permit = permit;
            agent
                .run(job, session.command, session.terminal, receive)
                .await;
        });
        Ok(AgentResponse::Execution(record))
    }

    async fn job(&self, id: Uuid) -> Result<Arc<Job>, ApiError> {
        self.jobs
            .lock()
            .await
            .get(&id)
            .cloned()
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, "execution not found"))
    }

    async fn read_output<R: AsyncRead + Unpin>(
        &self,
        job: &Job,
        mut reader: R,
        kind: EventKind,
        limit: u64,
    ) {
        let mut bytes = [0; 8192];
        loop {
            match reader.read(&mut bytes).await {
                Ok(0) => break,
                Ok(n) => self.output(job, kind, &bytes[..n], limit).await,
                Err(_) => {
                    job.truncated.store(true, Ordering::Relaxed);
                    self.push(
                        job,
                        EventKind::Diagnostic,
                        json!({"reason":"output_read_error"}),
                    )
                    .await;
                    break;
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    async fn run(
        self: Arc<Self>,
        job: Arc<Job>,
        spec: CommandSpec,
        terminal: Option<TerminalSize>,
        mut cancel: oneshot::Receiver<()>,
    ) {
        let reserve = async {
            if let Some(users) = self.session_users.as_ref().filter(|_| job.input.is_some()) {
                (None, Some(users.take().await))
            } else {
                (
                    Some(
                        self.commands
                            .clone()
                            .acquire_owned()
                            .await
                            .expect("private command limit"),
                    ),
                    None,
                )
            }
        };
        let (_permit, mut user) = tokio::select! {
            slot=reserve=>slot,
            _ = &mut cancel => {
                self.finish(&job, ExecutionState::Cancelled, None, CleanupState::Complete, None).await;
                return;
            }
        };
        let uid = user.as_ref().map_or(WORKLOAD_UID, |u| u.uid);
        let cwd = match self.workspace.cwd_handle(&spec.cwd) {
            Ok(value) => value,
            Err(error) => {
                self.finish(
                    &job,
                    ExecutionState::Failed,
                    None,
                    CleanupState::Complete,
                    Some(error.message),
                )
                .await;
                return;
            }
        };
        let mut command = Command::new(&spec.argv[0]);
        command
            .args(&spec.argv[1..])
            .current_dir(format!("/proc/self/fd/{}", cwd.as_raw_fd()))
            .env_clear()
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("HOME", "/workspace")
            .env("LANG", "C.UTF-8")
            .envs(&spec.env)
            .kill_on_drop(true);
        let mut task = if let Some(groups) = &self.task_groups {
            match groups.create(job.record.lock().await.id) {
                Ok(value) => Some(value),
                Err(error) => {
                    self.finish(
                        &job,
                        ExecutionState::Unknown,
                        None,
                        CleanupState::Unknown,
                        Some(format!("task ownership creation is unconfirmed: {error}")),
                    )
                    .await;
                    return;
                }
            }
        } else {
            None
        };
        let (mut child, pty) = match process::spawn(
            &mut command,
            terminal,
            job.input.is_some(),
            task.as_ref(),
            uid,
        ) {
            Ok(value) => value,
            Err(error) => {
                let clean = match &mut task {
                    Some(task) => task.collect(None).await.is_ok(),
                    None => true,
                };
                self.finish(
                    &job,
                    if clean {
                        ExecutionState::Failed
                    } else {
                        ExecutionState::Unknown
                    },
                    None,
                    if clean {
                        CleanupState::Complete
                    } else {
                        CleanupState::Unknown
                    },
                    Some(format!("process launch failed: {error}")),
                )
                .await;
                return;
            }
        };
        if let Some(u) = user.as_mut() {
            u.busy = true;
        }
        // Release parent copies of slave descriptors before observing terminal EOF.
        drop(command);
        drop(cwd);
        if let Some(input) = &job.input {
            input.lock().await.sink = Some(if let Some(pty) = &pty {
                InputSink::Terminal(pty.clone())
            } else {
                InputSink::Pipe(child.stdin.take())
            });
        }
        {
            let mut record = job.record.lock().await;
            record.state = ExecutionState::Running;
            record.started_at = Some(Utc::now());
            record.cleanup = CleanupState::Pending;
        }
        self.push(&job, EventKind::Started, json!({})).await;
        let out_agent = self.clone();
        let out_job = job.clone();
        let limit = spec.max_output_bytes;
        let readers = if let Some(pty) = pty {
            vec![tokio::spawn(async move {
                out_agent.read_terminal(&out_job, pty, limit).await;
            })]
        } else {
            let stdout = child.stdout.take().expect("piped stdout");
            let stderr = child.stderr.take().expect("piped stderr");
            let out = tokio::spawn(async move {
                out_agent
                    .read_output(&out_job, stdout, EventKind::Stdout, limit)
                    .await;
            });
            let err_agent = self.clone();
            let err_job = job.clone();
            let err = tokio::spawn(async move {
                err_agent
                    .read_output(&err_job, stderr, EventKind::Stderr, limit)
                    .await;
            });
            vec![out, err]
        };
        let (state, code, reason) = tokio::select! {
            status = child.wait() => match status {
                Ok(status) if status.success() => (ExecutionState::Succeeded, status.code(), None),
                Ok(status) => (ExecutionState::Failed, status.code(), Some("process exited unsuccessfully".into())),
                Err(error) => (ExecutionState::Unknown, None, Some(format!("process wait failed: {error}"))),
            },
            _ = &mut cancel => (ExecutionState::Cancelled, None, None),
            _ = tokio::time::sleep(Duration::from_secs(spec.timeout_seconds)) =>
                (ExecutionState::TimedOut, None, Some("command deadline exceeded".into())),
        };
        let clean = if let Some(task) = &mut task {
            // No UID-wide fallback is allowed once a per-task group is admitted.
            task.collect(Some(&mut child)).await.is_ok()
        } else {
            // Only the UID held by this task can be collected here.
            let clean = collect_uid_processes(uid).await;
            if let Some(u) = user.as_mut() {
                u.busy = !clean;
            }
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            clean
        };
        if let Some(input) = &job.input {
            input.lock().await.sink.take();
        }
        for mut reader in readers {
            if tokio::time::timeout(Duration::from_secs(2), &mut reader)
                .await
                .is_err()
            {
                reader.abort();
            }
        }
        if clean {
            self.finish(&job, state, code, CleanupState::Complete, reason)
                .await;
        } else {
            self.finish(
                &job,
                ExecutionState::Unknown,
                code,
                CleanupState::Unknown,
                Some("descendant cleanup unconfirmed; worker must terminate sandbox".into()),
            )
            .await;
        }
    }
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    ApiError::new(ErrorCode::Internal, error.to_string())
}

#[cfg(target_os = "linux")]
async fn collect_uid_processes(uid: u32) -> bool {
    for _ in 0..40 {
        let entries = match std::fs::read_dir("/proc") {
            Ok(value) => value,
            Err(_) => return false,
        };
        let mut alive = false;
        for entry in entries {
            let Ok(entry) = entry else {
                return false;
            };
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
                continue;
            };
            let status = match std::fs::read_to_string(entry.path().join("status")) {
                Ok(status) => status,
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound
                        || error.raw_os_error() == Some(libc::ESRCH) =>
                {
                    continue;
                }
                Err(_) => return false,
            };
            let own_uid = status
                .lines()
                .find_map(|line| line.strip_prefix("Uid:"))
                .and_then(|v| v.split_whitespace().next())
                .and_then(|v| v.parse::<u32>().ok());
            let state = status
                .lines()
                .find_map(|line| line.strip_prefix("State:"))
                .and_then(|value| value.trim_start().chars().next());
            if own_uid.is_none() || state.is_none() {
                return false;
            }
            let zombie = matches!(state, Some('Z' | 'X'));
            if own_uid == Some(uid) && !zombie {
                alive = true;
                // SAFETY: pid was observed with this reserved workload UID in the private PID namespace.
                if unsafe { libc::kill(pid, libc::SIGKILL) } != 0
                    && std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
                {
                    return false;
                }
            }
        }
        if !alive {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[cfg(target_os = "linux")]
async fn read_frame<R: AsyncRead + Unpin>(reader: R) -> Result<Vec<u8>, ApiError> {
    let mut bytes = Vec::new();
    BufReader::new(reader)
        .take(MAX_FRAME + 1)
        .read_until(b'\n', &mut bytes)
        .await
        .map_err(internal)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_FRAME {
        return Err(ApiError::new(
            ErrorCode::QuotaExceeded,
            "invalid or oversized agent frame",
        ));
    }
    Ok(bytes)
}

#[cfg(target_os = "linux")]
pub async fn serve(socket: &Path, workspace: &Path) -> Result<(), Box<dyn std::error::Error>> {
    serve_with_task_groups(socket, workspace, false).await
}

#[cfg(target_os = "linux")]
pub async fn serve_with_task_groups(
    socket: &Path,
    workspace: &Path,
    task_groups: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    serve_with_limits(socket, workspace, task_groups, None).await
}

/// The dedicated guest process applies the exact workload limit before it
/// binds the command socket. Its children run as the fixed non-root UID.
#[cfg(target_os = "linux")]
pub async fn serve_with_limits(
    socket: &Path,
    workspace: &Path,
    task_groups: bool,
    guest_task_limit: Option<u32>,
) -> Result<(), Box<dyn std::error::Error>> {
    // SAFETY: querying the effective UID has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        return Err(
            "agent supervisor must run as container root and drop workload identity".into(),
        );
    }
    if let Some(limit) = guest_task_limit {
        if task_groups {
            return Err("guest task limit requires the single workload UID mode".into());
        }
        process::install_guest_task_limit(limit)?;
    }
    std::fs::create_dir_all(workspace)?;
    let workspace_fd = std::fs::File::open(workspace)?;
    // SAFETY: fd is an owned directory descriptor; this is the dedicated sandbox workspace.
    if unsafe { libc::fchown(workspace_fd.as_raw_fd(), WORKLOAD_UID, WORKLOAD_UID) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    workspace_fd.set_permissions(std::fs::Permissions::from_mode(0o2770))?;
    let parent = socket.parent().ok_or("socket needs a parent")?;
    std::fs::create_dir_all(parent)?;
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
    let task_groups = if task_groups {
        Some(tasks::TaskGroups::guest().await?)
    } else {
        None
    };
    let command_limit = if task_groups.is_some() { 4 } else { 1 };
    let listener = UnixListener::bind(socket)?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
    let agent = Arc::new(Agent {
        preview: preview::Streams::default(),
        workspace: Workspace::open(workspace, Some((WORKLOAD_UID, WORKLOAD_UID)))?,
        jobs: Mutex::new(HashMap::new()),
        pending: Arc::new(Semaphore::new(capacity::EXECUTION_WINDOW)),
        commands: Arc::new(Semaphore::new(command_limit)),
        session_users: if task_groups.is_none() && guest_task_limit.is_none() {
            session_users::SessionUsers::configured()?
        } else {
            None
        },
        task_groups,
        guest_task_limit,
        buffered: AtomicUsize::new(0),
        contexts: contexts::Contexts::new()?,
    });
    let cleanup = Arc::downgrade(&agent);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            let Some(agent) = cleanup.upgrade() else {
                break;
            };
            agent.preview.reap().await;
            let _ = tokio::task::spawn_blocking(move || agent.workspace.reap_transfers()).await;
        }
    });
    loop {
        let (mut stream, _) = listener.accept().await?;
        let agent = agent.clone();
        tokio::spawn(async move {
            let outcome = match read_frame(&mut stream).await {
                Ok(bytes) => match serde_json::from_slice::<AgentRequest>(&bytes) {
                    Ok(request) => agent.request(request).await,
                    Err(_) => Err(ApiError::new(
                        ErrorCode::InvalidRequest,
                        "invalid agent request",
                    )),
                },
                Err(error) => Err(error),
            };
            let reply = match outcome {
                Ok(value) => AgentReply::Success(value),
                Err(error) => AgentReply::Error(error),
            };
            if let Ok(mut bytes) = serde_json::to_vec(&reply) {
                bytes.push(b'\n');
                let _ = stream.write_all(&bytes).await;
                let _ = stream.shutdown().await;
            }
        });
    }
}

#[cfg(target_os = "linux")]
pub async fn rpc_stdio(socket: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let request = read_frame(tokio::io::stdin()).await?;
    let mut stream = UnixStream::connect(socket).await?;
    stream.write_all(&request).await?;
    if request.last() != Some(&b'\n') {
        stream.write_all(b"\n").await?;
    }
    let reply = read_frame(stream).await?;
    let mut stdout = tokio::io::stdout();
    stdout.write_all(&reply).await?;
    stdout.flush().await?;
    Ok(())
}

/// Check the exact local supervisor without accepting an input request.
#[cfg(target_os = "linux")]
pub async fn ready(socket: &Path) -> Result<(), Box<dyn std::error::Error>> {
    tokio::time::timeout(Duration::from_secs(1), async {
        let mut stream = UnixStream::connect(socket).await?;
        stream.write_all(b"{\"method\":\"ping\"}\n").await?;
        let reply: AgentReply = serde_json::from_slice(&read_frame(stream.take(4096)).await?)?;
        match reply {
            AgentReply::Success(AgentResponse::Pong { version }) if version == AGENT_WIRE_ID => {
                Ok(())
            }
            _ => Err("the original agent did not confirm readiness".into()),
        }
    })
    .await?
}
