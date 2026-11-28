//! Real files/leases and killed metadata writers; guest/inspector inputs are synthetic.
use super::*;

fn ready(fixture: &Fixture) -> (RootfsStore, RootfsReference) {
    let store = fixture.store();
    let mut producer = fixture.session(&store);
    let reference = producer
        .capture(
            File::open(&fixture.source).unwrap(),
            0,
            fixture.manifest.barrier.clone(),
        )
        .unwrap();
    producer.confirm_source_resumed(fixture.resumed()).unwrap();
    producer
        .confirm_inspection_report(
            fixture.report(producer.manifest().unwrap()),
            fixture.inventory.clone(),
        )
        .unwrap();
    drop(producer);
    (store, reference)
}
fn pin(reference: &RootfsReference) -> RootfsContentPin {
    RootfsContentPin {
        reference: reference.clone(),
        template: Uuid::new_v4(),
        version: Uuid::new_v4(),
        publication: Uuid::new_v4(),
        version_sha256: "1".repeat(64),
    }
}
fn pin_path(fixture: &Fixture, pin: &RootfsContentPin) -> PathBuf {
    fixture
        .path
        .join("store")
        .join(format!("pin-{}.json", pin.version))
}

#[test]
fn independent_boot_copy_does_not_retire_two_template_version_holds() {
    if !root() {
        return;
    }
    let fixture = Fixture::new();
    let (store, reference) = ready(&fixture);
    let first = pin(&reference);
    let second = RootfsContentPin {
        template: first.template,
        version_sha256: "2".repeat(64),
        ..pin(&reference)
    };
    let boot = &fixture.manifest.intent.boot;
    let reserved = store.reserve_content_pin(&first, boot).unwrap();
    assert_eq!(reserved.phase, RootfsContentPinPhase::Held);
    assert!(!reserved.content_verified);
    assert!(
        store
            .verify_content_pin(&first, boot)
            .unwrap()
            .content_verified
    );
    store.reserve_content_pin(&second, boot).unwrap();
    assert_eq!(store.reserve_content_pin(&first, boot).unwrap(), reserved);
    assert!(!store.inspect_content_pin(&first).unwrap().content_verified);
    let generation = Uuid::new_v4();
    let target = RootfsBootTarget::observe(
        reference.clone(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        generation,
        "e".repeat(64),
        fixture.path.join(&generation.simple().to_string()[..12]),
    )
    .unwrap();
    store.reserve_boot(target.clone(), boot).unwrap();
    let reader = store.boot_reader(&target, boot).unwrap();
    store.dispatch_boot(&target).unwrap();
    let owned = crate::lifecycle::root::Root::create(target.path(), generation).unwrap();
    let disk = target.disk_path();
    std::fs::create_dir_all(disk.parent().unwrap()).unwrap();
    crate::fileio::copy(
        reader.file().try_clone().unwrap(),
        &disk,
        &reader.manifest.disk.sha256,
        reader.manifest.disk.size_bytes,
        0o600,
    )
    .unwrap();
    store
        .confirm_boot_materialized(&target, &reader, &owned)
        .unwrap();
    drop(reader);
    assert!(store.collect(reference.capture).is_err());
    assert_eq!(store.reserved_bytes().unwrap(), 64 * MIB);
    drop(store);
    let store = fixture.store();
    assert_eq!(
        store.inspect_content_pin(&first).unwrap().phase,
        RootfsContentPinPhase::Held
    );
    store.close_content_pin(&first).unwrap();
    assert!(store.collect(reference.capture).is_err());
    store.close_content_pin(&second).unwrap();
    assert_eq!(
        store.collect(reference.capture).unwrap()["disk_absent"],
        true
    );
    assert_eq!(store.reserved_bytes().unwrap(), 0);
    assert_eq!(
        crate::fileio::digest(File::open(&disk).unwrap()).unwrap(),
        (
            fixture.manifest.disk.sha256.clone(),
            fixture.manifest.disk.size_bytes
        )
    );
    owned.remove_all().unwrap();
    assert!(!target.path().exists());
    fixture.close();
}

#[test]
fn predispatch_close_and_collected_source_retries_never_reopen_a_version() {
    if !root() {
        return;
    }
    let fixture = Fixture::new();
    let (store, reference) = ready(&fixture);
    let closed = pin(&reference);
    let boot = &fixture.manifest.intent.boot;
    assert_eq!(
        store.close_content_pin(&closed).unwrap().phase,
        RootfsContentPinPhase::Closed
    );
    let result = store.reserve_content_pin(&closed, boot).unwrap();
    assert_eq!(result.phase, RootfsContentPinPhase::Closed);
    assert!(!result.content_verified);
    store.collect(reference.capture).unwrap();
    assert_eq!(store.reserved_bytes().unwrap(), 0);
    assert_eq!(store.close_content_pin(&closed).unwrap(), result);
    assert_eq!(store.reserve_content_pin(&closed, boot).unwrap(), result);
    assert_eq!(store.verify_content_pin(&closed, boot).unwrap(), result);
    let unseen = pin(&reference);
    let refusal = store.reserve_content_pin(&unseen, boot).unwrap_err();
    assert_eq!(
        refusal
            .downcast_ref::<goldenhoop_protocol::ApiError>()
            .unwrap()
            .code,
        goldenhoop_protocol::ErrorCode::InvalidState
    );
    assert!(!pin_path(&fixture, &unseen).exists());
    // An unacknowledged cancelled dispatch can close its never-created key even
    // after data GC; that tombstone cannot become another future hold.
    store.close_content_pin(&unseen).unwrap();
    assert_eq!(
        store.reserve_content_pin(&unseen, boot).unwrap().phase,
        RootfsContentPinPhase::Closed
    );
    let mut changed = closed.clone();
    changed.publication = Uuid::new_v4();
    assert!(store.close_content_pin(&changed).is_err());
    assert!(store.reserve_content_pin(&changed, boot).is_err());
    fixture.close();
}

#[test]
fn crossed_or_corrupted_pin_metadata_cannot_release_held_content() {
    if !root() {
        return;
    }
    let fixture = Fixture::new();
    let (store, reference) = ready(&fixture);
    let original = pin(&reference);
    let boot = &fixture.manifest.intent.boot;
    let before = std::fs::read_dir(fixture.path.join("store"))
        .unwrap()
        .count();
    for field in 0..7 {
        let mut changed = original.clone();
        match field {
            0 => changed.reference.installation = Uuid::nil(),
            1 => changed.reference.capture = Uuid::nil(),
            2 => changed.template = Uuid::nil(),
            3 => changed.version = Uuid::nil(),
            4 => changed.publication = Uuid::nil(),
            5 => changed.version_sha256 = "x".repeat(64),
            _ => changed.reference.manifest_sha256 = "f".repeat(64),
        }
        assert!(store.reserve_content_pin(&changed, boot).is_err());
        assert_eq!(
            std::fs::read_dir(fixture.path.join("store"))
                .unwrap()
                .count(),
            before
        );
    }
    store.reserve_content_pin(&original, boot).unwrap();
    for field in 0..4 {
        let mut changed = original.clone();
        match field {
            0 => changed.template = Uuid::new_v4(),
            1 => changed.publication = Uuid::new_v4(),
            2 => changed.version_sha256 = "a".repeat(64),
            _ => changed.reference.manifest_sha256 = "a".repeat(64),
        }
        assert!(store.reserve_content_pin(&changed, boot).is_err());
        assert!(store.close_content_pin(&changed).is_err());
        assert_eq!(
            store.inspect_content_pin(&original).unwrap().phase,
            RootfsContentPinPhase::Held
        );
    }
    let path = pin_path(&fixture, &original);
    let bytes = std::fs::read(&path).unwrap();
    let capture_path = fixture
        .path
        .join("store")
        .join(format!("capture-{}.json", reference.capture));
    let capture_before = std::fs::read(&capture_path).unwrap();
    let mut corrupted: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    corrupted["pin"]["reference"]["manifest_sha256"] = serde_json::json!("d".repeat(64));
    std::fs::write(&path, serde_json::to_vec(&corrupted).unwrap()).unwrap();
    assert!(store.collect(reference.capture).is_err());
    assert!(store.close_content_pin(&original).is_err());
    assert_eq!(std::fs::read(&capture_path).unwrap(), capture_before);
    assert!(
        fixture
            .path
            .join("store")
            .join(format!("capture-{}.disk", reference.capture))
            .is_file()
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        serde_json::to_vec(&corrupted).unwrap()
    );
    std::fs::write(&path, bytes).unwrap();
    store.close_content_pin(&original).unwrap();
    store.collect(reference.capture).unwrap();
    fixture.close();
}

fn binding(path: &Path) -> serde_json::Value {
    let file = File::open(path).unwrap();
    let mut bytes = vec![0u8; 16384];
    let count = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            c"user.goldenhoop.rootfs.store.v1".as_ptr(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
        )
    };
    assert!(count > 0);
    serde_json::from_slice(&bytes[..count as usize]).unwrap()
}
fn replace_binding(path: &Path, value: &serde_json::Value) {
    let file = File::open(path).unwrap();
    let bytes = serde_json::to_vec(value).unwrap();
    assert_eq!(
        unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                c"user.goldenhoop.rootfs.store.v1".as_ptr(),
                bytes.as_ptr().cast(),
                bytes.len(),
                libc::XATTR_REPLACE,
            )
        },
        0
    );
    file.sync_all().unwrap();
}
#[test]
fn legacy_handles_survive_upgrade_but_a_removed_capability_never_allows_gc() {
    if !root() {
        return;
    }
    let fixture = Fixture::new();
    let (legacy, reference) = ready(&fixture);
    let directory = fixture.path.join("store");
    let previous = binding(&directory);
    assert!(previous.get("content_pins").is_none());
    let pin = pin(&reference);
    legacy
        .reserve_content_pin(&pin, &fixture.manifest.intent.boot)
        .unwrap();
    let current = binding(&directory);
    assert_eq!(current["content_pins"], 1);
    let mut base = current.clone();
    base.as_object_mut().unwrap().remove("content_pins");
    assert_eq!(base, previous);
    legacy.root.current().unwrap();
    let reopened = fixture.store();
    replace_binding(&directory, &previous);
    assert!(reopened.root.current().is_err());
    assert!(legacy.collect(reference.capture).is_err());
    assert!(legacy.inspect_content_pin(&pin).is_err());
    replace_binding(&directory, &current);
    legacy.close_content_pin(&pin).unwrap();
    reopened.collect(reference.capture).unwrap();
    fixture.close();
}

