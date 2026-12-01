//! Local inode/lease tests. Ready fixtures contain synthetic parent observations;
//! they establish storage behavior only, never an actual formatter or VMM result.
use super::*;
use goldenhoop_image_builder::Content;
use goldenhoop_runtime::volumes::ManagedVolumeSpec;
use std::io::Write;

pub(super) fn policy() -> NativeVolumePolicy {
    let tool = Content {
        sha256: "a".repeat(64),
        size_bytes: 512,
    };
    NativeVolumePolicy {
        profile: "local-firecracker".into(),
        max_volumes: 2,
        max_bytes: 8 * 1024 * 1024,
        builder_image: format!("sha256:{}", "b".repeat(64)),
        runtime: BuilderRuntime::Runsc,
        allow_runc_development: false,
        inventory: VolumeFormatInventory {
            format: 1,
            builder_version: goldenhoop_image_builder::BUILDER_VERSION.into(),
            mke2fs: tool.clone(),
            e2fsck: tool.clone(),
            debugfs: tool,
        },
    }
}
fn request(store: &NativeVolumeStore) -> ManagedVolumeRequest {
    ManagedVolumeRequest {
        installation: store.root.installation(),
        volume: Uuid::new_v4(),
        generation: Uuid::new_v4(),
        creation: Uuid::new_v4(),
        spec: ManagedVolumeSpec {
            profile: store.policy.profile.clone(),
            capacity_bytes: 4 * 1024 * 1024,
        },
    }
}
fn fixture() -> Option<(tempfile::TempDir, NativeVolumeStore)> {
    fixture_version(false)
}
fn fixture_version(legacy: bool) -> Option<(tempfile::TempDir, NativeVolumeStore)> {
    if unsafe { libc::geteuid() } != 0 {
        return None;
    }
    let directory = tempfile::Builder::new()
        .prefix("gh-native-volume-")
        .tempdir_in("/var/lib")
        .unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = directory.path().join("store");
    let installation = Uuid::new_v4();
    let store = if legacy {
        NativeVolumeStore {
            root: Root::initialize_legacy(&path, installation).unwrap(),
            policy: policy(),
        }
    } else {
        NativeVolumeStore::initialize(&path, installation, policy()).unwrap()
    };
    Some((directory, store))
}
fn close(directory: tempfile::TempDir) {
    let path = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!path.exists());
}
fn original_disk(store: &NativeVolumeStore, scope: &Scope, record: &mut Record) -> File {
    let file = scope.anonymous().unwrap();
    let receipt = scope
        .stamp(&file, record.request(), record.disk_id)
        .unwrap();
    record.disk = Some(receipt.clone());
    store.save(record).unwrap();
    scope.publish(&file, &receipt).unwrap();
    file
}
fn regular(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
}
fn scope_path(directory: &tempfile::TempDir, id: Uuid) -> PathBuf {
    directory
        .path()
        .join("store")
        .join(format!("{:02x}", id.as_bytes()[0]))
}
fn ready_fixture(
    store: &NativeVolumeStore,
    request: &ManagedVolumeRequest,
) -> NativeVolumeReference {
    let (scope, _lease, mut record, created) = store.reserve(request, false).unwrap();
    assert!(created);
    let mut file = original_disk(store, &scope, &mut record);
    file.set_len(request.spec.capacity_bytes).unwrap();
    file.write_all(b"synthetic native unit fixture").unwrap();
    file.sync_all().unwrap();
    file.rewind().unwrap();
    let (sha256, size_bytes) =
        crate::fileio::digest_exact(file.try_clone().unwrap(), request.spec.capacity_bytes)
            .unwrap();
    file.rewind().unwrap();
    let manifest = FormattedVolume {
        format: 1,
        request_sha256: record
            .intent
            .format()
            .unwrap()
            .request()
            .unwrap()
            .fingerprint()
            .unwrap(),
        filesystem: "ext4".into(),
        filesystem_uuid: request.generation,
        block_bytes: 4096,
        root_uid: 1000,
        root_gid: 1000,
        root_mode: 0o700,
        disk: Content { sha256, size_bytes },
        inventory: record.intent.format().unwrap().inventory.clone(),
    };
    let metadata = file.metadata().unwrap();
    let output = serde_json::json!({"device":metadata.dev(),"inode":metadata.ino(),"mount_id":1});
    // These are deliberately synthetic metadata. No test claims to have run
    // ext4 tools, collected a Docker process, or obtained VerifiedVolumeDisk.
    record.formatter=Some(serde_json::from_value(serde_json::json!({"format":1,"intent":record.intent,"engine_id":"synthetic-native-unit",
        "host_boot_id":record.producer.process.boot_id,"nonce":Uuid::new_v4(),
        "actor":{"pid":record.producer.process.pid,"start_ticks":record.producer.process.start_ticks,"pid_namespace":record.producer.namespace_inode},
        "output":output,"sealed":{"identity":output,"content":manifest.disk,"ctime":metadata.ctime(),"ctime_ns":metadata.ctime_nsec()},
        "phase":"collected","pending":null,"input_created":false,"output_created":false,"seeder_id":"c".repeat(64),"formatter_id":"d".repeat(64),
        "start_dispatched":true,"copy_dispatched":true,
        "host":{"pid":7,"start_ticks":1,"boot_id":record.producer.process.boot_id,"process_cgroup":"/synthetic-unit","owned_cgroup":"/synthetic-unit",
            "limits":{"memory_max":268435456,"swap_max":0,"pids_max":64,"cpu_quota":100000,"cpu_period":100000}},
        "report":{"passed":true,"staging_absent":true,"tools_collected":true,"manifest":manifest,"error":null},"error":null})).unwrap());
    record.manifest = Some(manifest);
    let reference = store.reference(&record).unwrap();
    record.reference = Some(reference.clone());
    record.phase = NativeVolumePhase::Publishing;
    store.save(&record).unwrap();
    store.finish_publication(&scope, &mut record, file).unwrap();
    store.ready(&scope, &record).unwrap();
    reference
}
fn attachment(
    request: &ManagedVolumeRequest,
    reference: &NativeVolumeReference,
    read_only: bool,
) -> ManagedVolumeAttachment {
    ManagedVolumeAttachment {
        attachment: Uuid::new_v4(),
        volume: request.clone(),
        reference_sha256: reference.fingerprint().unwrap(),
        target: Uuid::new_v4(),
        mount_name: "data".into(),
        read_only,
    }
}

