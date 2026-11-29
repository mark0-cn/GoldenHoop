//! Root-owned per-command cgroup2 membership. This mode is explicitly enabled
//! by guest-init; an unavailable interface never falls back to UID-wide kills.
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString},
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use tokio::process::Child;
use uuid::Uuid;

const WORKLOADS: &str = "/sys/fs/cgroup/goldenhoop/workloads";
const LIMIT: Duration = Duration::from_secs(3);

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity(u64, u64);

fn directory_identity(file: &File) -> io::Result<Identity> {
    let metadata = file.metadata()?;
    if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
        return Err(invalid(
            "task group must be a protected root-owned directory",
        ));
    }
    let mut filesystem = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the live directory descriptor and output structure remain valid.
    if unsafe { libc::fstatfs(file.as_raw_fd(), filesystem.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstatfs initialized the complete output structure on success.
    let filesystem = unsafe { filesystem.assume_init() };
    if i128::from(filesystem.f_type) != i128::from(libc::CGROUP2_SUPER_MAGIC) {
        return Err(invalid(
            "task ownership requires the actual cgroup2 filesystem",
        ));
    }
    Ok(Identity(metadata.dev(), metadata.ino()))
}

fn open_at(directory: &File, name: &CStr, flags: libc::c_int) -> io::Result<File> {
    // SAFETY: the descriptor and NUL-terminated single-component name are live.
    let descriptor = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if descriptor < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a fresh descriptor whose sole owner is this File.
    Ok(unsafe { File::from_raw_fd(descriptor) })
}

fn bounded(file: File) -> io::Result<String> {
    let mut text = String::new();
    file.take(65537).read_to_string(&mut text)?;
    if text.len() > 65536 {
        return Err(invalid("task ownership observation exceeds its bound"));
    }
    Ok(text)
}

fn event(text: &str, wanted: &str) -> io::Result<bool> {
    let mut found = None;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        if fields.next() == Some(wanted) {
            let value = match (fields.next(), fields.next()) {
                (Some("0"), None) => false,
                (Some("1"), None) => true,
                _ => return Err(invalid("invalid task group event")),
            };
            if found.replace(value).is_some() {
                return Err(invalid("ambiguous task group event"));
            }
        }
    }
    found.ok_or_else(|| invalid("required task group event is unavailable"))
}

struct Root {
    path: PathBuf,
    directory: File,
    identity: Identity,
}
impl Root {
    fn verify(&self) -> io::Result<()> {
        let observed = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&self.path)?;
        if directory_identity(&observed)? != self.identity
            || directory_identity(&self.directory)? != self.identity
            || self.path.canonicalize()? != self.path
        {
            return Err(invalid("original task parent directory changed"));
        }
        Ok(())
    }
}

pub(super) struct TaskGroups(Arc<Root>);
impl TaskGroups {
    pub(super) async fn guest() -> io::Result<Self> {
        let groups = Self::at(Path::new(WORKLOADS))?;
        // An actual empty group exercises kill/events/removal before accepting
        // command requests. A directory or missing kernel support cannot pass.
        groups.create(Uuid::new_v4())?.collect(None).await?;
        Ok(groups)
    }

    fn at(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() || path.canonicalize()? != path {
            return Err(invalid(
                "task parent must be an unredirected absolute directory",
            ));
        }
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        let identity = directory_identity(&directory)?;
        if bounded(open_at(&directory, c"cgroup.type", libc::O_RDONLY)?)?.trim() != "domain"
            || !bounded(open_at(
                &directory,
                c"cgroup.subtree_control",
                libc::O_RDONLY,
            )?)?
            .trim()
            .is_empty()
        {
            return Err(invalid(
                "task parent requires a membership-only domain hierarchy",
            ));
        }
        Ok(Self(Arc::new(Root {
            path: path.into(),
            directory,
            identity,
        })))
    }

    pub(super) fn create(&self, id: Uuid) -> io::Result<TaskGroup> {
        if id.is_nil() {
            return Err(invalid("task identity cannot be nil"));
        }
        self.0.verify()?;
        let name = CString::new(format!("task-{}", id.simple())).expect("UUID task name");
        // SAFETY: the verified parent and literal single-component name are live.
        if unsafe { libc::mkdirat(self.0.directory.as_raw_fd(), name.as_ptr(), 0o755) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // A failed post-mkdir acquisition is unconfirmed cleanup. The agent
        // reports Unknown and requires whole-sandbox collection, never adoption.
        let directory = open_at(&self.0.directory, &name, libc::O_RDONLY | libc::O_DIRECTORY)?;
        let identity = directory_identity(&directory)?;
        Ok(TaskGroup {
            root: self.0.clone(),
            name,
            directory,
            identity,
            removed: false,
        })
    }
}

pub(super) struct TaskGroup {
    root: Arc<Root>,
    name: CString,
    directory: File,
    identity: Identity,
    removed: bool,
}
impl TaskGroup {
    fn verify(&self) -> io::Result<()> {
        self.root.verify()?;
        let observed = open_at(
            &self.root.directory,
            &self.name,
            libc::O_RDONLY | libc::O_DIRECTORY,
        )?;
        if self.removed
            || directory_identity(&observed)? != self.identity
            || directory_identity(&self.directory)? != self.identity
        {
            return Err(invalid("original command task group changed"));
        }
        Ok(())
    }