#[test]
fn active_pin_quota_and_closed_history_do_not_change_disk_byte_accounting() {
    if !root() {
        return;
    }
    let fixture = Fixture::new();
    let (store, reference) = ready(&fixture);
    let boot = &fixture.manifest.intent.boot;
    let pins: Vec<_> = (0..128).map(|_| pin(&reference)).collect();
    for pin in &pins {
        store.reserve_content_pin(pin, boot).unwrap();
    }
    let extra = pin(&reference);
    let error = store.reserve_content_pin(&extra, boot).unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<goldenhoop_protocol::ApiError>()
            .unwrap()
            .code,
        goldenhoop_protocol::ErrorCode::QuotaExceeded
    );
    assert!(!pin_path(&fixture, &extra).exists());
    assert_eq!(store.reserved_bytes().unwrap(), 64 * MIB);
    store.close_content_pin(&pins[0]).unwrap();
    store.reserve_content_pin(&extra, boot).unwrap();
    assert_eq!(
        store.reserve_content_pin(&pins[0], boot).unwrap().phase,
        RootfsContentPinPhase::Closed
    );
    for pin in pins.iter().skip(1).chain(std::iter::once(&extra)) {
        store.close_content_pin(pin).unwrap();
    }
    store.collect(reference.capture).unwrap();
    assert_eq!(store.reserved_bytes().unwrap(), 0);
    fixture.close();
}

