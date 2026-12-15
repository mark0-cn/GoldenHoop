use std::{io, process::Stdio};

use goldenhoop_protocol::TerminalSize;
use tokio::process::{Child, Command};

use super::{WORKLOAD_UID, tasks::TaskGroup, terminal::Pty};
use std::os::fd::AsRawFd;

pub(super) fn install_guest_task_limit(limit: u32) -> io::Result<()> {
    if !(64..=32_768).contains(&limit) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid guest task limit",
        ));
    }
    let desired = libc::rlim_t::from(limit);
    let mut current = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: current is writable and both calls affect or read only this process.
    if unsafe { libc::getrlimit(libc::RLIMIT_NPROC, &mut current) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if desired > current.rlim_cur || desired > current.rlim_max {
        return Err(io::Error::other(
            "existing guest task limit cannot be raised",
        ));
    }
    let exact = libc::rlimit {
        rlim_cur: desired,
        rlim_max: desired,
    };
    // SAFETY: exact is initialized and the operation can only lower process limits.
    if unsafe { libc::setrlimit(libc::RLIMIT_NPROC, &exact) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: current remains writable.
    if unsafe { libc::getrlimit(libc::RLIMIT_NPROC, &mut current) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if current.rlim_cur != desired || current.rlim_max != desired {
        return Err(io::Error::other(
            "hard guest task limit could not be confirmed",
        ));
    }
    Ok(())
}

pub(super) fn spawn(
    command: &mut Command,
    terminal: Option<TerminalSize>,
    interactive: bool,
    task: Option<&TaskGroup>,
    uid: u32,
) -> io::Result<(Child, Option<Pty>)> {
    let membership = task.map(TaskGroup::join_file).transpose()?;
    let membership_fd = membership.as_ref().map(AsRawFd::as_raw_fd);
    let pty = if let Some(size) = terminal {
        let (master, slave) = Pty::open(size)?;
        command
            .stdin(slave.try_clone()?)
            .stdout(slave.try_clone()?)
            .stderr(slave);
        command.env("TERM", "xterm-256color");
        Some(master)
    } else {
        command.stdin(if interactive {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        None
    };
    let has_terminal = pty.is_some();
    // SAFETY: the child hook calls only async-signal-safe libc functions, without allocation.
    unsafe {
        command.pre_exec(move || {
            if let Some(descriptor) = membership_fd {
                // Join the original root-owned task before privilege drop or
                // user code. The inherited descriptor closes on successful exec.
                if libc::write(descriptor, b"0".as_ptr().cast(), 1) != 1 {
                    return Err(io::Error::last_os_error());
                }
            }
            if has_terminal && (libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY, 0) == -1) {
                return Err(io::Error::last_os_error());
            }
            if libc::setgroups(0, std::ptr::null()) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::setgid(WORKLOAD_UID) != 0 || libc::setuid(uid) != 0 {
                return Err(io::Error::last_os_error());
            }
            libc::umask(0o002);
            Ok(())
        });
    }
    let child = command.spawn()?;
    drop(membership);
    Ok((child, pty))
}