#[test]
fn protected_root_refuses_foreign_installations_reinitialization_and_replaced_quota() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let path = directory.path().join("store");
    let installation = store.root.installation();
    assert!(NativeVolumeStore::initialize(&path, installation, policy()).is_err());
    assert!(NativeVolumeStore::open(&path, Uuid::new_v4(), policy()).is_err());
    let quota = path.join("quota.lock");
    let bytes = std::fs::read(&quota).unwrap();
    std::fs::rename(&quota, path.join("original-quota")).unwrap();
    regular(&quota, &bytes);
    assert!(NativeVolumeStore::open(&path, installation, policy()).is_err());
    assert!(store.reserve(&request(&store), false).is_err());
    assert_eq!(std::fs::read(&quota).unwrap(), bytes);
    close(directory);
}

#[tokio::test]
async fn explicit_legacy_upgrade_preserves_mutable_ready_data_and_fences_cached_old_roots() {
    let Some((directory, old)) = fixture_version(true) else {
        return;
    };
    let path = directory.path().join("store");
    let installation = old.root.installation();
    let store_id = old.root.store();
    let root_identity = BackingIdentity::of(&File::open(&path).unwrap()).unwrap();
    let quota_identity =
        BackingIdentity::of(&File::open(path.join("quota.lock")).unwrap()).unwrap();
    let request = request(&old);
    let reference = ready_fixture(&old, &request);
    let scope = old.root.scope(request.volume).unwrap();
    let record = old.load(&scope, &request).unwrap().unwrap();
    let mut data = scope
        .owned(record.disk.as_ref().unwrap(), true)
        .unwrap()
        .unwrap();
    data.write_all(b"mutable original data before explicit upgrade")
        .unwrap();
    data.sync_all().unwrap();
    data.rewind().unwrap();
    let before =
        crate::fileio::digest_exact(data.try_clone().unwrap(), request.spec.capacity_bytes)
            .unwrap();
    let lease = attachment(&request, &reference, false);
    old.reserve_attachment(&lease).unwrap();
    old.close_attachment(&lease).unwrap();
    assert!(NativeVolumeStore::open(&path, installation, policy()).is_err());
    let upgraded = NativeVolumeStore::upgrade(&path, installation, policy()).unwrap();
    assert_eq!(upgraded.root.version(), 2);
    assert_eq!(upgraded.root.store(), store_id);
    assert_eq!(
        BackingIdentity::of(&File::open(&path).unwrap()).unwrap(),
        root_identity
    );
    assert_eq!(
        BackingIdentity::of(&File::open(path.join("quota.lock")).unwrap()).unwrap(),
        quota_identity
    );
    assert_eq!(
        upgraded.observe_ready(&request).unwrap().reference(),
        &reference.value().unwrap()
    );
    data.rewind().unwrap();
    assert_eq!(
        crate::fileio::digest_exact(data.try_clone().unwrap(), request.spec.capacity_bytes)
            .unwrap(),
        before
    );
    assert!(old.root.current().is_err());
    assert!(old.close_attachment(&lease).is_err());
    assert!(old.collect(&request).await.is_err());
    assert_eq!(data.metadata().unwrap().nlink(), 1);
    assert!(upgraded.reserve_attachment(&lease).unwrap().closed);
    let retry = NativeVolumeStore::upgrade(&path, installation, policy()).unwrap();
    assert_eq!(
        retry.observe_ready(&request).unwrap().reference(),
        &reference.value().unwrap()
    );
    upgraded.collect(&request).await.unwrap();
    assert_eq!(data.metadata().unwrap().nlink(), 0);
    close(directory);
}

