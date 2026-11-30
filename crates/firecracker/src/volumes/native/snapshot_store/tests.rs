use super::*;
use crate::{
    control::{GuestBarrierPhase, GuestFilesystemState},
    volumes::snapshot::CopyFixture,
};
use std::{
    os::unix::{fs::FileExt, process::ExitStatusExt},
    process::Command,
    time::Duration,
};

const BYTES: u64 = 2 * MIN_MANAGED_VOLUME_BYTES;
const STORE: VolumeSnapshotStorePolicy = VolumeSnapshotStorePolicy {
    max_captures: 1,
    max_bytes: BYTES,
};
const COPY: VolumeSnapshotCopyPolicy = VolumeSnapshotCopyPolicy {
    max_bytes: BYTES,
    timeout: Duration::from_secs(30),
};

fn path(fixture: &CopyFixture) -> PathBuf {
    fixture.root.path().join("snapshots")
}

fn installed(fixture: &CopyFixture) -> VolumeSnapshotStore {
    VolumeSnapshotStore::initialize(&path(fixture), fixture.intent.source.installation, STORE)
        .unwrap()
}

fn reopen(fixture: &CopyFixture) -> VolumeSnapshotStore {
    VolumeSnapshotStore::open(&path(fixture), fixture.intent.source.installation, STORE).unwrap()
}

fn paused(
    store: &VolumeSnapshotStore,
    intent: VolumeSnapshotIntent,
    frozen: GuestVolumeBarrierInfo,
) -> VolumeSnapshotCapture {
    let mut session = store.reserve(intent).unwrap();
    assert!(session.pause_observed().is_err());
    session.begin().unwrap();
    assert!(session.begin().is_err());
    session.pause_dispatched(frozen).unwrap();
    session.pause_observed().unwrap();
    session
}

fn thaw(frozen: &GuestVolumeBarrierInfo) -> GuestVolumeBarrierInfo {
    let mut out = frozen.clone();
    out.phase = GuestBarrierPhase::Resumed;
    out.thaw_started = true;
    out.workload_frozen = false;
    out.filesystems = vec![
        GuestFilesystemState::Thawed,
        GuestFilesystemState::NotDispatched,
    ];
    out
}

fn disk(path: &Path, capture: Uuid, slot: usize) -> PathBuf {
    path.join(format!("{:02x}", capture.as_bytes()[0]))
        .join(object_name(capture, slot))
}

fn marker(file: &File) -> [u8; 4] {
    let mut bytes = [0; 4];
    file.read_exact_at(&mut bytes, 0).unwrap();
    bytes
}

fn worker_binding(
    store: &VolumeSnapshotStore,
    intent: &VolumeSnapshotIntent,
) -> goldenhoop_runtime::volume_snapshots::VolumeCaptureBinding {
    use goldenhoop_runtime::{
        RuntimeHandle,
        volume_snapshots::{VolumeCaptureBinding, VolumeCaptureRequest},
    };
    let source = &intent.source;
    VolumeCaptureBinding {
        store: store.store_id(),
        request: VolumeCaptureRequest {
            installation: source.installation,
            capture: source.capture,
            source: RuntimeHandle {
                sandbox_id: source.sandbox,
                profile: crate::lifecycle::PROFILE.into(),
                backend_ref: format!("fc1:{}:{}", source.installation, source.source_generation),
            },
            attachments: intent
                .slots
                .iter()
                .map(|slot| slot.attachment.clone())
                .collect(),
        },
    }
}

