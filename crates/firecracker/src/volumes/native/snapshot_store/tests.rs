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