#[tokio::test]
async fn legacy_upgrade_refuses_uncertain_producers_and_open_leases_without_reformatting() {
    let Some((directory, old)) = fixture_version(true) else {
        return;
    };
    let path = directory.path().join("store");
    let installation = old.root.installation();
    let uncertain = request(&old);
    let (scope, guard, record, _) = old.reserve(&uncertain, false).unwrap();
    drop(guard);
    let bytes = serde_json::to_vec(&record).unwrap();
    assert!(NativeVolumeStore::upgrade(&path, installation, policy()).is_err());
    assert!(old.root.current().is_ok());
    assert_eq!(
        serde_json::to_vec(&old.load(&scope, &uncertain).unwrap().unwrap()).unwrap(),
        bytes
    );
    assert!(!scope.exists(&volume_disk(uncertain.volume)).unwrap());
    old.collect(&uncertain).await.unwrap();
    let ready = request(&old);
    let reference = ready_fixture(&old, &ready);
    let lease = attachment(&ready, &reference, true);
    old.reserve_attachment(&lease).unwrap();
    assert!(NativeVolumeStore::upgrade(&path, installation, policy()).is_err());
    assert!(old.root.current().is_ok());
    assert!(!old.reserve_attachment(&lease).unwrap().closed);
    assert_eq!(
        old.observe_ready(&ready).unwrap().reference(),
        &reference.value().unwrap()
    );
    old.close_attachment(&lease).unwrap();
    let upgraded = NativeVolumeStore::upgrade(&path, installation, policy()).unwrap();
    upgraded.collect(&ready).await.unwrap();
    close(directory);
}

