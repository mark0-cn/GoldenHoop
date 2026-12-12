//! Exercise authenticated manager envelopes and recovery identity checks.
use super::*;
use base64::Engine;

#[test]
fn recovery_record_requires_exact_configuration_epoch_executable_and_scope() {
    // Shape validation is not process/socket authentication or KVM proof.
    let artifact = Artifact {
        path: "/operator/artifact".into(),
        sha256: "a".repeat(64),
        size: 1,
    };
    let cfg = DriverConfig {
        desktop_rootfs_sha256: None,
        native_volumes: None,
        volume_snapshots: None,
        installation_id: Uuid::new_v4(),
        data_root: "/var/lib/gm".into(),
        artifacts: BootInput {
            firecracker: artifact.clone(),
            jailer: artifact.clone(),
            kernel: artifact.clone(),
            rootfs: artifact.clone(),
        },
        supervisor: artifact,
        image: format!("sha256:{}", "a".repeat(64)),
        checkpoints: None,
        prepared_images: None,
        rootfs: None,
        max_resources: ResourceLimits {
            cpu_millis: 1000,
            memory_bytes: 256 * MIB,
            pids: 32,
        },
        capacity: HostCapacity::default(),
        max_ttl_seconds: 300,
    };
    cfg.validate().unwrap();
    let epoch = Uuid::new_v4();
    let mut record = ManagerRecord {
        format: 1,
        installation_id: cfg.installation_id,
        epoch,
        config_sha256: config_sha(&cfg).unwrap(),
        process: ProcessIdentity {
            pid: 42,
            start_ticks: 1,
            boot_id: boot_id().unwrap(),
            executable_sha256: cfg.supervisor.sha256.clone(),
            uid: 0,
        },
        cgroup: manager_group(&cfg, epoch),
        original_cgroup: "/sys/fs/cgroup".into(),
        ready: false,
        socket_identity: None,
        cgroup_identity: None,
        recovery: None,
        metadata_recovery: Default::default(),
    };
    validate_manager_record(&cfg, &record).unwrap();
    let mut changed = cfg.clone();
    changed.capacity.cpu_millis += 1;
    assert!(validate_manager_record(&changed, &record).is_err());
    changed = cfg.clone();
    changed.installation_id = Uuid::new_v4();
    assert!(validate_manager_record(&changed, &record).is_err());
    record.process.executable_sha256 = "b".repeat(64);
    assert!(validate_manager_record(&cfg, &record).is_err());
    record.process.executable_sha256 = cfg.supervisor.sha256.clone();
    record.epoch = Uuid::nil();
    assert!(validate_manager_record(&cfg, &record).is_err());
    record.epoch = epoch;
    record.cgroup = "/sys/fs/cgroup/foreign".into();
    assert!(validate_manager_record(&cfg, &record).is_err());
    record.cgroup = manager_group(&cfg, epoch);
    record.process.boot_id = Uuid::nil().to_string();
    assert!(validate_manager_record(&cfg, &record).is_err());
}

#[test]
fn actual_socket_receipt_preserves_replacement_symlink_and_unrecorded_endpoint() {
    // SAFETY: geteuid takes no arguments and only reads process credentials.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    use std::os::unix::{fs::symlink, net::UnixListener as Listener};
    let directory = tempfile::Builder::new()
        .prefix("ghm-receipt-")
        .tempdir_in("/var/lib")
        .unwrap();
    let socket = directory.path().join("manager.sock");
    let old = Listener::bind(&socket).unwrap();
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).unwrap();
    let receipt = PathIdentity::capture(&socket, true).unwrap();
    assert!(remove_socket(&socket, None).is_err());
    let saved = directory.path().join("saved.sock");
    std::fs::rename(&socket, &saved).unwrap();
    let replacement = Listener::bind(&socket).unwrap();
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).unwrap();
    let replacement_receipt = PathIdentity::capture(&socket, true).unwrap();
    assert!(remove_socket(&socket, Some(&receipt)).is_err());
    assert!(PathIdentity::verify(&socket, Some(&replacement_receipt), true).unwrap());
    let link = directory.path().join("link.sock");
    symlink(&saved, &link).unwrap();
    assert!(remove_socket(&link, Some(&receipt)).is_err());
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    drop(replacement);
    remove_socket(&socket, Some(&replacement_receipt)).unwrap();
    remove_socket(&socket, Some(&replacement_receipt)).unwrap();
    drop(old);
    remove_socket(&saved, Some(&receipt)).unwrap();
    let first = directory.path().join("group");
    std::fs::create_dir(&first).unwrap();
    let group_receipt = PathIdentity::capture(&first, false).unwrap();
    std::fs::rename(&first, directory.path().join("saved-group")).unwrap();
    std::fs::create_dir(&first).unwrap();
    assert!(PathIdentity::verify(&first, Some(&group_receipt), false).is_err());
    let path = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!path.exists());
}

