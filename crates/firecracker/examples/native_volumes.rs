//! Root-only conformance harness for the private native backing store.
//! Lease actions reserve/close metadata only; no VMM alias or guest mount exists.
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
struct Args {
    #[arg(long)]
    root: PathBuf,
    #[arg(long)]
    installation: uuid::Uuid,
    #[arg(long)]
    policy: PathBuf,
    #[arg(long)]
    request: Option<PathBuf>,
    #[command(subcommand)]
    action: Action,
}
#[derive(Subcommand)]
enum Action {
    Initialize,
    Upgrade,
    Provision,
    Inspect,
    ObserveReady,
    Reconcile,
    Collect,
    ReserveAttachment,
    CloseAttachment,
    PrepareAttachment {
        #[arg(long)]
        hold: bool,
    },
}

#[cfg(target_os = "linux")]
async fn execute(
    args: Args,
) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
    use goldenhoop_firecracker::volumes::{NativeVolumePolicy, NativeVolumeStore};
    use goldenhoop_runtime::volumes::{ManagedVolumeAttachment, ManagedVolumeRequest};
    use serde_json::json;
    use std::{
        fs::OpenOptions,
        io::{self, Read, Write},
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        path::Path,
    };
    type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
    fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(path)?;
        let m = file.metadata()?;
        if !m.is_file()
            || m.uid() != 0
            || m.mode() & 0o022 != 0
            || m.nlink() != 1
            || m.len() > 65536
        {
            return Err(io::Error::other("private conformance input differs").into());
        }
        let mut bytes = Vec::new();
        file.take(65537).read_to_end(&mut bytes)?;
        if bytes.len() > 65536 {
            return Err(io::Error::other("private conformance input exceeds bound").into());
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
    if unsafe { libc::geteuid() } != 0 {
        return Err(io::Error::other("native volume conformance requires root").into());
    }
    let policy: NativeVolumePolicy = read(&args.policy)?;
    if matches!(args.action, Action::Initialize) {
        NativeVolumeStore::initialize(&args.root, args.installation, policy)?;
        return Ok(
            json!({"result":"initialized","installation":args.installation,"lease_dispatch_supported":false}),
        );
    }
    if matches!(args.action, Action::Upgrade) {
        NativeVolumeStore::upgrade(&args.root, args.installation, policy)?;
        return Ok(json!({"result":"upgraded","root_format":2,"lease_dispatch_supported":false}));
    }
    let store = NativeVolumeStore::open(&args.root, args.installation, policy)?;
    let path = args
        .request
        .ok_or_else(|| io::Error::other("original request required"))?;
    if matches!(
        args.action,
        Action::ReserveAttachment | Action::CloseAttachment | Action::PrepareAttachment { .. }
    ) {
        let request: ManagedVolumeAttachment = read(&path)?;
        if let Action::PrepareAttachment { hold } = args.action {
            let prepared = store.prepare_attachment(&request)?;
            let observation = prepared.observe()?;
            if hold {
                println!(
                    "{}",
                    json!({"result":"prepared","pid":std::process::id(),"observation":observation})
                );
                std::io::stdout().flush()?;
                // The actual fixture owns this original process and kills it
                // via pidfd. The opaque mount and lease stay in this frame.
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
            return Ok(json!({"result":"prepared","observation":observation}));
        }
        let status = if matches!(args.action, Action::ReserveAttachment) {
            store.reserve_attachment(&request)?
        } else {
            store.close_attachment(&request)?
        };
        return Ok(json!({"result":"observed","status":status,"guest_mount_observed":false}));
    }
    let request: ManagedVolumeRequest = read(&path)?;
    match args.action {
        Action::Provision | Action::ObserveReady => {
            let ready = if matches!(args.action, Action::Provision) {
                store.provision(&request).await?
            } else {
                store.observe_ready(&request)?
            };
            ready.validate_for(&request)?;
            Ok(
                json!({"result":"ready","reference":ready.reference(),"status":store.inspect(&request)?}),
            )
        }
        Action::Inspect => Ok(json!({"result":"observed","status":store.inspect(&request)?})),
        Action::Reconcile => {
            Ok(json!({"result":"observed","status":store.reconcile(&request).await?}))
        }
        Action::Collect => {
            let collected = store.collect(&request).await?;
            collected.validate_for(&request)?;
            Ok(
                json!({"result":"collected","receipt":collected.receipt(),"status":store.inspect(&request)?}),
            )
        }
        Action::Initialize
        | Action::Upgrade
        | Action::ReserveAttachment
        | Action::CloseAttachment
        | Action::PrepareAttachment { .. } => unreachable!(),
    }
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let args = Args::parse();
    #[cfg(target_os = "linux")]
    match execute(args).await {
        Ok(value) => {
            println!("{value}");
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            println!(
                "{}",
                serde_json::json!({"result":"refused","error":error.to_string()})
            );
            std::process::ExitCode::from(2)
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = args;
        eprintln!("native persistent-volume backing conformance requires Linux root");
        std::process::ExitCode::from(2)
    }
}