#[test]
fn legacy_root_version_publication_requires_the_original_exclusive_quota_guard() {
    let Some((directory, old)) = fixture_version(true) else {
        return;
    };
    let shared = old.root.quota(false).unwrap();
    assert!(old.root.publish_upgrade(&shared).is_err());
    assert!(old.root.current().is_ok());
    drop(shared);
    let path = directory.path().join("store");
    let upgraded = NativeVolumeStore::upgrade(&path, old.root.installation(), policy()).unwrap();
    assert_eq!(upgraded.root.version(), 2);
    assert!(old.root.quota(true).is_err());
    close(directory);
}
#[test]
fn original_shard_and_root_replacements_are_preserved_and_never_adopted() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let req = request(&store);
    let shard = scope_path(&directory, req.volume);
    let saved = shard.with_extension("original");
    std::fs::rename(&shard, &saved).unwrap();
    std::fs::create_dir(&shard).unwrap();
    std::fs::set_permissions(&shard, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(store.inspect(&req).is_err());
    assert!(std::fs::read_dir(&shard).unwrap().next().is_none());
    let path = directory.path().join("store");
    std::fs::rename(&path, directory.path().join("original-store")).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(store.root.current().is_err());
    assert!(std::fs::read_dir(&path).unwrap().next().is_none());
    close(directory);
}
#[test]
fn anonymous_backing_is_stamped_before_no_clobber_publication_and_exact_inode_collection() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let req = request(&store);
    let scope = store.root.scope(req.volume).unwrap();
    let file = scope.anonymous().unwrap();
    assert_eq!(file.metadata().unwrap().nlink(), 0);
    let receipt = scope.stamp(&file, &req, Uuid::new_v4()).unwrap();
    assert!(!scope.exists(&volume_disk(req.volume)).unwrap());
    scope.publish(&file, &receipt).unwrap();
    assert_eq!(file.metadata().unwrap().nlink(), 1);
    let other = scope.anonymous().unwrap();
    let different = scope.stamp(&other, &req, Uuid::new_v4()).unwrap();
    assert!(scope.publish(&other, &different).is_err());
    assert!(scope.owned(&different, false).is_err());
    assert_eq!(
        scope
            .owned(&receipt, false)
            .unwrap()
            .unwrap()
            .metadata()
            .unwrap()
            .ino(),
        file.metadata().unwrap().ino()
    );
    scope.unlink(req.volume, Some(&receipt)).unwrap();
    assert_eq!(file.metadata().unwrap().nlink(), 0);
    assert!(!scope.exists(&volume_disk(req.volume)).unwrap());
    close(directory);
}
#[tokio::test]
async fn uncertain_original_header_reserves_capacity_until_positive_closure_without_format_replay()
{
    let Some((directory, mut store)) = fixture() else {
        return;
    };
    store.policy.max_volumes = 1;
    let req = request(&store);
    let scope = store.root.scope(req.volume).unwrap();
    let (lease, _) = scope
        .mutex(&volume_mutex(req.volume), &store.header(&req, None), None)
        .unwrap();
    drop(lease);
    assert!(store.reserve(&req, false).is_err());
    assert!(store.reserve(&request(&store), false).is_err());
    assert_eq!(store.inventory().unwrap().0, 1);
    store.collect(&req).await.unwrap();
    assert_eq!(store.inventory().unwrap().0, 0);
    assert!(store.provision(&req).await.is_err());
    let new = request(&store);
    drop(store.reserve(&new, false).unwrap());
    store.collect(&new).await.unwrap();
    close(directory);
}
#[tokio::test]
async fn closure_before_creation_and_retired_profile_cleanup_are_permanent() {
    let Some((directory, mut store)) = fixture() else {
        return;
    };
    let req = request(&store);
    store.collect(&req).await.unwrap();
    assert!(store.provision(&req).await.is_err());
    let mut changed = req.clone();
    changed.generation = Uuid::new_v4();
    assert!(store.collect(&changed).await.is_err());
    let req = request(&store);
    drop(store.reserve(&req, false).unwrap());
    store.policy.profile = "retired-profile".into();
    assert!(store.reserve(&request(&store), false).is_ok());
    store.collect(&req).await.unwrap();
    assert!(!store.inspect(&req).unwrap().reserved);
    close(directory);
}
#[tokio::test]
async fn substituted_backing_is_preserved_and_quota_released_only_after_original_unlink() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let req = request(&store);
    let (scope, lease, mut record, _) = store.reserve(&req, false).unwrap();
    let file = original_disk(&store, &scope, &mut record);
    let path = scope_path(&directory, req.volume).join(volume_disk(req.volume));
    let saved = path.with_extension("original");
    std::fs::rename(&path, &saved).unwrap();
    regular(&path, b"foreign fixture");
    let foreign = std::fs::metadata(&path).unwrap().ino();
    drop(lease);
    assert!(store.collect(&req).await.is_err());
    assert_eq!(std::fs::metadata(&path).unwrap().ino(), foreign);
    let status = store.inspect(&req).unwrap();
    assert!(status.closed && status.reserved);
    assert_eq!(file.metadata().unwrap().nlink(), 1);
    std::fs::remove_file(&path).unwrap();
    std::fs::rename(&saved, &path).unwrap();
    store.collect(&req).await.unwrap();
    assert_eq!(file.metadata().unwrap().nlink(), 0);
    assert!(!store.inspect(&req).unwrap().reserved);
    close(directory);
}
#[tokio::test]
async fn collected_backing_reappearance_never_reopens_cleanup_authority() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let req = request(&store);
    let (scope, lease, mut record, _) = store.reserve(&req, false).unwrap();
    let file = original_disk(&store, &scope, &mut record);
    drop(lease);
    store.collect(&req).await.unwrap();
    assert_eq!(file.metadata().unwrap().nlink(), 0);
    // Linux clears I_LINKABLE after the initial O_TMPFILE publication. The
    // deleted last link cannot be resurrected through its still-open FD.
    let error = scope
        .publish(&file, record.disk.as_ref().unwrap())
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<io::Error>().unwrap().raw_os_error(),
        Some(libc::ENOENT)
    );
    let path = scope_path(&directory, req.volume).join(volume_disk(req.volume));
    regular(&path, b"separately owned fixture reappearance");
    let foreign = std::fs::metadata(&path).unwrap().ino();
    assert!(store.collect(&req).await.is_err());
    assert_eq!(file.metadata().unwrap().nlink(), 0);
    assert_eq!(std::fs::metadata(&path).unwrap().ino(), foreign);
    std::fs::remove_file(&path).unwrap();
    store.collect(&req).await.unwrap();
    close(directory);
}

