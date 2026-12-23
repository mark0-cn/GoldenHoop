use super::*;

fn setup() -> (tempfile::TempDir, Registry, Job) {
    let (d, mut r) = crate::qemu::tests::isolated();
    let helper = format!("test.invalid/control@sha256:{}", "b".repeat(64));
    let cfg = Arc::make_mut(&mut r.cluster.config);
    cfg.copy_image = Some(helper.clone());
    cfg.clone_storage = false;
    let actor = cfg.installation;
    let image = Uuid::new_v4();
    let source_uid = Uuid::new_v4();
    let sha = "a".repeat(64);
    let spec = Import {
        name: "Source".into(),
        os: Guest::Windows,
        bus: Bus::Sata,
        firmware: Firmware::Bios,
        managed: false,
        bytes: GIB,
        format: Format::Raw,
        sha256: Some(sha.clone()),
    };
    r.begin(image, spec).unwrap();
    let mut item = r.record(image).unwrap();
    item.image.admin_only = true;
    item.image.phase = Phase::Review;
    item.image.sha256 = Some(sha.clone());
    item.image.virtual_bytes = Some(GIB);
    item.cleared = true;
    item.pv_uid = Some(source_uid);
    r.write(&item).unwrap();
    let project = Uuid::new_v4();
    let job = Job {
        actor,
        helper,
        intent: Uuid::new_v4(),
        source_uid,
        source_name: format!("gh-image-{image}"),
        expected: Some(sha),
        target_uid: Some(Uuid::new_v4()),
        pod_uid: Some(Uuid::new_v4()),
        view: CopyView {
            space: None,
            image_version: None,
            id: Uuid::new_v4(),
            action: CopyAction::Prepare,
            name: "test".into(),
            image,
            project,
            generation: 0,
            point: None,
            result_id: project,
            phase: Step::Copying,
            created_at: Utc::now(),
            completed_at: None,
            deleted_at: None,
            started_at: None,
            updated_at: None,
            attempts: 0,
            retries: 0,
            node: None,
            retry_from: None,
            bytes: GIB,
            written: None,
            sha256: None,
            detail: None,
        },
    };
    (d, r, job)
}

#[test]
fn fixed_pod_and_verified_outcome() {
    let (_d, r, mut j) = setup();
    let c = &r.cluster;
    assert!(pinned(&j.helper));
    assert!(!pinned("test.invalid:latest"));
    let mut pod = j.plan(c);
    pod["metadata"]["uid"] = json!(j.pod_uid);
    assert_eq!(j.verify_pod(c, &pod).unwrap(), j.pod_uid.unwrap());
    for (path, other) in [
        ("/metadata/uid", json!(Uuid::new_v4())),
        (
            "/spec/volumes/0/persistentVolumeClaim/readOnly",
            json!(false),
        ),
        (
            "/spec/volumes/1/persistentVolumeClaim/claimName",
            json!(j.source_name),
        ),
        ("/spec/serviceAccountName", json!("privileged")),
        ("/spec/containers/0/image", json!("unverified:latest")),
        ("/spec/automountServiceAccountToken", json!(true)),
    ] {
        let mut changed = pod.clone();
        *changed.pointer_mut(path).unwrap() = other;
        assert!(j.verify_pod(c, &changed).is_err());
    }
    let mut v = json!({"status":{"phase":"Succeeded","containerStatuses":[{"name":"copy","restartCount":0,
        "state":{"terminated":{"exitCode":0}}}]}});
    assert!(j.receipt(&v).is_err());
    for (n, h) in [(GIB - 1, "a".repeat(64)), (GIB, "e".repeat(64))] {
        v["status"]["containerStatuses"][0]["state"]["terminated"]["message"] =
            json!(json!({"bytes":n,"written":512,"sha256":h,"original_sha256":h}).to_string());
        assert!(j.receipt(&v).is_err());
    }
    v["status"]["containerStatuses"][0]["state"]["terminated"]["message"] = json!(
        json!({"bytes":GIB,"written":512,"sha256":j.expected,"original_sha256":j.expected})
            .to_string()
    );
    j.receipt(&v).unwrap();
    assert_eq!(j.view.sha256, j.expected);
    v["status"]["containerStatuses"][0]["state"]["terminated"]["exitCode"] = json!(1);
    assert!(j.receipt(&v).is_err());
}