#[test]
fn closed_volume_capture_identity_survives_restart_and_preserves_live_reservations() {
    let Some(fixture) = CopyFixture::new() else {
        return;
    };
    let store = installed(&fixture);
    let original = fixture.intent.clone();
    let running = store.reserve(original.clone()).unwrap();
    let mut unused = original.clone();
    unused.source.capture = Uuid::new_v4();
    let binding = worker_binding(&store, &unused);
    let closed = store
        .close_unstarted(&binding, unused.source.clone(), unused.source_store)
        .unwrap()
        .unwrap();
    closed.validate_for(&binding).unwrap();
    let reopened = reopen(&fixture);
    assert_eq!(
        reopened
            .close_unstarted(&binding, unused.source.clone(), unused.source_store)
            .unwrap(),
        Some(closed)
    );
    assert!(reopened.reserve(unused.clone()).is_err());
    assert!(reopened.inspect(unused.source.capture).is_err());
    assert!(!disk(&path(&fixture), unused.source.capture, 0).exists());
    assert!(reopened.intent(unused.source.capture).is_err());
    let mut foreign = binding.clone();
    foreign.store = Uuid::new_v4();
    assert!(
        reopened
            .close_unstarted(&foreign, unused.source.clone(), unused.source_store)
            .is_err()
    );
    let mut crossed = binding.clone();
    crossed.request.attachments[0].read_only ^= true;
    assert!(
        reopened
            .close_unstarted(&crossed, unused.source.clone(), unused.source_store)
            .is_err()
    );
    assert_eq!(
        reopened
            .close_unstarted(
                &worker_binding(&reopened, &original),
                original.source.clone(),
                original.source_store
            )
            .unwrap(),
        None
    );
    assert_eq!(
        running.status().unwrap().phase,
        VolumeSnapshotPhase::Reserved
    );
    assert_eq!(
        reopened
            .inspect(original.source.capture)
            .unwrap()
            .reserved_bytes,
        BYTES
    );
    assert_eq!(reopened.inventory().unwrap(), (1, BYTES, 2));
    drop(running);
    fixture.collect();
}

#[test]
fn volume_capture_close_and_reserve_race_has_one_owner_and_preserves_orphans() {
    fn contend<T>(mut op: impl FnMut() -> Result<T>) -> Result<T> {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match op() {
                Err(error)
                    if error.downcast_ref::<ApiError>().is_some_and(|api| {
                        api.code == ErrorCode::BackendUnavailable && api.retryable
                    }) =>
                {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(5));
                }
                result => return result,
            }
        }
    }
    let Some(fixture) = CopyFixture::new() else {
        return;
    };
    let store = installed(&fixture);
    let intent = fixture.intent.clone();
    let binding = worker_binding(&store, &intent);
    let other = reopen(&fixture);
    let barrier = std::sync::Barrier::new(2);
    let (reserved, closed) = std::thread::scope(|scope| {
        let reservation = scope.spawn(|| {
            barrier.wait();
            contend(|| store.reserve(intent.clone())).is_ok()
        });
        let rejection = scope.spawn(|| {
            barrier.wait();
            contend(|| other.close_unstarted(&binding, intent.source.clone(), intent.source_store))
                .unwrap()
                .is_some()
        });
        (reservation.join().unwrap(), rejection.join().unwrap())
    });
    assert_ne!(reserved, closed);
    assert_eq!(
        store.inventory().unwrap(),
        (u32::from(reserved), if reserved { BYTES } else { 0 }, 1)
    );
    let mut orphan = intent.clone();
    orphan.source.capture = Uuid::new_v4();
    let stray = disk(&path(&fixture), orphan.source.capture, 0);
    std::fs::write(&stray, b"unidentified object").unwrap();
    assert!(
        store
            .close_unstarted(
                &worker_binding(&store, &orphan),
                orphan.source.clone(),
                orphan.source_store
            )
            .is_err()
    );
    assert!(store.reserve(orphan.clone()).is_err());
    assert_eq!(std::fs::read(&stray).unwrap(), b"unidentified object");
    let scope = store.root.scope(orphan.source.capture).unwrap();
    assert!(!scope.exists(&header_name(orphan.source.capture)).unwrap());
    fixture.collect();
}