#[tokio::test]
async fn original_publication_recovery_rechecks_content_across_each_owner_mode_boundary() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    for (gid, mode) in [(0, 0o400), (VMM_GROUP, 0o400), (VMM_GROUP, 0o660)] {
        let req = request(&store);
        let reference = ready_fixture(&store, &req);
        let scope = store.root.scope(req.volume).unwrap();
        let mut record = store.load(&scope, &req).unwrap().unwrap();
        let file = scope
            .owned(record.disk.as_ref().unwrap(), true)
            .unwrap()
            .unwrap();
        assert_eq!(unsafe { libc::fchown(file.as_raw_fd(), 0, gid) }, 0);
        file.set_permissions(std::fs::Permissions::from_mode(mode))
            .unwrap();
        file.sync_all().unwrap();
        record.phase = NativeVolumePhase::Publishing;
        record.producer_settled = false;
        store.save(&record).unwrap();
        assert!(store.observe_ready(&req).is_err());
        let status = store.reconcile(&req).await.unwrap();
        assert_eq!(status.phase, NativeVolumePhase::Ready);
        assert_eq!(
            store.observe_ready(&req).unwrap().reference(),
            &reference.value().unwrap()
        );
        store.collect(&req).await.unwrap();
    }
    close(directory);
}

#[tokio::test]
async fn damaged_initial_publication_never_becomes_ready_or_reformats_the_original_file() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let req = request(&store);
    ready_fixture(&store, &req);
    let scope = store.root.scope(req.volume).unwrap();
    let mut record = store.load(&scope, &req).unwrap().unwrap();
    let mut file = scope
        .owned(record.disk.as_ref().unwrap(), true)
        .unwrap()
        .unwrap();
    file.write_all(b"changed initial content").unwrap();
    file.sync_all().unwrap();
    let identity = BackingIdentity::of(&file).unwrap();
    record.phase = NativeVolumePhase::Publishing;
    record.producer_settled = false;
    store.save(&record).unwrap();
    assert!(store.reconcile(&req).await.is_err());
    assert!(store.observe_ready(&req).is_err());
    assert_eq!(BackingIdentity::of(&file).unwrap(), identity);
    assert_eq!(
        store.inspect(&req).unwrap().phase,
        NativeVolumePhase::Publishing
    );
    // Complete parent collection and native inode unlink do not require the
    // damaged disk to pass a fresh format success check. This unit bypasses no
    // formatter re-observation: mark only its synthetic already-collected fixture.
    record.producer_settled = true;
    store.save(&record).unwrap();
    store.collect(&req).await.unwrap();
    close(directory);
}
#[tokio::test]
async fn ready_reference_tracks_original_inode_and_lineage_after_mutable_data_changes() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let req = request(&store);
    let reference = ready_fixture(&store, &req);
    let scope = store.root.scope(req.volume).unwrap();
    let record = store.load(&scope, &req).unwrap().unwrap();
    let mut file = scope
        .owned(record.disk.as_ref().unwrap(), true)
        .unwrap()
        .unwrap();
    file.write_all(b"data changed by future workload").unwrap();
    file.sync_all().unwrap();
    let before = store.observe_ready(&req).unwrap();
    assert_eq!(before.reference(), &reference.value().unwrap());
    let reopened =
        NativeVolumeStore::open(&directory.path().join("store"), req.installation, policy())
            .unwrap();
    assert_eq!(
        reopened.observe_ready(&req).unwrap().reference(),
        before.reference()
    );
    let mut cross = req.clone();
    cross.creation = Uuid::new_v4();
    assert!(reference.validate_for(&cross).is_err());
    assert!(store.provision(&cross).await.is_err());
    assert_eq!(
        store.provision(&req).await.unwrap().reference(),
        before.reference()
    );
    store.collect(&req).await.unwrap();
    close(directory);
}
#[tokio::test]
async fn detached_snapshot_probe_hashes_only_the_original_unleased_backing() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let req = request(&store);
    let reference = ready_fixture(&store, &req);
    let writer = attachment(&req, &reference, false);
    let hash = store.detached_probe_digest(&writer).unwrap();
    let mut foreign = writer.clone();
    foreign.reference_sha256 = "a".repeat(64);
    assert!(store.detached_probe_digest(&foreign).is_err());
    store.reserve_attachment(&writer).unwrap();
    assert!(store.detached_probe_digest(&writer).is_err());
    assert!(store.close_attachment(&writer).unwrap().closed);
    assert_eq!(store.detached_probe_digest(&writer).unwrap(), hash);

    let scope = store.root.scope(req.volume).unwrap();
    let record = store.load(&scope, &req).unwrap().unwrap();
    let mut file = scope
        .owned(record.disk.as_ref().unwrap(), true)
        .unwrap()
        .unwrap();
    file.write_all(b"changed fixture backing").unwrap();
    file.sync_all().unwrap();
    drop(file);
    assert_ne!(store.detached_probe_digest(&writer).unwrap(), hash);
    store.collect(&req).await.unwrap();
    close(directory);
}

