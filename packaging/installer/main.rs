//! Single-file Linux installer. The release job appends its exact accepted
//! shell backend, then a little-endian length and an eight-byte format marker.
//! Both entry points use identical prompts, hash pins, checks and rollback.
use std::{
    env,
    ffi::OsString,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsFd, AsRawFd, FromRawFd},
        unix::process::CommandExt,
    },
    path::PathBuf,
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

fn prompt(input: &mut File, label: &str) -> io::Result<String> {
    eprint!("{label} ");
    io::stderr().flush()?;
    // Reading ahead would steal piped answers from the selected backend.
    let mut data = Vec::new();
    let mut byte = [0];
    while input.read(&mut byte)? == 1 {
        if byte[0] == b'\n' {
            break;
        }
        if byte[0] == 0 || data.len() >= 4096 {
            return Err(io::Error::other("invalid answer"));
        }
        data.push(byte[0]);
    }
    Ok(String::from_utf8(data)
        .map_err(io::Error::other)?
        .trim()
        .to_owned())
}

fn main() -> io::Result<()> {
    let script = backend()?;
    let file = script_fd(&script)?;
    let args = env::args_os().skip(1).collect::<Vec<OsString>>();
    if !args.is_empty()
        && !matches!(
            args[0].to_str(),
            Some("--cached-release" | "--offline-deps")
        )
    {
        return Err(shell(&file).args(args).exec());
    }
    let version = script
        .lines()
        .find_map(|line| {
            line.strip_prefix("readonly version='")
                .and_then(|v| v.strip_suffix('\''))
        })
        .ok_or_else(|| io::Error::other("missing version"))?;
    let menu = script
        .split_once("cat <<'GOLDENHOOP_MENU'\n")
        .and_then(|(_, s)| s.split_once("\nGOLDENHOOP_MENU\n"))
        .map(|(menu, _)| menu)
        .ok_or_else(|| io::Error::other("missing installer menu"))?;
    if menu.lines().count() != 15
        || !menu.lines().enumerate().all(|(i, line)| {
            line.split_whitespace()
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                == Some((i + 1) % 15)
        })
    {
        return Err(io::Error::other("incomplete menu"));
    }
    let mut input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut offline = PathBuf::new();
    loop {
        println!(
            "\nGoldenHoop {version} · {}\n{menu}",
            if offline.as_os_str().is_empty() {
                "在线安装"
            } else {
                "离线安装"
            }
        );
        let answer = prompt(&mut input, "请输入编号：")?;
        if answer == "0" || answer.is_empty() {
            return Ok(());
        }
        let Ok(choice @ 1..=14) = answer.parse::<u8>() else {
            eprintln!("请输入 0 到 14 之间的编号。");
            continue;
        };
        if choice == 4 {
            let path = PathBuf::from(prompt(&mut input, "同版本离线包路径：")?).canonicalize()?;
            if !path.is_file() {
                return Err(io::Error::other("请选择普通文件。"));
            }
            offline = path;
            continue;
        }
        let status = shell(&file)
            .arg("--wizard-choice")
            .arg(choice.to_string())
            .arg(&offline)
            .args(&args)
            .status()?;
        if !status.success() {
            std::process::exit(status.code().unwrap_or(1));
        }
    }
}
