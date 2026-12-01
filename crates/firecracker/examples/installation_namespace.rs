//! Kernel and systemd fixture. It does not start a manager or advertise KVM.

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use goldenhoop_firecracker::lifecycle::installation::{
        NamespaceStart, RESTART_FOR_NAMESPACE, acquire,
    };
    use std::path::PathBuf;
    let mut args = std::env::args_os().skip(1);
    let installation: uuid::Uuid = args
        .next()
        .and_then(|value| value.into_string().ok())
        .ok_or("missing fixture installation")?
        .parse()?;
    let root = PathBuf::from(args.next().ok_or("missing fixture data root")?);
    if args.next().is_some() {
        return Err("unexpected fixture argument".into());
    }
    match acquire(installation, &root)? {
        NamespaceStart::RestartRequired => std::process::exit(RESTART_FOR_NAMESPACE),
        NamespaceStart::Retirement(_) => {
            return Err("the namespace fixture cannot retire a native installation".into());
        }
        NamespaceStart::Joined(_owner) => loop {
            std::thread::park();
        },
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("the namespace fixture requires a Linux systemd service");
    std::process::ExitCode::FAILURE
}