#[tokio::test]
async fn writer_reader_and_target_alias_leases_survive_reopen_and_block_collection() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let req = request(&store);
    let reference = ready_fixture(&store, &req);
    let writer = attachment(&req, &reference, false);
    assert!(!store.reserve_attachment(&writer).unwrap().dispatched);
    assert!(store.namespace_drain_inventory().is_err());
    assert!(
        store
            .reserve_attachment(&attachment(&req, &reference, true))
            .is_err()
    );
    assert!(store.collect(&req).await.is_err());
    let reopened =
        NativeVolumeStore::open(&directory.path().join("store"), req.installation, policy())
            .unwrap();
    assert_eq!(
        reopened.open_leases(req.volume).unwrap(),
        std::slice::from_ref(&writer)
    );
    assert!(reopened.close_attachment(&writer).unwrap().closed);
    assert_eq!(reopened.namespace_drain_inventory().unwrap(), (0, 1));
    assert!(reopened.reserve_attachment(&writer).unwrap().closed);
    assert!(
        reopened
            .reserve_attachment(&attachment(&req, &reference, true))
            .is_err()
    ); // volume admission closed by collect
    reopened.collect(&req).await.unwrap();
    close(directory);
}
#[tokio::test]
async fn shared_readers_exclude_writers_duplicate_targets_and_cross_volume_mount_names() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let a = request(&store);
    let ra = ready_fixture(&store, &a);
    let b = request(&store);
    let rb = ready_fixture(&store, &b);
    let one = attachment(&a, &ra, true);
    let two = attachment(&a, &ra, true);
    store.reserve_attachment(&one).unwrap();
    store.reserve_attachment(&two).unwrap();
    assert!(
        store
            .reserve_attachment(&attachment(&a, &ra, false))
            .is_err()
    );
    let mut alias = attachment(&a, &ra, true);
    alias.target = one.target;
    alias.mount_name = "alias".into();
    assert!(store.reserve_attachment(&alias).is_err());
    let mut conflict = attachment(&b, &rb, true);
    conflict.target = one.target;
    assert!(store.reserve_attachment(&conflict).is_err());
    conflict.mount_name = "other".into();
    store.reserve_attachment(&conflict).unwrap();
    for lease in [&one, &two, &conflict] {
        store.close_attachment(lease).unwrap();
    }
    store.collect(&a).await.unwrap();
    store.collect(&b).await.unwrap();
    close(directory);
}
#[tokio::test]
async fn close_before_lease_reservation_spends_the_original_request_and_volume_identity() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let req = request(&store);
    let lease = ManagedVolumeAttachment {
        attachment: Uuid::new_v4(),
        volume: req.clone(),
        reference_sha256: "a".repeat(64),
        target: Uuid::new_v4(),
        mount_name: "data".into(),
        read_only: false,
    };
    assert!(store.close_attachment(&lease).unwrap().closed);
    let mut changed = req.clone();
    changed.creation = Uuid::new_v4();
    assert!(store.reserve(&changed, false).is_err());
    let mut reused = request(&store);
    reused.generation = req.generation;
    assert!(store.reserve(&reused, false).is_err());
    let reference = ready_fixture(&store, &req);
    assert!(store.reserve_attachment(&lease).unwrap().closed);
    let mut crossed = lease.clone();
    crossed.reference_sha256 = reference.fingerprint().unwrap();
    assert!(store.reserve_attachment(&crossed).is_err());
    store.collect(&req).await.unwrap();
    close(directory);
}
#[test]
fn mutable_record_is_reloaded_after_acquiring_the_original_mutex() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let req = request(&store);
    drop(store.reserve(&req, false).unwrap());
    let scope = store.root.scope(req.volume).unwrap();
    let old = store.load(&scope, &req).unwrap().unwrap();
    let mut current = store.load(&scope, &req).unwrap().unwrap();
    current.closed = true;
    current.phase = NativeVolumePhase::Collecting;
    store.save(&current).unwrap();
    let (_lease, fresh) = store.locked_record(&scope, &req, old).unwrap();
    assert!(fresh.closed);
    assert_eq!(fresh.phase, NativeVolumePhase::Collecting);
    close(directory);
}

