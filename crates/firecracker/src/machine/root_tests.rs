use super::*;
use crate::lifecycle::{self, HostCapacity, VmOwner, private_directory, read_json, root::Root};
use std::os::unix::fs::PermissionsExt;

struct OwnedChild(std::process::Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn fixture() -> (tempfile::TempDir, DriverConfig, VmJournal) {
    let directory = tempfile::Builder::new()
        .prefix("ghr-")
        .tempdir_in("/var/lib")
        .unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    for name in ["vm", "records"] {
        private_directory(&directory.path().join(name)).unwrap();
    }
    let path = std::env::current_exe().unwrap();
    let (sha256, size) = digest(File::open(&path).unwrap()).unwrap();
    let artifact = Artifact { path, sha256, size };
    let resources = goldenhoop_protocol::ResourceLimits {
        cpu_millis: 1000,
        memory_bytes: 256 * MIB,
        pids: 32,
    };
    let cfg = DriverConfig {
        desktop_rootfs_sha256: None,
        native_volumes: None,
        volume_snapshots: None,
        installation_id: Uuid::new_v4(),
        data_root: directory.path().to_owned(),
        artifacts: BootInput {
            firecracker: artifact.clone(),
            jailer: artifact.clone(),
            kernel: artifact.clone(),
            rootfs: artifact.clone(),
        },
        supervisor: artifact.clone(),
        image: format!("sha256:{}", artifact.sha256),
        checkpoints: None,
        prepared_images: None,
        rootfs: None,
        max_resources: resources.clone(),
        capacity: HostCapacity::default(),
        max_ttl_seconds: 300,
    };
    cfg.validate().unwrap();
    let record = VmJournal {
        volume_boot: None,
        format: 1,
        owner: VmOwner {
            installation_id: cfg.installation_id,
            sandbox_id: Uuid::new_v4(),
            generation: Uuid::new_v4(),
            request_sha256: "a".repeat(64),
            expires_at: chrono::Utc::now() + chrono::Duration::seconds(120),
            host_boot_id: lifecycle::boot_id().unwrap(),
            boot_deadline_ns: lifecycle::boottime_ns().unwrap() + 120_000_000_000,
        },
        artifacts: cfg.artifacts.clone(),
        selected_image: None,
        rootfs_boot: None,
        capture_hold: None,
        rootfs_hold: None,
        volume_snapshot_hold: None,
        restore: None,
        profile_probe_context_sha256: None,
        resources,
        supervisor: None,
        supervisor_cgroup_identity: None,
        vm_cgroup_identity: None,
        vm_root: None,
        root_collection_started: false,
        supervisor_artifact: artifact,
        original_cgroup: PathBuf::from("/sys/fs/cgroup"),
        process: None,
        phase: "reserved".into(),
        ever_ready: false,
        error: None,
        console_tail: String::new(),
        supervisor_stderr_tail: String::new(),
        supervisor_cgroup_events: Default::default(),
    };
    atomic_json(&directory.path().join("cfg.json"), &cfg).unwrap();
    atomic_json(&directory.path().join("seed.json"), &record).unwrap();
    (directory, cfg, record)
}

#[test]
fn owned_writer() {
    let Some(directory) = std::env::var_os("GH_ROOT_FIXTURE") else {
        return;
    };
    let directory = PathBuf::from(directory);
    eprintln!("root_writer_stage=reading_config");
    let cfg: DriverConfig = read_json(&directory.join("cfg.json")).unwrap();
    let mut record: VmJournal = read_json(&directory.join("seed.json")).unwrap();
    let path = cfg.paths(record.owner.generation).unwrap().root;
    eprintln!("root_writer_stage=creating_root");
    let root = Root::create(&path, record.owner.generation).unwrap();
    record.supervisor = Some(root.receipt().producer.clone());
    record.vm_root = Some(root.receipt());
    record.phase = "preparing".into();
    eprintln!("root_writer_stage=acknowledging_root");
    atomic_json(&cfg.record_path(record.owner.sandbox_id), &record).unwrap();
    if std::env::var("GH_ROOT_ROLE").as_deref() == Ok("allocate") {
        eprintln!("root_writer_stage=allocation_cut");
        std::fs::write(directory.join("ready"), b"actual_root_acknowledged").unwrap();
        assert_eq!(unsafe { libc::raise(libc::SIGSTOP) }, 0);
        return;
    }
    atomic_json(
        &path.join("intent.json"),
        &serde_json::json!({"generation":record.owner.generation,"owner":record.owner}),
    )
    .unwrap();
    std::fs::create_dir(path.join("payload")).unwrap();
    std::fs::write(path.join("payload/file"), b"owned").unwrap();
    let mut machine = Machine::persistent(&cfg, record).unwrap();
    machine.root_handle = Some(root);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    eprintln!("root_writer_stage=collecting");
    runtime
        .block_on(machine.collect(&mut GuestReport::empty(machine.generation)))
        .unwrap();
}

async fn crash_case(role: &str) {
    if unsafe { libc::geteuid() } != 0 {
        assert!(
            std::env::var_os("GH_ROOT_REQUIRE_UID0").is_none(),
            "root gate is not UID0"
        );
        return;
    }
    let (directory, cfg, seed) = fixture();
    let root = cfg.paths(seed.owner.generation).unwrap().root;
    let log_path = directory.path().join("writer.log");
    let log = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&log_path)
        .unwrap();
    let mut child = OwnedChild(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "machine::root_tests::owned_writer",
                "--test-threads=1",
                "--nocapture",
            ])
            .env("GH_ROOT_FIXTURE", directory.path())
            .env("GH_ROOT_ROLE", role)
            .env("GH_ROOT_READY", directory.path().join("ready"))
            .env("GH_ROOT_REMOVAL_BARRIER", &root)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    let until = std::time::Instant::now() + Duration::from_secs(30);
    while !directory.path().join("ready").exists() {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "owned writer exited before real cut: {}",
            std::fs::read_to_string(&log_path).unwrap_or_default()
        );
        assert!(
            std::time::Instant::now() < until,
            "owned writer cut not reached; wait channel: {:?}; output: {}",
            std::fs::read_to_string(format!("/proc/{}/wchan", child.0.id())),
            std::fs::read_to_string(&log_path).unwrap_or_default()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let record: VmJournal = read_json(&cfg.record_path(seed.owner.sandbox_id)).unwrap();
    assert_eq!(
        record.supervisor.as_ref().unwrap(),
        &lifecycle::process_identity(child.0.id()).unwrap()
    );
    assert!(record.vm_root.is_some() && root.exists() && !root.join("intent.json").exists());
    assert_eq!(record.root_collection_started, role == "delete");
    let before = std::fs::symlink_metadata(&root).unwrap();
    assert!(
        Machine::recover(&cfg, record.clone()).is_err(),
        "missing marker cannot advertise a live VM"
    );
    assert!(
        Machine::recover_for_collection(&cfg, record.clone()).is_err(),
        "live producer must retain authority"
    );
    child.0.kill().unwrap();
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
    assert_eq!(
        unsafe {
            libc::waitid(
                libc::P_PID,
                child.0.id(),
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOWAIT,
            )
        },
        0
    );
    assert!(
        Machine::recover_for_collection(&cfg, record.clone()).is_err(),
        "zombie is not writer absence"
    );
    child.0.wait().unwrap();
    assert!(!Path::new("/proc").join(child.0.id().to_string()).exists());
    let mut recovered = Machine::recover_for_collection(&cfg, record).unwrap();
    let after = std::fs::symlink_metadata(&root).unwrap();
    assert_eq!((before.dev(), before.ino()), (after.dev(), after.ino()));
    let mut report = GuestReport::empty(recovered.generation);
    recovered.collect(&mut report).await.unwrap();
    assert!(report.root_absent && report.cgroup_absent && report.vmm_reaped && !root.exists());
    let final_record: VmJournal = read_json(&cfg.record_path(seed.owner.sandbox_id)).unwrap();
    assert_eq!(final_record.phase, "vm_collected");
    assert!(final_record.root_collection_started);
    drop(recovered);
    let path = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!path.exists());
}

