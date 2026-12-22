//! Build only brand-new private disks. Never mount a guest volume or ask
//! a host image tool to parse an existing sandbox disk.
use super::*;
use std::{
    fs::OpenOptions,
    os::unix::fs::FileExt,
    process::{Command, Stdio},
};
const MIB: u64 = 1 << 20;
const FIRST: u32 = 2048;

fn mbr(bytes: u64, serial: Uuid) -> Result<[u8; 512]> {
    if bytes < 256 * MIB || !bytes.is_multiple_of(MIB) || serial.is_nil() {
        return Err(INVALID);
    }
    let sectors = u32::try_from(bytes / 512).map_err(|_| INVALID)?;
    let mut sector = [0_u8; 512];
    // Windows uses this disk signature to recognize the same private disk
    // on a new machine. The system disk stays first in the boot order.
    let signature = (serial.as_u128() as u32).max(1);
    sector[440..444].copy_from_slice(&signature.to_le_bytes());
    sector[447..450].copy_from_slice(&[32, 33, 0]);
    sector[450] = 7;
    sector[451..454].copy_from_slice(&[254, 255, 255]);
    sector[454..458].copy_from_slice(&FIRST.to_le_bytes());
    sector[458..462].copy_from_slice(&(sectors - FIRST).to_le_bytes());
    sector[510..].copy_from_slice(&[0x55, 0xaa]);
    Ok(sector)
}

fn run(binary: &str, dir: &Path, args: &[&str]) -> Result<()> {
    let status = Command::new(binary)
        .current_dir(dir)
        .args(args)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| UNSUPPORTED)?;
    if status.success() {
        Ok(())
    } else {
        Err(FAILED)
    }
}
fn temporary(dir: &Path, name: &str, bytes: u64) -> Result<File> {
    let file = OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .open(dir.join(name))
        .map_err(|_| CAPACITY)?;
    file.set_len(bytes).map_err(|_| CAPACITY)?;
    Ok(file)
}

// The formatted partition is mostly holes. Copy initialized regions only;
// never write or read the entire virtual capacity during a first launch.
fn project(dir: &Path, bytes: u64, serial: Uuid) -> Result<()> {
    let sector = mbr(bytes, serial)?;
    let payload = bytes - MIB;
    let partition = temporary(dir, "partition", payload)?;
    run(
        "/usr/sbin/mkntfs",
        dir,
        &[
            "-F",
            "-Q",
            "-s",
            "512",
            "-p",
            "2048",
            "-H",
            "255",
            "-S",
            "63",
            "-L",
            "GH-Projects",
            "partition",
        ],
    )?;
    let mut header = [0u8; 512];
    partition
        .read_exact_at(&mut header, 0)
        .map_err(|_| VERIFY)?;
    if &header[3..11] != b"NTFS    "
        || header[28..32] != FIRST.to_le_bytes()
        || header[510..] != [0x55, 0xaa]
    {
        return Err(VERIFY);
    }
    let disk = temporary(dir, "new.raw", bytes)?;
    disk.write_all_at(&sector, 0).map_err(|_| CAPACITY)?;
    let mut buf = vec![0; MIB as usize];
    for offset in (0..payload).step_by(buf.len()) {
        if goldenhoop_runtime::disk::is_hole(&partition, offset, buf.len()).map_err(|_| FAILED)? {
            continue;
        }
        partition
            .read_exact_at(&mut buf, offset)
            .map_err(|_| VERIFY)?;
        disk.write_all_at(&buf, offset + MIB)
            .map_err(|_| CAPACITY)?;
    }
    run(
        "/usr/bin/qemu-img",
        dir,
        &["convert", "-f", "raw", "-O", "qcow2", "new.raw", "layer"],
    )
}

/// Only an empty controller-created file can be initialized. Existing files
/// are checked for type and virtual capacity without following backing names.
pub(super) fn prepare(
    file: &mut File,
    slot: Slot,
    bytes: u64,
    initialize: bool,
    serial: Uuid,
) -> Result<()> {
    let meta = file.metadata().map_err(|_| IDENTITY)?;
    if !meta.is_file()
        || meta.uid() != 65532
        || meta.mode() & 0o777 != 0o600
        || meta.nlink() != 1
        || serial.is_nil()
    {
        return Err(IDENTITY);
    }
    if meta.len() == 0 {
        if !initialize {
            return Err(IDENTITY);
        }
        let tmp = tempfile::tempdir().map_err(|_| CAPACITY)?;
        let dir = tmp.path();
        match slot {
            Slot::System => run(
                "/usr/bin/qemu-img",
                dir,
                &["create", "-f", "qcow2", "layer", &bytes.to_string()],
            )?,
            Slot::Project => project(dir, bytes, serial)?,
        }
        let mut source = File::open(dir.join("layer")).map_err(|_| FAILED)?;
        let size = source.metadata().map_err(|_| FAILED)?.len();
        if io::copy(&mut source, file).map_err(|_| CAPACITY)? != size {
            return Err(VERIFY);
        }
        file.sync_all().map_err(|_| CAPACITY)?;
    }
    let mut header = [0u8; 32];
    file.read_exact_at(&mut header, 0).map_err(|_| VERIFY)?;
    if &header[..4] != b"QFI\xfb"
        || header[8..20] != [0u8; 12]
        || header[24..32] != bytes.to_be_bytes()
    {
        return Err(IDENTITY);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ntfs_layout_uses_a_stable_bounded_partition() {
        let serial = Uuid::from_u128(22001);
        let bytes = 32 << 30;
        let m = mbr(bytes, serial).unwrap();
        assert_eq!(m[440..444], 22001u32.to_le_bytes());
        assert_eq!(m[450], 7);
        assert_eq!(m[454..458], 2048u32.to_le_bytes());
        assert_eq!(m[458..462], ((bytes / 512 - 2048) as u32).to_le_bytes());
        assert!(mbr(2u64 << 40, serial).is_err());
        assert!(mbr(1 << 20, serial).is_err());
        assert!(mbr(bytes, Uuid::nil()).is_err());
    }
}
