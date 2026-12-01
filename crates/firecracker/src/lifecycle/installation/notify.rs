//! systemd owns the descriptor after the sender exits. The notification
//! barrier orders delivery; only the next invocation proves retention.

use super::{FD_NAME, Result, invalid, syscall};
use std::{
    env, io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixDatagram},
    },
    time::Duration,
};

pub(super) struct Store(UnixDatagram);

impl Store {
    pub(super) fn connect() -> Result<Self> {
        let invocation = env::var("INVOCATION_ID").unwrap_or_default();
        if env::var("FDSTORE").as_deref() != Ok("1")
            || invocation.len() != 32
            || !invocation.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(invalid(
                "native installation requires a systemd unit with one descriptor store slot",
            )
            .into());
        }
        let address = env::var("NOTIFY_SOCKET").unwrap_or_default();
        let address = if let Some(name) = address.strip_prefix('@') {
            if !name.starts_with("/org/freedesktop/systemd") {
                return Err(invalid("unexpected systemd notification address").into());
            }
            SocketAddr::from_abstract_name(name.as_bytes())?
        } else {
            if !address.starts_with("/run/systemd/") {
                return Err(invalid("unexpected systemd notification path").into());
            }
            SocketAddr::from_pathname(address)?
        };
        let socket = UnixDatagram::unbound()?;
        socket.connect_addr(&address)?;
        socket.set_write_timeout(Some(Duration::from_secs(5)))?;
        Ok(Self(socket))
    }

    pub(super) fn retain(&self, file: &std::fs::File) -> Result<()> {
        self.with_descriptor(
            format!("FDSTORE=1\nFDNAME={FD_NAME}\nFDPOLL=0").as_bytes(),
            file.as_raw_fd(),
        )?;
        self.barrier()
    }

    pub(super) fn release(&self) -> Result<()> {
        let message = format!("FDSTOREREMOVE=1\nFDNAME={FD_NAME}");
        if self.0.send(message.as_bytes())? != message.len() {
            return Err(invalid("systemd descriptor release notification was incomplete").into());
        }
        self.barrier()
    }

    fn barrier(&self) -> Result<()> {
        let mut pipe = [-1; 2];
        syscall(unsafe { libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC) })?;
        let read = unsafe { OwnedFd::from_raw_fd(pipe[0]) };
        let write = unsafe { OwnedFd::from_raw_fd(pipe[1]) };
        self.with_descriptor(b"BARRIER=1", write.as_raw_fd())?;
        drop(write);
        let mut event = libc::pollfd {
            fd: read.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        match unsafe { libc::poll(&mut event, 1, 5_000) } {
            1 if event.revents & libc::POLLHUP != 0 => Ok(()),
            -1 => Err(io::Error::last_os_error().into()),
            _ => Err(invalid("systemd did not confirm notification delivery").into()),
        }
    }

    fn with_descriptor(&self, body: &[u8], descriptor: libc::c_int) -> io::Result<()> {
        // A cmsghdr array gives the ancillary buffer ABI alignment on both
        // glibc and musl. All pointers are live until the datagram is queued.
        let mut buffer: [libc::cmsghdr; 4] = unsafe { std::mem::zeroed() };
        let mut data = libc::iovec {
            iov_base: body.as_ptr().cast_mut().cast(),
            iov_len: body.len(),
        };
        let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
        message.msg_iov = &mut data;
        message.msg_iovlen = 1;
        message.msg_control = buffer.as_mut_ptr().cast();
        const FD_BYTES: u32 = std::mem::size_of::<libc::c_int>() as u32;
        let length = unsafe { libc::CMSG_SPACE(FD_BYTES) };
        if std::mem::size_of_val(&buffer) < length as usize {
            return Err(invalid(
                "systemd descriptor notification exceeds its buffer",
            ));
        }
        message.msg_controllen = length as _;
        let header = unsafe { libc::CMSG_FIRSTHDR(&message) };
        if header.is_null() {
            return Err(invalid("systemd descriptor notification header is absent"));
        }
        unsafe {
            (*header).cmsg_len = libc::CMSG_LEN(FD_BYTES) as _;
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            libc::CMSG_DATA(header)
                .cast::<libc::c_int>()
                .write_unaligned(descriptor);
        }
        let sent = unsafe { libc::sendmsg(self.0.as_raw_fd(), &message, libc::MSG_NOSIGNAL) };
        if sent < 0 {
            Err(io::Error::last_os_error())
        } else if sent as usize != body.len() {
            Err(invalid("systemd descriptor notification was incomplete"))
        } else {
            Ok(())
        }
    }
}