#[test]
fn pin_writer_child_entry() {
    let Some(path) = std::env::var_os("GH_ROOTFS_PIN_RECOVERY_FIXTURE") else {
        return;
    };
    let path = PathBuf::from(path);
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path.join("pin-child.json")).unwrap()).unwrap();
    let pin: RootfsContentPin = serde_json::from_value(value["record"]["pin"].clone()).unwrap();
    let store = RootfsStore::open_or_initialize(
        &path.join("store"),
        pin.reference.installation,
        RootfsStorePolicy {
            max_bytes: 64 * MIB,
            max_captures: 1,
        },
    )
    .unwrap();
    let _quota = store.root.quota(true).unwrap();
    store.root.enable_content_pins().unwrap();
    metadata::json_observed(
        &path.join("store").join(format!("pin-{}.json", pin.version)),
        &value["record"],
        value["replace"].as_bool().unwrap(),
        |cut| {
            if cut == "pending_synced" {
                std::fs::write(path.join("pin-child.ready"), b"pending_synced").unwrap();
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        },
    )
    .unwrap();
}

#[test]
fn killed_pending_pin_publisher_and_closer_recover_hold_and_permanent_closure() {
    if !root() {
        return;
    }
    for closing in [false, true] {
        let fixture = Fixture::new();
        let (store, reference) = ready(&fixture);
        let original = pin(&reference);
        let boot = &fixture.manifest.intent.boot;
        store.reserve_content_pin(&original, boot).unwrap();
        let mut record: serde_json::Value =
            serde_json::from_slice(&std::fs::read(pin_path(&fixture, &original)).unwrap()).unwrap();
        let selected = if closing {
            record["phase"] = serde_json::json!("closed");
            original.clone()
        } else {
            store.close_content_pin(&original).unwrap();
            let selected = pin(&reference);
            record["pin"] = serde_json::to_value(&selected).unwrap();
            selected
        };
        std::fs::write(
            fixture.path.join("pin-child.json"),
            serde_json::to_vec(&serde_json::json!({"record":record,"replace":closing})).unwrap(),
        )
        .unwrap();
        let mut child = OwnedChild(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "rootfs::storage::tests::pins::pin_writer_child_entry",
                    "--test-threads=1",
                ])
                .env("GH_ROOTFS_PIN_RECOVERY_FIXTURE", &fixture.path)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(15);
        while !fixture.path.join("pin-child.ready").exists() {
            assert!(
                child.try_wait().unwrap().is_none(),
                "pin writer exited before its durable pending receipt"
            );
            assert!(
                Instant::now() < deadline,
                "pin writer did not reach its bounded cut"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(store.collect(reference.capture).is_err());
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());
        assert!(!Path::new("/proc").join(child.id().to_string()).exists());
        let recovered = fixture.store();
        let status = recovered.inspect_content_pin(&selected).unwrap();
        assert_eq!(
            status.phase,
            if closing {
                RootfsContentPinPhase::Closed
            } else {
                RootfsContentPinPhase::Held
            }
        );
        if !closing {
            assert!(recovered.collect(reference.capture).is_err());
            assert!(
                recovered
                    .verify_content_pin(&selected, boot)
                    .unwrap()
                    .content_verified
            );
            recovered.close_content_pin(&selected).unwrap();
        }
        assert_eq!(
            recovered
                .reserve_content_pin(&selected, boot)
                .unwrap()
                .phase,
            RootfsContentPinPhase::Closed
        );
        recovered.collect(reference.capture).unwrap();
        assert_eq!(recovered.reserved_bytes().unwrap(), 0);
        fixture.close();
    }
}
