use super::*;
use crate::{
    control::{
        GUEST_CONTROL_VERSION, GuestFilesystemState,
        volume_boot::{GuestVolumeBoot, GuestVolumeDevice, GuestVolumeMount},
    },
    volumes::BackingIdentity,
};
use goldenhoop_runtime::volumes::{
    MIN_MANAGED_VOLUME_BYTES, ManagedVolumeRequest, ManagedVolumeSpec,
};
use std::{fs, os::unix::fs::FileExt};

const BYTES: u64 = MIN_MANAGED_VOLUME_BYTES;
const POLICY: VolumeSnapshotCopyPolicy = VolumeSnapshotCopyPolicy {
    max_bytes: 2 * BYTES,
    timeout: Duration::from_secs(30),
};

pub(crate) struct Fixture {
    pub(crate) root: tempfile::TempDir,
    pub(crate) output: File,
    pub(crate) intent: VolumeSnapshotIntent,
    pub(crate) frozen: GuestVolumeBarrierInfo,
    pub(crate) sources: Vec<File>,
}

impl Fixture {
    pub(crate) fn new() -> Option<Self> {
        if unsafe { libc::geteuid() } != 0 {
            return None;
        }
        let root = tempfile::Builder::new()
            .prefix("gh-volume-copy-")
            .tempdir_in("/var/lib")
            .unwrap();
        let source = CaptureIdentity {
            installation: Uuid::new_v4(),
            sandbox: Uuid::new_v4(),
            source_generation: Uuid::new_v4(),
            capture: Uuid::new_v4(),
            request_sha256: "a".repeat(64),
        };
        let store = Uuid::new_v4();
        let output_dir = root.path().join("copies");
        fs::create_dir(&output_dir).unwrap();
        fs::set_permissions(&output_dir, Permissions::from_mode(0o700)).unwrap();
        let output = File::open(&output_dir).unwrap();
        let mut slots = Vec::new();
        let mut mounts = Vec::new();
        let mut sources = Vec::new();
        for (index, name, read_only) in [(0, "data", false), (1, "readonly", true)] {
            let path = root.path().join(name);
            let writer = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .unwrap();
            writer.set_len(BYTES).unwrap();
            writer.write_all_at(name.as_bytes(), 0).unwrap();
            assert_eq!(unsafe { libc::fchown(writer.as_raw_fd(), 0, 10000) }, 0);
            writer
                .set_permissions(Permissions::from_mode(0o660))
                .unwrap();
            writer.sync_all().unwrap();
            let m = writer.metadata().unwrap();
            let birth = m.created().unwrap().duration_since(UNIX_EPOCH).unwrap();
            let volume = ManagedVolumeRequest {
                installation: source.installation,
                volume: Uuid::new_v4(),
                generation: Uuid::new_v4(),
                creation: Uuid::new_v4(),
                spec: ManagedVolumeSpec {
                    capacity_bytes: BYTES,
                    profile: "local-firecracker".into(),
                },
            };
            let backing = NativeVolumeReference {
                format: 1,
                store,
                disk: Uuid::new_v4(),
                installation: volume.installation,
                volume: volume.volume,
                generation: volume.generation,
                creation: volume.creation,
                request_sha256: volume.fingerprint().unwrap(),
                filesystem_uuid: volume.generation,
                capacity_bytes: BYTES,
                backing: BackingIdentity {
                    device: m.dev(),
                    inode: m.ino(),
                    birth_seconds: birth.as_secs(),
                    birth_nanoseconds: birth.subsec_nanos(),
                },
                initial_format_sha256: "b".repeat(64),
                restored: None,
            };
            let device = GuestVolumeDevice {
                mount_name: name.into(),
                serial: firecracker_file_serial(m.dev(), m.rdev(), m.ino()),
                filesystem_uuid: volume.generation,
                capacity_bytes: BYTES,
                read_only,
            };
            let attachment = ManagedVolumeAttachment {
                attachment: Uuid::new_v4(),
                volume,
                reference_sha256: backing.fingerprint().unwrap(),
                target: source.sandbox,
                mount_name: name.into(),
                read_only,
            };
            slots.push(VolumeSnapshotSlot {
                attachment,
                backing,
                artifact: Uuid::new_v4(),
            });
            mounts.push(GuestVolumeMount {
                device,
                major: 254,
                minor: index,
                mount_id: u64::from(index) + 2,
                block_read_only: read_only,
                no_suid: true,
                no_device: true,
            });
            sources.push(File::open(path).unwrap());
        }
        let plan = GuestVolumeBoot {
            format: 1,
            generation: source.source_generation,
            root_serial: "1".into(),
            devices: mounts.iter().map(|mount| mount.device.clone()).collect(),
        };
        let original = GuestVolumeMountReport {
            plan,
            anchor_mount_id: 1,
            anchor_read_only: true,
            anchor_no_suid: true,
            anchor_no_device: true,
            anchor_no_exec: true,
            mounts,
        };
        let barrier = Uuid::new_v4();
        let frozen = GuestVolumeBarrierInfo {
            protocol: GUEST_CONTROL_VERSION,
            format: 1,
            generation: source.source_generation,
            barrier,
            phase: GuestBarrierPhase::Quiesced,
            workload_frozen: true,
            thaw_started: false,
            volumes: original.clone(),
            filesystems: vec![
                GuestFilesystemState::Frozen,
                GuestFilesystemState::NotDispatched,
            ],
        };
        let intent = VolumeSnapshotIntent {
            source,
            source_store: store,
            barrier,
            original,
            slots,
        };
        Some(Self {
            root,
            output,
            intent,
            frozen,
            sources,
        })
    }

