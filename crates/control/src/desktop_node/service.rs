use goldenhoop_control::qemu::desktop::*;
use serde_json::{Value, json};
use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    os::fd::AsRawFd,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
};
use uuid::Uuid;
mod directory;
mod files;
mod libvirt;
mod project_files;
use libvirt::Machine;
mod boot;
mod snapshot;
mod volume;
type Result<T> = std::result::Result<T, &'static str>;
const UNAVAILABLE: &str = "unavailable";
const IDENTITY: &str = "changed";
const BUSY: &str = "busy";
const INVALID: &str = "invalid";
const AGENT: &str = "guest";
const VERIFY: &str = "verification";
const CAPACITY: &str = "capacity";
const FAILED: &str = "operation";
const UNSUPPORTED: &str = "unsupported";

pub(super) fn run() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut prefix = [0; 4];
    input.read_exact(&mut prefix)?;
    let n = u32::from_be_bytes(prefix);
    if n == 0 || n > 4096 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut message = vec![0; n as usize];
    input.read_exact(&mut message)?;
    let reply = serde_json::from_slice::<Message>(&message)
        .map_err(|_| INVALID)
        .and_then(|m| dispatch(m, &mut input))
        .unwrap_or_else(|reason| Reply::Failure {
            reason: reason.into(),
        });
    respond(reply)
}

fn respond(result: Reply) -> io::Result<()> {
    let bytes = serde_json::to_vec(&result)?;
    if bytes.len() > 1 << 20 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut out = io::stdout().lock();
    out.write_all(&(bytes.len() as u32).to_be_bytes())?;
    out.write_all(&bytes)?;
    out.flush()
}

fn dispatch(message: Message, input: &mut impl Read) -> Result<Reply> {
    let t = message.target;
    let expected = env::var("GH_DESKTOP_INSTALLATION").map_err(|_| INVALID)?;
    let ns = env::var("GH_DESKTOP_NAMESPACE").map_err(|_| INVALID)?;
    if t.installation.to_string() != expected
        || [t.installation, t.pod, t.sandbox, t.vmi]
            .iter()
            .any(Uuid::is_nil)
        || ns.is_empty()
        || ns.len() > 63
        || ns.starts_with('-')
        || ns.ends_with('-')
        || !ns
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(IDENTITY);
    }
    let volumes = Path::new("/var/lib/kubelet/pods")
        .join(t.pod.to_string())
        .join("volumes/kubernetes.io~empty-dir");
    let runtime = volumes.join("libvirt-runtime");
    let vnc = volumes
        .join("private")
        .join(t.vmi.to_string())
        .join("virt-vnc");
    let socket = runtime.join("virtqemud-sock");
    let overlay = volumes.join("ephemeral-disks/disk-data/system/disk.qcow2");
    if ![&vnc, &socket].iter().all(|p| {
        p.canonicalize().is_ok_and(|c| c == **p)
            && p.symlink_metadata()
                .is_ok_and(|m| m.file_type().is_socket() && m.uid() == 107)
    }) {
        return Err(IDENTITY);
    }
    let dir = File::open(&runtime).map_err(|_| IDENTITY)?;
    dir.try_lock().map_err(|_| BUSY)?;
    // One process per request. The directory-relative socket also works
    // when the kubelet's path is longer than sockaddr_un.sun_path.
    // Stay on the directory inode we locked even if the Pod disappears.
    env::set_current_dir(format!("/proc/self/fd/{}", dir.as_raw_fd())).map_err(|_| IDENTITY)?;
    let native = overlay.canonicalize().is_ok_and(|p| p == overlay)
        && overlay
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.uid() == 107 && m.nlink() == 1);
    let space = if native {
        fs2::available_space(&overlay).ok()
    } else {
        None
    };
    let vm = Machine::open(&format!("{ns}_gh-run-{}", t.sandbox))?;
    match message.request {
        Request::ConfigurePointer => vm.pointer(),
        Request::Mount {
            slot,
            bytes,
            initialize,
            serial,
        } if native => vm.attach(slot, bytes, initialize, serial),
        Request::Sleep { op, point } if native && !point.is_nil() => vm.hibernate(op, point),
        Request::Drive { serial, op } if native && op.valid() => vm.drive(serial, op),
        Request::DriveUpload {
            serial,
            folder,
            file,
        } if native => vm.drive_upload(serial, &folder, file, input),
        Request::ListFiles => {
            if native && vm.in_progress()? {
                return Err(BUSY);
            }
            vm.list_files()
        }
        Request::Export { name } => {
            if native && vm.in_progress()? {
                return Err(BUSY);
            }
            vm.export(&name)
        }
        Request::Upload(upload) => {
            if native && vm.in_progress()? {
                return Err(BUSY);
            }
            vm.upload(upload, input)
        }
        Request::Inspect => vm.status(native),
        Request::Snapshot(a) if native && a.valid() => vm.mutate(a, space),
        _ => Err(UNSUPPORTED),
    }
}
