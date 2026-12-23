//! One unprivileged libvirt connection per request. A guest transfer uses
//! the same domain handle throughout, including read-back and close. Neither
//! file contents nor monitor requests pass through a command interpreter.
use super::*;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::ptr::{self, NonNull};

type Handle = *mut c_void;
type Release = unsafe extern "C" fn(Handle) -> c_int;
type Agent = unsafe extern "C" fn(Handle, *const c_char, c_int, c_uint) -> *mut c_char;
type Monitor = unsafe extern "C" fn(Handle, *const c_char, *mut *mut c_char, c_uint) -> c_int;
type MonitorFiles = unsafe extern "C" fn(
    Handle,
    *const c_char,
    c_uint,
    *mut c_int,
    *mut c_uint,
    *mut *mut c_int,
    *mut *mut c_char,
    c_uint,
) -> c_int;

// The dependency is specific to the dedicated amd64 launcher node. Keeping
// it runtime-loaded means neither controller images nor builds require it.
struct Library(NonNull<c_void>);
impl Library {
    fn open() -> Result<Self> {
        // SAFETY: this is an absolute, immutable system library path. Keep
        // its code resident for process lifetime for libvirt's own threads.
        NonNull::new(unsafe {
            libc::dlopen(
                c"/usr/lib/x86_64-linux-gnu/libvirt-qemu.so.0".as_ptr(),
                libc::RTLD_NOW | libc::RTLD_LOCAL | libc::RTLD_NODELETE,
            )
        })
        .map(Self)
        .ok_or(UNAVAILABLE)
    }
    fn get(&self, name: &CStr) -> Result<NonNull<c_void>> {
        // SAFETY: the handle remains live, and name is a C string.
        NonNull::new(unsafe { libc::dlsym(self.0.as_ptr(), name.as_ptr()) }).ok_or(UNAVAILABLE)
    }
}
impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: exactly one reference obtained by Library::open.
        unsafe {
            libc::dlclose(self.0.as_ptr());
        }
    }
}

macro_rules! symbol {
    ($lib:ident,$name:literal,$signature:ty) => {{
        let ptr = $lib.get($name)?;
        // SAFETY: each binding uses the corresponding public libvirt.h or
        // libvirt-qemu.h signature. This Linux target uses POSIX dlsym.
        unsafe { std::mem::transmute::<*mut c_void, $signature>(ptr.as_ptr()) }
    }};
}

struct Object(NonNull<c_void>, Release);
impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: each live object holds exactly one reference paired with
        // its release API. Fields drop in domain, connection, library order.
        unsafe {
            (self.1)(self.0.as_ptr());
        }
    }
}
pub(super) struct Machine {
    domain: Object,
    _connection: Object,
    _library: Library,
    monitor: Monitor,
    monitor_files: Option<MonitorFiles>,
    agent: Agent,
}

