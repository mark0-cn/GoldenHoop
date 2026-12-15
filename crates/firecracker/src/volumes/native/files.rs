//! Local kernel identities and descriptor-relative ownership. Metadata is
//! partitioned so the existing per-directory atomic recovery bound stays useful.
use super::*;
use std::{
    ffi::{CStr, CString},
    os::fd::FromRawFd,
    time::UNIX_EPOCH,
};

const ROOT: &CStr = c"user.goldenhoop.volume.store.v1";
const SHARD: &CStr = c"user.goldenhoop.volume.shard.v1";
const DISK: &CStr = c"user.goldenhoop.volume.backing.v1";

#[derive(Clone, Copy, PartialEq, Eq)]
enum RootRole {
    Volume,
    Snapshot,
}
impl RootRole {
    fn root(self) -> &'static CStr {
        match self {
            Self::Volume => ROOT,
            Self::Snapshot => c"user.goldenhoop.volume-snapshot.store.v1",
        }
    }
    fn shard(self) -> &'static CStr {
        match self {
            Self::Volume => SHARD,
            Self::Snapshot => c"user.goldenhoop.volume-snapshot.shard.v1",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Volume => "native-volumes",
            Self::Snapshot => "native-volume-snapshots",
        }
    }
    fn allows(self, format: u16) -> bool {
        match self {
            Self::Volume => matches!(format, 1 | 2),
            Self::Snapshot => format == 1,
        }
    }
}