    pub(crate) fn collect(self) {
        let root = self.root.path().to_owned();
        assert_eq!(fs::read_dir(root.join("copies")).unwrap().count(), 0);
        self.root.close().unwrap();
        assert!(!root.exists());
    }

    fn capture(&self) -> VolumeSnapshotDraft {
        VolumeSnapshotDraft::capture(
            self.intent.clone(),
            self.frozen.clone(),
            &self.sources,
            &self.output,
            POLICY,
        )
        .unwrap()
    }
}

fn prefix(file: &File) -> [u8; 4] {
    let mut data = [0; 4];
    file.read_exact_at(&mut data, 0).unwrap();
    data
}

fn node(file: &File) -> (u64, u64) {
    let metadata = file.metadata().unwrap();
    (metadata.dev(), metadata.ino())
}

#[test]
fn original_volume_set_materializes_independent_restore_backings_and_keeps_ro_lineage() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let draft = fixture.capture();
    let reference = draft.manifest().reference().unwrap();
    let (manifest, disks) = draft.into_parts();
    assert_eq!(manifest.admit(&reference, 2 * BYTES).unwrap(), 2 * BYTES);
    assert_eq!(manifest.intent.slots, fixture.intent.slots);
    let restore = || {
        VolumeSnapshotRestoreDraft::materialize(
            &manifest,
            &reference,
            &disks,
            &fixture.output,
            POLICY,
        )
        .unwrap()
        .into_parts()
    };
    let (first_ref, first) = restore();
    let (second_ref, second) = restore();
    assert_eq!(reference, first_ref);
    assert_eq!(reference, second_ref);
    for (((old, immutable), left), right) in
        fixture.sources.iter().zip(&disks).zip(&first).zip(&second)
    {
        assert_eq!(
            [node(old), node(immutable), node(left), node(right)]
                .into_iter()
                .collect::<BTreeSet<_>>()
                .len(),
            4
        );
        assert_eq!(prefix(old), prefix(immutable));
        assert_eq!(prefix(left), prefix(right));
        assert_eq!(prefix(immutable), prefix(right));
        assert_eq!(immutable.metadata().unwrap().nlink(), 0);
    }
    first[0].write_all_at(b"only", 0).unwrap();
    assert_eq!(prefix(&first[0]), *b"only");
    assert_eq!(prefix(&second[0]), *b"data");
    assert_eq!(prefix(&fixture.sources[0]), *b"data");
    assert_eq!(prefix(&disks[0]), *b"data");
    assert!(disks[0].write_all_at(b"nope", 0).is_err());
    assert!(manifest.intent.slots[1].attachment.read_only);
    drop((disks, first, second));
    fixture.collect();
}

