//! Policy/metadata checks only. Actual RAM continuation is a separate KVM gate.
use super::*;
use crate::checkpoint::{
    CheckpointStorePolicy,
    storage::{Destination, restore::RestoreIntent},
};
use crate::lifecycle::{
    image::tests::fixture,
    rootfs_snapshots::tests::{prepared_fixture, source_journal},
};

#[test]
fn prepared_memory_source_binds_original_image_after_job_gc_without_rootfs_policy() {
    let (mut cfg, info) = fixture();
    cfg.data_root = PathBuf::from(format!(
        "/var/lib/gmp-{}",
        &Uuid::new_v4().simple().to_string()[..8]
    ));
    let mut source = source_journal(&cfg);
    source.artifacts = cfg
        .selected_artifacts(source.owner.generation, &info)
        .unwrap();
    source.selected_image = Some(info.clone());
    let origin = cfg.memory_source_origin(&source).unwrap();
    let image = info.reference.to_string();
    assert!(cfg.rootfs.is_none());
    cfg.validate_memory_source_image(&source, Some(&origin), &image)
        .unwrap();
    assert!(!cfg.data_root.exists());
    assert!(
        cfg.validate_memory_source_image(&source, None, &image)
            .is_err()
    );
    assert!(
        cfg.validate_memory_source_image(&source, Some(&origin), &cfg.image)
            .is_err()
    );
    for field in 0..5 {
        let mut changed = origin.clone();
        let RootfsOrigin::Prepared {
            image,
            generation,
            manifest_sha256,
            disk,
        } = &mut changed
        else {
            unreachable!()
        };
        match field {
            0 => *image = Uuid::new_v4(),
            1 => *generation = Uuid::new_v4(),
            2 => *manifest_sha256 = "d".repeat(64),
            3 => disk.sha256 = "e".repeat(64),
            _ => disk.size_bytes *= 2,
        }
        assert!(
            cfg.validate_memory_source_image(&source, Some(&changed), &info.reference.to_string())
                .is_err()
        );
    }
    let mut changed = cfg.clone();
    changed
        .prepared_images
        .as_mut()
        .unwrap()
        .inventory
        .agent
        .sha256 = "f".repeat(64);
    assert!(changed.memory_source_origin(&source).is_err());
    changed = cfg.clone();
    changed.prepared_images = None;
    assert!(changed.memory_source_origin(&source).is_err());
}

fn binding(
    cfg: &DriverConfig,
    source: &VmJournal,
    origin: RootfsOrigin,
    target: &VmJournal,
) -> RestoreBinding {
    let mut manifest = crate::checkpoint::tests::fixture();
    manifest.source.installation = cfg.installation_id;
    manifest.source.sandbox = source.owner.sandbox_id;
    manifest.source.source_generation = source.owner.generation;
    manifest.source.request_sha256 = source.owner.request_sha256.clone();
    manifest.barrier.generation = source.owner.generation;
    manifest.runtime.firecracker_sha256 = cfg.artifacts.firecracker.sha256.clone();
    manifest.runtime.jailer_sha256 = cfg.artifacts.jailer.sha256.clone();
    manifest.runtime.kernel_sha256 = cfg.artifacts.kernel.sha256.clone();
    manifest.resources = target.resources.clone();
    manifest.memory.size_bytes = target.resources.memory_bytes;
    manifest.disk.size_bytes = source.artifacts.rootfs.size;
    manifest.disk.sha256 = "1".repeat(64);
    manifest.rootfs_origin = Some(origin);
    RestoreBinding {
        expected_source: Some(driver::native_handle(
            cfg.installation_id,
            source.owner.sandbox_id,
            source.owner.generation,
        )),
        prepared_boot: Some(cfg.memory_prepared_boot().unwrap()),
        intent: RestoreIntent {
            fork: false,
            reference: manifest.reference().unwrap(),
            runtime: manifest.runtime.clone(),
            rootfs_origin: manifest.rootfs_origin.clone(),
            restoration: Uuid::new_v4(),
            sandbox: target.owner.sandbox_id,
            generation: target.owner.generation,
            destination: Destination::observe(
                &cfg.paths(target.owner.generation).unwrap().root,
                target.owner.generation,
            )
            .unwrap(),
        },
        source_manifest: Some(manifest),
    }
}

