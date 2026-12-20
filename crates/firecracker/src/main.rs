use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "goldenhoop-firecracker", version)]
struct Args {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Calculate a native envelope. Does not inspect or change a running installation.
    PlanCapacity {
        #[arg(long)]
        cpu_millis: u64,
        #[arg(long)]
        memory_mib: u64,
        #[arg(long)]
        free_mib: u64,
        #[arg(long)]
        rootfs_mib: u64,
        #[arg(long)]
        commands_only: bool,
    },
    /// Foreground native installation service, independent of the API worker.
    Manage {
        #[arg(long)]
        config: std::path::PathBuf,
    },
    /// Foreground manager with a mount namespace retained by a systemd unit.
    ManageInstalled {
        #[arg(long)]
        config: std::path::PathBuf,
        #[arg(long)]
        installation: uuid::Uuid,
    },
    /// Request draining; the service's parent still confirms final collection.
    ManagerStop {
        #[arg(long)]
        config: std::path::PathBuf,
    },
    /// Stage retirement of a stopped, positively drained installed namespace.
    RequestRetirement {
        #[arg(long)]
        config: std::path::PathBuf,
    },
    /// Stage a drained installation's compatible supervisor replacement.
    PrepareInstalledUpgrade {
        #[arg(long)]
        config: std::path::PathBuf,
        #[arg(long)]
        candidate_config: std::path::PathBuf,
    },
    /// Cancel a prepared replacement before the new service has activated.
    CancelInstalledUpgrade {
        #[arg(long)]
        config: std::path::PathBuf,
    },
    /// Observe actual KVM access; does not establish a usable runtime profile.
    ProbeKvm,
    /// Private actual jailed boot/guest/collection gate; no profile publication.
    ProbeGuest {
        #[arg(long)]
        config: std::path::PathBuf,
        #[arg(long)]
        checkpoint_config: Option<std::path::PathBuf>,
    },
    /// Verify a private retained capture; never grants restore authority.
    CheckpointInspect {
        #[arg(long)]
        config: std::path::PathBuf,
    },
    /// Collect exact owned objects after the original writer and jail are gone.
    CheckpointCollect {
        #[arg(long)]
        config: std::path::PathBuf,
    },
    /// Private source-fenced single-use continuation and actual target gate.
    ProbeRestore {
        #[arg(long)]
        config: std::path::PathBuf,
    },
    /// Private root lifecycle service, launched only from a durable driver intent.
    Supervise {
        #[arg(long)]
        config: std::path::PathBuf,
        #[arg(long)]
        sandbox: uuid::Uuid,
        #[arg(long)]
        generation: uuid::Uuid,
        #[arg(long, hide = true)]
        image_fd: Option<u32>,
    },
    /// Exercise the native driver traits using private root-owned input files.
    DriverCall {
        #[arg(long)]
        config: std::path::PathBuf,
        #[arg(long)]
        request: std::path::PathBuf,
    },
}

fn checkpoint_store(
    config: std::path::PathBuf,
    collect: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    #[cfg(target_os = "linux")]
    {
        let config = goldenhoop_firecracker::checkpoint::CheckpointProbeConfig::read(&config)?;
        let value = if collect {
            goldenhoop_firecracker::checkpoint::collect_store(&config)?
        } else {
            goldenhoop_firecracker::checkpoint::inspect_store(&config)?
        };
        println!("{}", serde_json::to_string(&value)?);
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (config, collect);
        Err("native checkpoint store requires Linux root".into())
    }
}

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let action = Args::parse().command;
    if let Action::ManageInstalled {
        config,
        installation,
    } = &action
    {
        #[cfg(target_os = "linux")]
        {
            use goldenhoop_firecracker::lifecycle::{
                DriverConfig,
                installation::{
                    self as native_installation, NamespaceStart, RESTART_FOR_NAMESPACE,
                    RETIREMENT_REFUSED, RetirementExit,
                },
                run_installed_manager,
            };
            let cfg = DriverConfig::read(config)?;
            if cfg.installation_id != *installation {
                return Err("systemd instance and native installation identities differ".into());
            }
            let namespace = match native_installation::acquire_manager(&cfg)? {
                NamespaceStart::RestartRequired => std::process::exit(RESTART_FOR_NAMESPACE),
                NamespaceStart::Joined(namespace) => namespace,
                NamespaceStart::Retirement(retirement) => match retirement.finish(&cfg) {
                    Ok(RetirementExit::RestartRequired) => {
                        std::process::exit(RESTART_FOR_NAMESPACE)
                    }
                    Ok(RetirementExit::Complete) => {
                        println!("{}", serde_json::json!({"retirement":"complete"}));
                        return Ok(());
                    }
                    Err(error) => {
                        eprintln!("installed namespace retirement refused: {error}");
                        std::process::exit(RETIREMENT_REFUSED);
                    }
                },
            };
            return tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(run_installed_manager(cfg, namespace));
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (config, installation);
            return Err("installed native manager requires Linux root/KVM and systemd".into());
        }
    }
    run(action)
}

