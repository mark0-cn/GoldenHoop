//! Actual trusted-parent contract harness, not a public volume provider/API.
//! The private fixture directory owns a permanent lease, journal and data file.
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
struct Args {
    #[arg(long)]
    directory: PathBuf,
    #[arg(long)]
    allow_runc_development: bool,
    #[command(subcommand)]
    action: Action,
}
#[derive(Subcommand)]
enum Action {
    Run {
        #[arg(long)]
        intent: PathBuf,
        #[arg(long)]
        hold_phase: Option<String>,
    },
    Reconcile,
    Verify {
        #[arg(long)]
        file: Option<PathBuf>,
    },
    RefuseReplay,
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use goldenhoop_images::volume::{
        FormatIntent, FormatPhase, FormatState, VerifiedVolumeDisk, VolumeFormatter,
    };
    use serde_json::{Value, json};
    use std::{
        fs::{File, OpenOptions},
        io::{self, Read, Write},
        os::{
            fd::AsRawFd,
            unix::fs::{MetadataExt, OpenOptionsExt},
        },
        path::{Component, Path},
    };

    fn invalid(message: &str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, message)
    }
    fn private_directory(path: &Path) -> io::Result<()> {
        if unsafe { libc::geteuid() } != 0
            || !path.is_absolute()
            || path
                .components()
                .any(|p| matches!(p, Component::CurDir | Component::ParentDir))
        {
            return Err(invalid("trusted root fixture directory required"));
        }
        let mut current = Some(path);
        while let Some(value) = current {
            let metadata = std::fs::symlink_metadata(value)?;
            if !metadata.is_dir()
                || metadata.file_type().is_symlink()
                || metadata.uid() != 0
                || metadata.mode() & 0o022 != 0
                || value == path && metadata.mode() & 0o7777 != 0o700
            {
                return Err(invalid("fixture directory ownership differs"));
            }
            current = value.parent();
        }
        Ok(())
    }
    fn read<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != 0
            || metadata.mode() & 0o022 != 0
            || metadata.nlink() != 1
            || metadata.len() > 65536
        {
            return Err(invalid("private fixture record differs"));
        }
        let mut bytes = Vec::new();
        file.take(65537).read_to_end(&mut bytes)?;
        if bytes.len() > 65536 {
            return Err(invalid("fixture record exceeds bound"));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
    fn atomic_json(path: &Path, value: &impl serde::Serialize) -> io::Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| invalid("record parent absent"))?;
        let temporary = parent.join(format!("journal-{}.next", uuid::Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&temporary)?;
        let result = (|| {
            file.write_all(&serde_json::to_vec(value)?)?;
            file.sync_all()?;
            std::fs::rename(&temporary, path)?;
            File::open(parent)?.sync_all()
        })();
        if result.is_err() {
            match std::fs::remove_file(&temporary) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
        }
        result
    }
    fn writer(
        directory: &Path,
        hold: Option<FormatPhase>,
    ) -> impl FnMut(&FormatState) -> io::Result<()> + '_ {
        let path = directory.join("journal.json");
        move |state| {
            state.validate(&state.intent, &state.engine_id, state.host_boot_id)?;
            if path.exists() {
                let old: FormatState = read(&path)?;
                state.same_operation(&old)?;
            }
            atomic_json(&path, state)?;
            if hold == Some(state.phase) {
                atomic_json(
                    &directory.join("held.json"),
                    &json!({"pid":std::process::id(),"phase":state.phase,"nonce":state.nonce,"state":state}),
                )?;
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
            Ok(())
        }
    }
    fn describe(output: VerifiedVolumeDisk) -> io::Result<Value> {
        let (intent, manifest, file) = output.into_parts();
        let metadata = file.metadata()?;
        Ok(
            json!({"typed_output":true,"intent":intent,"manifest":manifest,"file":{"device":metadata.dev(),"inode":metadata.ino(),"links":metadata.nlink(),"uid":metadata.uid(),"gid":metadata.gid(),"mode":metadata.mode()&0o7777,"size":metadata.len()}}),
        )
    }
    pub async fn run(args: Args) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        private_directory(&args.directory)?;
        let lease_path = args.directory.join("lease");
        let lease = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(lease_path)?;
        let metadata = lease.metadata()?;
        if !metadata.is_file()
            || metadata.uid() != 0
            || metadata.mode() & 0o7777 != 0o600
            || metadata.nlink() != 1
            || unsafe { libc::flock(lease.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0
        {
            return Err(invalid("original fixture lease is unavailable").into());
        }
        let formatter = VolumeFormatter::connect(args.allow_runc_development).await?;
        let journal = args.directory.join("journal.json");
        let output = args.directory.join("volume.ext4");
        let report = match args.action {
            Action::Run { intent, hold_phase } => {
                if journal.exists() {
                    return Err(invalid(
                        "original journal exists; never rerun a started operation",
                    )
                    .into());
                }
                let intent: FormatIntent = read(&intent)?;
                intent.request()?;
                let hold = hold_phase
                    .map(|s| serde_json::from_value::<FormatPhase>(Value::String(s)))
                    .transpose()?;
                let file = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                    .open(&output)?;
                let mut state = formatter.reserve(intent, &file)?;
                match formatter
                    .run(&mut state, file, writer(&args.directory, hold))
                    .await
                {
                    Ok(value) => {
                        json!({"passed":true,"phase":state.phase,"output":describe(value)?})
                    }
                    Err(error) => {
                        json!({"passed":false,"phase":state.phase,"error":error.to_string(),"state_error":state.error,"pending":state.pending})
                    }
                }
            }
            Action::Reconcile => {
                let mut state: FormatState = read(&journal)?;
                formatter
                    .reconcile(&mut state, writer(&args.directory, None))
                    .await?;
                let output = if state.ready_result().is_ok() {
                    describe(
                        formatter
                            .verified_output(&state, File::open(&output)?)
                            .await?,
                    )?
                } else {
                    json!({"typed_output":false})
                };
                json!({"passed":true,"phase":state.phase,"reconciled":true,"original_result_error":state.error,"output":output})
            }
            Action::Verify { file } => {
                let state: FormatState = read(&journal)?;
                let result = formatter
                    .verified_output(&state, File::open(file.as_deref().unwrap_or(&output))?)
                    .await;
                match result {
                    Ok(value) => json!({"passed":true,"output":describe(value)?}),
                    Err(error) => json!({"passed":false,"error":error.to_string()}),
                }
            }
            Action::RefuseReplay => {
                let mut state: FormatState = read(&journal)?;
                let result = formatter
                    .run(
                        &mut state,
                        File::open(&output)?,
                        writer(&args.directory, None),
                    )
                    .await;
                json!({"passed":result.is_err(),"replay_refused":result.is_err(),"phase":state.phase})
            }
        };
        println!("{}", serde_json::to_string(&report)?);
        if report["passed"] != true {
            std::process::exit(2);
        }
        Ok(())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args = Args::parse();
    #[cfg(target_os = "linux")]
    return linux::run(args).await;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = args;
        Err("the trusted volume formatter parent requires Linux".into())
    }
}
