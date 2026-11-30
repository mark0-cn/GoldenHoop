//! Rootful runtime-rs pins sandbox state under /run/kata/<sid> and starts
//! QEMU as a child of the original containerd sandbox shim (which runs in
//! that sandbox's bundle). A real VM must hold an anonymous KVM VM fd.
use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
};

use serde::Deserialize;

use crate::reservation::native_id;

const BUNDLES: &str = "/run/containerd/io.containerd.runtime.v2.task/k8s.io";
const STATE: &str = "/run/kata";
const PROC_LIMIT: usize = 65_536;
const FD_LIMIT: usize = 65_536;
const MAX_STATE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VerifiedVm {
    pub qemu_pid: u32,
    pub qemu_start_ticks: u64,
    pub shim_pid: u32,
    pub shim_start_ticks: u64,
}

pub(super) fn original_gone(sandbox: &str, vm: VerifiedVm) -> bool {
    native_id(sandbox)
        && epoch_gone(vm.qemu_pid, vm.qemu_start_ticks)
        && epoch_gone(vm.shim_pid, vm.shim_start_ticks)
        && path_absent(&Path::new(STATE).join(sandbox))
        && path_absent(&Path::new(BUNDLES).join(sandbox))
}

pub(super) fn path_absent(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
}

fn epoch_gone(pid: u32, start: u64) -> bool {
    if pid <= 1 || start == 0 {
        return false;
    }
    let path = Path::new("/proc").join(pid.to_string()).join("stat");
    match File::open(path) {
        Err(error) => error.kind() == io::ErrorKind::NotFound,
        Ok(input) => read_bounded(input, 8192)
            .and_then(|stat| {
                std::str::from_utf8(&stat)
                    .ok()?
                    .rsplit_once(") ")?
                    .1
                    .split_ascii_whitespace()
                    .nth(19)?
                    .parse::<u64>()
                    .ok()
            })
            .is_some_and(|current| current != 0 && current != start),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Process {
    parent: u32,
    start: u64,
}

#[derive(Debug, Deserialize)]
struct SandboxState {
    hypervisor: Hypervisor,
    #[serde(default)]
    bootstrap: bool,
    #[serde(default)]
    vmm_exit_confirmed: bool,
}

#[derive(Debug, Deserialize)]
struct Hypervisor {
    hypervisor_type: String,
    id: String,
}

pub(super) fn attest(sandbox_id: &str, qemu: &Path, shim: &Path) -> Option<VerifiedVm> {
    if !native_id(sandbox_id) {
        return None;
    }
    let state_root = Path::new(STATE);
    let state = state_root.join(sandbox_id);
    let bundles = Path::new(BUNDLES);
    let bundle = bundles.join(sandbox_id);
    trusted_directory(state_root)?;
    trusted_directory(&state)?;
    trusted_directory(bundles)?;
    let original_bundle = trusted_directory(&bundle)?;
    if !state_matches(&state.join("state.json"), sandbox_id)
        || !fs::symlink_metadata(bundle.join("qmp.sock"))
            .ok()?
            .file_type()
            .is_socket()
    {
        return None;
    }
    let expected_qemu = executable(qemu)?;
    let expected_shim = executable(shim)?;
    let proc = Path::new("/proc");
    let mut owner = None;
    for (index, entry) in fs::read_dir(proc).ok()?.enumerate() {
        if index >= PROC_LIMIT {
            return None;
        }
        let entry = entry.ok()?;
        let Some(pid) = entry.file_name().to_str().and_then(numeric_pid) else {
            continue;
        };
        let path = entry.path();
        if !same_executable(&path, &expected_qemu) {
            continue;
        }
        let Some(child) = process(&path) else {
            continue;
        };
        let parent = proc.join(child.parent.to_string());
        if !same_executable(&parent, &expected_shim)
            || !fs::metadata(parent.join("cwd")).is_ok_and(|cwd| same_inode(&cwd, &original_bundle))
        {
            continue;
        }
        let shim_process = process(&parent)?;
        if !has_vm_fd(&path)
            || process(&path) != Some(child)
            || process(&parent) != Some(shim_process)
        {
            return None;
        }
        let candidate = VerifiedVm {
            qemu_pid: pid,
            qemu_start_ticks: child.start,
            shim_pid: child.parent,
            shim_start_ticks: shim_process.start,
        };
        if owner.replace(candidate).is_some() {
            return None;
        }
    }
    if !state_matches(&state.join("state.json"), sandbox_id)
        || !trusted_directory(&bundle).is_some_and(|current| same_inode(&current, &original_bundle))
    {
        return None;
    }
    owner
}

fn state_matches(path: &Path, sandbox_id: &str) -> bool {
    let state = || {
        let expected = fs::symlink_metadata(path).ok()?;
        if !expected.is_file() || !trusted(&expected) {
            return None;
        }
        let file = File::open(path).ok()?;
        let opened = file.metadata().ok()?;
        if !trusted(&opened) || !same_inode(&expected, &opened) {
            return None;
        }
        serde_json::from_slice::<SandboxState>(&read_bounded(file, MAX_STATE_BYTES)?).ok()
    };
    state().is_some_and(|value| {
        value.hypervisor.id == sandbox_id
            && value.hypervisor.hypervisor_type == "qemu"
            && !value.bootstrap
            && !value.vmm_exit_confirmed
    })
}

fn trusted_directory(path: &Path) -> Option<Metadata> {
    let meta = fs::symlink_metadata(path).ok()?;
    (meta.is_dir() && trusted(&meta)).then_some(meta)
}

pub(super) fn executable(path: &Path) -> Option<Metadata> {
    let meta = fs::metadata(path).ok()?;
    (meta.is_file() && meta.mode() & 0o111 != 0 && trusted(&meta)).then_some(meta)
}

pub(super) fn detached_qemu(vm: VerifiedVm, sandbox: &str, guest_image: &Path) -> bool {
    let proc = Path::new("/proc").join(vm.qemu_pid.to_string());
    let owner = Process {
        parent: vm.shim_pid,
        start: vm.qemu_start_ticks,
    };
    if process(&proc) != Some(owner) {
        return false;
    }
    let Some(bytes) = File::open(proc.join("cmdline"))
        .ok()
        .and_then(|f| read_bounded(f, 64 * 1024))
    else {
        return false;
    };
    no_network_args(&bytes, sandbox)
        && fs::metadata(guest_image).is_ok_and(|image| {
            image.is_file() && trusted(&image) && holds_readonly_image(&proc, &image)
        })
        && process(&proc) == Some(owner)
}

fn no_network_args(bytes: &[u8], sandbox: &str) -> bool {
    let Some(args) = bytes.strip_suffix(&[0]) else {
        return false;
    };
    let mut args = args.split(|byte| *byte == 0);
    if args.next().is_none_or(<[u8]>::is_empty) {
        return false;
    }
    let mut defaults_off = false;
    let mut user_config_off = false;
    let mut disk = None;
    let mut block = None;
    while let Some(arg) = args.next() {
        match arg {
            b"-nodefaults" => defaults_off = true,
            b"-no-user-config" => user_config_off = true,
            b"-nographic" | b"-no-reboot" => {}
            b"-name" | b"-kernel" | b"-append" | b"-smp" | b"-machine" | b"-cpu" | b"-m"
            | b"-rtc" | b"-vga" => {
                if args.next().is_none_or(|value| value.is_empty() || value[0] == b'-') {
                    return false;
                }
            }
            b"-chardev" => {
                if !args.next().is_some_and(|value| {
                    value == format!("socket,id=virtiofsd-chardev,path=/run/kata/{sandbox}/root/virtiofsd.sock").as_bytes()
                        || value == format!("socket,id=charconsole0,server=on,wait=off,path=/run/kata/{sandbox}/root/console.sock").as_bytes()
                }) {
                    return false;
                }
            }
            b"-qmp" => {
                if args.next()
                    .and_then(|value| std::str::from_utf8(value).ok())
                    .and_then(|value| value.strip_prefix("unix:fd="))
                    .and_then(|value| value.strip_suffix(",server=on,wait=off"))
                    .and_then(numeric_pid)
                    .is_none_or(|fd| fd <= 2)
                {
                    return false;
                }
            }
            b"-object" => {
                if !args.next().is_some_and(|value| {
                    value == b"rng-random,id=rng0,filename=/dev/urandom"
                        || value.strip_prefix(b"memory-backend-file,id=entire-guest-memory-share,mem-path=/dev/shm,size=")
                            .and_then(|value| value.strip_suffix(b",share=on,prealloc=off,readonly=off"))
                            .is_some_and(|size| !size.is_empty() && size.len() <= 16 && size.iter().all(|b| b.is_ascii_digit() || b"KMG".contains(b)))
                }) {
                    return false;
                }
            }
            b"-add-fd" if disk.is_none() => {
                let Some(source) = args.next().and_then(storage_arg) else {
                    return false;
                };
                disk = Some(source);
            }
            b"-blockdev" if block.is_none() => block = args.next(),
            b"-device" => {
                let Some(driver) = args.next().and_then(|value| value.split(|byte| *byte == b',').next()) else {
                    return false;
                };
                if !matches!(
                    driver,
                    b"pci-bridge"
                        | b"pcie-root-port"
                        | b"vhost-user-fs-pci"
                        | b"vhost-vsock-pci"
                        | b"virtio-rng-pci"
                        | b"virtio-serial-pci"
                        | b"virtconsole"
                        | b"virtio-blk-pci"
                        | b"virtio-scsi-pci"
                        | b"scsi-hd"
                        | b"nvdimm"
                        | b"virtio-mem-pci"
                        | b"virtio-balloon-pci"
                        | b"virtio-pmem-pci"
                ) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    // Kata 4.4 creates one raw guest image node. A free-form opaque label
    // alone is not enough: the same fdset must back the read-only file node.
    defaults_off && user_config_off && disk.zip(block).is_some_and(|((set, id), block)| {
        format!("driver=file,node-name=image-dev_{id},filename=/dev/fdset/{set},aio=threads,cache.direct=off,cache.no-flush=off,read-only=on").as_bytes() == block
    })
}

fn storage_arg(value: &[u8]) -> Option<(u32, &str)> {
    let mut parts = std::str::from_utf8(value).ok()?.split(',');
    let fd = numeric_pid(parts.next()?.strip_prefix("fd=")?)?;
    let set = numeric_pid(parts.next()?.strip_prefix("set=")?)?;
    let name = parts
        .next()?
        .strip_prefix("opaque=kata-block:dev_")?
        .strip_suffix(":block-source")?;
    (fd > 2
        && (1..=16).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && parts.next().is_none())
    .then_some((set, name))
}

fn holds_readonly_image(proc: &Path, image: &Metadata) -> bool {
    let Ok(fds) = fs::read_dir(proc.join("fd")) else {
        return false;
    };
    // QEMU duplicates the inherited fd into its fdset and closes the
    // launch-time number. Match the configured image inode in the live VM.
    fds.take(FD_LIMIT).filter_map(Result::ok).any(|fd| {
        let name = fd.file_name();
        if name.to_str().and_then(numeric_pid).is_none_or(|n| n <= 2) {
            return false;
        }
        let path = fd.path();
        readonly_storage_fd(proc, &name, &path, image)
    })
}

fn readonly_storage_fd(proc: &Path, name: &std::ffi::OsStr, path: &Path, image: &Metadata) -> bool {
    let matches_image = || fs::metadata(path).is_ok_and(|m| m.is_file() && same_inode(&m, image));
    if !matches_image() {
        return false;
    }
    let Some(flags) = File::open(proc.join("fdinfo").join(name))
        .ok()
        .and_then(|file| read_bounded(file, 4 * 1024))
    else {
        return false;
    };
    std::str::from_utf8(&flags)
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("flags:"))
                .map(str::trim)
        })
        .and_then(|mode| u64::from_str_radix(mode, 8).ok())
        .is_some_and(|mode| mode & (libc::O_ACCMODE | libc::O_PATH) as u64 == 0)
        && matches_image()
}

fn trusted(meta: &Metadata) -> bool {
    meta.uid() == 0 && meta.mode() & 0o022 == 0
}

fn same_inode(left: &Metadata, right: &Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

fn same_executable(process: &Path, pinned: &Metadata) -> bool {
    fs::metadata(process.join("exe")).is_ok_and(|exe| same_inode(&exe, pinned))
}

fn numeric_pid(value: &str) -> Option<u32> {
    let pid = value.parse::<u32>().ok().filter(|pid| *pid > 0)?;
    (pid.to_string() == value).then_some(pid)
}

fn process(root: &Path) -> Option<Process> {
    let buf = read_bounded(File::open(root.join("stat")).ok()?, 8192)?;
    process_fields(std::str::from_utf8(&buf).ok()?)
}

fn process_fields(value: &str) -> Option<Process> {
    let (_, trailing) = value.rsplit_once(") ")?;
    let mut fields = trailing.split_ascii_whitespace();
    if matches!(fields.next()?, "Z" | "X" | "x") {
        return None;
    }
    let parent = numeric_pid(fields.next()?)?;
    let start = fields
        .nth(17)?
        .parse::<u64>()
        .ok()
        .filter(|time| *time > 0)?;
    Some(Process { parent, start })
}

fn has_vm_fd(process: &Path) -> bool {
    if let Ok(fds) = fs::read_dir(process.join("fd")) {
        for (index, fd) in fds.enumerate() {
            if index >= FD_LIMIT {
                break;
            }
            if fd
                .ok()
                .and_then(|fd| fs::read_link(fd.path()).ok())
                .as_ref()
                .is_some_and(|path| {
                    path == Path::new("anon_inode:kvm-vm")
                        || path == Path::new("anon_inode:[kvm-vm]")
                })
            {
                return true;
            }
        }
    }
    false
}

fn read_bounded(input: File, limit: usize) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    input.take((limit + 1) as u64).read_to_end(&mut data).ok()?;
    (data.len() <= limit).then_some(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detached_vm_checks_the_live_root_disk_instead_of_the_closed_launch_fd() {
        use std::os::{fd::AsRawFd, unix::net::UnixStream};

        let disk = tempfile::NamedTempFile::new().unwrap();
        let meta = disk.as_file().metadata().unwrap();
        let proc = Path::new("/proc/self");
        assert!(!holds_readonly_image(proc, &meta)); // only writable so far
        let (socket, _peer) = UnixStream::pair().unwrap();
        let args = format!(
            "qemu\0-nodefaults\0-no-user-config\0-add-fd\0fd={},set=1,opaque=kata-block:dev_a07:block-source\0\
             -blockdev\0driver=file,node-name=image-dev_a07,filename=/dev/fdset/1,aio=threads,cache.direct=off,cache.no-flush=off,read-only=on\0",
            socket.as_raw_fd()
        );
        // QEMU can reuse the launch-time fd for a socket. It is not evidence.
        let parse = |args: &str| no_network_args(args.as_bytes(), "test-sandbox");
        assert!(parse(&args));
        assert!(!holds_readonly_image(proc, &meta));
        let file = File::open(disk.path()).unwrap();
        assert!(holds_readonly_image(proc, &meta));
        let unrelated = tempfile::NamedTempFile::new().unwrap();
        assert!(!holds_readonly_image(
            proc,
            &unrelated.as_file().metadata().unwrap()
        ));
        drop(file);
        assert!(!holds_readonly_image(proc, &meta));

        assert!(!parse(&args.replace("/fdset/1", "/fdset/2")));
        assert!(!parse(&args.replace("read-only=on", "read-only=off")));
        for suffix in [
            "--netdev=user\0",
            "-device\0virtio-net-pci\0",
            "-readconfig\0bogus\0",
            "-chardev\0socket,id=charconsole0,host=127.0.0.1,port=999\0",
        ] {
            assert!(!parse(&format!("{args}{suffix}")));
        }
    }

    #[test]
    fn vm_process_identity_reads_exact_parent_and_start_after_the_last_paren() {
        // State is field 3, parent is field 4, starttime is field 22.
        let raw = "101 (qemu) worker) S 57 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 567890 23";
        assert_eq!(
            process_fields(raw),
            Some(Process {
                parent: 57,
                start: 567890
            })
        );
        assert!(process_fields(&raw.replace(" S 57 ", " Z 57 ")).is_none());
        assert!(process_fields("101 (qemu) S 57 5").is_none());
    }
}
