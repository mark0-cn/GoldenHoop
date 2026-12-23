//! Windows guest transport and process adapter. Only an SCM-launched service
//! in a dedicated guest can open COM1. No TCP command or administrative port.
use super::*;
use std::{
    io::{self, Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::PathBuf,
};
use windows_sys::{
    Win32::{Devices::Communication::*, System::Services::*},
    core::w,
};
mod network;
pub(super) mod terminal;
mod workspace;
pub(super) use network::ports;
static STOP: AtomicBool = AtomicBool::new(false);

fn root() -> PathBuf {
    PathBuf::from(
        std::env::var_os("GOLDENHOOP_GUEST_WORKSPACE").unwrap_or_else(|| r"C:\Workspace".into()),
    )
}
fn cwd(spec: &CommandSpec) -> io::Result<PathBuf> {
    let relative = spec.cwd.strip_prefix("/workspace/").unwrap_or("");
    let base = root().canonicalize()?;
    let dir = base.join(relative).canonicalize()?;
    if !dir.is_dir() || !dir.starts_with(base) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir)
}
impl Agent {
    pub(super) async fn run(
        self: Arc<Self>,
        job: Arc<Job>,
        spec: CommandSpec,
        size: Option<TerminalSize>,
        mut cancel: oneshot::Receiver<()>,
    ) {
        let _permit = tokio::select! {
            biased;
            _=&mut cancel=>{self.finish(&job,ExecutionState::Cancelled,None,CleanupState::Complete,None).await;return}
            acquired=self.commands.clone().acquire_owned()=>match acquired{Ok(p)=>p,Err(_)=>return}
        };
        if spec
            .argv
            .first()
            .is_some_and(|a| a == "goldenhoop-workspace")
        {
            let args = spec.argv;
            let result =
                tokio::task::spawn_blocking(move || workspace::operate(&root(), &args)).await;
            if matches!(result, Ok(Ok(()))) {
                self.finish(
                    &job,
                    ExecutionState::Succeeded,
                    Some(0),
                    CleanupState::Complete,
                    None,
                )
                .await
            } else {
                self.finish(
                    &job,
                    ExecutionState::Failed,
                    Some(4),
                    CleanupState::Complete,
                    Some("Workspace checkpoint failed".into()),
                )
                .await
            }
            return;
        }
        let mut child = match cwd(&spec)
            .and_then(|dir| terminal::Process::launch(&spec, &dir, size, job.input.is_some()))
        {
            Ok(child) => child,
            Err(e) => {
                self.finish(
                    &job,
                    ExecutionState::Failed,
                    None,
                    CleanupState::Complete,
                    Some(format!("Guest process start failed: {e}")),
                )
                .await;
                return;
            }
        };
        network::track(&child.job);
        if let Some(input) = &job.input {
            input.lock().await.sink = child.input.take()
        }
        {
            let mut rec = job.record.lock().await;
            rec.state = ExecutionState::Running;
            rec.cleanup = CleanupState::Pending;
            rec.started_at = Some(Utc::now());
        }
        self.push(&job, EventKind::Started, json!({})).await;
        let mut readers = Vec::new();
        for (file, kind) in child.readers.drain(..) {
            let agent = self.clone();
            let copy = job.clone();
            readers.push(tokio::spawn(async move {
                agent
                    .read_output(
                        &copy,
                        tokio::fs::File::from_std(file),
                        kind,
                        spec.max_output_bytes,
                    )
                    .await
            }));
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(spec.timeout_seconds);
        let (state, code) = loop {
            match child.result() {
                Ok(Some(code)) => {
                    break (
                        if code == 0 {
                            ExecutionState::Succeeded
                        } else {
                            ExecutionState::Failed
                        },
                        Some(code),
                    );
                }
                Err(_) => break (ExecutionState::Failed, None),
                _ => (),
            }
            tokio::select! {
               _=&mut cancel=>break (ExecutionState::Cancelled,None),
               _=tokio::time::sleep_until(deadline)=>break (ExecutionState::TimedOut,None),
               _=tokio::time::sleep(Duration::from_millis(15))=>()
            }
        };
        let mut cleaned = child.collect().await;
        if let Some(input) = &job.input {
            let sink = input.lock().await.sink.take();
            // ClosePseudoConsole may wait for the output drainer.
            cleaned &= tokio::task::spawn_blocking(move || drop(sink))
                .await
                .is_ok();
        }
        for mut t in readers {
            if !matches!(
                tokio::time::timeout(Duration::from_secs(6), &mut t).await,
                Ok(Ok(()))
            ) {
                t.abort();
                cleaned = false;
            }
        }
        let (cleanup, reason) = if cleaned {
            (CleanupState::Complete, None)
        } else {
            (
                CleanupState::Unknown,
                Some("Windows job collection unconfirmed".to_string()),
            )
        };
        self.finish(&job, state, code, cleanup, reason).await;
    }
}
fn open_serial() -> io::Result<std::fs::File> {
    let serial = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(r"\\.\COM1")?;
    let handle = serial.as_raw_handle();
    let mut settings = DCB {
        DCBlength: std::mem::size_of::<DCB>() as _,
        ..Default::default()
    };
    let timeouts = COMMTIMEOUTS {
        ReadIntervalTimeout: 10,
        ReadTotalTimeoutConstant: 100,
        WriteTotalTimeoutConstant: 30000,
        ..Default::default()
    };
    // SAFETY: valid exclusive serial handle and initialized Windows configuration structures.
    unsafe {
        if GetCommState(handle, &mut settings) == 0 {
            return Err(io::Error::last_os_error());
        }
        settings.BaudRate = 115200;
        settings.ByteSize = 8;
        settings._bitfield = 1;
        settings.Parity = NOPARITY;
        settings.StopBits = ONESTOPBIT;
        if SetCommState(handle, &settings) == 0 || SetCommTimeouts(handle, &timeouts) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(serial)
}
fn serve(handle: SERVICE_STATUS_HANDLE) -> Result<(), Box<dyn std::error::Error>> {
    use std::path::{Component, Prefix};
    let path = root();
    if !path.is_absolute()
        || !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
        || path.file_name().is_none()
        || path.components().any(|c| c == Component::ParentDir)
    {
        return Err("Expected a guest-local workspace directory".into());
    }
    std::fs::create_dir_all(&path)?;
    let agent = Arc::new(Agent {
        preview: preview::Streams::default(),
        workspace: Workspace::open(&path, None)?,
        jobs: Default::default(),
        pending: Arc::new(Semaphore::new(capacity::EXECUTION_WINDOW)),
        commands: Arc::new(Semaphore::new(4)),
        guest_task_limit: None,
        buffered: AtomicUsize::new(0),
    });
    let mut serial = open_serial()?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()?;
    rt.block_on(network::start())?;
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: SERVICE_RUNNING,
        dwControlsAccepted: SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
        ..Default::default()
    };
    // SAFETY: the current service registration is live and status is initialized.
    if unsafe { SetServiceStatus(handle, &status) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let reaper = agent.clone();
    rt.spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            reaper.preview.reap().await;
            reaper.workspace.reap_transfers();
        }
    });
    let mut bytes = vec![0u8; 8192];
    let mut line = Vec::new();
    let mut oversized = false;
    while !STOP.load(Ordering::Acquire) {
        let count = serial.read(&mut bytes)?;
        for &b in &bytes[..count] {
            if b != b'\n' {
                if line.len() < AGENT_RPC_FRAME_LIMIT {
                    line.push(b)
                } else {
                    oversized = true
                }
                continue;
            }
            let data = std::mem::take(&mut line);
            if std::mem::take(&mut oversized) || data.is_empty() {
                continue;
            }
            let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&data) else {
                continue;
            };
            let Some(nonce) = value["nonce"]
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .filter(|n| !n.is_nil())
            else {
                continue;
            };
            let Ok(req) = serde_json::from_value(value["request"].take()) else {
                continue;
            };
            let reply = match rt.block_on(agent.request(req)) {
                Ok(value) => AgentReply::Success(value),
                Err(e) => AgentReply::Error(e),
            };
            let response = serde_json::to_vec(&json!({"nonce":nonce,"reply":reply}))?;
            if response.len() < AGENT_RPC_FRAME_LIMIT {
                serial.write_all(&response)?;
                serial.write_all(b"\n")?;
            }
        }
    }
    rt.shutdown_timeout(Duration::from_secs(10));
    Ok(())
}

