//! Create a fresh data disk inside the existing isolated converter. Only fixed
//! tools/arguments run; the host never mounts or repairs a workload filesystem.
use super::*;
use crate::volume::{
    FormattedVolume, VolumeFormatInventory, VolumeFormatReport, VolumeFormatRequest,
};
use std::io::{Seek, SeekFrom};
use uuid::Uuid;
const DEBUGFS: &str = "/usr/sbin/debugfs";

pub fn inventory() -> io::Result<VolumeFormatInventory> {
    let cancel = AtomicBool::new(false);
    let result = VolumeFormatInventory {
        format: 1,
        builder_version: env!("CARGO_PKG_VERSION").into(),
        mke2fs: content(trusted(Path::new(MKFS))?, &cancel)?,
        e2fsck: content(trusted(Path::new(FSCK))?, &cancel)?,
        debugfs: content(trusted(Path::new(DEBUGFS))?, &cancel)?,
    };
    result.validate()?;
    Ok(result)
}
pub fn read_request() -> io::Result<VolumeFormatRequest> {
    let file = trusted(Path::new("/input/format-volume.json"))?;
    if file.metadata()?.len() > 65536 {
        return Err(invalid("volume format request exceeds its bound"));
    }
    let mut bytes = Vec::new();
    file.take(65537).read_to_end(&mut bytes)?;
    if bytes.len() > 65536 {
        return Err(invalid("volume format request exceeds its bound"));
    }
    let request: VolumeFormatRequest = serde_json::from_slice(&bytes)?;
    request.validate()?;
    Ok(request)
}
fn clean_disk(path: &Path, request: &VolumeFormatRequest) -> io::Result<File> {
    let mut file = trusted(path)?;
    let metadata = file.metadata()?;
    if metadata.len() != request.capacity_bytes || metadata.nlink() != 1 {
        return Err(invalid("volume disk length or original link count differs"));
    }
    file.seek(SeekFrom::Start(1024))?;
    let mut block = [0u8; 1024];
    file.read_exact(&mut block)?;
    super::rootfs::clean_superblock(&block, request.capacity_bytes)?;
    if u32::from_le_bytes(block[0x18..0x1c].try_into().unwrap()) != 2
        || Uuid::from_slice(&block[0x68..0x78]).map_err(io::Error::other)? != request.generation
    {
        return Err(invalid("volume ext4 UUID or block geometry differs"));
    }
    file.rewind()?;
    Ok(file)
}
pub async fn format(request: VolumeFormatRequest, cancel: Arc<AtomicBool>) -> VolumeFormatReport {
    format_inner(request, cancel, None).await
}
pub async fn format_authorized(
    request: VolumeFormatRequest,
    permit: HostPermit,
    cancel: Arc<AtomicBool>,
) -> VolumeFormatReport {
    format_inner(request, cancel, Some(permit)).await
}
async fn format_inner(
    request: VolumeFormatRequest,
    cancel: Arc<AtomicBool>,
    permit: Option<HostPermit>,
) -> VolumeFormatReport {
    let mut report = VolumeFormatReport {
        passed: false,
        staging_absent: false,
        tools_collected: true,
        manifest: None,
        error: None,
    };
    let stage = Path::new("/output").join(format!("volume-{}.writing", request.generation));
    let ready = Path::new("/output").join(format!("volume-{}", request.generation));
    let mut owned = false;
    let timer = {
        let flag = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(600)).await;
            flag.store(true, Ordering::Release);
        })
    };
    let result = async {
        request.validate()?;
        if let Some(permit) = &permit {
            verify_isolation()?;
            permit.validate_volume(&request)?;
            if fs::read_to_string("/proc/sys/kernel/hostname")?.trim()
                != request.generation.simple().to_string()
            {
                return Err(invalid("volume permit hostname/generation differs"));
            }
            if permit.runtime == BuilderRuntime::RuncDevelopment {
                verify_context()?;
            }
        } else {
            verify_context()?;
        }
        if cancel.load(Ordering::Acquire) {
            return Err(invalid("volume formatting cancelled before effects"));
        }
        let output = fs::symlink_metadata("/output")?;
        if !output.is_dir()
            || output.file_type().is_symlink()
            || output.uid() != 0
            || output.mode() & 0o022 != 0
        {
            return Err(invalid(
                "volume output must be a protected root-owned directory",
            ));
        }
        if !absent(&stage)? || !absent(&ready)? {
            return Err(invalid(
                "volume generation exists; reconcile its original owner",
            ));
        }
        let pinned = inventory()?;
        if pinned != request.inventory {
            return Err(invalid(
                "volume formatter tools differ from the pinned request",
            ));
        }
        fs::DirBuilder::new().mode(0o700).create(&stage)?;
        owned = true;
        let mut owner = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o400)
            .open(stage.join("owner.json"))?;
        owner.write_all(&serde_json::to_vec(&request)?)?;
        owner.sync_all()?;
        drop(owner);
        let root = stage.join("empty");
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        let directory = Dir::open_ambient_dir(&root, ambient_authority())?;
        own_directory(&directory, 1000, 1000, 0o700)?;
        drop(directory);
        let disk = stage.join("volume.ext4");
        let args = [
            "-t".into(),
            "ext4".into(),
            "-q".into(),
            "-F".into(),
            "-b".into(),
            "4096".into(),
            "-m".into(),
            "0".into(),
            "-U".into(),
            request.generation.to_string().into(),
            "-E".into(),
            "root_owner=1000:1000,lazy_itable_init=0,lazy_journal_init=0".into(),
            "-d".into(),
            root.as_os_str().to_owned(),
            disk.as_os_str().to_owned(),
            (request.capacity_bytes / 4096).to_string().into(),
        ];
        tool(MKFS, &args, cancel.clone(), &mut report.tools_collected).await?;
        // e2fsprogs1.47 root_owner does not set the root's permissions. This is
        // only our freshly created data disk and a fixed inode/command; no
        // caller path, workload filesystem repair or host mount is accepted.
        tool(
            DEBUGFS,
            &[
                "-w".into(),
                "-R".into(),
                "set_inode_field <2> mode 040700".into(),
                disk.as_os_str().to_owned(),
            ],
            cancel.clone(),
            &mut report.tools_collected,
        )
        .await?;
        tool(
            FSCK,
            &["-f".into(), "-n".into(), disk.as_os_str().to_owned()],
            cancel.clone(),
            &mut report.tools_collected,
        )
        .await?;
        let (count, bytes) = tool_output(
            DEBUGFS,
            &["-R".into(), "stat <2>".into(), disk.as_os_str().to_owned()],
            cancel.clone(),
            &mut report.tools_collected,
        )
        .await?;
        if count != bytes.len() {
            return Err(invalid("volume root metadata exceeds retained bound"));
        }
        super::rootfs::volume_root_metadata(
            std::str::from_utf8(&bytes).map_err(io::Error::other)?,
        )?;
        if inventory()? != pinned {
            return Err(invalid(
                "volume formatter tool inventory changed during conversion",
            ));
        }
        let final_disk = disk.clone();
        let final_root = root.clone();
        let expected = request.clone();
        let flag = cancel.clone();
        let disk_content = tokio::task::spawn_blocking(move || {
            let mut output = clean_disk(&final_disk, &expected)?;
            output.sync_all()?;
            let result = content(&mut output, &flag)?;
            output.set_permissions(fs::Permissions::from_mode(0o400))?;
            drop(output);
            if content(clean_disk(&final_disk, &expected)?, &flag)? != result {
                return Err(invalid("formatted volume content readback differs"));
            }
            fs::remove_dir(&final_root)?;
            if !absent(&final_root)? {
                return Err(invalid("volume formatter empty staging remains"));
            }
            Ok::<_, io::Error>(result)
        })
        .await
        .map_err(io::Error::other)??;
        let manifest = FormattedVolume {
            format: 1,
            request_sha256: request.fingerprint()?,
            filesystem: "ext4".into(),
            filesystem_uuid: request.generation,
            block_bytes: 4096,
            root_uid: 1000,
            root_gid: 1000,
            root_mode: 0o700,
            disk: disk_content,
            inventory: pinned,
        };
        manifest.validate_for(&request)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o400)
            .open(stage.join("manifest.json"))?;
        file.write_all(&serde_json::to_vec(&manifest)?)?;
        file.sync_all()?;
        drop(file);
        File::open(&stage)?.sync_all()?;
        if cancel.load(Ordering::Acquire) {
            return Err(invalid("volume formatting cancelled before publication"));
        }
        super::publication::publish_volume(&stage, &ready)?;
        report.manifest = Some(manifest);
        Ok::<_, io::Error>(())
    }
    .await;
    timer.abort();
    if let Err(error) = result {
        report.error = Some(error.to_string());
        if owned && report.tools_collected {
            match fs::remove_dir_all(&stage) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(cleanup) => {
                    report.error = Some(format!(
                        "{error}; volume staging collection failed: {cleanup}"
                    ))
                }
            }
        }
    } else {
        report.passed = true;
    }
    report.staging_absent = absent(&stage).unwrap_or(false);
    if report.passed && !report.staging_absent {
        report.passed = false;
        report.error = Some("volume staging absence is unconfirmed".into());
    }
    report
}
