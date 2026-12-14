#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use std::{
        fs,
        net::{IpAddr, SocketAddr},
        path::PathBuf,
        str::FromStr,
        sync::Arc,
        time::Duration,
    };

    use clap::Parser;
    use goldenhoop_firecracker::lifecycle::DriverConfig;
    use goldenhoop_kubernetes::{FirecrackerNodeServer, NodeVmJournal, NodeVmScope, NodeVmWorker};
    use kube::{
        Client, Config,
        config::{KubeConfigOptions, Kubeconfig},
    };
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgSslMode};
    use tokio::{
        net::TcpListener,
        signal::unix::{SignalKind, signal},
    };
    use uuid::Uuid;

    #[derive(Parser)]
    #[command(about = "Serve original Firecracker VM operations on one trusted Kubernetes node")]
    struct Args {
        #[arg(long)]
        node: String,
        #[arg(long)]
        node_uid: Uuid,
        #[arg(long)]
        scope: PathBuf,
        #[arg(long)]
        kubernetes_reader_kubeconfig: PathBuf,
        #[arg(long)]
        firecracker_config: PathBuf,
        #[arg(long)]
        postgres_url_file: PathBuf,
        #[arg(long)]
        listen: SocketAddr,
        #[arg(long)]
        controller_ca: PathBuf,
        #[arg(long, required = true)]
        controller_certificate_sha256: Vec<String>,
        #[arg(long)]
        certificate: PathBuf,
        #[arg(long)]
        key: PathBuf,
    }

    let args = Args::parse();
    let scope: NodeVmScope = serde_json::from_slice(&fs::read(args.scope)?)?;
    let native = DriverConfig::read(&args.firecracker_config)?;
    let secret = private_file(&args.postgres_url_file)?;
    let url = std::str::from_utf8(&secret)?.trim();
    let options =
        PgConnectOptions::from_str(url).map_err(|_| "invalid PostgreSQL configuration")?;
    let local = options.get_host() == "localhost"
        || options
            .get_host()
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if !local && !matches!(options.get_ssl_mode(), PgSslMode::VerifyFull) {
        return Err("a remote node journal requires PostgreSQL sslmode=verify-full".into());
    }
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    }
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(options)
        .await
        .map_err(|_| "could not connect to the node journal")?;
    let journal = NodeVmJournal::new(pool, scope.installation).await?;
    let config = Config::from_custom_kubeconfig(
        Kubeconfig::read_from(args.kubernetes_reader_kubeconfig)?,
        &KubeConfigOptions::default(),
    )
    .await?;
    let worker = NodeVmWorker::new(
        journal,
        Client::try_from(config)?,
        scope,
        args.node,
        args.node_uid,
        native,
    )?;
    let server = FirecrackerNodeServer::new(Arc::new(worker), &args.controller_certificate_sha256)?;
    let listener = TcpListener::bind(args.listen).await?;
    let mut terminate = signal(SignalKind::terminate())?;
    let key = private_file(&args.key)?;
    server
        .serve(
            listener,
            &fs::read(args.controller_ca)?,
            &fs::read(args.certificate)?,
            &key,
            async {
                tokio::select! { _ = terminate.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
            },
        )
        .await?;
    Ok(())
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn private_file(path: &std::path::Path) -> std::io::Result<zeroize::Zeroizing<Vec<u8>>> {
    use std::{
        fs::OpenOptions,
        io::{self, Read},
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };

    const LIMIT: u64 = 65536;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    let denied = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected a private root-owned node credential file",
        )
    };
    if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o077 != 0 || meta.len() > LIMIT {
        return Err(denied());
    }
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() as u64 > LIMIT {
        return Err(denied());
    }
    Ok(bytes)
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
fn main() -> std::process::ExitCode {
    eprintln!("the Firecracker node worker requires Linux x86_64");
    std::process::ExitCode::FAILURE
}
