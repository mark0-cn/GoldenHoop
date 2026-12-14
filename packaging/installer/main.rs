//! Single-file Linux installer. The release job appends its exact accepted
//! shell backend, then a little-endian length and an eight-byte format marker.
//! Both entry points use identical prompts, hash pins, checks and rollback.
use std::{
    env,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::process::CommandExt,
    },
    process::Command,
};

fn backend() -> io::Result<String> {
    let mut file = File::open("/proc/self/exe")?;
    let end = file.seek(SeekFrom::End(-16))?;
    let mut trailer = [0; 16];
    file.read_exact(&mut trailer)?;
    let size = u64::from_le_bytes(trailer[..8].try_into().expect("eight bytes"));
    if &trailer[8..] != b"GHWIZ001" || size >= end || !(1..=1_048_576).contains(&size) {
        return Err(io::Error::other("invalid GoldenHoop installer trailer"));
    }
    file.seek(SeekFrom::Start(end - size))?;
    let mut script = String::new();
    file.take(size).read_to_string(&mut script)?;
    if !script.starts_with("#!/usr/bin/env bash\n# installer-menu-contract:")
        || script.contains("@GOLDENHOOP_INSTALLER_")
        || script.contains("@GOLDENHOOP_VERSION@")
    {
        return Err(io::Error::other("unrendered installer backend"));
    }
    Ok(script)
}

// Hand a private anonymous script to bash without consuming the user's stdin,
// exceeding the argument size limit or leaving temporary executables on disk.
fn script_fd(source: &str) -> io::Result<File> {
    unsafe extern "C" {
        fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
    }
    // SAFETY: the fixed name is NUL-terminated. Zero flags allow the child
    // to read the anonymous file across exec via /proc/self/fd.
    let raw = unsafe { memfd_create(c"goldenhoop-wizard".as_ptr(), 0) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: memfd_create transferred sole ownership of a fresh descriptor.
    let mut file = unsafe { File::from_raw_fd(raw) };
    file.write_all(source.as_bytes())?;
    file.rewind()?;
    Ok(file)
}

fn shell(file: &File) -> Command {
    let mut cmd = Command::new("/bin/bash");
    cmd.env_remove("BASH_ENV")
        .env_remove("ENV")
        .arg("--noprofile")
        .arg("--norc")
        .arg(format!("/proc/self/fd/{}", file.as_raw_fd()));
    cmd
}

fn main() -> io::Result<()> {
    // The two artifacts deliberately share discovery, navigation, safety
    // prompts and input consumption, including the legacy pipe protocol.
    let file = script_fd(&backend()?)?;
    Err(shell(&file).args(env::args_os().skip(1)).exec())
}
