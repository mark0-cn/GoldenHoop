//! Rootful runtime-rs pins sandbox state under /run/kata/<sid> and starts
//! QEMU as a child of the original containerd sandbox shim (which runs in
//! that sandbox's bundle). A real VM must hold an anonymous KVM VM fd.
use std::{
    fs::{self, File, Metadata},
    io::Read,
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

pub(super) fn detached_qemu(vm: VerifiedVm) -> bool {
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
    no_network_args(&bytes) && process(&proc) == Some(owner)
}

fn no_network_args(bytes: &[u8]) -> bool {
    let Some(args) = bytes.strip_suffix(&[0]) else {
        return false;
    };
    let mut args = args.split(|byte| *byte == 0).skip(1);
    let mut defaults_off = false;
    let mut user_config_off = false;
    while let Some(arg) = args.next() {
        let flag = arg.strip_prefix(b"--").or_else(|| arg.strip_prefix(b"-"));
        let option = flag.and_then(|flag| flag.split(|byte| *byte == b'=').next());
        match option {
            Some(b"nodefaults") if arg == b"-nodefaults" => defaults_off = true,
            Some(b"no-user-config") if arg == b"-no-user-config" => user_config_off = true,
            Some(b"net" | b"netdev" | b"nic" | b"readconfig" | b"set" | b"add-fd") => return false,
            Some(b"device") => {
                let Some(driver) = args
                    .next()
                    .filter(|_| arg == b"-device")
                    .and_then(|value| value.split(|byte| *byte == b',').next())
                else {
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
            _ => {}
        }
    }
    defaults_off && user_config_off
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