impl BackingIdentity {
    pub(super) fn of(file: &File) -> Result<Self> {
        let metadata = file.metadata()?;
        let birth = metadata.created()?.duration_since(UNIX_EPOCH)?;
        if metadata.ino() == 0 {
            return Err(invalid("native volume inode identity absent").into());
        }
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            birth_seconds: birth.as_secs(),
            birth_nanoseconds: birth.subsec_nanos(),
        })
    }
}
fn component(name: &str) -> Result<CString> {
    if name.is_empty()
        || name.len() > 128
        || name == "."
        || name == ".."
        || name
            .bytes()
            .any(|v| v == b'/' || v == b'\\' || v.is_ascii_control())
    {
        return Err(invalid("invalid native volume store component").into());
    }
    Ok(CString::new(name)?)
}
fn open_child(parent: &File, name: &str, flags: i32) -> Result<Option<File>> {
    let raw = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            component(name)?.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        )
    };
    if raw < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(error.into());
    }
    Ok(Some(unsafe { File::from_raw_fd(raw) }))
}
fn trusted_metadata(file: &File) -> Result<()> {
    let m = file.metadata()?;
    if !m.is_file()
        || m.uid() != 0
        || m.gid() != 0
        || m.mode() & 0o7777 != 0o600
        || m.nlink() != 1
        || m.len() > 65536
    {
        return Err(invalid("native volume metadata ownership or type differs").into());
    }
    Ok(())
}
pub(super) fn attribute<T: serde::de::DeserializeOwned>(file: &File, name: &CStr) -> Result<T> {
    let mut bytes = vec![0u8; 16384];
    let count = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            name.as_ptr(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
        )
    };
    if count < 0 {
        return Err(io::Error::last_os_error().into());
    }
    if count == 0 || count as usize >= bytes.len() {
        return Err(invalid("native volume object receipt exceeds bound").into());
    }
    Ok(serde_json::from_slice(&bytes[..count as usize])?)
}
pub(super) fn attach(file: &File, name: &CStr, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > 16384 {
        return Err(invalid("native volume object receipt exceeds bound").into());
    }
    if unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            name.as_ptr(),
            bytes.as_ptr().cast(),
            bytes.len(),
            libc::XATTR_CREATE,
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    file.sync_all()?;
    Ok(())
}
fn directory(parent: &File, name: &str) -> Result<File> {
    let file = open_child(parent, name, libc::O_RDONLY | libc::O_DIRECTORY)?
        .ok_or_else(|| invalid("native volume directory absent"))?;
    let metadata = file.metadata()?;
    if !metadata.is_dir()
        || metadata.uid() != 0
        || metadata.gid() != 0
        || metadata.mode() & 0o7777 != 0o700
    {
        return Err(invalid("native volume directory ownership differs").into());
    }
    Ok(file)
}
fn parent(path: &Path) -> Result<File> {
    if unsafe { libc::geteuid() } != 0
        || !path.is_absolute()
        || path.components().any(|v| {
            matches!(
                v,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
    {
        return Err(invalid("native volume store requires a trusted root absolute path").into());
    }
    let ancestor = path
        .parent()
        .ok_or_else(|| invalid("native volume store parent absent"))?;
    if std::fs::canonicalize(ancestor)? != ancestor {
        return Err(invalid("native volume store ancestry redirects").into());
    }
    for value in ancestor.ancestors() {
        let m = std::fs::symlink_metadata(value)?;
        if !m.is_dir() || m.uid() != 0 || m.mode() & 0o022 != 0 {
            return Err(invalid("native volume store ancestry is untrusted").into());
        }
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(ancestor)?;
    let mut filesystem = std::mem::MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::fstatfs(file.as_raw_fd(), filesystem.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    if ![0xef53, 0x58465342, 0x9123683e, 0x794c7630]
        .contains(&i128::from(unsafe { filesystem.assume_init() }.f_type))
    {
        return Err(invalid(
            "native volume store requires supported local persistent disk storage",
        )
        .into());
    }
    Ok(file)
}
fn lock(file: &File, exclusive: bool) -> Result<()> {
    let result = if exclusive {
        fs2::FileExt::try_lock_exclusive(file)
    } else {
        fs2::FileExt::try_lock_shared(file)
    };
    result.map_err(|e| {
        if e.kind() == io::ErrorKind::WouldBlock {
            let mut error = goldenhoop_protocol::ApiError::new(
                goldenhoop_protocol::ErrorCode::BackendUnavailable,
                crate::volumes::VOLUME_METADATA_BUSY,
            );
            error.retryable = true;
            error.into()
        } else {
            e.into()
        }
    })
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    format: u16,
    installation: Uuid,
    store: Uuid,
    path: PathBuf,
    parent: BackingIdentity,
    directory: BackingIdentity,
    quota: BackingIdentity,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ShardBinding {
    format: u16,
    store: Uuid,
    name: String,
    parent: BackingIdentity,
    directory: BackingIdentity,
}
pub(super) struct Root {
    path: PathBuf,
    file: File,
    binding: Binding,
    role: RootRole,
}
pub(super) struct QuotaGuard {
    lock: crate::file_lock::ProcessLock,
    binding: Binding,
    exclusive: bool,
}
pub(super) struct Scope {
    path: PathBuf,
    file: File,
    store: Uuid,
    role: RootRole,
}

pub(super) fn volume_record(id: Uuid) -> String {
    format!("volume-{id}.json")
}
pub(super) fn volume_mutex(id: Uuid) -> String {
    format!("volume-{id}.lock")
}
pub(super) fn volume_disk(id: Uuid) -> String {
    format!("volume-{id}.disk")
}
pub(super) fn lease_record(id: Uuid) -> String {
    format!("lease-{id}.json")
}
pub(super) fn lease_mutex(id: Uuid) -> String {
    format!("lease-{id}.lock")
}
impl Root {
    pub(super) fn initialize(path: &Path, installation: Uuid) -> Result<Self> {
        Self::initialize_version(path, installation, 2, RootRole::Volume)
    }
    #[cfg(test)]
    pub(super) fn initialize_legacy(path: &Path, installation: Uuid) -> Result<Self> {
        Self::initialize_version(path, installation, 1, RootRole::Volume)
    }
    pub(super) fn initialize_snapshots(path: &Path, installation: Uuid) -> Result<Self> {
        Self::initialize_version(path, installation, 1, RootRole::Snapshot)
    }
    fn initialize_version(
        path: &Path,
        installation: Uuid,
        format: u16,
        role: RootRole,
    ) -> Result<Self> {
        if installation.is_nil() {
            return Err(invalid("nil native volume installation").into());
        }
        if !role.allows(format) {
            return Err(invalid("unsupported native volume root version").into());
        }
        let parent = parent(path)?;
        let name = component(
            path.file_name()
                .and_then(|v| v.to_str())
                .ok_or_else(|| invalid("volume root name absent"))?,
        )?;
        if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .expect("validated component");
        let file = directory(&parent, name)?;
        let store = Uuid::new_v4();
        metadata::initial_json(
            &path.join("quota.lock"),
            &serde_json::json!({"format":1,"store":store,"role":role.label()}),
        )?;
        let quota = open_child(&file, "quota.lock", libc::O_RDONLY)?
            .ok_or_else(|| invalid("native volume quota absent"))?;
        trusted_metadata(&quota)?;
        let binding = Binding {
            format,
            installation,
            store,
            path: path.to_owned(),
            parent: BackingIdentity::of(&parent)?,
            directory: BackingIdentity::of(&file)?,
            quota: BackingIdentity::of(&quota)?,
        };
        for number in 0..256 {
            let name = format!("{number:02x}");
            if unsafe { libc::mkdirat(file.as_raw_fd(), component(&name)?.as_ptr(), 0o700) } != 0 {
                return Err(io::Error::last_os_error().into());
            }
            let shard = directory(&file, &name)?;
            let receipt = ShardBinding {
                format: 1,
                store,
                name,
                parent: binding.directory.clone(),
                directory: BackingIdentity::of(&shard)?,
            };
            attach(&shard, role.shard(), &receipt)?;
        }
        file.sync_all()?;
        attach(&file, role.root(), &binding)?;
        parent.sync_all()?;
        Self::open_version(path, installation, role, format == 1)
    }
    pub(super) fn open(path: &Path, installation: Uuid) -> Result<Self> {
        Self::open_version(path, installation, RootRole::Volume, false)
    }
    pub(super) fn open_for_upgrade(path: &Path, installation: Uuid) -> Result<Self> {
        Self::open_version(path, installation, RootRole::Volume, true)
    }
    pub(super) fn open_snapshots(path: &Path, installation: Uuid) -> Result<Self> {
        Self::open_version(path, installation, RootRole::Snapshot, false)
    }
    fn open_version(
        path: &Path,
        installation: Uuid,
        role: RootRole,
        allow_legacy: bool,
    ) -> Result<Self> {
        let parent = parent(path)?;
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or_else(|| invalid("native volume root name absent"))?;
        let file = directory(&parent, name)?;
        let binding: Binding = attribute(&file, role.root())?;
        if !role.allows(binding.format)
            || binding.installation != installation
            || installation.is_nil()
            || binding.store.is_nil()
            || binding.path != path
            || binding.parent != BackingIdentity::of(&parent)?
            || binding.directory != BackingIdentity::of(&file)?
        {
            return Err(invalid("native volume store persistent identity differs").into());
        }
        if role == RootRole::Volume && binding.format == 1 && !allow_legacy {
            return Err(
                invalid("native volume format1 requires explicit settled-store upgrade").into(),
            );
        }
        let root = Self {
            path: path.to_owned(),
            file,
            binding,
            role,
        };
        root.quota(false)?;
        Ok(root)
    }
    pub(super) fn current(&self) -> Result<()> {
        let parent = parent(&self.path)?;
        let name = self
            .path
            .file_name()
            .and_then(|v| v.to_str())
            .expect("validated root");
        let file = directory(&parent, name)?;
        if attribute::<Binding>(&file, self.role.root())? != self.binding
            || BackingIdentity::of(&file)? != self.binding.directory
            || BackingIdentity::of(&parent)? != self.binding.parent
        {
            return Err(invalid("native volume root was replaced").into());
        }
        Ok(())
    }
    pub(super) fn store(&self) -> Uuid {
        self.binding.store
    }
    pub(super) fn installation(&self) -> Uuid {
        self.binding.installation
    }
    pub(super) fn version(&self) -> u16 {
        self.binding.format
    }
    pub(super) fn sync_named_admission(&self) -> Result<()> {
        self.current()?;
        if self.version() != 2 {
            return Err(invalid("native named mounts require upgraded format2").into());
        }
        self.file.sync_all()?;
        self.current()
    }
    pub(super) fn quota(&self, exclusive: bool) -> Result<QuotaGuard> {
        self.current()?;
        let file = open_child(&self.file, "quota.lock", libc::O_RDWR)?
            .ok_or_else(|| invalid("native volume quota mutex absent; no replacement created"))?;
        trusted_metadata(&file)?;
        if BackingIdentity::of(&file)? != self.binding.quota {
            return Err(invalid("native volume quota identity differs").into());
        }
        let mut bytes = Vec::new();
        Read::by_ref(&mut &file)
            .take(65537)
            .read_to_end(&mut bytes)?;
        if serde_json::from_slice::<serde_json::Value>(&bytes)?
            != serde_json::json!({"format":1,"store":self.store(),"role":self.role.label()})
        {
            return Err(invalid("native volume quota binding differs").into());
        }
        lock(&file, exclusive)?;
        let lock = crate::file_lock::ProcessLock::held(file);
        // An older cached root may have inspected the binding immediately
        // before another process acquired this mutex and upgraded the store.
        self.current()?;
        let named = open_child(&self.file, "quota.lock", libc::O_RDONLY)?
            .ok_or_else(|| invalid("original native quota mutex disappeared"))?;
        trusted_metadata(&named)?;
        if BackingIdentity::of(&named)? != self.binding.quota {
            return Err(invalid("native quota mutex changed during admission").into());
        }
        Ok(QuotaGuard {
            lock,
            binding: self.binding.clone(),
            exclusive,
        })
    }
    pub(super) fn publish_upgrade(&self, guard: &QuotaGuard) -> Result<Self> {
        self.current()?;
        if self.role != RootRole::Volume
            || self.binding.format != 1
            || !guard.exclusive
            || guard.binding != self.binding
            || BackingIdentity::of(guard.lock.file())? != self.binding.quota
        {
            return Err(
                invalid("native root upgrade lacks its original format1 quota guard").into(),
            );
        }
        let mut binding = self.binding.clone();
        binding.format = 2;
        let bytes = serde_json::to_vec(&binding)?;
        if bytes.len() > 16384 {
            return Err(invalid("native root upgrade receipt exceeds bound").into());
        }
        if unsafe {
            libc::fsetxattr(
                self.file.as_raw_fd(),
                ROOT.as_ptr(),
                bytes.as_ptr().cast(),
                bytes.len(),
                libc::XATTR_REPLACE,
            )
        } != 0
        {
            return Err(io::Error::last_os_error().into());
        }
        self.file.sync_all()?;
        let root = Self {
            path: self.path.clone(),
            file: self.file.try_clone()?,
            binding,
            role: self.role,
        };
        root.current()?;
        Ok(root)
    }
    pub(super) fn scope(&self, id: Uuid) -> Result<Scope> {
        self.named_scope(&format!("{:02x}", id.as_bytes()[0]))
    }
    pub(super) fn named_scope(&self, name: &str) -> Result<Scope> {
        self.current()?;
        if name.len() != 2
            || !name
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(invalid("invalid volume metadata shard").into());
        }
        let file = directory(&self.file, name)?;
        let binding: ShardBinding = attribute(&file, self.role.shard())?;
        if binding.format != 1
            || binding.store != self.store()
            || binding.name != name
            || binding.parent != self.binding.directory
            || binding.directory != BackingIdentity::of(&file)?
        {
            return Err(invalid("native volume shard identity differs").into());
        }
        Ok(Scope {
            path: self.path.join(name),
            file,
            store: self.store(),
            role: self.role,
        })
    }
    pub(super) fn scopes(&self) -> Result<Vec<Scope>> {
        (0..256)
            .map(|n| self.named_scope(&format!("{n:02x}")))
            .collect()
    }
}
impl Scope {
    pub(super) fn contains(&self, id: Uuid) -> bool {
        self.path.file_name().and_then(|n| n.to_str())
            == Some(format!("{:02x}", id.as_bytes()[0]).as_str())
    }
    pub(super) fn recover_headers(
        &self,
        validate: impl Fn(&str, &[u8]) -> Result<()>,
    ) -> Result<()> {
        let result = metadata::recover_matching_entries(
            &self.path,
            |name| {
                name.ends_with(".lock")
                    && match self.role {
                        RootRole::Volume => {
                            name.starts_with("volume-")
                                || name.starts_with("lease-")
                                || name.starts_with("restore-")
                        }
                        RootRole::Snapshot => name.starts_with("snapshot-"),
                    }
            },
            true,
            validate,
        )?;
        if !result.unconfirmed.is_empty() {
            return Err(invalid("native volume header writer remains unconfirmed").into());
        }
        Ok(())
    }
    pub(super) fn exists(&self, name: &str) -> Result<bool> {
        Ok(open_child(&self.file, name, libc::O_RDONLY)?.is_some())
    }
    pub(super) fn identity(&self, name: &str) -> Result<BackingIdentity> {
        let file = open_child(&self.file, name, libc::O_RDONLY)?
            .ok_or_else(|| invalid("native metadata inode absent"))?;
        trusted_metadata(&file)?;
        BackingIdentity::of(&file)
    }
    pub(super) fn read<T: serde::de::DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let Some(mut file) = open_child(&self.file, name, libc::O_RDONLY)? else {
            return Ok(None);
        };
        trusted_metadata(&file)?;
        let mut bytes = Vec::new();
        Read::by_ref(&mut file)
            .take(65537)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 65536 {
            return Err(invalid("native volume record exceeds bound").into());
        }
        Ok(Some(serde_json::from_slice(&bytes)?))
    }
    pub(super) fn write(&self, name: &str, value: &impl Serialize, replace: bool) -> Result<()> {
        component(name)?;
        if serde_json::to_vec(value)?.len() > 65536 {
            return Err(invalid("native volume record exceeds bound").into());
        }
        if replace {
            metadata::atomic_json(&self.path.join(name), value)
        } else {
            metadata::initial_json(&self.path.join(name), value)
        }
    }
    pub(super) fn recover(
        &self,
        names: &[&str],
        validate: impl Fn(&str, &[u8]) -> Result<()>,
    ) -> Result<()> {
        let result = metadata::recover_entries(&self.path, names, true, validate)?;
        if !result.unconfirmed.is_empty() {
            return Err(
                invalid("native volume original metadata writer remains unconfirmed").into(),
            );
        }
        Ok(())
    }
    pub(super) fn names(&self, prefix: &str, suffix: &str) -> Result<Vec<Uuid>> {
        let mut ids = Vec::new();
        for (count, entry) in std::fs::read_dir(&self.path)?.enumerate() {
            if count >= 8192 {
                return Err(invalid("native volume shard metadata exceeds bound").into());
            }
            let entry = entry?;
            let name = entry.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| invalid("native volume metadata name is not UTF8"))?;
            if let Some(text) = name
                .strip_prefix(prefix)
                .and_then(|v| v.strip_suffix(suffix))
            {
                let id = Uuid::parse_str(text)?;
                if id.is_nil() || format!("{prefix}{id}{suffix}") != name {
                    return Err(invalid("native volume metadata filename differs").into());
                }
                ids.push(id);
            }
        }
        Ok(ids)
    }
    pub(super) fn mutex(
        &self,
        name: &str,
        expected: &impl Serialize,
        recorded: Option<&BackingIdentity>,
    ) -> Result<(File, BackingIdentity)> {
        if !self.exists(name)? {
            if recorded.is_some() {
                return Err(invalid(
                    "native volume original mutex missing; no replacement created",
                )
                .into());
            }
            self.write(name, expected, false)?;
        }
        self.lock_named(name, expected, recorded, true)
    }
    pub(super) fn shared_mutex(
        &self,
        name: &str,
        expected: &impl Serialize,
        recorded: &BackingIdentity,
    ) -> Result<File> {
        self.lock_named(name, expected, Some(recorded), false)
            .map(|(file, _)| file)
    }
    fn lock_named(
        &self,
        name: &str,
        expected: &impl Serialize,
        recorded: Option<&BackingIdentity>,
        exclusive: bool,
    ) -> Result<(File, BackingIdentity)> {
        let file = open_child(
            &self.file,
            name,
            if exclusive {
                libc::O_RDWR
            } else {
                libc::O_RDONLY
            },
        )?
        .ok_or_else(|| invalid("native volume mutex absent"))?;
        trusted_metadata(&file)?;
        let identity = BackingIdentity::of(&file)?;
        if recorded.is_some_and(|v| v != &identity)
            || self.read::<serde_json::Value>(name)?.as_ref()
                != Some(&serde_json::to_value(expected)?)
        {
            return Err(invalid("native volume mutex binding differs").into());
        }
        lock(&file, exclusive)?;
        if self.identity(name)? != identity {
            return Err(invalid("native volume mutex changed after locking").into());
        }
        Ok((file, identity))
    }
    pub(super) fn descriptor(&self) -> &File {
        &self.file
    }
    pub(super) fn object(&self, name: &str) -> Result<Option<File>> {
        open_child(&self.file, name, libc::O_RDONLY)
    }
    pub(super) fn link_original(&self, file: &File, name: &str) -> Result<()> {
        let source = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
        let name = component(name)?;
        // SAFETY: both names and the owned directory descriptor are live.
        if unsafe {
            libc::linkat(
                libc::AT_FDCWD,
                source.as_ptr(),
                self.file.as_raw_fd(),
                name.as_ptr(),
                libc::AT_SYMLINK_FOLLOW,
            )
        } != 0
        {
            return Err(io::Error::last_os_error().into());
        }
        self.file.sync_all()?;
        Ok(())
    }
    pub(super) fn unlink_original(&self, name: &str, file: &File) -> Result<()> {
        let named = self
            .object(name)?
            .ok_or_else(|| invalid("original named object absent before unlink"))?;
        if BackingIdentity::of(&named)? != BackingIdentity::of(file)?
            || file.metadata()?.nlink() != 1
        {
            return Err(invalid("original named object changed before unlink").into());
        }
        // SAFETY: the live directory and canonical name match the original inode.
        if unsafe { libc::unlinkat(self.file.as_raw_fd(), component(name)?.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.file.sync_all()?;
        if file.metadata()?.nlink() != 0 || self.exists(name)? {
            return Err(invalid("original named object removal unconfirmed").into());
        }
        Ok(())
    }
    pub(super) fn anonymous(&self) -> Result<File> {
        let fd = unsafe {
            libc::openat(
                self.file.as_raw_fd(),
                c".".as_ptr(),
                libc::O_TMPFILE | libc::O_RDWR | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    pub(super) fn stamp(
        &self,
        file: &File,
        request: &ManagedVolumeRequest,
        disk: Uuid,
    ) -> Result<DiskReceipt> {
        self.stamp_sized(file, request, disk, 0)
    }

    pub(super) fn stamp_import(
        &self,
        file: &File,
        request: &ManagedVolumeRequest,
        disk: Uuid,
    ) -> Result<DiskReceipt> {
        self.stamp_sized(file, request, disk, request.spec.capacity_bytes)
    }

    fn stamp_sized(
        &self,
        file: &File,
        request: &ManagedVolumeRequest,
        disk: Uuid,
        size: u64,
    ) -> Result<DiskReceipt> {
        let m = file.metadata()?;
        if !m.is_file()
            || m.uid() != 0
            || m.gid() != 0
            || m.mode() & 0o7777 != 0o600
            || m.len() != size
            || m.nlink() != 0
            || m.dev() != self.file.metadata()?.dev()
            || disk.is_nil()
        {
            return Err(invalid("new native backing descriptor differs").into());
        }
        let receipt = DiskReceipt {
            format: 1,
            store: self.store,
            request_sha256: request.fingerprint()?,
            volume: request.volume,
            disk,
            identity: BackingIdentity::of(file)?,
        };
        attach(file, DISK, &receipt)?;
        Ok(receipt)
    }
    pub(super) fn publish(&self, file: &File, receipt: &DiskReceipt) -> Result<()> {
        if BackingIdentity::of(file)? != receipt.identity
            || attribute::<DiskReceipt>(file, DISK)? != *receipt
        {
            return Err(invalid("native backing original descriptor differs").into());
        }
        let source = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
        let name = component(&volume_disk(receipt.volume))?;
        if unsafe {
            libc::linkat(
                libc::AT_FDCWD,
                source.as_ptr(),
                self.file.as_raw_fd(),
                name.as_ptr(),
                libc::AT_SYMLINK_FOLLOW,
            )
        } != 0
        {
            return Err(io::Error::last_os_error().into());
        }
        self.file.sync_all()?;
        self.owned(receipt, true)?
            .ok_or_else(|| invalid("published native backing absent"))?;
        Ok(())
    }
    pub(super) fn owned(&self, receipt: &DiskReceipt, write: bool) -> Result<Option<File>> {
        let Some(file) = open_child(
            &self.file,
            &volume_disk(receipt.volume),
            if write { libc::O_RDWR } else { libc::O_RDONLY },
        )?
        else {
            return Ok(None);
        };
        let m = file.metadata()?;
        if !m.is_file()
            || m.uid() != 0
            || m.nlink() != 1
            || BackingIdentity::of(&file)? != receipt.identity
            || receipt.store != self.store
            || attribute::<DiskReceipt>(&file, DISK)? != *receipt
        {
            return Err(invalid("native backing original inode, receipt or owner differs").into());
        }
        Ok(Some(file))
    }
    pub(super) fn unlink(&self, id: Uuid, receipt: Option<&DiskReceipt>) -> Result<()> {
        let name = volume_disk(id);
        if let Some(receipt) = receipt {
            if receipt.volume != id {
                return Err(invalid("native volume collection identity differs").into());
            }
            if let Some(file) = self.owned(receipt, false)? {
                if unsafe { libc::unlinkat(self.file.as_raw_fd(), component(&name)?.as_ptr(), 0) }
                    != 0
                {
                    return Err(io::Error::last_os_error().into());
                }
                self.file.sync_all()?;
                if file.metadata()?.nlink() != 0 {
                    return Err(invalid("native backing original link remains").into());
                }
            }
        } else if self.exists(&name)? {
            return Err(invalid("unacknowledged native backing is preserved").into());
        }
        if self.exists(&name)? {
            return Err(invalid("native backing absence unconfirmed").into());
        }
        Ok(())
    }
}