#[tokio::main(flavor = "current_thread")]
async fn run(action: Action) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match action {
        Action::PlanCapacity {
            cpu_millis,
            memory_mib,
            free_mib,
            rootfs_mib,
            commands_only,
        } => {
            let data = goldenhoop_protocol::capacity::native_plan(
                cpu_millis,
                memory_mib,
                free_mib,
                rootfs_mib,
                commands_only,
            )
            .ok_or("not enough unreserved CPU, memory or disk for one VM and a checkpoint")?;
            println!("{data}");
        }
        Action::Manage { config } => {
            #[cfg(target_os = "linux")]
            goldenhoop_firecracker::lifecycle::run_manager(config).await?;
            #[cfg(not(target_os = "linux"))]
            {
                let _ = config;
                return Err("native manager requires Linux root/KVM".into());
            }
        }
        Action::ManageInstalled { .. } => unreachable!("namespace entry must precede Tokio"),
        Action::PrepareInstalledUpgrade {
            config,
            candidate_config,
        } => {
            #[cfg(target_os = "linux")]
            {
                use goldenhoop_firecracker::lifecycle::{DriverConfig, installation};
                installation::prepare_supervisor_upgrade(
                    &DriverConfig::read(&config)?,
                    &DriverConfig::read(&candidate_config)?,
                )?;
                println!(
                    "{}",
                    serde_json::json!({"upgrade":"prepared","requires_service_start":true})
                );
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (config, candidate_config);
                return Err("installed supervisor upgrades require Linux root and systemd".into());
            }
        }
        Action::CancelInstalledUpgrade { config } => {
            #[cfg(target_os = "linux")]
            {
                use goldenhoop_firecracker::lifecycle::{DriverConfig, installation};
                installation::cancel_supervisor_upgrade(&DriverConfig::read(&config)?)?;
                println!("{}", serde_json::json!({"upgrade":"cancelled"}));
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = config;
                return Err("installed supervisor upgrades require Linux root and systemd".into());
            }
        }
        Action::RequestRetirement { config } => {
            #[cfg(target_os = "linux")]
            {
                use goldenhoop_firecracker::lifecycle::{DriverConfig, installation};
                installation::request_retirement(&DriverConfig::read(&config)?)?;
                println!(
                    "{}",
                    serde_json::json!({"retirement":"requested","requires_service_start":true})
                );
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = config;
                return Err("installed retirement requires Linux root and systemd".into());
            }
        }
        Action::ManagerStop { config } => {
            #[cfg(target_os = "linux")]
            {
                use goldenhoop_firecracker::lifecycle::{DriverConfig, FirecrackerDriver};
                FirecrackerDriver::connect(DriverConfig::read(&config)?)?
                    .request_manager_shutdown()
                    .await?;
                println!(
                    "{}",
                    serde_json::json!({"stop_requested":true,"cleanup":"pending"})
                );
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = config;
                return Err("native manager requires Linux root/KVM".into());
            }
        }
        Action::Supervise {
            config,
            sandbox,
            generation,
            image_fd,
        } => {
            #[cfg(target_os = "linux")]
            {
                let input = image_fd
                    .map(goldenhoop_firecracker::lifecycle::inherited_input)
                    .transpose()?;
                goldenhoop_firecracker::lifecycle::run_supervisor_with_input(
                    config, sandbox, generation, input,
                )
                .await?;
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (config, sandbox, generation, image_fd);
                return Err("native supervisor requires Linux root/KVM".into());
            }
        }
        Action::DriverCall { config, request } => {
            #[cfg(target_os = "linux")]
            {
                let value =
                    goldenhoop_firecracker::lifecycle::run_driver_call(config, request).await?;
                println!("{}", serde_json::to_string(&value)?);
                if value["ok"] != true {
                    std::process::exit(2);
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (config, request);
                return Err("native driver requires Linux root/KVM".into());
            }
        }
        Action::ProbeKvm => {
            let observation = goldenhoop_firecracker::kvm::probe_kvm();
            println!("{}", serde_json::to_string(&observation)?);
            if observation.state != goldenhoop_firecracker::kvm::KvmState::Ready {
                std::process::exit(2);
            }
        }
        Action::CheckpointInspect { config } => checkpoint_store(config, false)?,
        Action::CheckpointCollect { config } => checkpoint_store(config, true)?,
        Action::ProbeRestore { config } => {
            #[cfg(target_os = "linux")]
            {
                let cfg = goldenhoop_firecracker::machine::RestoreProbeConfig::read(&config)?;
                let report = goldenhoop_firecracker::machine::validate_restore(cfg).await;
                println!("{}", serde_json::to_string(&report)?);
                if !matches!(report.result.as_str(), "passed" | "existing") {
                    std::process::exit(2);
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = config;
                return Err("native restore requires Linux x86_64 root/KVM".into());
            }
        }
        Action::ProbeGuest {
            config,
            checkpoint_config,
        } => {
            #[cfg(target_os = "linux")]
            {
                use std::io::Read;
                let file = std::fs::File::open(config)?;
                let mut bytes = Vec::new();
                file.take(65537).read_to_end(&mut bytes)?;
                if bytes.len() > 65536 {
                    return Err("boot configuration exceeds limit".into());
                }
                let input = serde_json::from_slice(&bytes)?;
                let checkpoint = checkpoint_config
                    .map(|path| {
                        goldenhoop_firecracker::checkpoint::CheckpointProbeConfig::read(&path)
                    })
                    .transpose()?;
                let report = goldenhoop_firecracker::machine::validate_guest_with_checkpoint(
                    input, checkpoint,
                )
                .await;
                println!("{}", serde_json::to_string(&report)?);
                if !report.passed {
                    std::process::exit(2);
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (config, checkpoint_config);
                return Err("jailed guest validation requires Linux x86_64 KVM".into());
            }
        }
    }
    Ok(())
}