#[tokio::test]
async fn snapshot_import_publishes_independent_native_volumes_and_keeps_original_modes() {
    use crate::volumes::snapshot::{VolumeRestorePhase, VolumeRestoreRequest};
    let Some(fixture) = CopyFixture::new() else {
        return;
    };
    let snapshots = installed(&fixture);
    let mut production = paused(&snapshots, fixture.intent.clone(), fixture.frozen.clone());
    production.capture(&fixture.sources, COPY).unwrap();
    production.resume_started().unwrap();
    let published = production
        .confirm_source_thawed(thaw(&fixture.frozen))
        .unwrap()
        .reference
        .unwrap();
    drop(production);
    let pin = snapshots.read(&published).unwrap();
    let root = fixture.root.path().join("imported");
    let volumes = super::super::NativeVolumeStore::initialize(
        &root,
        published.installation,
        super::super::tests::policy(),
    )
    .unwrap();
    let targets = VolumeRestoreRequest {
        restore: Uuid::new_v4(),
        snapshot: published.clone(),
        volumes: fixture
            .intent
            .slots
            .iter()
            .map(|slot| {
                let mut target = slot.attachment.volume.clone();
                target.volume = Uuid::new_v4();
                target.generation = Uuid::new_v4();
                target.creation = Uuid::new_v4();
                target
            })
            .collect(),
    };
    let mut incomplete = targets.clone();
    incomplete.volumes.pop();
    assert!(
        volumes
            .restore_snapshot_set(&incomplete, &pin, COPY)
            .is_err()
    );
    let imported = volumes.restore_snapshot_set(&targets, &pin, COPY).unwrap();
    assert_eq!(imported.phase, VolumeRestorePhase::Ready);
    assert_eq!(imported.references.len(), 2);
    assert!(volumes.restore_snapshot_set(&targets, &pin, COPY).is_err());
    let mut crossed = targets.clone();
    crossed.volumes.swap(0, 1);
    assert!(
        volumes
            .reconcile_snapshot_restore(&crossed, COPY.timeout)
            .is_err()
    );

    let mut mounted = Vec::new();
    for (i, (request, reference)) in targets.volumes.iter().zip(&imported.references).enumerate() {
        assert_eq!(reference.format, 2);
        assert_eq!(
            reference.filesystem_uuid,
            fixture.intent.slots[i].backing.filesystem_uuid
        );
        assert_ne!(reference.filesystem_uuid, request.generation);
        let named = volumes.root.scope(request.volume).unwrap();
        let file = named
            .object(&files::volume_disk(request.volume))
            .unwrap()
            .unwrap();
        assert_eq!(BackingIdentity::of(&file).unwrap(), reference.backing);
        assert_ne!(reference.backing, fixture.intent.slots[i].backing.backing);
        assert_eq!(marker(&file), marker(&fixture.sources[i]));
        let attachment = goldenhoop_runtime::volumes::ManagedVolumeAttachment {
            attachment: Uuid::new_v4(),
            target: Uuid::new_v4(),
            mount_name: fixture.intent.slots[i].attachment.mount_name.clone(),
            read_only: !fixture.intent.slots[i].attachment.read_only,
            volume: request.clone(),
            reference_sha256: reference.fingerprint().unwrap(),
        };
        assert!(volumes.reserve_attachment(&attachment).is_err());
        assert_eq!(
            volumes.observe_ready(request).unwrap().reference(),
            &reference.value().unwrap()
        );
        mounted.push(file);
    }
    drop(pin);
    assert_eq!(
        snapshots.collect(published.capture).unwrap().phase,
        VolumeSnapshotPhase::Collected
    );
    assert_eq!(
        volumes
            .reconcile_snapshot_restore(&targets, COPY.timeout)
            .unwrap(),
        imported
    );
    assert_eq!(marker(&mounted[0]), *b"data");
    for request in &targets.volumes {
        volumes.collect(request).await.unwrap();
        assert_eq!(
            volumes.inspect(request).unwrap().phase,
            crate::volumes::NativeVolumePhase::Collected
        );
    }
    assert!(
        mounted
            .iter()
            .all(|file| file.metadata().unwrap().nlink() == 0)
    );
    drop((snapshots, volumes, mounted));
    fixture.collect();
}