#[tokio::test]
async fn closure_before_native_record_preserves_the_full_volume_identity_before_any_new_claim() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let req = request(&store);
    let original = ManagedVolumeAttachment {
        attachment: Uuid::new_v4(),
        volume: req.clone(),
        reference_sha256: "a".repeat(64),
        target: Uuid::new_v4(),
        mount_name: "data".into(),
        read_only: true,
    };
    store.close_attachment(&original).unwrap();
    for same_volume in [true, false] {
        let mut crossed = original.clone();
        crossed.attachment = Uuid::new_v4();
        if same_volume {
            crossed.volume.creation = Uuid::new_v4();
        } else {
            crossed.volume.volume = Uuid::new_v4();
            crossed.volume.creation = Uuid::new_v4();
        }
        assert!(store.close_attachment(&crossed).is_err());
        assert!(
            !store
                .root
                .scope(crossed.attachment)
                .unwrap()
                .exists(&lease_mutex(crossed.attachment))
                .unwrap()
        );
        assert!(
            !store
                .root
                .scope(crossed.volume.volume)
                .unwrap()
                .exists(&volume_mutex(crossed.volume.volume))
                .unwrap()
        );
    }
    assert_eq!(store.lease_headers().unwrap().len(), 1);
    store.collect(&req).await.unwrap();
    close(directory);
}