unsafe extern "system" fn control(code: u32) {
    if matches!(code, SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN) {
        STOP.store(true, Ordering::Release)
    }
}
unsafe extern "system" fn service(_: u32, _: *mut *mut u16) {
    // SAFETY: the static service name and callback live until the SCM dispatcher returns.
    let handle = unsafe { RegisterServiceCtrlHandlerW(w!("GoldenHoopGuest"), Some(control)) };
    if handle.is_null() {
        return;
    }
    let mut status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: SERVICE_START_PENDING,
        dwWaitHint: 15000,
        ..Default::default()
    };
    // SAFETY: handle came from SCM and status is initialized for this service.
    if unsafe { SetServiceStatus(handle, &status) } == 0 {
        return;
    }
    let ok = std::panic::catch_unwind(|| serve(handle)).is_ok_and(|r| r.is_ok());
    status.dwCurrentState = SERVICE_STOPPED;
    status.dwControlsAccepted = 0;
    status.dwWaitHint = 0;
    status.dwWin32ExitCode = if ok { 0 } else { 1 };
    // SAFETY: this is the final status call, with the original registration handle.
    unsafe { SetServiceStatus(handle, &status) };
}
/// Accept SCM startup only. The service belongs inside the isolated Windows
/// image and should run under a dedicated unprivileged local identity.
pub fn windows_guest() -> Result<(), Box<dyn std::error::Error>> {
    let mut name: Vec<u16> = "GoldenHoopGuest\0".encode_utf16().collect();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: the service table has the required null terminator. Its storage
    // and name live across the blocking call.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