#[test]
fn durable_volume_snapshot_requires_exact_source_release_and_live_readers_pin_gc() {
    let Some(fixture) = CopyFixture::new() else {
        return;
    };
    let store = installed(&fixture);
    let capture = fixture.intent.source.capture;
    assert!(Root::open(&path(&fixture), fixture.intent.source.installation).is_err());
    assert!(VolumeSnapshotStore::open(&path(&fixture), Uuid::new_v4(), STORE).is_err());
    let mut session = paused(&store, fixture.intent.clone(), fixture.frozen.clone());
    session.capture(&fixture.sources, COPY).unwrap();
    let reference = session
        .record
        .publication
        .as_ref()
        .unwrap()
        .reference
        .clone();
    assert!(store.read(&reference).is_err());
    assert!(store.reopen_capture(capture).is_err());
    assert_eq!(
        store.inspect(capture).unwrap().phase,
        VolumeSnapshotPhase::Captured
    );
    drop((session, store));

    let store = reopen(&fixture);
    assert!(store.collect(capture).is_err());
    let mut recovered = store.reopen_capture(capture).unwrap();
    let receipt = thaw(&fixture.frozen);
    assert!(recovered.confirm_source_thawed(receipt.clone()).is_err());
    recovered.resume_started().unwrap();
    assert!(recovered.resume_started().is_err());
    let mut other = receipt.clone();
    other.barrier = Uuid::new_v4();
    assert!(recovered.confirm_source_thawed(other).is_err());
    let mut unknown = receipt.clone();
    unknown.filesystems[0] = GuestFilesystemState::NotDispatched;
    assert!(recovered.confirm_source_thawed(unknown).is_err());
    let status = recovered.confirm_source_thawed(receipt).unwrap();
    assert_eq!(status.phase, VolumeSnapshotPhase::Ready);
    assert_eq!(status.reference.as_ref(), Some(&reference));
    assert!(status.source_released);
    drop(recovered);

    let lease1 = store.read(&reference).unwrap();
    let lease2 = store.read(&reference).unwrap();
    let (_, first) = lease1
        .materialize(&fixture.output, COPY)
        .unwrap()
        .into_parts();
    let (_, second) = lease2
        .materialize(&fixture.output, COPY)
        .unwrap()
        .into_parts();
    first[0].write_all_at(b"only", 0).unwrap();
    assert_eq!(marker(&second[0]), *b"data");
    drop(lease1);
    assert!(store.collect(capture).is_err());
    drop(lease2);
    let closed = store.collect(capture).unwrap();
    assert_eq!(closed.phase, VolumeSnapshotPhase::Collected);
    assert_eq!(closed.reserved_bytes, 0);
    assert!(store.read(&reference).is_err());
    assert!(store.reserve(fixture.intent.clone()).is_err());
    assert_eq!(store.collect(capture).unwrap(), closed);
    for slot in 0..2 {
        assert!(!disk(&path(&fixture), capture, slot).exists());
    }
    assert_eq!(marker(&second[0]), *b"data");
    assert_eq!(marker(&fixture.sources[0]), *b"data");
    drop((store, first, second));
    fixture.collect();
}

const CUT: &str = "GH_VOLUME_SNAPSHOT_PUBLICATION_TEST_REQUEST";
const CASE: &str = "volumes::native::snapshot_store::tests::volume_snapshot_recovers_original_partial_and_complete_sets_after_process_death";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cut {
    stop_after: usize,
    intent: VolumeSnapshotIntent,
    frozen: GuestVolumeBarrierInfo,
}

fn producer_cut(request: PathBuf) -> ! {
    let base = request.parent().unwrap();
    let cut: Cut = serde_json::from_slice(&std::fs::read(&request).unwrap()).unwrap();
    let store = VolumeSnapshotStore::open(
        &base.join("snapshots"),
        cut.intent.source.installation,
        STORE,
    )
    .unwrap();
    let sources = [
        File::open(base.join("data")).unwrap(),
        File::open(base.join("readonly")).unwrap(),
    ];
    paused(&store, cut.intent, cut.frozen)
        .capture_observed(&sources, COPY, |slot| {
            if slot == cut.stop_after {
                // SAFETY: the test child kills only itself after an actual link.
                assert_eq!(unsafe { libc::kill(libc::getpid(), libc::SIGKILL) }, 0);
                unreachable!("the original producer cannot continue after SIGKILL");
            }
        })
        .unwrap();
    panic!("test did not cut the original publication");
}

