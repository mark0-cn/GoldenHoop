//! Controller-owned disk registry shared by the API and worker. No user file
//! names are used as paths. Chunks are stored under a separate blob namespace.
use super::*;
use crate::qemu::cluster::{PVC, uid};
use chrono::Utc;
use goldenhoop_artifacts::{BlobRef, BlobStore, S3Config};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BlobConfig {
    endpoint: String,
    bucket: String,
    region: String,
    access_key_file: PathBuf,
    secret_key_file: PathBuf,
}
#[derive(Clone)]
pub struct Registry {
    pub(super) copies: super::copies::Index,
    pub(super) cluster: Cluster,
    pub(super) blobs: BlobStore,
}
/// Administrator-selected defaults for new instances of one disk version.
/// Runtime and account limits still apply to the actual request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootDefaults {
    pub cpu_millis: u32,
    pub memory_mib: u64,
}
impl BootDefaults {
    /// Require settings that the Windows runtime can represent exactly.
    pub fn validate(self) -> Result<()> {
        use goldenhoop_protocol::capacity::{MAX_CPU_MILLIS, MAX_MEMORY_MIB};
        if !(1000..=MAX_CPU_MILLIS).contains(&self.cpu_millis)
            || !self.cpu_millis.is_multiple_of(1000)
            || !(256..=MAX_MEMORY_MIB).contains(&self.memory_mib)
            || !self.memory_mib.is_multiple_of(256)
        {
            return Err(invalid("Use whole CPU cores and 256 MiB memory increments"));
        }
        Ok(())
    }
}

/// Navigation defaults accompany an image without changing the disk identity.
/// The network selection is a console suggestion. It is never a network grant.
pub struct LaunchChoice {
    pub image: Image,
    pub boot: Option<BootDefaults>,
    pub network: goldenhoop_protocol::WorkspaceNetwork,
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Record {
    pub(super) image: Image,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) boot_defaults: Option<BootDefaults>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) network_default: Option<goldenhoop_protocol::WorkspaceNetwork>,
    pub(super) cleared: bool,
    pub(super) pending: Option<Uuid>,
    pub(super) pv_uid: Option<Uuid>,
    pub(super) trial_uid: Option<Uuid>,
    pub(super) dv_uid: Option<Uuid>,
    pub(super) submitted: bool,
}
pub(super) fn atomic<T: Serialize>(path: &Path, item: &T) -> Result<()> {
    let bytes = serde_json::to_vec(item).map_err(|_| invalid("Invalid QEMU receipt"))?;
    let tmp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let mut f = File::create_new(&tmp).map_err(io)?;
    let result = (|| {
        f.write_all(&bytes).map_err(io)?;
        f.sync_all().map_err(io)?;
        drop(f);
        fs::rename(&tmp, path).map_err(io)?;
        #[cfg(unix)]
        File::open(path.parent().ok_or_else(missing)?)
            .and_then(|p| p.sync_all())
            .map_err(io)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
pub(super) fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let f = File::open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            missing()
        } else {
            io(e)
        }
    })?;
    serde_json::from_reader(f).map_err(|_| conflict("QEMU record is unreadable"))
}
pub(super) fn lock(path: &Path) -> Result<File> {
    try_lock(path, Duration::ZERO)
}

