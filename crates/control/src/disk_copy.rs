//! This mode runs without a service account, database, or network. Paths are
//! fixed by the Pod contract. Treat the entire guest, including the boot sector,
//! as opaque bytes. Never mount a guest partition on the node.
use goldenhoop_protocol::qemu::{GIB, MAX_DISK};
use goldenhoop_runtime::disk::{clone_extents, is_hole};
use ring::digest::{Context, SHA256};
#[cfg(test)]
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{self, Seek, SeekFrom, Write},
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

fn invalid() -> io::Error {
    io::Error::other("Unexpected offline disk identity or format")
}

fn copy(source: &Path, destination: &Path, original: u64) -> io::Result<serde_json::Value> {
    let input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(source)?;
    let before = input.metadata()?;
    let bytes = before.len();
    if !before.is_file()
        || before.nlink() != 1
        || !(512..=MAX_DISK).contains(&bytes)
        || !bytes.is_multiple_of(512)
        || !(512..=bytes).contains(&original)
        || !original.is_multiple_of(512)
        || bytes > original.div_ceil(GIB) * GIB
    {
        return Err(invalid());
    }
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o660)
        .custom_flags(libc::O_NOFOLLOW)
        .open(destination)?;
    let mut hash = Context::new(&SHA256);
    let cloned = clone_extents(&input, &output)?;
    static ZERO: [u8; 65536] = [0; 65536];
    let mut prefix = None;
    let mut buf = vec![0; 4 << 20];
    let mut consumed = 0;
    let mut written = 0;
    while consumed < bytes {
        let wanted = (bytes - consumed).min(buf.len() as u64) as usize;
        let data = &mut buf[..wanted];
        if is_hole(&input, consumed, wanted)? {
            data.fill(0);
        } else {
            input.read_exact_at(data, consumed)?;
        }
        if consumed == 0
            && [
                b"QFI\xfb".as_slice(),
                b"KDMV",
                b"vhdxfile",
                b"conectix",
                b"<<< Oracle VM VirtualBox",
            ]
            .iter()
            .any(|h| data.starts_with(h))
        {
            return Err(invalid());
        }
        // CDI can round an imported filesystem disk up to a GiB. Verify the
        // exact submitted raw range and require all added bytes to be zero.
        let n = original.saturating_sub(consumed).min(wanted as u64) as usize;
        hash.update(&data[..n]);
        if consumed < original && consumed + wanted as u64 >= original {
            prefix = Some(hex::encode(hash.clone().finish()));
        }
        if data[n..].iter().any(|b| *b != 0) {
            return Err(invalid());
        }
        hash.update(&data[n..]);
        if cloned {
            consumed += wanted as u64;
            continue;
        }
        // Coalesce adjacent non-empty regions. Seek past zeros and preserve the
        // logical length even if the final extent, or the whole disk, is empty.
        const BLOCK: usize = 64 * 1024;
        let mut start = None;
        for (i, chunk) in data.chunks(BLOCK).enumerate() {
            if chunk != &ZERO[..chunk.len()] {
                start.get_or_insert(i * BLOCK);
            } else if let Some(pos) = start.take() {
                output.seek(SeekFrom::Start(consumed + pos as u64))?;
                output.write_all(&data[pos..i * BLOCK])?;
                written += (i * BLOCK - pos) as u64;
            }
        }
        if let Some(pos) = start {
            output.seek(SeekFrom::Start(consumed + pos as u64))?;
            output.write_all(&data[pos..])?;
            written += (wanted - pos) as u64;
        }
        consumed += wanted as u64;
    }
    output.set_len(bytes)?;
    output.sync_all()?;
    File::open(destination.parent().ok_or_else(invalid)?)?.sync_all()?;
    let after = input.metadata()?;
    if before.modified()? != after.modified()?
        || before.ctime() != after.ctime()
        || before.ctime_nsec() != after.ctime_nsec()
        || before.len() != after.len()
        || output.metadata()?.len() != bytes
    {
        return Err(invalid());
    }
    Ok(
        serde_json::json!({"bytes":bytes,"sha256":hex::encode(hash.finish()),"original_sha256":prefix,"written":written}),
    )
}

pub(super) fn run(original: u64) -> io::Result<()> {
    let receipt = copy(
        Path::new("/input/disk.img"),
        Path::new("/output/disk.img"),
        original,
    )?;
    let mut log = OpenOptions::new()
        .write(true)
        .truncate(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open("/dev/termination-log")?;
    log.write_all(receipt.to_string().as_bytes())?;
    log.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_sparse_copy_is_replay_safe() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source");
        let dst = dir.path().join("target");
        let mut data = vec![0u8; (9 << 20) + 512];
        for p in [0, 65535, 3 << 20, (4 << 20) + 50, 8 << 20] {
            data[p] = 101;
        }
        std::fs::write(&src, &data).unwrap();
        let receipt = copy(&src, &dst, data.len() as u64).unwrap();
        assert_eq!(receipt["bytes"], data.len());
        assert_eq!(receipt["sha256"], format!("{:x}", Sha256::digest(&data)));
        assert!(receipt["written"].as_u64().unwrap() < data.len() as u64 / 2);
        assert_eq!(std::fs::read(&dst).unwrap(), data);
        assert!(copy(&src, &dst, data.len() as u64).is_err());
        std::fs::write(&dst, b"changed").unwrap();
        assert_eq!(std::fs::read(&src).unwrap(), data);
    }

    #[test]
    fn verified_prefix_and_zero_padding_only() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("padded");
        let mut input = vec![0u8; 8 << 20];
        input[11] = 84;
        let original = (4 << 20) + 512;
        std::fs::write(&src, &input).unwrap();
        let result = copy(&src, &dir.path().join("copy"), original as u64).unwrap();
        assert_eq!(
            result["original_sha256"],
            format!("{:x}", Sha256::digest(&input[..original]))
        );
        assert_eq!(result["sha256"], format!("{:x}", Sha256::digest(&input)));
        input[original] = 1;
        std::fs::write(&src, &input).unwrap();
        assert!(copy(&src, &dir.path().join("refused"), original as u64).is_err());
    }

    #[test]
    fn refuse_links_truncated_disks_and_backing_chains() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source");
        let target = dir.path().join("target");
        let link = dir.path().join("alias");
        std::fs::write(&src, [0; 511]).unwrap();
        assert!(copy(&src, &target, 512).is_err());
        std::os::unix::fs::symlink(&src, &link).unwrap();
        std::fs::write(&src, [0; 512]).unwrap();
        assert!(copy(&link, &target, 512).is_err());
        assert!(copy(&src, &link, 512).is_err());
        let mut raw = [0; 512];
        raw[..4].copy_from_slice(b"QFI\xfb");
        std::fs::write(&src, raw).unwrap();
        assert!(copy(&src, &target, 512).is_err());
    }
}