#[tokio::test]
async fn fenced_restore_points_and_immutable_versions() {
    let (_dir, r, mut j) = setup();
    j.view.sha256 = j.expected.clone();
    let version = j.view.image;
    let project = j.view.project;
    r.commit_job(&j).unwrap();
    assert_eq!(r.copy_reservations().unwrap(), GIB);
    assert!(r.disk_tasks(Uuid::new_v4()).unwrap().is_empty());
    assert!(r.check_disk_idle(project).is_err());
    assert!(r.delete_system(project).await.is_err());
    let mut request = goldenhoop_protocol::CreateSandbox::new(
        CONSOLE,
        r.selected(&environment(version), true)
            .unwrap()
            .reference()
            .unwrap(),
    );
    request
        .metadata
        .insert(ADMIN_TRIAL.into(), project.to_string());
    assert!(
        r.reserve_system(project, Uuid::new_v4(), version, &mut request)
            .is_err()
    );
    j.view.phase = Step::Verifying;
    r.commit_result(&j).unwrap();
    r.commit_result(&j).unwrap();
    j.view.phase = Step::Ready;
    r.commit_job(&j).unwrap();
    assert_eq!(r.copy_reservations().unwrap(), GIB);
    let mut point = j.clone();
    point.view.id = Uuid::new_v4();
    point.view.action = CopyAction::Snapshot;
    point.view.result_id = Uuid::new_v4();
    point.target_uid = Some(Uuid::new_v4());
    r.commit_job(&point).unwrap();
    let mut restore = CopyOrder {
        space: None,
        image_version: None,
        actor: j.actor,
        action: CopyAction::Restore,
        request: Uuid::new_v4(),
        name: "new".into(),
        image: version,
        project: Uuid::new_v4(),
        generation: 0,
        point: Some(point.view.id),
    };
    assert!(r.point(&restore).is_ok());
    restore.actor = Uuid::new_v4();
    assert!(r.point(&restore).is_err());
    assert!(r.delete_point(restore.actor, point.view.id).is_err());
    restore.action = CopyAction::SaveVersion;
    restore.point = None;
    assert!(r.queue_copy(restore).is_err());
    let mut next = point.clone();
    let boot = super::super::BootDefaults {
        cpu_millis: 2000,
        memory_mib: 2048,
    };
    r.set_boot_defaults(version, j.expected.as_deref().unwrap(), None, Some(boot))
        .unwrap();
    next.view.action = CopyAction::SaveVersion;
    next.view.image_version = Some("v4.0.1-team.2".into());
    next.view.result_id = Uuid::new_v4();
    next.view.sha256 = Some("c".repeat(64));
    next.target_uid = Some(Uuid::new_v4());
    r.commit_result(&next).unwrap();
    assert!(r.published(&environment(next.view.result_id)).is_err());
    assert_eq!(
        r.record(next.view.result_id).unwrap().boot_defaults,
        Some(boot)
    );
    r.set_boot_defaults(version, j.expected.as_deref().unwrap(), Some(boot), None)
        .unwrap();
    r.commit_result(&next).unwrap();
    assert_eq!(
        r.record(next.view.result_id).unwrap().boot_defaults,
        Some(boot)
    );
    assert_eq!(
        r.record(next.view.result_id).unwrap().image.sha256,
        next.view.sha256
    );
    assert_eq!(
        r.record(next.view.result_id).unwrap().image.image_version,
        next.view.image_version
    );
    assert_eq!(r.record(version).unwrap().image.sha256, j.expected);
    assert_eq!(r.record(version).unwrap().image.image_version, None);
    let mut conflict = next.clone();
    conflict.view.image_version = Some("v4.0.1-team.3".into());
    assert!(r.commit_result(&conflict).is_err());
    next.target_uid = Some(Uuid::new_v4());
    assert!(r.commit_result(&next).is_err());
    r.reserve_system(project, Uuid::new_v4(), version, &mut request)
        .unwrap();
    Driver::new(r.clone(), false).validate(&request).unwrap();
    assert!(Driver::new(r, false).warm(&request).is_err());
}

#[test]
fn closed_disk_history_remains_idempotent_outside_the_live_index() {
    let (_tmp, r, mut j) = setup();
    j.view.phase = Step::Ready;
    j.view.completed_at = Some(Utc::now());
    j.view.action = CopyAction::Snapshot;
    r.commit_job(&j).unwrap();
    assert!(!r.archive_closed(&j).unwrap());
    let completed = j.view.completed_at;
    j.view.phase = Step::Deleted;
    j.view.deleted_at = Some(Utc::now());
    r.commit_job(&j).unwrap();
    assert!(r.archive_closed(&j).unwrap());
    assert!(!r.copy_path(j.view.id).exists());
    assert!(r.archive_path(j.view.id).exists());
    assert!(r.jobs().unwrap().is_empty());
    assert!(r.disk_tasks(j.actor).unwrap().is_empty());
    assert_eq!(r.job(j.view.id).unwrap().view.completed_at, completed);
    assert!(r.delete_point(j.actor, j.view.id).is_ok());
    assert!(r.task(Uuid::new_v4(), j.view.id).is_err());
    assert!(
        r.queue_copy(CopyOrder {
            space: None,
            image_version: None,
            action: j.view.action,
            image: j.view.image,
            actor: j.actor,
            request: j.view.id,
            name: j.view.name,
            project: j.view.project,
            generation: j.view.generation,
            point: None
        })
        .is_err()
    );
}