#[test]
fn full_identity_history_refuses_new_tombstones_without_blocking_an_original_request() {
    let installation = Uuid::from_u128(u128::MAX);
    let history: Vec<_> = (0..MAX_VOLUMES)
        .map(|n| ManagedVolumeRequest {
            installation,
            volume: Uuid::from_u128(n as u128 * 4 + 1),
            generation: Uuid::from_u128(n as u128 * 4 + 2),
            creation: Uuid::from_u128(n as u128 * 4 + 3),
            spec: ManagedVolumeSpec {
                profile: "local-firecracker".into(),
                capacity_bytes: 4 * 1024 * 1024,
            },
        })
        .collect();
    let fresh = ManagedVolumeRequest {
        installation,
        volume: Uuid::from_u128(u128::MAX - 1),
        generation: Uuid::from_u128(u128::MAX - 2),
        creation: Uuid::from_u128(u128::MAX - 3),
        spec: history[0].spec.clone(),
    };
    assert!(admit_history(&fresh, &history).is_err());
    assert!(admit_history(&history[0], &history).is_ok());
    let mut crossed = history[0].clone();
    crossed.creation = fresh.creation;
    assert!(admit_history(&crossed, &history).is_err());
}

#[tokio::test]
async fn detached_preparation_refuses_missing_crossed_and_closed_original_leases_before_kernel_effects()
 {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let req = request(&store);
    let reference = ready_fixture(&store, &req);
    let original = attachment(&req, &reference, true);
    assert!(store.prepare_attachment(&original).is_err());
    store.reserve_attachment(&original).unwrap();
    let mut crossed = original.clone();
    crossed.read_only = false;
    assert!(store.prepare_attachment(&crossed).is_err());
    store.close_attachment(&original).unwrap();
    assert!(store.prepare_attachment(&original).is_err());
    assert!(
        store
            .root
            .scope(original.attachment)
            .unwrap()
            .read::<LeaseRecord>(&lease_record(original.attachment))
            .unwrap()
            .unwrap()
            .closed
    );
    store.collect(&req).await.unwrap();
    close(directory);
}

#[tokio::test]
async fn opaque_detached_preparation_holds_its_original_lease_and_never_publishes_a_named_mount() {
    let Some((directory, store)) = fixture() else {
        return;
    };
    let req = request(&store);
    let reference = ready_fixture(&store, &req);
    let original = attachment(&req, &reference, true);
    store.reserve_attachment(&original).unwrap();
    let result = store.prepare_attachment(&original);
    match result {
        Ok(prepared) => {
            let observed = serde_json::to_value(prepared.observe().unwrap()).unwrap();
            assert_eq!(observed["alias_dispatched"], false);
            assert_eq!(observed["descriptor_exported"], false);
            assert_eq!(observed["read_only"], true);
            assert_ne!(
                observed["detached_mount_unique_id"],
                observed["source_mount_unique_id"]
            );
            assert!(store.close_attachment(&original).is_err());
            drop(prepared);
        }
        Err(error) => {
            // Root without SYS_ADMIN or unique mount IDs exercises refusal only.
            // A successful software check here is not actual mount acceptance.
            let error = error
                .downcast_ref::<goldenhoop_protocol::ApiError>()
                .unwrap();
            assert_eq!(
                error.code,
                goldenhoop_protocol::ErrorCode::UnsupportedCapability
            );
        }
    }
    assert!(store.close_attachment(&original).unwrap().closed);
    store.collect(&req).await.unwrap();
    close(directory);
}