#[tokio::test]
async fn actual_sigkill_after_root_ack_before_marker_recovers_same_inode() {
    crash_case("allocate").await;
}

#[tokio::test]
async fn actual_sigkill_after_marker_unlink_resumes_partial_root_collection() {
    crash_case("delete").await;
}

#[test]
fn volume_target_is_prepared_before_jailer_and_replaced_ancestry_is_refused() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let (directory, cfg, seed) = fixture();
    let paths = cfg.paths(seed.owner.generation).unwrap();
    let root = Root::create(&paths.root, seed.owner.generation).unwrap();
    std::fs::create_dir_all(&paths.jail).unwrap();
    assert!(root.volume_target(&seed.owner).is_err());
    let target = root.prepare_volume_target(&seed.owner).unwrap();
    target.require_publisher().unwrap();
    assert_eq!(target.jail.metadata().unwrap().uid(), 10000);
    assert_eq!(target.jail.metadata().unwrap().mode() & 0o7777, 0o700);
    let old = paths.jail.with_file_name("original-root");
    std::fs::rename(&paths.jail, &old).unwrap();
    std::fs::create_dir(&paths.jail).unwrap();
    let replacement = File::open(&paths.jail).unwrap();
    assert_eq!(
        unsafe { libc::fchown(replacement.as_raw_fd(), 10000, 10000) },
        0
    );
    replacement
        .set_permissions(std::fs::Permissions::from_mode(0o700))
        .unwrap();
    assert!(target.verify().is_err());
    std::fs::remove_dir(&paths.jail).unwrap();
    std::fs::rename(&old, &paths.jail).unwrap();
    target.verify().unwrap();
    drop(target);
    root.remove_all().unwrap();
    assert!(!paths.root.exists());
    let path = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!path.exists());
}