    fn file(&self, name: &CStr, flags: libc::c_int) -> io::Result<File> {
        self.verify()?;
        let file = open_at(&self.directory, name, flags)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
            return Err(invalid("task control file ownership differs"));
        }
        Ok(file)
    }

    pub(super) fn join_file(&self) -> io::Result<File> {
        self.file(c"cgroup.procs", libc::O_WRONLY)
    }

    fn write(&self, name: &CStr, value: &[u8]) -> io::Result<()> {
        self.file(name, libc::O_WRONLY)?.write_all(value)
    }

    fn events(&self) -> io::Result<String> {
        bounded(self.file(c"cgroup.events", libc::O_RDONLY)?)
    }

    fn remove(&mut self) -> io::Result<()> {
        self.verify()?;
        // SAFETY: only the bound, empty original directory is removed relative
        // to its still-verified parent. No recursive removal or path traversal.
        if unsafe {
            libc::unlinkat(
                self.root.directory.as_raw_fd(),
                self.name.as_ptr(),
                libc::AT_REMOVEDIR,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        match open_at(
            &self.root.directory,
            &self.name,
            libc::O_RDONLY | libc::O_DIRECTORY,
        ) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(invalid("original task directory absence is unconfirmed")),
        }
        // kernfs getattr reports subdirectories+2 even through a removed
        // directory descriptor. Verify the original kernel interface is gone
        // as well as the name, rather than applying regular-filesystem nlink.
        match open_at(&self.directory, c"cgroup.events", libc::O_RDONLY) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            _ => {
                return Err(invalid(
                    "original task kernel interface absence is unconfirmed",
                ));
            }
        }
        self.removed = true;
        Ok(())
    }

    pub(super) async fn collect(&mut self, child: Option<&mut Child>) -> io::Result<()> {
        self.write(c"cgroup.freeze", b"1")?;
        let deadline = tokio::time::Instant::now() + LIMIT;
        while !event(&self.events()?, "frozen")? {
            if tokio::time::Instant::now() >= deadline {
                return Err(invalid("task freeze remains unconfirmed"));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The frozen membership cannot fork user descendants while identities
        // are observed. Kernel cgroup.kill also covers concurrent migrations.
        let mut members = BTreeMap::new();
        for line in bounded(self.file(c"cgroup.procs", libc::O_RDONLY)?)?.lines() {
            let pid: u32 = line
                .parse()
                .map_err(|_| invalid("invalid task process identity"))?;
            if let Some(start) = process_start(pid)? {
                members.insert(pid, start);
            }
        }
        self.write(c"cgroup.kill", b"1")?;
        if let Some(child) = child {
            tokio::time::timeout(LIMIT, child.wait())
                .await
                .map_err(|_| invalid("original command child reap remains unconfirmed"))??;
        }
        let deadline = tokio::time::Instant::now() + LIMIT;
        loop {
            let mut present = false;
            for (&pid, &start) in &members {
                present |= process_start(pid)? == Some(start);
            }
            if !event(&self.events()?, "populated")?
                && !present
                && bounded(self.file(c"cgroup.procs", libc::O_RDONLY)?)?
                    .trim()
                    .is_empty()
            {
                return self.remove();
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(invalid(
                    "original task processes or directory collection remains unconfirmed",
                ));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

impl Drop for TaskGroup {
    fn drop(&mut self) {
        if !self.removed {
            // Best effort for cancellation/unwinding. Only collect() can supply
            // a positive cleanup result; Drop cannot turn Unknown into Complete.
            let _ = self.write(c"cgroup.kill", b"1");
            if self
                .events()
                .is_ok_and(|value| matches!(event(&value, "populated"), Ok(false)))
            {
                let _ = self.remove();
            }
        }
    }
}

fn process_start(pid: u32) -> io::Result<Option<u64>> {
    if pid == 0 {
        return Err(invalid("invalid task process identity"));
    }
    let file = match File::open(format!("/proc/{pid}/stat")) {
        Ok(file) => file,
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                || error.raw_os_error() == Some(libc::ESRCH) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let text = bounded(file)?;
    let fields = text
        .rsplit_once(')')
        .ok_or_else(|| invalid("invalid task process stat"))?
        .1;
    let start = fields
        .split_whitespace()
        .nth(19)
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| invalid("missing task process start identity"))?;
    Ok(Some(start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_require_one_unambiguous_binary_value() {
        assert!(event("populated 0\nfrozen 1\n", "frozen").unwrap());
        assert!(!event("populated 0\nfrozen 1\n", "populated").unwrap());
        for value in [
            "",
            "populated 2",
            "populated 0\npopulated 1",
            "populated 0 extra",
        ] {
            assert!(event(value, "populated").is_err());
        }
    }

    #[test]
    fn ordinary_directories_and_redirects_cannot_supply_task_authority() {
        let temp = tempfile::tempdir().unwrap();
        assert!(TaskGroups::at(temp.path()).is_err());
        let redirected = temp.path().join("redirect");
        std::os::unix::fs::symlink(temp.path(), &redirected).unwrap();
        assert!(TaskGroups::at(&redirected).is_err());
        assert!(process_start(0).is_err());
        assert!(process_start(std::process::id()).unwrap().is_some());
    }
}