#[test]
fn copy_refuses_partial_or_reordered_original_set_before_publishing_any_bytes() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let copy = |intent, frozen, sources: &[File], policy| {
        VolumeSnapshotDraft::capture(intent, frozen, sources, &fixture.output, policy)
    };
    assert!(
        copy(
            fixture.intent.clone(),
            fixture.frozen.clone(),
            &fixture.sources[..1],
            POLICY
        )
        .is_err()
    );
    let reversed = [
        fixture.sources[1].try_clone().unwrap(),
        fixture.sources[0].try_clone().unwrap(),
    ];
    assert!(
        copy(
            fixture.intent.clone(),
            fixture.frozen.clone(),
            &reversed,
            POLICY
        )
        .is_err()
    );
    let mut partial = fixture.frozen.clone();
    partial.filesystems[0] = GuestFilesystemState::Unknown;
    partial.phase = GuestBarrierPhase::Unknown;
    assert!(copy(fixture.intent.clone(), partial, &fixture.sources, POLICY).is_err());
    let mut crossed = fixture.intent.clone();
    crossed.slots[1].artifact = crossed.slots[0].artifact;
    assert!(copy(crossed, fixture.frozen.clone(), &fixture.sources, POLICY).is_err());
    let barely = VolumeSnapshotCopyPolicy {
        max_bytes: 2 * BYTES - 1,
        ..POLICY
    };
    assert!(
        copy(
            fixture.intent.clone(),
            fixture.frozen.clone(),
            &fixture.sources,
            barely
        )
        .is_err()
    );
    drop(reversed);
    fixture.collect();
}

#[test]
fn restore_refuses_corrupt_second_artifact_and_leaves_no_named_partial_output() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let (manifest, mut disks) = fixture.capture().into_parts();
    let reference = manifest.reference().unwrap();
    let mut foreign = reference.clone();
    foreign.manifest_sha256 = "f".repeat(64);
    assert!(
        VolumeSnapshotRestoreDraft::materialize(
            &manifest,
            &foreign,
            &disks,
            &fixture.output,
            POLICY
        )
        .is_err()
    );
    let replacement = anonymous(&fixture.output).unwrap();
    replacement.set_len(BYTES).unwrap();
    replacement
        .write_all_at(b"nonauthoritative bytes", 0)
        .unwrap();
    replacement
        .set_permissions(Permissions::from_mode(0o400))
        .unwrap();
    disks[1] = reopen(&replacement).unwrap();
    assert!(
        VolumeSnapshotRestoreDraft::materialize(
            &manifest,
            &reference,
            &disks,
            &fixture.output,
            POLICY
        )
        .is_err()
    );
    assert_eq!(prefix(&disks[0]), *b"data");
    assert_eq!(prefix(&fixture.sources[1]), *b"read");
    drop((disks, replacement));
    fixture.collect();
}

#[test]
fn copy_rechecks_deadline_before_publishing_the_read_back_digest() {
    let Some(fixture) = Fixture::new() else {
        return;
    };
    let deadline = Deadline(Instant::now());
    let mut guard_calls = 0;
    let copy = fileio::copy_checked(
        reopen(&fixture.sources[0]).unwrap(),
        anonymous(&fixture.output).unwrap(),
        None,
        BYTES,
        || {
            guard_calls += 1;
            // The input copy admits each block. Refuse in the output re-read.
            if guard_calls > (BYTES / 65536) + 3 {
                deadline.check()?;
            }
            Ok(())
        },
    );
    assert_eq!(copy.unwrap_err().kind(), io::ErrorKind::TimedOut);
    fixture.collect();
}