#[test]
fn prepared_restore_seals_manifest_boot_and_target_size_without_reopening_image_content() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let (mut cfg, mut info) = fixture();
    info.manifest.disk.size_bytes = 128 * MIB;
    info.reference =
        PreparedImageReference::for_manifest(info.reference.id, &info.manifest).unwrap();
    let policy = cfg.prepared_images.as_mut().unwrap();
    policy.max_disk_bytes = 128 * MIB;
    policy.disk_budget_bytes = 256 * MIB;
    policy.staging_bytes = 128 * MIB;
    cfg.checkpoints = Some(CheckpointStorePolicy {
        max_bytes: 2 * 1024 * MIB,
        max_checkpoints: 4,
    });
    let directory = tempfile::Builder::new()
        .prefix("gmp-")
        .tempdir_in("/var/lib")
        .unwrap();
    cfg.data_root = directory.path().to_owned();
    std::fs::create_dir(cfg.data_root.join("vm")).unwrap();
    let mut source = source_journal(&cfg);
    source.resources = cfg.max_resources.clone();
    source.artifacts = cfg
        .selected_artifacts(source.owner.generation, &info)
        .unwrap();
    source.selected_image = Some(info);
    let origin = cfg.memory_source_origin(&source).unwrap();
    let mut target = source_journal(&cfg);
    target.resources = source.resources.clone();
    let original = binding(&cfg, &source, origin, &target);
    target.artifacts = cfg.memory_restore_artifacts(&original).unwrap();
    target.restore = Some(original.clone());
    target.validate(&cfg, target.owner.sandbox_id).unwrap();
    assert_eq!(target.artifacts.rootfs.size, 128 * MIB);
    assert_ne!(target.artifacts.rootfs.size, cfg.artifacts.rootfs.size);
    assert_eq!(original.prepared_boot.as_ref().unwrap().workload_pids, 256);
    assert_eq!(target.resources.pids, 32);
    assert_ne!(
        original.source_manifest.as_ref().unwrap().disk.sha256,
        target.artifacts.rootfs.sha256
    );
    assert!(!cfg.paths(target.owner.generation).unwrap().root.exists());
    for field in 0..8 {
        let mut changed = original.clone();
        match field {
            0 => changed.prepared_boot = None,
            1 => changed.source_manifest = None,
            2 => changed.prepared_boot.as_mut().unwrap().guest_config.sha256 = "d".repeat(64),
            3 => {
                let Some(RootfsOrigin::Prepared { image, .. }) = &mut changed.intent.rootfs_origin
                else {
                    unreachable!()
                };
                *image = Uuid::new_v4();
            }
            4 => changed.intent.rootfs_origin = None,
            5 => {
                changed
                    .source_manifest
                    .as_mut()
                    .unwrap()
                    .source
                    .source_generation = Uuid::new_v4()
            }
            6 => {
                changed.expected_source = Some(driver::native_handle(
                    cfg.installation_id,
                    Uuid::new_v4(),
                    Uuid::new_v4(),
                ))
            }
            _ => changed.source_manifest.as_mut().unwrap().disk.sha256 = "e".repeat(64),
        }
        target.restore = Some(changed.clone());
        assert!(changed.validate(&cfg, &target).is_err(), "field {field}");
    }
    target.restore = Some(original.clone());
    let mut changed = cfg.clone();
    changed
        .prepared_images
        .as_mut()
        .unwrap()
        .inventory
        .init
        .sha256 = "f".repeat(64);
    assert!(original.validate(&changed, &target).is_err());
    target.resources.pids += 1;
    assert!(original.validate(&cfg, &target).is_err());
    target.resources = source.resources;
    // Legacy configured targets keep exactly the pre-extension JSON shape.
    let mut legacy_manifest = original.source_manifest.as_ref().unwrap().clone();
    legacy_manifest.rootfs_origin = None;
    legacy_manifest.disk.size_bytes = cfg.artifacts.rootfs.size;
    let legacy_reference = legacy_manifest.reference().unwrap();
    assert_ne!(legacy_reference, original.intent.reference);
    let mut legacy = original;
    legacy.intent.reference = legacy_reference;
    legacy.intent.rootfs_origin = None;
    legacy.prepared_boot = None;
    legacy.source_manifest = None;
    legacy.expected_source = None;
    target.artifacts = cfg.artifacts.clone();
    target.restore = Some(legacy.clone());
    legacy.validate(&cfg, &target).unwrap();
    let bytes = serde_json::to_vec(&legacy).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
        serde_json::json!({"intent":legacy.intent})
    );
    assert_eq!(
        serde_json::from_slice::<RestoreBinding>(&bytes).unwrap(),
        legacy
    );
    let path = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!path.exists());
}

#[test]
fn rootfs_derived_prepared_source_and_memory_target_preserve_the_same_original_origin() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let (mut cfg, _, ready, _) = prepared_fixture();
    cfg.checkpoints = Some(CheckpointStorePolicy {
        max_bytes: 2 * 1024 * MIB,
        max_checkpoints: 4,
    });
    let directory = tempfile::Builder::new()
        .prefix("gmp-")
        .tempdir_in("/var/lib")
        .unwrap();
    cfg.data_root = directory.path().to_owned();
    std::fs::create_dir(cfg.data_root.join("vm")).unwrap();
    let rootfs: crate::rootfs::RootfsManifest =
        serde_json::from_value(ready["manifest"].clone()).unwrap();
    let mut source = source_journal(&cfg);
    let target = crate::rootfs::storage::RootfsBootTarget::observe(
        rootfs.reference().unwrap(),
        Uuid::new_v4(),
        source.owner.sandbox_id,
        source.owner.generation,
        source.owner.request_sha256.clone(),
        cfg.paths(source.owner.generation).unwrap().root,
    )
    .unwrap();
    source.rootfs_boot = Some(RootfsBootBinding {
        target,
        manifest: rootfs.clone(),
    });
    source.artifacts = cfg
        .rootfs_boot_artifacts(source.rootfs_boot.as_ref().unwrap())
        .unwrap();
    source.validate(&cfg, source.owner.sandbox_id).unwrap();
    let origin = cfg.memory_source_origin(&source).unwrap();
    assert_eq!(origin, rootfs.intent.origin);
    cfg.validate_memory_source_image(
        &source,
        Some(&origin),
        &cfg.memory_image_name(Some(&origin)).unwrap(),
    )
    .unwrap();
    let mut restored = source_journal(&cfg);
    let saved = binding(&cfg, &source, origin.clone(), &restored);
    restored.artifacts = cfg.memory_restore_artifacts(&saved).unwrap();
    restored.restore = Some(saved);
    restored.validate(&cfg, restored.owner.sandbox_id).unwrap();
    assert_eq!(cfg.memory_source_origin(&restored).unwrap(), origin);
    assert_eq!(cfg.rootfs_source_origin(&restored).unwrap(), origin);
    assert!(!cfg.data_root.join("rootfs").exists());
    assert!(!cfg.data_root.join("checkpoints").exists());
    let path = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!path.exists());
}
