use std::{error::Error, io, path::Path};
use zeroize::Zeroizing;

pub(crate) fn bootstrap_token(
    inline: Option<String>,
    file: Option<&Path>,
    systemd: Option<&str>,
) -> Result<Zeroizing<String>, Box<dyn Error>> {
    let bytes = match (inline, file, systemd) {
        (Some(token), None, None) => return Ok(Zeroizing::new(token)),
        (None, Some(path), None) => goldenhoop_credentials::read_private_config(path)?,
        (None, None, Some(name)) => systemd_credential(name)?,
        _ => return Err("configure exactly one API bootstrap credential".into()),
    };
    if bytes.len() > 514 {
        return Err("API token file exceeds the supported size".into());
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| "invalid API token file")?;
    let token = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    Ok(Zeroizing::new(token.to_owned()))
}

#[cfg(target_os = "linux")]
fn systemd_credential(name: &str) -> io::Result<Zeroizing<Vec<u8>>> {
    use std::{
        ffi::CString,
        fs::{File, OpenOptions},
        io::Read,
        mem::MaybeUninit,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::fs::{MetadataExt, OpenOptionsExt},
        },
        path::PathBuf,
    };
    let unsafe_credential = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "systemd credential is unavailable or unsafe",
        )
    };
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(unsafe_credential());
    }
    let path = std::env::var_os("CREDENTIALS_DIRECTORY")
        .map(PathBuf::from)
        .ok_or_else(unsafe_credential)?;
    if path.parent() != Some(Path::new("/run/credentials")) || path.file_name().is_none() {
        return Err(unsafe_credential());
    }
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let dir = directory.metadata()?;
    let uid = unsafe { libc::geteuid() };
    let mut storage = MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::fstatvfs(directory.as_raw_fd(), storage.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let storage = unsafe { storage.assume_init() };
    // The group class can carry systemd's ACL for the service user. Its
    // read-only mount and absence of access for other users are required.
    if (dir.uid() != 0 && dir.uid() != uid)
        || dir.mode() & 0o027 != 0
        || storage.f_flag & libc::ST_RDONLY == 0
    {
        return Err(unsafe_credential());
    }
    let name = CString::new(name).map_err(|_| unsafe_credential())?;
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.dev() != dir.dev()
        || metadata.len() > 514
        || (metadata.uid() != 0 && metadata.uid() != uid)
        || metadata.mode() & 0o337 != 0
    {
        return Err(unsafe_credential());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(515).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(not(target_os = "linux"))]
fn systemd_credential(_: &str) -> io::Result<Zeroizing<Vec<u8>>> {
    Err(io::Error::other("systemd credentials require Linux"))
}

pub(crate) struct Readiness {
    #[cfg(target_os = "linux")]
    socket: Option<std::os::unix::net::UnixDatagram>,
}

impl Readiness {
    pub(crate) fn open(enabled: bool) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            use std::{
                env,
                os::{
                    linux::net::SocketAddrExt,
                    unix::net::{SocketAddr, UnixDatagram},
                },
                time::Duration,
            };
            if !enabled {
                return Ok(Self { socket: None });
            }
            let name = env::var_os("NOTIFY_SOCKET")
                .ok_or_else(|| io::Error::other("systemd notification socket is required"))?;
            let name_bytes = name.as_encoded_bytes();
            let address = if let Some(abstract_name) = name_bytes.strip_prefix(b"@") {
                SocketAddr::from_abstract_name(abstract_name)?
            } else if name_bytes.starts_with(b"/") {
                SocketAddr::from_pathname(Path::new(&name))?
            } else {
                return Err(io::Error::other("invalid systemd notification address"));
            };
            let socket = UnixDatagram::unbound()?;
            socket.connect_addr(&address)?;
            socket.set_write_timeout(Some(Duration::from_secs(5)))?;
            Ok(Self {
                socket: Some(socket),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            if enabled {
                return Err(io::Error::other("systemd readiness requires Linux"));
            }
            Ok(Self {})
        }
    }

    pub(crate) fn publish(self) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        if let Some(socket) = self.socket {
            const READY: &[u8] = b"READY=1";
            if socket.send(READY)? != READY.len() {
                return Err(io::Error::other(
                    "could not send complete systemd readiness",
                ));
            }
        }
        Ok(())
    }
}