#[test]
fn volume_snapshot_recovers_original_partial_and_complete_sets_after_process_death() {
    if let Some(request) = std::env::var_os(CUT) {
        producer_cut(PathBuf::from(request));
    }
    for index in [0, 1] {
        let Some(fixture) = CopyFixture::new() else {
            return;
        };
        drop(installed(&fixture));
        let request = fixture.root.path().join("cut.json");
        std::fs::write(
            &request,
            serde_json::to_vec(&Cut {
                stop_after: index,
                intent: fixture.intent.clone(),
                frozen: fixture.frozen.clone(),
            })
            .unwrap(),
        )
        .unwrap();
        let exited = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CASE, "--nocapture"])
            .env(CUT, &request)
            .status()
            .unwrap();
        assert_eq!(exited.signal(), Some(libc::SIGKILL));
        assert!(disk(&path(&fixture), fixture.intent.source.capture, 0).exists());
        assert_eq!(
            disk(&path(&fixture), fixture.intent.source.capture, 1).exists(),
            index == 1
        );
        let store = reopen(&fixture);
        let id = fixture.intent.source.capture;
        assert_eq!(
            store.inspect(id).unwrap().phase,
            VolumeSnapshotPhase::Publishing
        );
        let mut current = store.reopen_capture(id).unwrap();
        let status = current.status().unwrap();
        assert_eq!(
            status.phase,
            if index == 0 {
                VolumeSnapshotPhase::Failed
            } else {
                VolumeSnapshotPhase::Captured
            }
        );
        assert_eq!(status.reserved_bytes, BYTES);
        assert!(!status.source_released && status.reference.is_none());
        let mut different = fixture.intent.clone();
        different.source.capture = Uuid::new_v4();
        assert!(store.reserve(different).is_err());
        assert!(current.capture(&fixture.sources, COPY).is_err());
        assert!(current.collect().is_err());
        current.resume_started().unwrap();
        let final_state = current
            .confirm_source_thawed(thaw(&fixture.frozen))
            .unwrap();
        assert_eq!(
            final_state.phase,
            if index == 0 {
                VolumeSnapshotPhase::Failed
            } else {
                VolumeSnapshotPhase::Ready
            }
        );
        assert!(final_state.source_released);
        drop(current);
        if index == 1 {
            let lease = store.read(final_state.reference.as_ref().unwrap()).unwrap();
            let (_, disks) = lease
                .materialize(&fixture.output, COPY)
                .unwrap()
                .into_parts();
            assert_eq!(marker(&disks[0]), *b"data");
        }
        assert_eq!(
            store.collect(id).unwrap().phase,
            VolumeSnapshotPhase::Collected
        );
        for slot in 0..2 {
            assert!(!disk(&path(&fixture), id, slot).exists());
        }
        std::fs::remove_file(request).unwrap();
        fixture.collect();
    }
}

#[test]
fn volume_snapshot_gc_preserves_live_original_and_substituted_files_until_identity_is_restored() {
    let Some(fixture) = CopyFixture::new() else {
        return;
    };
    let store = installed(&fixture);
    let id = fixture.intent.source.capture;
    let mut capture = paused(&store, fixture.intent.clone(), fixture.frozen.clone());
    capture.capture(&fixture.sources, COPY).unwrap();
    capture.resume_started().unwrap();
    let reference = capture
        .confirm_source_thawed(thaw(&fixture.frozen))
        .unwrap()
        .reference
        .unwrap();
    drop(capture);
    let first = disk(&path(&fixture), id, 0);
    let second = disk(&path(&fixture), id, 1);
    let held = fixture.root.path().join("second-original");
    std::fs::rename(&second, &held).unwrap();
    std::fs::copy(&held, &second).unwrap();
    assert!(store.read(&reference).is_err());
    assert!(store.collect(id).is_err());
    assert_eq!(
        std::fs::read(&second).unwrap(),
        std::fs::read(&held).unwrap()
    );
    assert!(first.exists());
    assert_eq!(store.inspect(id).unwrap().reserved_bytes, BYTES);
    std::fs::remove_file(&second).unwrap();
    std::fs::rename(held, &second).unwrap();
    assert_eq!(
        store.collect(id).unwrap().phase,
        VolumeSnapshotPhase::Collected
    );
    assert!(!first.exists() && !second.exists());
    fixture.collect();
}
