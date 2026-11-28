use super::*;

pub(crate) fn prepared_origin() -> crate::rootfs::RootfsOrigin {
    crate::rootfs::RootfsOrigin::Prepared {
        image: Uuid::new_v4(),
        generation: Uuid::new_v4(),
        manifest_sha256: "9".repeat(64),
        disk: crate::rootfs::RootfsArtifact {
            sha256: "8".repeat(64),
            size_bytes: 64 * MIB,
        },
    }
}

#[test]
fn legacy_origin_absence_keeps_the_original_private_reference() {
    let manifest: CheckpointManifest =
        serde_json::from_str(include_str!("fixtures/legacy-no-origin.json")).unwrap();
    assert!(manifest.rootfs_origin.is_none());
    assert_eq!(
        manifest.reference().unwrap().manifest_sha256,
        "7530d48bd5203fd2ae0c09dcf90a1920710c592d474bb97f76f65c54d6558698"
    );
    assert!(
        serde_json::to_value(&manifest)
            .unwrap()
            .get("rootfs_origin")
            .is_none()
    );
}

#[test]
fn memory_reference_seals_origin_and_rejects_crossed_image_or_disk_size() {
    use crate::rootfs::RootfsOrigin;
    let mut manifest = fixture();
    manifest.rootfs_origin = Some(prepared_origin());
    let reference = manifest.reference().unwrap();
    for field in 0..4 {
        let mut changed = manifest.clone();
        let Some(RootfsOrigin::Prepared {
            image,
            generation,
            manifest_sha256,
            disk,
        }) = &mut changed.rootfs_origin
        else {
            unreachable!()
        };
        match field {
            0 => *image = Uuid::new_v4(),
            1 => *generation = Uuid::new_v4(),
            2 => *manifest_sha256 = "7".repeat(64),
            _ => disk.sha256 = "6".repeat(64),
        }
        assert!(
            changed
                .admit(&reference, &manifest.runtime, u64::MAX)
                .is_err()
        );
    }
    let mut changed = manifest.clone();
    changed.rootfs_origin = None;
    assert!(
        changed
            .admit(&reference, &manifest.runtime, u64::MAX)
            .is_err()
    );
    let Some(RootfsOrigin::Prepared { disk, .. }) = &manifest.rootfs_origin else {
        unreachable!()
    };
    changed.rootfs_origin = Some(RootfsOrigin::Configured { disk: disk.clone() });
    assert!(
        changed
            .admit(&reference, &manifest.runtime, u64::MAX)
            .is_err()
    );
    let Some(RootfsOrigin::Prepared { disk, .. }) = &mut manifest.rootfs_origin else {
        unreachable!()
    };
    disk.size_bytes += 4096;
    assert!(manifest.reference().is_err());
    let Some(RootfsOrigin::Prepared { image, disk, .. }) = &mut manifest.rootfs_origin else {
        unreachable!()
    };
    disk.size_bytes -= 4096;
    *image = Uuid::nil();
    assert!(manifest.reference().is_err());
}

pub(crate) fn fixture() -> CheckpointManifest {
    let source = CaptureIdentity {
        installation: Uuid::new_v4(),
        sandbox: Uuid::new_v4(),
        source_generation: Uuid::new_v4(),
        capture: Uuid::new_v4(),
        request_sha256: "a".repeat(64),
    };
    let object = |size_bytes| CheckpointContent {
        id: Uuid::new_v4(),
        sha256: "b".repeat(64),
        size_bytes,
    };
    CheckpointManifest {
        format: 1,
        rootfs_origin: None,
        barrier: GuestBarrierInfo {
            protocol: GUEST_CONTROL_VERSION,
            generation: source.source_generation,
            barrier: Uuid::new_v4(),
            phase: GuestBarrierPhase::Quiesced,
            workload_frozen: true,
            rootfs_synced: true,
        },
        source,
        runtime: CheckpointRuntime {
            firecracker_version: "1.18.0".into(),
            firecracker_sha256: "c".repeat(64),
            jailer_sha256: "d".repeat(64),
            kernel_sha256: "e".repeat(64),
            architecture: "x86_64".into(),
            host_compatibility_sha256: "f".repeat(64),
        },
        resources: ResourceLimits {
            cpu_millis: 1000,
            memory_bytes: 128 * MIB,
            pids: 32,
        },
        state: object(1024),
        memory: object(128 * MIB),
        disk: object(64 * MIB),
    }
}

#[test]
fn trusted_reference_binds_every_role_source_barrier_and_exact_runtime() {
    let manifest = fixture();
    let reference = manifest.reference().unwrap();
    let budget = 192 * MIB + 1024;
    assert_eq!(
        manifest
            .admit(&reference, &manifest.runtime, budget)
            .unwrap(),
        budget
    );
    for edit in 0..8 {
        let mut changed = manifest.clone();
        match edit {
            0 => changed.source.source_generation = Uuid::new_v4(),
            1 => changed.source.capture = Uuid::new_v4(),
            2 => changed.barrier.barrier = Uuid::new_v4(),
            3 => changed.memory.sha256 = "0".repeat(64),
            4 => changed.disk.id = Uuid::new_v4(),
            5 => changed.resources.cpu_millis = 2000,
            6 => changed.runtime.host_compatibility_sha256 = "0".repeat(64),
            _ => changed.source.request_sha256 = "0".repeat(64),
        }
        assert!(
            changed
                .admit(&reference, &manifest.runtime, budget)
                .is_err()
        );
    }
    assert!(
        manifest
            .admit(&reference, &manifest.runtime, budget - 1)
            .is_err()
    );
    let mut runtime = manifest.runtime.clone();
    runtime.firecracker_sha256 = "0".repeat(64);
    assert!(manifest.admit(&reference, &runtime, budget).is_err());
}

#[test]
fn malformed_or_incomplete_capture_cannot_mint_a_content_reference() {
    for edit in 0..13 {
        let mut value = fixture();
        match edit {
            0 => value.source.installation = Uuid::nil(),
            1 => value.barrier.phase = GuestBarrierPhase::Resumed,
            2 => value.barrier.rootfs_synced = false,
            3 => value.barrier.workload_frozen = false,
            4 => value.barrier.protocol = 2,
            5 => value.state.size_bytes = MAX_CHECKPOINT_STATE_BYTES + 1,
            6 => value.memory.size_bytes += 1,
            7 => value.disk.size_bytes = u64::MAX,
            8 => value.disk.id = value.state.id,
            9 => value.state.sha256 = "A".repeat(64),
            10 => value.runtime.architecture = "aarch64".into(),
            11 => value.resources.memory_bytes = u64::MAX,
            _ => value.memory.id = Uuid::nil(),
        }
        assert!(value.reference().is_err(), "malformed variant {edit}");
    }
}

#[test]
fn manifest_decoding_is_strict_and_reference_is_stable_through_roundtrip() {
    let value = fixture();
    let reference = value.reference().unwrap();
    let mut json = serde_json::to_value(&value).unwrap();
    let decoded: CheckpointManifest = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(decoded.reference().unwrap(), reference);
    json["memory"]["host_path"] = serde_json::json!("/arbitrary");
    assert!(serde_json::from_value::<CheckpointManifest>(json).is_err());
}