#[test]
fn restored_immutable_jail_allows_only_the_capture_directory_to_be_written() {
    use std::os::unix::{fs::symlink, process::CommandExt};
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let (fixture, cfg, seed) = fixture();
    let paths = cfg.paths(seed.owner.generation).unwrap();
    let root = Root::create(&paths.root, seed.owner.generation).unwrap();
    std::fs::create_dir_all(&paths.jail).unwrap();
    std::fs::set_permissions(&paths.jail, std::fs::Permissions::from_mode(0o755)).unwrap();
    let backing = paths.jail.join("restore-memory");
    std::fs::write(&backing, b"immutable").unwrap();
    std::fs::set_permissions(&backing, std::fs::Permissions::from_mode(0o444)).unwrap();
    let jail = File::open(&paths.jail).unwrap();
    let fd = jail.as_raw_fd();
    for _ in 0..2 {
        let capture = Uuid::new_v4();
        let output = root.capture_output(capture, VMM_UID).unwrap();
        let (state, memory) = output.paths();
        let mut child = std::process::Command::new("/bin/sh");
        child
            .arg("-ec")
            .arg(
                r#"
            test ! -w .
            test ! -w restore-memory
            umask 077
            printf vm-state > ".$1"
            printf guest-ram > ".$2"
        "#,
            )
            .arg("snapshot-writer")
            .arg(&state)
            .arg(&memory);
        // SAFETY: forked child only; keep the parent's privileges/working
        // directory unchanged. These calls and exec require no allocations.
        unsafe {
            child.pre_exec(move || {
                if libc::fchdir(fd) == -1
                    || libc::setgroups(0, std::ptr::null()) == -1
                    || libc::setgid(VMM_UID) == -1
                    || libc::setuid(VMM_UID) == -1
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        assert!(child.status().unwrap().success());
        let (state_file, memory_file) = output.files().unwrap();
        assert_eq!(state_file.metadata().unwrap().uid(), VMM_UID);
        assert_eq!(io::read_to_string(state_file).unwrap(), "vm-state");
        assert_eq!(io::read_to_string(memory_file).unwrap(), "guest-ram");
        assert!(root.capture_output(capture, VMM_UID).is_err());
        let file = paths.jail.join(state.trim_start_matches('/'));
        std::fs::remove_file(&file).unwrap();
        symlink(&backing, file).unwrap();
        assert!(output.files().is_err());
    }
    let occupied = Uuid::new_v4();
    symlink(
        &backing,
        paths.jail.join(format!("ghcp-{}", occupied.simple())),
    )
    .unwrap();
    assert!(root.capture_output(occupied, VMM_UID).is_err());
    let legacy = Uuid::new_v4();
    std::fs::write(
        paths.jail.join(format!("ghcp-{}-state", legacy.simple())),
        b"prior",
    )
    .unwrap();
    assert!(root.capture_output(legacy, VMM_UID).is_err());
    assert_eq!(std::fs::read(backing).unwrap(), b"immutable");
    assert_eq!(
        (
            jail.metadata().unwrap().uid(),
            jail.metadata().unwrap().mode() & 0o7777
        ),
        (0, 0o755)
    );
    root.remove_all().unwrap();
    assert!(!paths.root.exists());
    fixture.close().unwrap();
}
