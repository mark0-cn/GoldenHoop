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
#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Record {
    pub(super) image: Image,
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
    let mut seed = Sha256::new();
    seed.update(b"goldenhoop-qemu-imports-v1");
    seed.update(config.installation.as_bytes());
    let namespace =
        Uuid::from_slice(&seed.finalize()[..16]).map_err(|_| invalid("Invalid image namespace"))?;
    if let Some(path) = &config.object_storage {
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
        BlobStore::local(&config.root.join("parts"), namespace)
    }
}
impl Registry {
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
        if item.image.id != id {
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
        self.cluster.config.upload_limit() * GIB
    }
    /// Maximum expanded guest disk size in bytes.
    pub fn max_disk_size(&self) -> u64 {
        self.cluster.config.max_disk_gib * GIB
    }
    /// Combined size allowed for all unfinished uploads in bytes.
    pub fn max_staging_size(&self) -> u64 {
        self.cluster.config.max_staging_gib * GIB
    }
    pub fn list(&self) -> Result<Vec<Image>> {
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
                let item = self.record(id)?.image;
                if item.phase != Phase::Cancelled {
                    items.push(item)
                }
            }
        }
        items.sort_by_key(|im| std::cmp::Reverse(im.created_at));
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
        Ok(r.image)
    }
    /// Reserve staging space exactly once. Reusing the UUID with a different
    /// image description cannot replace, reopen or append to a published disk.
    pub fn begin(&self, id: Uuid, spec: Import) -> Result<Image> {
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
            return if item.spec == spec {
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
            cleared: false,
            pending: None,
            pv_uid: None,
            trial_uid: None,
            dv_uid: None,
            submitted: false,
        })?;
        Ok(image)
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
    pub(super) fn parts(&self, r: &Record) -> Result<Vec<BlobRef>> {
        if r.cleared || r.image.received == 0 {
            return Ok(vec![]);
        }
        let mut f = std::io::BufReader::new(
            File::open(self.path(r.image.id).with_extension("parts")).map_err(io)?,
        );
        let mut left = r.image.received;
        let mut parts = Vec::new();
        while left > 0 {
            let n = left.min(PART as u64);
            parts.push(Self::decode(&mut f, n)?);
            left -= n;
        }
        Ok(parts)
    }
    pub(super) async fn verify_parts(&self, r: &Record) -> Result<String> {
        let mut hash = Sha256::new();
        let mut offset = 0;
        for part in self.parts(r)? {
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
        use futures_util::{StreamExt, TryStreamExt, stream};
        let ids = self
            .parts(r)?
            .into_iter()
            .map(|v| v.id)
            .chain(r.pending)
            .collect::<Vec<_>>();
        stream::iter(ids)
            .map(|id| self.blobs.delete(id))
            .buffer_unordered(8)
            .try_collect::<Vec<_>>()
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
