//! Firecracker creates snapshot files as its jail UID. A restored jail keeps
//! its top level root-owned to protect the read-only VM state and memory.
use super::*;

pub(crate) struct CaptureOutput {
    jail: File,
    directory: File,
    name: String,
}

impl Root {
    pub(crate) fn capture_output(&self, capture: Uuid, uid: u32) -> Result<CaptureOutput> {
        self.verify()?;
        if capture.is_nil() || uid == 0 {
            return Err(invalid("snapshot needs a capture ID and unprivileged VMM UID").into());
        }
        let jail = self.open_jail()?;
        let name = format!("ghcp-{}", capture.simple());
        for suffix in ["state", "memory"] {
            match child(&jail, OsStr::new(&format!("{name}-{suffix}")), libc::O_PATH) {
                Err(e)
                    if e.downcast_ref::<io::Error>()
                        .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) => {}
                Err(e) => return Err(e),
                Ok(_) => return Err(invalid("original snapshot output is already occupied").into()),
            }
        }
        let c_name = CString::new(name.as_bytes())?;
        // Create and chown only in the private, receipt-verified VM root.
        // The VMM cannot substitute an inode before we grant ownership.
        if unsafe { libc::mkdirat(self.directory.as_raw_fd(), c_name.as_ptr(), 0o700) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        let directory = child(
            &self.directory,
            OsStr::new(&name),
            libc::O_RDONLY | libc::O_DIRECTORY,
        )?;
        if unsafe { libc::fchown(directory.as_raw_fd(), uid, uid) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        let metadata = directory.metadata()?;
        if metadata.uid() != uid || metadata.gid() != uid || metadata.mode() & 0o7777 != 0o700 {
            return Err(invalid("snapshot output ownership or permissions differ").into());
        }
        // Never adopt an occupied name (including a symlink). A crash leaves
        // only VM-owned descendants for the existing FD-based VM collector.
        if unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                self.directory.as_raw_fd(),
                c_name.as_ptr(),
                jail.as_raw_fd(),
                c_name.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        } != 0
        {
            return Err(io::Error::last_os_error().into());
        }
        let output = CaptureOutput {
            jail,
            directory,
            name,
        };
        output.verify()?;
        Ok(output)
    }
}

impl CaptureOutput {
    pub(crate) fn paths(&self) -> (String, String) {
        (
            format!("/{}/state", self.name),
            format!("/{}/memory", self.name),
        )
    }
    pub(crate) fn files(&self) -> Result<(File, File)> {
        self.verify()?;
        let open = |name: &str| {
            child(
                &self.directory,
                OsStr::new(name),
                libc::O_RDONLY | libc::O_NONBLOCK,
            )
        };
        Ok((open("state")?, open("memory")?))
    }
    fn verify(&self) -> Result<()> {
        let current = child(
            &self.jail,
            OsStr::new(&self.name),
            libc::O_RDONLY | libc::O_DIRECTORY,
        )?;
        if !same(&current.metadata()?, &self.directory.metadata()?) {
            return Err(invalid("snapshot output directory was replaced").into());
        }
        Ok(())
    }
}
