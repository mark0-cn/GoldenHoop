//! Process containment and pseudoconsole support for the dedicated guest.
//! The job list is supplied at creation, before the first user instruction.
use super::*;
use std::{
    ffi::{OsStr, OsString, c_void},
    fs::File,
    io::{self, Error},
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Security::SECURITY_ATTRIBUTES,
    System::{Console::*, JobObjects::*, Pipes::CreatePipe, Threading::*},
};
fn ok(n: i32) -> io::Result<()> {
    if n == 0 {
        Err(Error::last_os_error())
    } else {
        Ok(())
    }
}
fn wide(s: impl AsRef<OsStr>) -> io::Result<Vec<u16>> {
    let mut text: Vec<u16> = s.as_ref().encode_wide().collect();
    if text.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    text.push(0);
    Ok(text)
}
fn pipe(child_reads: bool) -> io::Result<(File, File)> {
    let mut r = null_mut();
    let mut w = null_mut();
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as _,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    // SAFETY: CreatePipe initializes two distinct handles on success. Each is
    // converted to an owned File once, including on subsequent error paths.
    unsafe {
        ok(CreatePipe(&mut r, &mut w, &sa, 0))?;
        let read = File::from_raw_handle(r);
        let write = File::from_raw_handle(w);
        ok(SetHandleInformation(
            if child_reads { w } else { r },
            HANDLE_FLAG_INHERIT,
            0,
        ))?;
        if child_reads {
            Ok((read, write))
        } else {
            Ok((write, read))
        }
    }
}
fn coord(size: TerminalSize) -> COORD {
    COORD {
        X: size.columns as i16,
        Y: size.rows as i16,
    }
}

struct Console(HPCON);
impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: this is the only owner, the main read pipe is drained concurrently.
        unsafe { ClosePseudoConsole(self.0) }
    }
}
pub(in crate::service) struct Pty {
    input: tokio::fs::File,
    console: Arc<Console>,
}
impl Pty {
    pub(in crate::service) fn resize(&self, size: TerminalSize) -> io::Result<()> {
        // SAFETY: an Arc holds the pseudoconsole live for the synchronous resize.
        let status = unsafe { ResizePseudoConsole(self.console.0, coord(size)) };
        if status < 0 {
            Err(Error::from_raw_os_error(status))
        } else {
            Ok(())
        }
    }
    pub(in crate::service) async fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.input.write_all(bytes).await?;
        self.input.flush().await
    }
}
struct Attributes(Vec<usize>);
impl Attributes {
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: documented size query, then an aligned backing allocation
        // which outlives the attribute list and CreateProcessW.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut bytes);
            if bytes == 0 {
                return Err(Error::last_os_error());
            }
            let mut buf = vec![0usize; bytes.div_ceil(size_of::<usize>())];
            ok(InitializeProcThreadAttributeList(
                buf.as_mut_ptr().cast(),
                2,
                0,
                &mut bytes,
            ))?;
            Ok(Self(buf))
        }
    }
    fn ptr(&mut self) -> *mut c_void {
        self.0.as_mut_ptr().cast()
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: construction requires an initialized attribute list.
        unsafe { DeleteProcThreadAttributeList(self.ptr()) }
    }
}
/// Quote for CommandLineToArgvW/CRT. The caller supplies an argument vector,
/// never a shell command. Scripts require an explicitly selected interpreter.
fn quote(arg: &str) -> String {
    let mut text = String::from("\"");
    let mut slash = 0usize;
    for c in arg.chars() {
        if c == '\\' {
            slash += 1;
            continue;
        }
        text.push_str(&"\\".repeat(if c == '"' { slash * 2 + 1 } else { slash }));
        text.push(c);
        slash = 0;
    }
    text.push_str(&"\\".repeat(slash * 2));
    text.push('"');
    text
}

