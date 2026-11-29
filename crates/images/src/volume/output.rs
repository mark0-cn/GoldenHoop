use super::*;
use goldenhoop_image_builder::{Content, volume::FormattedVolume};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OutputIdentity {
    device: u64,
    inode: u64,
    mount_id: u64,
}
impl OutputIdentity {
    pub(super) fn capture(file: &File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != 0
            || metadata.gid() != 0
            || metadata.nlink() != 1
        {
            return Err(invalid(
                "volume output is not an original root-owned regular file",
            ));
        }
        let mut filesystem = std::mem::MaybeUninit::<libc::statfs>::uninit();
        if unsafe { libc::fstatfs(file.as_raw_fd(), filesystem.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if ![0xef53, 0x58465342, 0x9123683e, 0x01021994, 0x794c7630]
            .contains(&unsafe { filesystem.assume_init() }.f_type)
        {
            return Err(invalid(
                "volume output requires a supported local kernel filesystem",
            ));
        }
        let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", file.as_raw_fd()))?;
        let mounts = info
            .lines()
            .filter_map(|line| line.strip_prefix("mnt_id:").map(str::trim))
            .collect::<Vec<_>>();
        if mounts.len() != 1 {
            return Err(invalid("volume output mount identity absent"));
        }
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            mount_id: mounts[0].parse().map_err(io::Error::other)?,
        })
    }
    pub(super) fn empty(file: &File) -> io::Result<Self> {
        let identity = Self::capture(file)?;
        let metadata = file.metadata()?;
        let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
        if metadata.len() != 0
            || metadata.mode() & 0o7777 != 0o600
            || flags < 0
            || flags & libc::O_ACCMODE != libc::O_RDWR
            || flags & libc::O_APPEND != 0
        {
            return Err(invalid(
                "volume output must be a new empty private read/write file",
            ));
        }
        Ok(identity)
    }
    pub(super) fn require(&self, file: &File) -> io::Result<()> {
        if *self != Self::capture(file)? {
            return Err(invalid("volume output original inode or mount differs"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SealedOutput {
    identity: OutputIdentity,
    content: Content,
    ctime: i64,
    ctime_ns: i64,
}
impl SealedOutput {
    pub(super) fn validate_binding(
        &self,
        identity: &OutputIdentity,
        content: &Content,
    ) -> io::Result<()> {
        if &self.identity != identity || &self.content != content {
            return Err(invalid(
                "volume seal belongs to another original output or content",
            ));
        }
        Ok(())
    }
    pub(super) fn verify(&self, file: &mut File, expected: &Content) -> io::Result<()> {
        self.identity.require(file)?;
        let metadata = file.metadata()?;
        if metadata.mode() & 0o7777 != 0o400
            || metadata.len() != expected.size_bytes
            || &self.content != expected
            || (metadata.ctime(), metadata.ctime_nsec()) != (self.ctime, self.ctime_ns)
        {
            return Err(invalid("volume output original sealed metadata differs"));
        }
        file.seek(SeekFrom::Start(0))?;
        let mut hash = Sha256::new();
        let mut buffer = [0u8; 65536];
        let mut size = 0u64;
        loop {
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            size += n as u64;
            if size > expected.size_bytes {
                return Err(invalid("volume output grew"));
            }
            hash.update(&buffer[..n]);
        }
        if size != expected.size_bytes || format!("{:x}", hash.finalize()) != expected.sha256 {
            return Err(invalid("volume output content readback differs"));
        }
        let after = file.metadata()?;
        if (
            after.dev(),
            after.ino(),
            after.len(),
            after.mode(),
            after.ctime(),
            after.ctime_nsec(),
        ) != (
            metadata.dev(),
            metadata.ino(),
            metadata.len(),
            metadata.mode(),
            metadata.ctime(),
            metadata.ctime_nsec(),
        ) {
            return Err(invalid("volume output changed during readback"));
        }
        file.seek(SeekFrom::Start(0))?;
        Ok(())
    }
}

pub(super) async fn copy_output(
    docker: &bollard::Docker,
    id: &str,
    state: &FormatState,
    file: &mut File,
) -> io::Result<SealedOutput> {
    state.output.require(file)?;
    OutputIdentity::empty(file)?;
    let request = state.intent.request()?;
    let directory = format!("/output/volume-{}", request.generation);
    let owner: VolumeFormatRequest = serde_json::from_slice(
        &crate::transfer::FileStream::open(
            docker,
            id,
            &format!("{directory}/owner.json"),
            "owner.json",
            65536,
        )
        .await?
        .small()
        .await?,
    )?;
    let manifest: FormattedVolume = serde_json::from_slice(
        &crate::transfer::FileStream::open(
            docker,
            id,
            &format!("{directory}/manifest.json"),
            "manifest.json",
            65536,
        )
        .await?
        .small()
        .await?,
    )?;
    let reported = state
        .report
        .as_ref()
        .and_then(|v| v.manifest.as_ref())
        .ok_or_else(|| invalid("volume report manifest absent before readback"))?;
    if owner != request || serde_json::to_vec(&manifest)? != serde_json::to_vec(reported)? {
        return Err(invalid(
            "volume output owner/manifest differs from original result",
        ));
    }
    manifest.validate_for(&request)?;
    let mut input = crate::transfer::FileStream::open(
        docker,
        id,
        &format!("{directory}/volume.ext4"),
        "volume.ext4",
        request.capacity_bytes,
    )
    .await?;
    if input.size != request.capacity_bytes {
        return Err(invalid("volume output size differs"));
    }
    use tokio::io::AsyncReadExt;
    file.seek(SeekFrom::Start(0))?;
    let mut remaining = input.size;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];
    while remaining > 0 {
        let n = input
            .reader
            .read(&mut buffer[..remaining.min(65536) as usize])
            .await?;
        if n == 0 {
            return Err(invalid("volume output truncated"));
        }
        // Synchronous descriptor writes finish before the next await. Dropping
        // this future cannot leave an off-thread file writer behind.
        file.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
        remaining -= n as u64;
    }
    input.finish().await?;
    if format!("{:x}", hash.finalize()) != manifest.disk.sha256 {
        return Err(invalid("volume output digest differs"));
    }
    file.sync_all()?;
    file.set_permissions(std::fs::Permissions::from_mode(0o400))?;
    file.sync_all()?;
    state.output.require(file)?;
    let metadata = file.metadata()?;
    let sealed = SealedOutput {
        identity: state.output.clone(),
        content: manifest.disk.clone(),
        ctime: metadata.ctime(),
        ctime_ns: metadata.ctime_nsec(),
    };
    sealed.verify(file, &manifest.disk)?;
    Ok(sealed)
}

/// Non-deserializable private handoff. A saved manifest never grants a file or
/// proves collection; reopening requires fresh whole-file/identity verification.
pub struct VerifiedVolumeDisk {
    intent: FormatIntent,
    manifest: FormattedVolume,
    file: File,
}
impl VerifiedVolumeDisk {
    pub fn intent(&self) -> &FormatIntent {
        &self.intent
    }
    pub fn manifest(&self) -> &FormattedVolume {
        &self.manifest
    }
    pub fn into_parts(self) -> (FormatIntent, FormattedVolume, File) {
        (self.intent, self.manifest, self.file)
    }
    pub(super) fn from_collected(state: &FormatState, mut file: File) -> io::Result<Self> {
        let manifest = state.ready_result()?.clone();
        state
            .sealed
            .as_ref()
            .ok_or_else(|| invalid("volume output sealing absent"))?
            .verify(&mut file, &manifest.disk)?;
        Ok(Self {
            intent: state.intent.clone(),
            manifest,
            file,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sealed_output_requires_original_inode_exact_content_and_seal_metadata() {
        if unsafe { libc::geteuid() } != 0 {
            return;
        }
        let mut original = tempfile::NamedTempFile::new().unwrap();
        let identity = OutputIdentity::empty(original.as_file()).unwrap();
        original.write_all(b"original owned bytes").unwrap();
        original.as_file().sync_all().unwrap();
        original
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o400))
            .unwrap();
        let metadata = original.as_file().metadata().unwrap();
        let content = Content {
            sha256: format!("{:x}", Sha256::digest(b"original owned bytes")),
            size_bytes: 20,
        };
        let sealed = SealedOutput {
            identity,
            content: content.clone(),
            ctime: metadata.ctime(),
            ctime_ns: metadata.ctime_nsec(),
        };
        sealed.verify(original.as_file_mut(), &content).unwrap();
        let mut replacement = tempfile::NamedTempFile::new().unwrap();
        replacement.write_all(b"original owned bytes").unwrap();
        replacement
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o400))
            .unwrap();
        assert!(sealed.verify(replacement.as_file_mut(), &content).is_err());
        original.as_file_mut().rewind().unwrap();
        original.write_all(b"corrupt!").unwrap();
        original.as_file().sync_all().unwrap();
        assert!(sealed.verify(original.as_file_mut(), &content).is_err());
    }
}