// Only initialization and short off-thread capacity admissions wait. Never
// block a Tokio worker behind a guest operation.
pub(super) fn try_lock(path: &Path, budget: Duration) -> Result<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .map_err(io)?;
    let start = std::time::Instant::now();
    let mut delay = Duration::from_millis(5);
    loop {
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => return Ok(file),
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
            {
                let remaining = budget.saturating_sub(start.elapsed());
                if remaining.is_zero() {
                    return Err(conflict(if budget.is_zero() {
                        "QEMU operation in progress"
                    } else {
                        "QEMU registry initialization timed out"
                    }));
                }
                std::thread::sleep(delay.min(remaining));
                delay = (delay * 2).min(Duration::from_millis(80));
            }
            Err(e) => return Err(io(e)),
        }
    }
}
fn storage(config: &Config) -> Result<BlobStore> {
    assets(config, b"goldenhoop-qemu-imports-v1", "parts")
}
fn assets(config: &Config, domain: &[u8], directory: &str) -> Result<BlobStore> {
    private_assets(
        config.installation,
        domain,
        config.object_storage.as_deref(),
        Some(config.root.join(directory)),
    )
}
fn private_assets(
    installation: Uuid,
    domain: &[u8],
    object: Option<&Path>,
    root: Option<PathBuf>,
) -> Result<BlobStore> {
    let mut seed = Sha256::new();
    seed.update(domain);
    seed.update(installation.as_bytes());
    let namespace =
        Uuid::from_slice(&seed.finalize()[..16]).map_err(|_| invalid("Invalid image namespace"))?;
    if let Some(path) = object {
        let spec: BlobConfig = serde_json::from_slice(&private_file(path, true)?)
            .map_err(|_| invalid("Invalid QEMU object storage settings"))?;
        let secret = |p: &Path| {
            String::from_utf8(private_file(p, true)?)
                .map(|s| s.trim().to_string())
                .map_err(|_| invalid("Invalid object store credential"))
        };
        BlobStore::s3(
            S3Config {
                endpoint: spec.endpoint,
                bucket: spec.bucket,
                region: spec.region,
                access_key_id: secret(&spec.access_key_file)?,
                secret_access_key: secret(&spec.secret_key_file)?,
                session_token: None,
            },
            namespace,
        )
    } else {
        BlobStore::local(&root.ok_or_else(missing)?, namespace)
    }
}
impl Registry {
    /// Dedicated shared-control deployments may configure an independent
    /// object endpoint without enabling QEMU or exposing worker secrets.
    pub fn workflow_store(
        installation: Uuid,
        provider: Option<&Self>,
    ) -> Result<Option<BlobStore>> {
        if let Some(path) = std::env::var_os("GOLDENHOOP_WORKFLOW_STORAGE") {
            return private_assets(
                installation,
                b"goldenhoop-workflow-v1",
                Some(Path::new(&path)),
                None,
            )
            .map(Some);
        }
        provider.map(Self::project_storage).transpose()
    }
    /// Use a separate object prefix for project files. QEMU image collection
    /// cannot enumerate, overwrite or reclaim those objects.
    pub fn project_storage(&self) -> Result<BlobStore> {
        assets(
            &self.cluster.config,
            b"goldenhoop-workflow-v1",
            "project-files",
        )
    }
    /// Returns None unless this installation explicitly enabled the provider.
    /// Invalid configuration fails closed, including a changed namespace UID.
    pub async fn load(installation: Uuid) -> Result<Option<Self>> {
        tokio::task::spawn_blocking(move || Self::configured(installation))
            .await
            .map_err(|_| unavailable("QEMU registry initialization interrupted"))?
    }
    /// Synchronous entry point for startup outside an async executor.
    /// A concurrent first initialization can hold the registry for up to five seconds.
    pub fn configured(installation: Uuid) -> Result<Option<Self>> {
        let Some(path) = std::env::var_os("GOLDENHOOP_QEMU_CONFIG") else {
            return Ok(None);
        };
        let mut config: Config = serde_json::from_slice(&private_file(Path::new(&path), false)?)
            .map_err(|_| invalid("Invalid QEMU configuration"))?;
        config.web = web::Provider::configured(&config.namespace)?;
        config.desktop = desktop::Node::configured()?;
        config.copy_image = std::env::var_os("GOLDENHOOP_QEMU_COPY_IMAGE")
            .map(|v| {
                v.into_string()
                    .map_err(|_| invalid("Invalid system copy helper"))
            })
            .transpose()?;
        Self::open(config, installation).map(Some)
    }
    pub(super) fn open(config: Config, installation: Uuid) -> Result<Self> {
        config.validate(installation)?;
        let blobs = Self::initialize(&config)?;
        Ok(Self {
            cluster: Cluster::new(config)?,
            copies: Default::default(),
            blobs,
        })
    }
    pub(super) fn initialize(config: &Config) -> Result<BlobStore> {
        let root = &config.root;
        if !root.is_dir() || root.is_symlink() || root.canonicalize().map_err(io)? != *root {
            return Err(invalid(
                "QEMU storage must be a dedicated canonical directory",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if root.metadata().map_err(io)?.permissions().mode() & 0o077 != 0 {
                return Err(invalid("QEMU storage must be private"));
            }
        }
        let marker = root.join("installation");
        // After the marker is atomically published, readers only validate the
        // immutable binding. No writer lock is needed on service restarts.
        let init = if marker.try_exists().map_err(io)? {
            None
        } else {
            Some(try_lock(
                &root.join("registry.lock"),
                Duration::from_secs(5),
            )?)
        };
        let blobs = storage(config)?;
        let binding = (
            config.installation,
            config.namespace_uid,
            blobs.binding().to_string(),
        );
        if marker.try_exists().map_err(io)? {
            if read::<(Uuid, Uuid, String)>(&marker)? != binding {
                return Err(conflict("QEMU storage binding changed"));
            }
        } else {
            if init.is_none()
                || fs::read_dir(root).map_err(io)?.any(|p| {
                    !p.is_ok_and(|d| {
                        matches!(d.file_name().to_str(), Some("parts" | "registry.lock"))
                    })
                })
            {
                return Err(invalid("QEMU registry requires an empty directory"));
            }
            atomic(&marker, &binding)?;
        }
        drop(init);
        Ok(blobs)
    }
    pub(super) fn root(&self) -> &Path {
        &self.cluster.config.root
    }
    pub(super) fn path(&self, id: Uuid) -> PathBuf {
        self.root().join(format!("image-{id}.json"))
    }
    pub(super) fn write(&self, r: &Record) -> Result<()> {
        atomic(&self.path(r.image.id), r)
    }
    pub(super) fn record(&self, id: Uuid) -> Result<Record> {
        let item: Record = read(&self.path(id))?;
        if let Some(defaults) = item.boot_defaults {
            defaults.validate()?;
        }
        if item.image.id != id
            || item
                .image
                .image_version
                .as_deref()
                .is_some_and(|v| !valid_image_version(v))
        {
            return Err(conflict("QEMU identity mismatch"));
        }
        Ok(item)
    }
    pub(super) fn guard(&self, id: Uuid) -> Result<File> {
        if id.is_nil() {
            return Err(invalid("A nonzero request UUID is required"));
        }
        lock(&self.root().join(format!("image-{id}.lock")))
    }
    pub fn uploads_enabled(&self) -> bool {
        self.cluster.upload.is_some() || self.cluster.config.upload_signer_uid.is_some()
    }
    pub fn clones_enabled(&self) -> bool {
        self.cluster.config.clone_storage
    }
    /// Maximum size of one transferred file in bytes.
    pub fn max_size(&self) -> u64 {
        self.cluster
            .config
            .upload_limit()
            .map_or(MAX_DISK, |g| g * GIB)
    }
    /// Maximum expanded guest disk size in bytes.
    pub fn max_disk_size(&self) -> u64 {
        self.cluster
            .config
            .max_disk_gib
            .map_or(MAX_DISK, |g| g * GIB)
    }
    /// Combined size allowed for all unfinished uploads in bytes.
    pub fn max_staging_size(&self) -> u64 {
        self.cluster
            .config
            .max_staging_gib
            .map_or(MAX_DISK, |g| g * GIB)
    }
    /// Configured limits for display, independent of the current free-space sample.
    pub fn configured_limits(&self) -> Value {
        let cfg = &self.cluster.config;
        json!({"upload_gib":cfg.upload_limit(),"disk_gib":cfg.max_disk_gib,
          "staging_gib":cfg.max_staging_gib,"reserve_gib":cfg.local_free_reserve_gib})
    }
    pub fn list(&self) -> Result<Vec<Image>> {
        Ok(self
            .launch_choices()?
            .into_iter()
            .map(|item| item.image)
            .collect())
    }
    /// Read image identity and launch settings together from each atomic record.
    pub fn list_with_boot_defaults(&self) -> Result<Vec<(Image, Option<BootDefaults>)>> {
        Ok(self
            .launch_choices()?
            .into_iter()
            .map(|item| (item.image, item.boot))
            .collect())
    }
    /// Collect each version, its CPU and memory settings and the suggested
    /// network menu selection from the same atomic receipt.
    pub fn launch_choices(&self) -> Result<Vec<LaunchChoice>> {
        let mut items = Vec::new();
        for file in fs::read_dir(self.root()).map_err(io)? {
            let entry = file.map_err(io)?;
            let n = entry.file_name();
            if let Some(id) = n
                .to_str()
                .and_then(|s| s.strip_prefix("image-"))
                .and_then(|s| s.strip_suffix(".json"))
                .and_then(|s| s.parse().ok())
            {
                let item = self.record(id)?;
                if item.image.phase != Phase::Cancelled {
                    items.push(LaunchChoice {
                        image: item.image,
                        boot: item.boot_defaults,
                        network: item.network_default.unwrap_or_default(),
                    })
                }
            }
        }
        items.sort_by_key(|item| std::cmp::Reverse(item.image.created_at));
        Ok(items)
    }
    pub fn version_info(&self, environment: &str) -> Result<Image> {
        let image = self
            .record(version(environment).ok_or_else(missing)?)?
            .image;
        if !image.selectable(true) && image.phase != Phase::Retired {
            return Err(missing());
        }
        Ok(image)
    }
    pub fn published(&self, environment: &str) -> Result<Image> {
        self.selected(environment, false)
    }
    /// Serialize allowlist changes with administrator distribution actions.
    /// Keep this guard until the complete access change is durable.
    pub fn distribution_lock(&self, id: Uuid) -> Result<File> {
        lock(&self.root().join(format!("access-{id}.lock")))
    }
    /// Restricted versions require an independent access check in the workbench.
    /// Prewarming and ordinary API requests always use published().
    pub fn selected(&self, environment: &str, administrator: bool) -> Result<Image> {
        self.selected_with_boot_defaults(environment, administrator)
            .map(|(image, _)| image)
    }
    /// Resolve a launchable image and its defaults using the same visibility checks as selection.
    pub fn selected_with_boot_defaults(
        &self,
        environment: &str,
        administrator: bool,
    ) -> Result<(Image, Option<BootDefaults>)> {
        let r = self.record(version(environment).ok_or_else(missing)?)?;
        if !administrator && r.image.admin_only {
            return Err(missing());
        }
        if !r.image.selectable(administrator)
            || r.pv_uid.is_none()
            || (r.image.admin_only && (!r.cleared || r.trial_uid.is_some()))
        {
            return Err(conflict("QEMU template has not been published"));
        }
        Ok((r.image, r.boot_defaults))
    }
    /// Reserve staging space exactly once. Reusing the UUID with a different
    /// image description cannot replace, reopen or append to a published disk.
    pub fn begin(&self, id: Uuid, spec: Import) -> Result<Image> {
        self.begin_versioned(id, spec, None)
    }
    /// Start an upload with a display label. Conflicting labels cannot reuse an upload ID.
    pub fn begin_versioned(
        &self,
        id: Uuid,
        spec: Import,
        image_version: Option<String>,
    ) -> Result<Image> {
        if image_version
            .as_deref()
            .is_some_and(|v| !valid_image_version(v))
        {
            return Err(invalid("Invalid image version"));
        }
        if !self.uploads_enabled() {
            return Err(unavailable("The CDI upload proxy is not configured"));
        }
        if spec.bytes > self.max_size() {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "Image file exceeds upload limit",
            ));
        }
        if spec.format == Format::Raw && spec.bytes > self.max_disk_size() {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "Virtual disk capacity exceeds limit",
            ));
        }
        spec.validate(self.max_size())?;
        let _lock = lock(&self.root().join("registry.lock"))?;
        if self.path(id).try_exists().map_err(io)? {
            let item = self.record(id)?.image;
            return if item.spec == spec && item.image_version == image_version {
                Ok(item)
            } else {
                Err(conflict("Request UUID already used"))
            };
        }
        let existing = self.list()?;
        let used = Self::staging_usage(&existing);
        if used.saturating_add(spec.bytes) > self.max_staging_size() {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "QEMU staging budget exceeded",
            ));
        }
        let _guard = self.guard(id)?;
        let image = Image {
            id,
            image_version,
            spec,
            phase: Phase::Uploading,
            admin_only: false,
            created_at: Utc::now(),
            received: 0,
            virtual_bytes: None,
            sha256: None,
            detail: None,
        };
        self.check_free(&image, &existing)?;
        self.write(&Record {
            image: image.clone(),
            boot_defaults: None,
            network_default: None,
            cleared: false,
            pending: None,
            pv_uid: None,
            trial_uid: None,
            dv_uid: None,
            submitted: false,
        })?;
        Ok(image)
    }
    /// Set or clear defaults on the reviewed bytes only. A retry of the same
    /// update succeeds. A stale editor cannot overwrite a different selection.
    ///
    /// # Errors
    /// Reject invalid sizes, a stale digest or previous value, and disks in transition.
    pub fn set_boot_defaults(
        &self,
        id: Uuid,
        sha: &str,
        previous: Option<BootDefaults>,
        next: Option<BootDefaults>,
    ) -> Result<Option<BootDefaults>> {
        self.set_launch_defaults(id, sha, previous, next, None)
            .map(|(boot, _)| boot)
    }
    /// Commit one guarded change to the resource pair and optional network
    /// selection. Omitted network edits preserve the saved preference.
    ///
    /// # Errors
    /// Reject stale edits, unsupported guests, invalid resources or unavailable networking.
    pub fn set_launch_defaults(
        &self,
        id: Uuid,
        sha: &str,
        previous: Option<BootDefaults>,
        next: Option<BootDefaults>,
        network: Option<(
            goldenhoop_protocol::WorkspaceNetwork,
            goldenhoop_protocol::WorkspaceNetwork,
        )>,
    ) -> Result<(Option<BootDefaults>, goldenhoop_protocol::WorkspaceNetwork)> {
        use goldenhoop_protocol::WorkspaceNetwork::Offline;
        if !digest(sha) {
            return Err(invalid("Invalid image digest"));
        }
        if let Some(value) = next {
            value.validate()?;
        }
        let _access = self.distribution_lock(id)?;
        let _guard = self.guard(id)?;
        let mut r = self.record(id)?;
        if !matches!(r.image.phase, Phase::Review | Phase::Published)
            || r.pv_uid.is_none()
            || r.trial_uid.is_some()
            || r.image.sha256.as_deref() != Some(sha)
        {
            return Err(conflict("Review the current image and its digest"));
        }
        let current = r.network_default.unwrap_or_default();
        let (before, after) = network.unwrap_or((current, current));
        if after != Offline
            && current != after
            && (!self.web_configured() || r.image.spec.managed || !r.image.selectable(true))
        {
            return Err(invalid(
                "A selectable display-only desktop and gateway are required",
            ));
        }
        if r.boot_defaults == next && current == after {
            return Ok((next, after));
        }
        if r.boot_defaults != previous || before != current {
            return Err(conflict("Refresh the image boot settings before saving"));
        }
        r.boot_defaults = next;
        r.network_default = (after != Offline).then_some(after);
        self.write(&r)?;
        Ok((next, after))
    }
    /// Label an existing unversioned disk once. Serialize with publication, and
    /// bind the write to the exact reviewed bytes. Grants and IDs are unchanged.
    pub fn label_version(&self, id: Uuid, sha: &str, label: &str) -> Result<Image> {
        if !digest(sha) || !valid_image_version(label) {
            return Err(invalid("Invalid image digest or version"));
        }
        let _access = self.distribution_lock(id)?;
        let _guard = self.guard(id)?;
        let mut r = self.record(id)?;
        if !matches!(
            r.image.phase,
            Phase::Review | Phase::Published | Phase::Retired
        ) || r.pv_uid.is_none()
            || r.image.sha256.as_deref() != Some(sha)
        {
            return Err(conflict("Review the current image and its digest"));
        }
        match r.image.image_version.as_deref() {
            Some(v) if v == label => return Ok(r.image),
            Some(_) => return Err(conflict("This image version is already set")),
            None => {}
        }
        r.image.image_version = Some(label.to_owned());
        self.write(&r)?;
        Ok(r.image)
    }
    /// Retry a part at the same offset with the same bytes. Never append
    /// past a hole, or acknowledge a chunk before reading back its digest.
    pub async fn part(&self, id: Uuid, offset: u64, sha: &str, bytes: &[u8]) -> Result<Image> {
        let _guard = self.guard(id)?;
        let mut r = self.record(id)?;
        if r.image.phase != Phase::Uploading
            || offset > r.image.received
            || !offset.is_multiple_of(PART as u64)
        {
            return Err(conflict("Refresh upload offset before continuing"));
        }
        if !digest(sha)
            || bytes.is_empty()
            || bytes.len() as u64 != (r.image.spec.bytes - offset).min(PART as u64)
            || format!("{:x}", Sha256::digest(bytes)) != sha
        {
            return Err(invalid("Chunk size or SHA-256 mismatch"));
        }
        if offset < r.image.received {
            return if self
                .part_digest(id, (offset / PART as u64) as usize)?
                .sha256
                == sha
            {
                Ok(r.image)
            } else {
                Err(conflict("A different chunk was already stored"))
            };
        }
        let part = *r.pending.get_or_insert_with(Uuid::new_v4);
        if offset == 0 {
            let _budget = lock(&self.root().join("registry.lock"))?;
            r.image.virtual_bytes = Some(r.image.spec.capacity_with_limits(
                bytes,
                self.max_size(),
                self.max_disk_size(),
            )?);
            // Publish the expanded reservation before another upload checks space.
            self.check_free(&r.image, &self.list()?)?;
            self.write(&r)?;
        } else {
            self.check_upload_headroom(&r.image)?;
            self.write(&r)?;
        }
        let stored = self.blobs.put(part, bytes).await?;
        if stored.sha256 != sha {
            return Err(conflict("Unexpected stored chunk"));
        }
        // The index is fixed-width. Appending a 500 GiB upload must not
        // rewrite tens of thousands of previous receipts on every request.
        let mut index = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path(id).with_extension("parts"))
            .map_err(io)?;
        index
            .seek(SeekFrom::Start(offset / (PART as u64) * 80))
            .map_err(io)?;
        index.write_all(stored.id.as_bytes()).map_err(io)?;
        index.write_all(stored.sha256.as_bytes()).map_err(io)?;
        index.sync_all().map_err(io)?;
        r.image.received += bytes.len() as u64;
        r.pending = None;
        self.write(&r)?;
        Ok(r.image)
    }
    /// Handle an interrupted transfer without requiring an upload of its prefix.
    pub fn part_digest(&self, id: Uuid, index: usize) -> Result<BlobRef> {
        let r = self.record(id)?;
        let offset = (index as u64)
            .checked_mul(PART as u64)
            .ok_or_else(missing)?;
        if r.cleared || offset >= r.image.received {
            return Err(missing());
        }
        let mut f = File::open(self.path(id).with_extension("parts")).map_err(io)?;
        f.seek(SeekFrom::Start(index as u64 * 80)).map_err(io)?;
        Self::decode(&mut f, (r.image.received - offset).min(PART as u64))
    }
    fn decode(f: &mut impl Read, size_bytes: u64) -> Result<BlobRef> {
        let mut bytes = [0u8; 80];
        f.read_exact(&mut bytes).map_err(io)?;
        let id = Uuid::from_slice(&bytes[..16]).map_err(|_| missing())?;
        let sha256 = std::str::from_utf8(&bytes[16..]).map_err(|_| missing())?;
        if id.is_nil() || !digest(sha256) {
            return Err(conflict("Corrupt disk upload index"));
        }
        Ok(BlobRef {
            id,
            size_bytes,
            sha256: sha256.into(),
        })
    }
    // Read the acknowledged prefix only. A large disk must not require a Vec
    // of every part in memory for verification, CDI transfer or reclamation.
    pub(super) fn parts(
        &self,
        r: &Record,
    ) -> Result<impl ExactSizeIterator<Item = Result<BlobRef>> + Send + use<>> {
        let total = if r.cleared { 0 } else { r.image.received };
        if total > r.image.spec.bytes || total > MAX_DISK {
            return Err(conflict("Invalid disk upload length"));
        }
        let count = usize::try_from(total.div_ceil(PART as u64)).map_err(|_| missing())?;
        let mut index = if count == 0 {
            None
        } else {
            let f = File::open(self.path(r.image.id).with_extension("parts")).map_err(io)?;
            if f.metadata().map_err(io)?.len() < count as u64 * 80 {
                return Err(conflict("Truncated disk upload index"));
            }
            Some(std::io::BufReader::new(f))
        };
        Ok((0..count).map(move |i| {
            let bytes = (total - i as u64 * PART as u64).min(PART as u64);
            Self::decode(index.as_mut().ok_or_else(missing)?, bytes)
        }))
    }
    pub(super) async fn verify_parts(&self, r: &Record) -> Result<String> {
        let mut hash = Sha256::new();
        let mut offset = 0;
        for part in self.parts(r)? {
            let part = part?;
            let data = self.blobs.read(&part).await?;
            if offset == 0
                && Some(r.image.spec.capacity_with_limits(
                    &data,
                    self.max_size(),
                    self.max_disk_size(),
                )?) != r.image.virtual_bytes
            {
                return Err(conflict("Expanded disk size changed since admission"));
            }
            offset += data.len() as u64;
            hash.update(&data)
        }
        let sum = format!("{:x}", hash.finalize());
        if offset != r.image.spec.bytes || r.image.spec.sha256.as_ref().is_some_and(|s| s != &sum) {
            return Err(conflict("Full image length or digest changed"));
        }
        Ok(sum)
    }
    pub(super) async fn clear_parts(&self, r: &mut Record) -> Result<()> {
        use futures_util::{TryStreamExt, stream};
        // Validate every entry before deleting any blob. The per-image guard
        // prevents uploads from replacing this index between passes.
        self.parts(r)?.try_for_each(|part| part.map(|_| ()))?;
        let ids = self
            .parts(r)?
            .map(|part| part.map(|p| p.id))
            .chain(r.pending.map(Ok));
        stream::iter(ids)
            .try_for_each_concurrent(8, |id| self.blobs.delete(id))
            .await?;
        r.pending = None;
        r.cleared = true;
        self.write(r)?;
        let index = self.path(r.image.id).with_extension("parts");
        if index.try_exists().map_err(io)? {
            fs::remove_file(index).map_err(io)?;
        }
        Ok(())
    }
    pub(super) async fn verified_source(&self, r: &Record) -> Result<String> {
        let name = format!("gh-image-{}", r.image.id);
        let pv = self.cluster.get(PVC, &name).await?.ok_or_else(missing)?;
        if Some(uid(&pv)?) != r.pv_uid
            || pv["status"]["phase"] != "Bound"
            || pv["spec"]["volumeMode"] != "Filesystem"
            || pv["spec"]["storageClassName"] != self.cluster.config.storage_class
            || !pv["metadata"]["deletionTimestamp"].is_null()
        {
            return Err(conflict("Source disk no longer matches the approved PVC"));
        }
        Ok(name)
    }
}