#[test]
fn a_sub_gib_disk_uses_the_same_reservation_before_and_after_cdi_padding() {
    use goldenhoop_protocol::capacity::{Caps, Metric};
    let (_folder, r, mut first) = setup();
    first.view.bytes = 8 * 1024 * 1024;
    first.view.phase = Step::Queued;
    r.commit_job(&first).unwrap();
    let mut plan = Budget::default();
    plan.document
        .policy
        .users
        .insert(first.actor, Caps::from([(Metric::DiskMib, 1500)]));
    r.set_copy_budget(plan).unwrap();
    let image = r.record(first.view.image).unwrap().image;
    let order = CopyOrder {
        space: None,
        image_version: None,
        action: CopyAction::Prepare,
        actor: first.actor,
        request: Uuid::new_v4(),
        image: first.view.image,
        project: Uuid::new_v4(),
        generation: 0,
        name: "next".into(),
        point: None,
    };
    for phase in [
        Step::Queued,
        Step::Allocating,
        Step::Copying,
        Step::Verifying,
    ] {
        first.view.phase = phase;
        if phase == Step::Verifying {
            first.view.bytes = GIB
        }
        r.commit_job(&first).unwrap();
        assert_eq!(r.disk_usage().unwrap()["global"]["disk_mib"], 1024);
        assert_eq!(
            r.admit_copy(&order, &image).unwrap_err().code,
            ErrorCode::QuotaExceeded
        );
        assert_eq!(
            r.copy_capacity(first.actor, &image).unwrap()["working_disks"],
            0
        );
    }
}

#[tokio::test]
async fn cancel_before_allocation_is_fenced_and_replayable() {
    let (_d, r, mut j) = setup();
    j.view.phase = Step::Queued;
    j.target_uid = None;
    j.pod_uid = None;
    let id = j.view.id;
    let project = j.view.project;
    r.commit_job(&j).unwrap();
    assert!(r.cancel_copy(Uuid::new_v4(), id, project, 0).await.is_err());
    assert!(r.cancel_copy(j.actor, id, project, 1).await.is_err());
    assert!(r.cancel_copy(j.actor, id, Uuid::new_v4(), 0).await.is_err());
    assert_eq!(r.job(id).unwrap().view.phase, Step::Queued);
    assert_eq!(
        r.cancel_copy(j.actor, id, project, 0)
            .await
            .unwrap()
            .task_state(),
        "cancelling"
    );
    assert!(r.check_disk_idle(project).is_err());
    r.reconcile_copy(id).await.unwrap();
    assert_eq!(
        r.cancel_copy(j.actor, id, project, 0)
            .await
            .unwrap()
            .task_state(),
        "cancelled"
    );
    assert!(r.check_disk_idle(project).is_ok());
    assert_eq!(r.copy_reservations().unwrap(), 0);
    assert_eq!(r.disk_usage().unwrap()["global"]["working_disks"], 0);
    assert!(r.restart_failed(j.actor, id).is_err());
    assert!(r.retry_copy(j.actor, id).is_err());
    assert_eq!(r.record(j.view.image).unwrap().pv_uid, Some(j.source_uid));
}

#[tokio::test]
async fn cancelling_copy_never_removes_published_data_or_source() {
    let (_d, r, mut j) = setup();
    let v = &mut j.view;
    v.started_at = Some(Utc::now());
    let (id, project) = (v.id, v.project);
    for phase in [Step::Verifying, Step::Ready, Step::Deleting, Step::Cleaning] {
        j.view.phase = phase;
        r.commit_job(&j).unwrap();
        assert!(r.cancel_copy(j.actor, id, project, 0).await.is_err());
        assert_eq!(r.job(id).unwrap().view.phase, phase);
    }
    j.view.phase = Step::Copying;
    r.commit_job(&j).unwrap();
    r.cancel_copy(j.actor, id, project, 0).await.unwrap();
    let mut cancelled = r.job(id).unwrap();
    assert!(cancelled.view.cancelling());
    cancelled.target_uid = Some(cancelled.source_uid);
    assert!(r.finish_cancel(&mut cancelled).await.is_err());
    assert!(r.check_disk_idle(project).is_err());
}