fn environment(spec: &CommandSpec) -> io::Result<Vec<u16>> {
    let mut env = std::collections::BTreeMap::<String, (OsString, OsString)>::new();
    // Forward the guest's system/toolchain settings, never the service's entire environment.
    for key in [
        "SystemRoot",
        "SystemDrive",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "CommonProgramFiles",
        "ComSpec",
        "Path",
        "PATHEXT",
        "TEMP",
        "TMP",
        "APPDATA",
        "LOCALAPPDATA",
        "USERPROFILE",
        "USERNAME",
        "COMPUTERNAME",
        "PROCESSOR_ARCHITECTURE",
        "NUMBER_OF_PROCESSORS",
    ] {
        if let Some(value) = std::env::var_os(key) {
            env.insert(key.to_uppercase(), (key.into(), value));
        }
    }
    for (k, v) in &spec.env {
        if k.is_empty() || k.contains('=') {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        env.insert(k.to_uppercase(), (k.into(), v.into()));
    }
    let mut block = Vec::new();
    for (_, (mut name, val)) in env {
        name.push("=");
        name.push(val);
        block.extend(wide(name)?);
    }
    block.push(0);
    Ok(block)
}
pub(super) struct Process {
    pub(super) job: Arc<OwnedHandle>,
    process: OwnedHandle,
    pub(super) input: Option<InputSink>,
    pub(super) readers: Vec<(File, EventKind)>,
}
impl Process {
    pub(super) fn launch(
        spec: &CommandSpec,
        dir: &std::path::Path,
        size: Option<TerminalSize>,
        session: bool,
    ) -> io::Result<Self> {
        let mut argv = spec.argv.clone();
        if argv.first().is_none_or(|s| s.is_empty() || s.contains('"')) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if argv[0] == "/bin/sh" || argv[0] == "/bin/bash" {
            if argv.len() != 1 || !session {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            argv = vec![
                "powershell.exe".into(),
                "-NoLogo".into(),
                "-NoProfile".into(),
            ];
        }
        let mut line = wide(argv.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" "))?;
        let cwd = wide(dir)?;
        let env = environment(spec)?;
        let (input, write) = pipe(true)?;
        let (output, read) = pipe(false)?;
        let (error, readerr) = pipe(false)?;
        let streams = [
            input.as_raw_handle(),
            output.as_raw_handle(),
            error.as_raw_handle(),
        ];
        let mut attrs = Attributes::new()?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = attrs.ptr();
        let mut pi = PROCESS_INFORMATION::default();
        let mut readers = vec![(read, EventKind::Stdout)];
        // SAFETY: the native handles remain live while referenced by startup and
        // attrs. Mutable, NUL-terminated buffers and a double-NUL-terminated
        // environment are valid until CreateProcessW returns. The child only
        // inherits the exact handle list, or no handles for ConPTY.
        unsafe {
            let raw = CreateJobObjectW(null(), null());
            if raw.is_null() {
                return Err(Error::last_os_error());
            }
            let job = OwnedHandle::from_raw_handle(raw);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            limits.BasicLimitInformation.ActiveProcessLimit = 256;
            ok(SetInformationJobObject(
                raw,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as _,
            ))?;
            ok(UpdateProcThreadAttribute(
                attrs.ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                (&raw const raw).cast(),
                size_of::<HANDLE>(),
                null_mut(),
                null(),
            ))?;
            let (inherit, flags, sink) = if let Some(size) = size {
                // An SCM service or a test runner may have redirected its
                // own streams. Exclude those handles from the pseudoconsole.
                startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
                startup.StartupInfo.hStdInput =
                    windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
                startup.StartupInfo.hStdOutput =
                    windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
                startup.StartupInfo.hStdError =
                    windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
                let mut pseudo = 0;
                let rc = CreatePseudoConsole(coord(size), streams[0], streams[1], 0, &mut pseudo);
                if rc < 0 {
                    return Err(Error::from_raw_os_error(rc));
                }
                let console = Arc::new(Console(pseudo));
                ok(UpdateProcThreadAttribute(
                    attrs.ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                    pseudo as *mut c_void,
                    size_of::<HPCON>(),
                    null_mut(),
                    null(),
                ))?;
                (
                    0,
                    0,
                    Some(InputSink::Terminal(Pty {
                        input: tokio::fs::File::from_std(write),
                        console,
                    })),
                )
            } else {
                ok(UpdateProcThreadAttribute(
                    attrs.ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    streams.as_ptr().cast(),
                    size_of_val(&streams),
                    null_mut(),
                    null(),
                ))?;
                startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
                startup.StartupInfo.hStdInput = streams[0];
                startup.StartupInfo.hStdOutput = streams[1];
                startup.StartupInfo.hStdError = streams[2];
                readers.push((readerr, EventKind::Stderr));
                (
                    1,
                    CREATE_NO_WINDOW,
                    session.then(|| InputSink::Pipe(Some(tokio::fs::File::from_std(write)))),
                )
            };
            ok(CreateProcessW(
                null(),
                line.as_mut_ptr(),
                null(),
                null(),
                inherit,
                flags | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                env.as_ptr().cast(),
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut pi,
            ))?;
            drop(OwnedHandle::from_raw_handle(pi.hThread));
            Ok(Self {
                job: Arc::new(job),
                process: OwnedHandle::from_raw_handle(pi.hProcess),
                input: sink,
                readers,
            })
        }
    }
    pub(super) fn result(&self) -> io::Result<Option<i32>> {
        let mut code = 0;
        // SAFETY: process is an owned process handle. Output is initialized on success.
        unsafe {
            match WaitForSingleObject(self.process.as_raw_handle(), 0) {
                WAIT_TIMEOUT => Ok(None),
                WAIT_OBJECT_0 => {
                    ok(GetExitCodeProcess(self.process.as_raw_handle(), &mut code))?;
                    Ok(Some(code as i32))
                }
                _ => Err(Error::last_os_error()),
            }
        }
    }
    pub(super) async fn collect(&self) -> bool {
        // SAFETY: job was created by this agent, is private and remains owned.
        if unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) } == 0 {
            return false;
        }
        for _ in 0..120 {
            let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            // SAFETY: the writable structure and byte length match the queried class.
            if unsafe {
                QueryInformationJobObject(
                    self.job.as_raw_handle(),
                    JobObjectBasicAccountingInformation,
                    (&raw mut info).cast(),
                    size_of_val(&info) as _,
                    null_mut(),
                )
            } == 0
            {
                return false;
            }
            if info.ActiveProcesses == 0 {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(25)).await
        }
        false
    }
}
#[test]
fn literal_arguments() {
    assert_eq!(quote(""), "\"\"");
    assert_eq!(quote("a b\\"), "\"a b\\\\\"");
    assert_eq!(quote("a\"b"), "\"a\\\"b\"");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn native_job_captures_exit_and_both_streams() {
        let tmp = tempfile::tempdir().unwrap();
        let command = CommandSpec::new(["whoami.exe", "/?"]);
        let mut job = Process::launch(&command, tmp.path(), None, false).unwrap();
        let readers: Vec<_> = job
            .readers
            .drain(..)
            .map(|(mut f, _)| {
                tokio::task::spawn_blocking(move || {
                    let mut data = Vec::new();
                    if let Err(e) = std::io::Read::read_to_end(&mut f, &mut data) {
                        assert_eq!(e.kind(), io::ErrorKind::BrokenPipe)
                    }
                    data.len()
                })
            })
            .collect();
        let exit = tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                if let Some(code) = job.result().unwrap() {
                    break code;
                }
                tokio::time::sleep(Duration::from_millis(25)).await
            }
        })
        .await
        .unwrap();
        assert_eq!(exit, 0);
        assert!(job.collect().await);
        let mut n = 0;
        for r in readers {
            n += r.await.unwrap()
        }
        assert!(n > 0)
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn conpty_input_resize_and_owned_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let command = CommandSpec::new(["cmd.exe", "/d", "/q"]);
        let mut job = Process::launch(
            &command,
            tmp.path(),
            Some(TerminalSize {
                rows: 20,
                columns: 80,
            }),
            true,
        )
        .unwrap();
        let mut reader = job.readers.pop().unwrap().0;
        let output = tokio::task::spawn_blocking(move || {
            let mut data = Vec::new();
            let _ = std::io::Read::read_to_end(&mut reader, &mut data);
            String::from_utf8_lossy(&data).into_owned()
        });
        let Some(InputSink::Terminal(pty)) = job.input.as_mut() else {
            panic!("missing terminal")
        };
        pty.resize(TerminalSize {
            rows: 25,
            columns: 100,
        })
        .unwrap();
        pty.write_all(b"set /a 12345+54321\rexit 17\r")
            .await
            .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Some(code) = job.result().unwrap() {
                    break code;
                }
                tokio::time::sleep(Duration::from_millis(20)).await
            }
        })
        .await;
        assert!(job.collect().await);
        drop(job);
        assert_eq!(result.unwrap(), 17);
        assert!(output.await.unwrap().contains("66666"));
    }
}