impl Machine {
    pub(super) fn open(name: &str) -> Result<Self> {
        // SAFETY: this single-threaded helper processes one connection. No
        // libraries have been initialized. Clear all groups and all three
        // IDs before loading libvirt or opening anything in the launcher.
        let dropped = unsafe {
            libc::setgroups(0, ptr::null()) == 0
                && libc::setresgid(107, 107, 107) == 0
                && libc::setresuid(107, 107, 107) == 0
                && libc::geteuid() == 107
                && libc::getegid() == 107
        };
        if !dropped {
            return Err(UNAVAILABLE);
        }
        let name = CString::new(name).map_err(|_| INVALID)?;
        let lib = Library::open()?;
        let connect = symbol!(
            lib,
            c"virConnectOpen",
            unsafe extern "C" fn(*const c_char) -> Handle
        );
        let close = symbol!(lib, c"virConnectClose", Release);
        let count = symbol!(
            lib,
            c"virConnectNumOfDomains",
            unsafe extern "C" fn(Handle) -> c_int
        );
        let lookup = symbol!(
            lib,
            c"virDomainLookupByName",
            unsafe extern "C" fn(Handle, *const c_char) -> Handle
        );
        let free = symbol!(lib, c"virDomainFree", Release);
        let agent = symbol!(lib, c"virDomainQemuAgentCommand", Agent);
        let monitor = symbol!(lib, c"virDomainQemuMonitorCommand", Monitor);
        let monitor_files = lib
            .get(c"virDomainQemuMonitorCommandWithFiles")
            .ok()
            .map(|sym| {
                // SAFETY: libvirt-qemu.h defines this exact ABI since 8.2.
                // The handle outlives the machine and its monitor connections.
                unsafe { std::mem::transmute::<*mut c_void, MonitorFiles>(sym.as_ptr()) }
            });
        // SAFETY: the fixed URI is NUL-terminated. The process has already
        // changed directory to the verified and locked runtime directory.
        let raw = unsafe { connect(c"qemu+unix:///session?socket=./virtqemud-sock".as_ptr()) };
        let connection = Object(NonNull::new(raw).ok_or(UNAVAILABLE)?, close);
        // SAFETY: connection owns a non-null, live virConnectPtr.
        if unsafe { count(raw) } != 1 {
            return Err(IDENTITY);
        }
        // SAFETY: name is built only from the configured namespace and UUID.
        // The connection outlives the returned domain.
        let domain = unsafe { lookup(raw, name.as_ptr()) };
        Ok(Self {
            domain: Object(NonNull::new(domain).ok_or(IDENTITY)?, free),
            _connection: connection,
            _library: lib,
            agent,
            monitor,
            monitor_files,
        })
    }

    fn send(
        &self,
        verb: &'static str,
        args: Option<Value>,
        guest: bool,
        file: Option<&File>,
    ) -> Result<Value> {
        let mut cmd = json!({"execute":verb});
        if let Some(args) = args {
            cmd["arguments"] = args
        }
        let command = CString::new(cmd.to_string()).map_err(|_| INVALID)?;
        let mut result = ptr::null_mut();
        let error = if guest { AGENT } else { FAILED };
        let domain = self.domain.0.as_ptr();
        // SAFETY: the domain and command are live for each synchronous
        // call. The result slot is writable. Flags 0 request JSON replies.
        unsafe {
            if let Some(f) = file {
                let send = self.monitor_files.ok_or(UNSUPPORTED)?;
                let mut fd = f.as_raw_fd();
                if send(
                    domain,
                    command.as_ptr(),
                    1,
                    &mut fd,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut result,
                    0,
                ) != 0
                {
                    return Err(error);
                }
            } else if guest {
                result = (self.agent)(domain, command.as_ptr(), 15, 0)
            } else if (self.monitor)(domain, command.as_ptr(), &mut result, 0) != 0 {
                return Err(error);
            }
        }
        let output = NonNull::new(result).ok_or(error)?;
        // SAFETY: both APIs return a caller-owned NUL-terminated string on
        // success. Decode to an owned value before freeing with libc once.
        let decoded = unsafe {
            let bytes = CStr::from_ptr(output.as_ptr()).to_bytes();
            let val = if bytes.len() <= 2 << 20 {
                serde_json::from_slice::<Value>(bytes).ok()
            } else {
                None
            };
            libc::free(output.as_ptr().cast());
            val
        };
        decoded
            .and_then(|mut v| v.as_object_mut()?.remove("return"))
            .ok_or(error)
    }
    pub(super) fn monitor(&self, operation: &'static str, args: Option<Value>) -> Result<Value> {
        self.send(operation, args, false, None)
    }
    pub(super) fn guest(&self, operation: &'static str, args: Option<Value>) -> Result<Value> {
        self.send(operation, args, true, None)
    }
    pub(super) fn pass_file(&self, file: &File, serial: Uuid) -> Result<u64> {
        let info = self.send(
            "add-fd",
            Some(json!({"opaque":format!("gh-storage-{serial}")})),
            false,
            Some(file),
        )?;
        info["fdset-id"].as_u64().ok_or(FAILED)
    }
}
