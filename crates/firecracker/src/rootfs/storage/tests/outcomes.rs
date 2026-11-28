//! Actual root-owned metadata and reopen. The source process and disk are local
//! fixtures, not a real VMM; no KVM recovery/collection claim is made here.
use super::*;

#[test]
fn unused_native_rootfs_id_closes_durably_without_reservation_and_cannot_rebind() {
    if !root() {
        return;
    }
    let fixture = Fixture::new();
    let store = fixture.store();
    let source = fixture.manifest.intent.source.clone();
    let answer = store.close_unstarted(source.clone()).unwrap().unwrap();
    assert_eq!(answer["phase"], "refused");
    assert_eq!(answer["source_released"], true);
    assert_eq!(answer["source_resumed"], false); // No thaw was dispatched.
    assert_eq!(answer["objects_absent"], true);
    assert_eq!(store.reserved_bytes().unwrap(), 0);
    assert!(
        !store
            .root
            .exists(&files::record_name(source.capture))
            .unwrap()
    );
    assert!(!store.root.exists(&files::job_name(source.capture)).unwrap());
    assert_eq!(store.refusal_for(&source).unwrap(), Some(answer.clone()));
    drop(store);
    let store = fixture.store();
    assert_eq!(store.inspect(source.capture).unwrap(), answer);
    assert_eq!(
        store.close_unstarted(source.clone()).unwrap(),
        Some(answer.clone())
    );
    for field in [0, 1, 2] {
        let mut foreign = source.clone();
        match field {
            0 => foreign.sandbox = Uuid::new_v4(),
            1 => foreign.source_generation = Uuid::new_v4(),
            _ => foreign.request_sha256 = "e".repeat(64),
        }
        assert!(store.refusal_for(&foreign).is_err());
        assert!(store.close_unstarted(foreign).is_err());
        assert_eq!(store.inspect(source.capture).unwrap(), answer);
    }
    let error = store
        .reserve(
            fixture.manifest.intent.clone(),
            fixture.vmm.id(),
            &File::open(&fixture.source).unwrap(),
            0,
        )
        .err()
        .unwrap();
    assert_eq!(
        error
            .downcast_ref::<goldenhoop_protocol::ApiError>()
            .unwrap()
            .code,
        goldenhoop_protocol::ErrorCode::InvalidState
    );
    assert_eq!(store.reserved_bytes().unwrap(), 0);
    let mut another = fixture.manifest.intent.clone();
    another.source.capture = Uuid::new_v4();
    let session = store
        .reserve(
            another,
            fixture.vmm.id(),
            &File::open(&fixture.source).unwrap(),
            0,
        )
        .unwrap();
    assert_eq!(store.reserved_bytes().unwrap(), 64 * MIB); // Refusal consumed no active slot.
    drop(session);
    drop(store);
    fixture.close();
}

#[test]
fn interrupted_rootfs_admission_before_record_closes_only_for_the_original_source() {
    if !root() {
        return;
    }
    let fixture = Fixture::new();
    let store = fixture.store();
    let source = fixture.manifest.intent.source.clone();
    {
        let _quota = store.root.quota(true).unwrap();
        store.root.admit(&fixture.manifest.intent).unwrap();
        let (_mutex, _) = store
            .root
            .job(&fixture.manifest.intent, None, true)
            .unwrap();
        assert!(
            !store
                .root
                .exists(&files::record_name(source.capture))
                .unwrap()
        );
    }
    drop(store);
    let store = fixture.store();
    let mut foreign = source.clone();
    foreign.source_generation = Uuid::new_v4();
    assert!(store.close_unstarted(foreign).is_err());
    assert!(
        !store
            .root
            .exists(&super::super::outcomes::refusal_name(source.capture))
            .unwrap()
    );
    let answer = store.close_unstarted(source.clone()).unwrap().unwrap();
    assert_eq!(answer["phase"], "refused");
    assert!(store.root.exists(&files::job_name(source.capture)).unwrap()); // Original mutex retained.
    assert_eq!(store.refusal_for(&source).unwrap(), Some(answer));
    assert_eq!(store.reserved_bytes().unwrap(), 0);
    assert!(
        store
            .reserve(
                fixture.manifest.intent.clone(),
                fixture.vmm.id(),
                &File::open(&fixture.source).unwrap(),
                0
            )
            .is_err()
    );
    drop(store);
    fixture.close();
}

#[test]
fn unbound_legacy_rootfs_mutex_or_corrupt_outcome_never_proves_unused_collection() {
    if !root() {
        return;
    }
    let fixture = Fixture::new();
    let store = fixture.store();
    let source = fixture.manifest.intent.source.clone();
    let (mutex, _) = store
        .root
        .job(&fixture.manifest.intent, None, true)
        .unwrap();
    drop(mutex);
    assert!(store.close_unstarted(source.clone()).is_err());
    assert!(
        !store
            .root
            .exists(&super::super::outcomes::refusal_name(source.capture))
            .unwrap()
    );
    assert_eq!(store.reserved_bytes().unwrap(), 0);
    let mut unused = source.clone();
    unused.capture = Uuid::new_v4();
    store.close_unstarted(unused.clone()).unwrap().unwrap();
    let name = super::super::outcomes::refusal_name(unused.capture);
    let mut changed: serde_json::Value = store.root.read_json(&name).unwrap();
    changed["store"] = serde_json::json!(Uuid::new_v4());
    metadata::atomic_json(&store.root.path.join(&name), &changed).unwrap();
    assert!(store.refusal_for(&unused).is_err());
    assert!(store.close_unstarted(unused).is_err());
    drop(store);
    fixture.close();
}

#[test]
fn an_existing_native_rootfs_reservation_cannot_be_closed_as_never_dispatched() {
    if !root() {
        return;
    }
    let fixture = Fixture::new();
    let store = fixture.store();
    let session = fixture.session(&store);
    let before = store
        .inspect(fixture.manifest.intent.source.capture)
        .unwrap();
    assert!(
        store
            .close_unstarted(fixture.manifest.intent.source.clone())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .inspect(fixture.manifest.intent.source.capture)
            .unwrap(),
        before
    );
    assert_eq!(store.reserved_bytes().unwrap(), 64 * MIB);
    assert!(
        !store
            .root
            .exists(&super::super::outcomes::refusal_name(
                fixture.manifest.intent.source.capture
            ))
            .unwrap()
    );
    drop(session);
    let name = super::super::outcomes::admission_name(fixture.manifest.intent.source.capture);
    let mut changed: serde_json::Value = store.root.read_json(&name).unwrap();
    changed["source"]["sandbox"] = serde_json::json!(Uuid::new_v4());
    metadata::atomic_json(&store.root.path.join(name), &changed).unwrap();
    assert!(
        store
            .inspect(fixture.manifest.intent.source.capture)
            .is_err()
    );
    assert!(
        store
            .close_unstarted(fixture.manifest.intent.source.clone())
            .is_err()
    );
    drop(store);
    fixture.close();
}