#[tokio::test]
async fn manager_envelopes_cross_real_sockets_with_the_shared_frame_ceiling() {
    // Framing integration only. This fixture does not establish a usable
    // runtime, manager service or hardware capability.
    let installation_id = Uuid::new_v4();
    let epoch = Uuid::new_v4();
    let config_sha256 = "a".repeat(64);
    let encoded = base64::engine::general_purpose::STANDARD.encode(vec![0u8; 16 * 1024 * 1024]);
    for operation in [
        Operation::Shutdown,
        Operation::Call {
            call: Box::new(DriverCall::Rpc {
                handle: RuntimeHandle {
                    sandbox_id: Uuid::new_v4(),
                    profile: PROFILE.into(),
                    backend_ref: format!("fc1:{installation_id}:{}", Uuid::new_v4()),
                },
                request: AgentRequest::WriteFile {
                    path: "frame-boundary".into(),
                    data_base64: encoded.clone(),
                },
            }),
        },
    ] {
        let (client, server) = UnixStream::pair().unwrap();
        let digest = config_sha256.clone();
        let responder = tokio::spawn(async move {
            let mut server = BufReader::new(server);
            let frame = read_frame(&mut server, FRAME_LIMIT).await.unwrap();
            let request: Request = serde_json::from_slice(&frame).unwrap();
            assert_eq!(request.installation_id, installation_id);
            assert_eq!(request.epoch, epoch);
            assert_eq!(request.config_sha256, digest);
            match request.operation {
                Operation::Shutdown => (),
                Operation::CreatePrepared { .. } => {
                    panic!("unexpected private image method in ordinary frame contract")
                }
                Operation::Call { call } => match *call {
                    DriverCall::Rpc {
                        request: AgentRequest::WriteFile { path, data_base64 },
                        ..
                    } => {
                        assert_eq!(path, "frame-boundary");
                        assert_eq!(
                            base64::engine::general_purpose::STANDARD
                                .decode(data_base64)
                                .unwrap()
                                .len(),
                            16 * 1024 * 1024
                        );
                    }
                    _ => panic!("unexpected manager request"),
                },
            }
            let mut reply = serde_json::to_vec(&Reply {
                installation_id,
                epoch,
                config_sha256: digest,
                result: Ok(serde_json::Value::Null),
            })
            .unwrap();
            reply.push(b'\n');
            server.get_mut().write_all(&reply).await.unwrap();
            server.get_mut().shutdown().await.unwrap();
        });
        let mut client = BufReader::new(client);
        let mut bytes = serde_json::to_vec(&Request {
            installation_id,
            epoch,
            config_sha256: config_sha256.clone(),
            operation,
        })
        .unwrap();
        assert!(bytes.len() < FRAME_LIMIT);
        bytes.push(b'\n');
        client.get_mut().write_all(&bytes).await.unwrap();
        let frame = read_frame(&mut client, FRAME_LIMIT).await.unwrap();
        let reply: Reply = serde_json::from_slice(&frame).unwrap();
        assert_eq!(reply.installation_id, installation_id);
        assert_eq!(reply.epoch, epoch);
        assert_eq!(reply.config_sha256, config_sha256);
        assert_eq!(reply.result.unwrap(), serde_json::Value::Null);
        responder.await.unwrap();
    }
    assert!(
        !unavailable().retryable,
        "an uncertain native transport must not request replay"
    );
}
