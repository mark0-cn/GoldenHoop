//! Local models and private in-memory requests only. No API-server connection,
//! guest credentials, real system disk, or production catalog is needed.
use super::*;
use super::{
    driver::{Hardware, validate_plan},
    registry::*,
};
use goldenhoop_protocol::CreateSandbox;
use sha2::{Digest, Sha256};

pub(super) fn isolated() -> (tempfile::TempDir, Registry) {
    let temp = tempfile::tempdir().unwrap();
    let config = Config {
        installation: Uuid::new_v4(),
        namespace: "qemu-fixture".into(),
        namespace_uid: Uuid::new_v4(),
        root: temp.path().to_owned(),
        storage_class: "test-store".into(),
        api_server: "https://invalid.example".into(),
        token_file: temp.path().join("unused"),
        ca: temp.path().join("ca"),
        upload_proxy: Some("https://upload.invalid".into()),
        upload_ca: Some(temp.path().join("ca")),
        upload_address: None,
        upload_signer_uid: None,
        max_disk_gib: Some(32),
        max_upload_gib: None,
        local_free_reserve_gib: None,
        windows_optimizations: windows::Policy::Auto,
        max_staging_gib: Some(32),
        clone_storage: true,
        copy_image: None,
        web: None,
        desktop: None,
        object_storage: None,
    };
    config.validate(config.installation).unwrap();
    let blobs =
        goldenhoop_artifacts::BlobStore::local(&config.root.join("parts"), config.installation)
            .unwrap();
    let registry = Registry {
        copies: Default::default(),
        cluster: Cluster {
            client: reqwest::Client::new(),
            upload: Some(reqwest::Client::new()),
            config: Arc::new(config),
        },
        blobs,
    };
    (temp, registry)
}
fn spec() -> Import {
    Import {
        name: "Private test".into(),
        format: Format::Raw,
        os: Guest::Linux,
        firmware: Firmware::Bios,
        bus: Bus::Sata,
        managed: false,
        bytes: 1024,
        sha256: None,
    }
}
fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
#[tokio::test]
async fn staging_replays_exact_bytes_never_auto_publishes_and_collects() {
    let (_dir, r) = isolated();
    let id = Uuid::new_v4();
    let mut s = spec();
    s.bytes = PART as u64 + 512;
    assert_eq!(r.begin(id, s.clone()).unwrap().phase, Phase::Uploading);
    assert!(r.begin(id, spec()).is_err());
    assert!(r.verify(id).is_err());
    let empty = [0; 512];
    assert!(
        r.part(id, PART as u64, &digest(&empty), &empty)
            .await
            .is_err()
    );
    let data = vec![19; PART];
    let sum = digest(&data);
    assert!(r.part(id, 0, &"0".repeat(64), &data).await.is_err());
    r.part(id, 0, &sum, &data).await.unwrap();
    assert_eq!(
        r.part(id, 0, &sum, &data).await.unwrap().received,
        PART as u64
    );
    let other = vec![23; PART];
    assert!(r.part(id, 0, &digest(&other), &other).await.is_err());
    let reconnected = r.clone();
    assert_eq!(reconnected.begin(id, s).unwrap().received, PART as u64);
    reconnected
        .part(id, PART as u64, &digest(&empty), &empty)
        .await
        .unwrap();
    let row = r.record(id).unwrap();
    assert_eq!(r.parts(&row).unwrap().len(), 2);
    let entries = r.parts(&row).unwrap().collect::<Result<Vec<_>>>().unwrap();
    assert_eq!(entries[0].size_bytes, PART as u64);
    assert_eq!(entries[1].size_bytes, 512);
    assert_eq!(r.part_digest(id, 0).unwrap().sha256, sum);
    assert_eq!(r.part_digest(id, 1).unwrap().size_bytes, 512);
    assert!(r.part_digest(id, usize::MAX).is_err());
    let whole = r.verify_parts(&row).await.unwrap();
    assert_eq!(whole, digest(&[&data[..], &empty].concat()));
    assert!(r.publish(id, &whole, false).await.is_err());
    assert!(r.published(&environment(id)).is_err());
    assert_eq!(r.cancel(id).await.unwrap().phase, Phase::Cancelled);
    assert_eq!(r.cancel(id).await.unwrap().phase, Phase::Cancelled);
    assert!(r.list().unwrap().is_empty());
    assert!(r.blobs.ids().await.unwrap().is_empty());
}
#[test]
fn identity_is_pinned_across_plan_admission_and_cleanup() {
    let (_dir, r) = isolated();
    let id = Uuid::new_v4();
    let intent = Uuid::new_v4();
    let observed = Uuid::new_v4();
    let image = r.begin(id, spec()).unwrap();
    let c = &r.cluster;
    let plan = c.plan(
        "owned",
        id,
        intent,
        Hardware {
            image: &image,
            source: "source",
            writable: false,
            cpu: 2,
            mib: 4096,
        },
    );
    assert_eq!(
        plan["spec"]["domain"]["devices"]["autoattachPodInterface"],
        false
    );
    let grace = Duration::from_secs(
        plan["spec"]["terminationGracePeriodSeconds"]
            .as_u64()
            .unwrap(),
    );
    let budget = cluster::cleanup_budget(cluster::VMI);
    // The launcher disappeared 91 seconds after an import trial on KubeVirt.
    assert!(budget > Duration::from_secs(91));
    assert_eq!(budget - grace, Duration::from_secs(90));
    for kind in [cluster::DV, cluster::PVC, "pods"] {
        assert_eq!(cluster::cleanup_budget(kind), Duration::from_secs(90));
    }
    assert_eq!(
        plan["spec"]["volumes"][0]["ephemeral"]["persistentVolumeClaim"]["claimName"],
        "source"
    );
    let mut mixed = plan.clone();
    mixed["spec"]["volumes"][0]["persistentVolumeClaim"] = json!({"claimName":"source"});
    assert!(validate_plan(&plan, &mixed).is_err());
    let mut writable = plan.clone();
    writable["spec"]["volumes"][0]["ephemeral"]["persistentVolumeClaim"]["readOnly"] = json!(false);
    assert!(validate_plan(&plan, &writable).is_err());
    let mut actual = plan.clone();
    actual["metadata"]["uid"] = json!(observed);
    assert_eq!(c.verify(&actual, "owned", id, intent).unwrap(), observed);
    assert!(c.verify(&actual, "owned", id, Uuid::new_v4()).is_err());
    assert!(c.verify(&actual, "replacement", id, intent).is_err());
    validate_plan(&plan, &actual).unwrap();
    actual["spec"]["networks"] = json!([{"name":"outside"}]);
    assert!(validate_plan(&plan, &actual).is_err());
    let mut changed = plan.clone();
    changed["spec"]["volumes"][0]["ephemeral"]["persistentVolumeClaim"]["claimName"] =
        json!("wrong");
    assert!(validate_plan(&plan, &changed).is_err());
    let mut request = CreateSandbox::new(CONSOLE, "not-a-published-image");
    assert!(Driver::new(r.clone(), false).validate(&request).is_err());
    r.reserve_system(id, intent, id, &mut request).unwrap();
    assert!(Driver::new(r, false).warm(&request).is_err());
}
#[test]
fn private_review_cannot_enter_the_public_catalog_or_warm_pool() {
    let (_dir, r) = isolated();
    let id = Uuid::new_v4();
    r.begin(id, spec()).unwrap();
    let mut row = r.record(id).unwrap();
    row.image.phase = Phase::Review;
    row.image.sha256 = Some("a".repeat(64));
    row.pv_uid = Some(Uuid::new_v4());
    let env = environment(id);
    let mut req = CreateSandbox::new(CONSOLE, row.image.reference().unwrap());
    let driver = Driver::new(r.clone(), false);
    r.write(&row).unwrap();
    assert!(r.selected(&env, true).is_err());
    row.image.admin_only = true;
    row.cleared = true;
    r.write(&row).unwrap();
    assert!(r.published(&env).is_err());
    assert!(r.selected(&env, true).unwrap().admin_only);
    assert!(r.selected(&env, false).is_err());
    assert_eq!(Registry::staging_usage(&r.list().unwrap()), 0);
    assert!(driver.validate(&req).is_err());
    req.metadata
        .insert(ADMIN_TRIAL.into(), Uuid::new_v4().to_string());
    driver.validate(&req).unwrap();
    req.metadata
        .insert(WEB_WORKSPACE.into(), req.metadata[ADMIN_TRIAL].clone());
    assert!(driver.validate(&req).is_err());
    req.metadata.remove(WEB_WORKSPACE);
    assert!(driver.warm(&req).is_err());
    row.image.spec.managed = true;
    r.write(&row).unwrap();
    assert!(r.selected(&env, true).is_err());
    row.image.spec.managed = false;
    row.image.admin_only = false;
    row.image.phase = Phase::Published;
    r.write(&row).unwrap();
    assert!(driver.validate(&req).is_err());
    req.metadata.clear();
    driver.validate(&req).unwrap();
}

#[test]
fn profile_cannot_promote_a_console_disk_to_an_agent() {
    let (_dir, r) = isolated();
    let id = Uuid::new_v4();
    r.begin(id, spec()).unwrap();
    let mut row = r.record(id).unwrap();
    row.image.sha256 = Some("a".repeat(64));
    row.image.phase = Phase::Published;
    row.pv_uid = Some(Uuid::new_v4());
    r.write(&row).unwrap();
    let mut request = CreateSandbox::new(CONSOLE, row.image.reference().unwrap());
    let driver = Driver::new(r.clone(), false);
    driver.validate(&request).unwrap();
    request.profile = MANAGED.into();
    assert!(Driver::new(r.clone(), true).validate(&request).is_err());
    request.profile = CONSOLE.into();
    request.image = request.image.replace("aaaa", "bbbb");
    assert!(driver.validate(&request).is_err());
    row.image.phase = Phase::Retired;
    r.write(&row).unwrap();
    request.image = row.image.reference().unwrap();
    assert!(driver.validate(&request).is_err());
}

#[tokio::test]
async fn scheduler_retries_preserve_uid_and_missing_api_is_not_cleanup() {
    use axum::{
        Json, Router,
        body::Body,
        http::{Request, StatusCode},
        response::IntoResponse,
    };
    use goldenhoop_protocol::{CleanupState, Sandbox, SandboxState};
    use goldenhoop_runtime::{ObservedState, RuntimeDriver};
    use std::sync::Mutex;
    let (_temp, mut r) = isolated();
    let id = Uuid::new_v4();
    let template = Uuid::new_v4();
    let pvc = Uuid::new_v4();
    let run_uid = Uuid::new_v4();
    let current = Arc::new(Mutex::new(None::<Value>));
    let copy = current.clone();
    let uncertain = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fail = uncertain.clone();
    let ns = r.cluster.config.namespace_uid;
    let installation = r.cluster.config.installation;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    // Only the loopback fixture has an HTTP client; production accepts TLS only.
    let cfg = Arc::get_mut(&mut r.cluster.config).unwrap();
    cfg.api_server = format!("http://{}", listener.local_addr().unwrap());
    std::fs::write(&cfg.token_file, b"fixture").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cfg.token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let app=Router::new().fallback(move|req:Request<Body>|{
        let current=copy.clone();
        let broken=fail.clone();
        async move{
            let path=req.uri().path().to_owned();
            let method=req.method().clone();
            let dry=req.uri().query()==Some("dryRun=All");
            let bytes=axum::body::to_bytes(req.into_body(),128*1024).await.unwrap();
            if path=="/api/v1/namespaces/qemu-fixture"{
                return Json(json!({"metadata":{"uid":ns,"labels":{(cluster::PREFIX):installation}},"status":{"phase":"Active"}})).into_response()
            }
            if path.ends_with("/pods"){
                return Json(json!({"items":[{
                    "metadata":{"labels":{"kubevirt.io/created-by":run_uid},"ownerReferences":[
                        {"kind":"VirtualMachineInstance","uid":run_uid,"controller":true}]},
                    "spec":{"nodeName":"kvm-test","containers":[{"name":"compute","resources":{"limits":{"devices.kubevirt.io/kvm":"1"}}}]},
                    "status":{"phase":"Running"}}]})).into_response()
            }
            if path.ends_with(&format!("/persistentvolumeclaims/gh-image-{template}")){
                return Json(json!({"metadata":{"uid":pvc},"status":{"phase":"Bound"},"spec":{"storageClassName":"test-store","volumeMode":"Filesystem"}})).into_response()
            }
            assert!(path.starts_with("/apis/kubevirt.io/v1/namespaces/qemu-fixture/virtualmachineinstances"));
            let mut live=current.lock().unwrap();
            if method=="POST"{
                assert!(live.is_none());
                let mut plan:Value=serde_json::from_slice(&bytes).unwrap();
                plan["metadata"]["uid"]=json!(run_uid);
                plan["status"]=json!({"phase":"Running","nodeName":"kvm-test"});
                if !dry{*live=Some(plan.clone())}
                return Json(plan).into_response()
            }
            if broken.load(std::sync::atomic::Ordering::SeqCst){
                return (StatusCode::NOT_FOUND,Json(json!({"kind":"Status","reason":"NotFound"}))).into_response()
            }
            if method=="DELETE"{
                let intent:Value=serde_json::from_slice(&bytes).unwrap();
                assert_eq!(intent["preconditions"]["uid"],run_uid.to_string());
                return Json(live.take().unwrap()).into_response()
            }
            if let Some(resource)=live.as_ref(){return Json(resource.clone()).into_response()}
            (StatusCode::NOT_FOUND,Json(json!({"kind":"Status","reason":"NotFound","details":{"name":format!("gh-run-{id}")}}))).into_response()
        }
    });
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    r.begin(template, spec()).unwrap();
    let mut record = r.record(template).unwrap();
    record.image.sha256 = Some("b".repeat(64));
    record.image.phase = Phase::Published;
    record.pv_uid = Some(pvc);
    r.write(&record).unwrap();
    let spec = CreateSandbox::new(CONSOLE, record.image.reference().unwrap());
    let sandbox = Sandbox {
        id,
        profile: CONSOLE.into(),
        image: spec.image.clone(),
        state: SandboxState::Starting,
        desired_state: Default::default(),
        cleanup: CleanupState::Pending,
        created_at: chrono::Utc::now(),
        expires_at: chrono::Utc::now() + chrono::Duration::minutes(20),
        observed_at: None,
        resources: spec.resources.clone(),
        gpu_count: None,
        metadata: Default::default(),
        reason: None,
    };
    let driver = Driver::new(r.clone(), false);
    let handle = driver.create(&sandbox, &spec).await.unwrap();
    assert_eq!(driver.create(&sandbox, &spec).await.unwrap(), handle);
    let reopened = Driver::new(r, false);
    let recovered = reopened.discover().await.unwrap();
    assert_eq!(recovered.as_slice(), std::slice::from_ref(&handle));
    assert_eq!(
        reopened.inspect(&handle).await.unwrap().state,
        ObservedState::Running
    );
    assert!(!reopened.confirmed_shutdown(&handle).await.unwrap());
    current.lock().unwrap().as_mut().unwrap()["status"]["phase"] = json!("Failed");
    assert!(!reopened.confirmed_shutdown(&handle).await.unwrap());
    current.lock().unwrap().as_mut().unwrap()["status"]["phase"] = json!("Succeeded");
    assert!(reopened.confirmed_shutdown(&handle).await.unwrap());
    current.lock().unwrap().as_mut().unwrap()["metadata"]["deletionTimestamp"] =
        json!("2026-02-01T00:00:00Z");
    assert!(!reopened.confirmed_shutdown(&handle).await.unwrap());
    current.lock().unwrap().as_mut().unwrap()["metadata"]["deletionTimestamp"] = Value::Null;
    current.lock().unwrap().as_mut().unwrap()["metadata"]["uid"] = json!(Uuid::new_v4());
    assert!(reopened.confirmed_shutdown(&handle).await.is_err());
    assert!(reopened.remove(&handle).await.is_err());
    current.lock().unwrap().as_mut().unwrap()["metadata"]["uid"] = json!(run_uid);
    uncertain.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(reopened.remove(&handle).await.is_err());
    assert!(current.lock().unwrap().is_some());
    uncertain.store(false, std::sync::atomic::Ordering::SeqCst);
    reopened.remove(&handle).await.unwrap();
    reopened.remove(&handle).await.unwrap();
    assert!(current.lock().unwrap().is_none());
    assert!(reopened.discover().await.unwrap().is_empty());
    task.abort();
    let _ = task.await;
}

#[test]
fn rotating_signers_require_the_pinned_public_object_and_service() {
    let (_tmp, mut registry) = isolated();
    let cfg = Arc::get_mut(&mut registry.cluster.config).unwrap();
    let id = Uuid::new_v4();
    cfg.upload_signer_uid = Some(id);
    assert!(cfg.validate(cfg.installation).is_err());
    cfg.upload_ca = None;
    assert!(cfg.validate(cfg.installation).is_err());
    cfg.upload_proxy = Some("https://cdi-uploadproxy.cdi.svc".into());
    cfg.validate(cfg.installation).unwrap();
    let mut cm = json!({"metadata":{"name":"cdi-uploadproxy-signer-bundle","namespace":"cdi","uid":id},"data":{"ca-bundle.crt":"first"}});
    assert_eq!(Cluster::signer_bundle(&cm, id).unwrap(), b"first");
    cm["data"]["ca-bundle.crt"] = json!("second");
    assert_eq!(Cluster::signer_bundle(&cm, id).unwrap(), b"second");
    assert!(Cluster::signer_bundle(&cm, Uuid::new_v4()).is_err());
    assert!(Cluster::tls(cfg, b"not-a-certificate", true).is_err());
    cm["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
    assert!(Cluster::signer_bundle(&cm, id).is_err());
}

#[test]
fn kvm_device_capacity_accepts_canonical_kubernetes_counts() {
    for count in ["1", "256", "1k", "2M"] {
        assert!(cluster::has_kvm_devices(count), "{count}");
    }
    for count in [
        "",
        "0",
        "0k",
        "2m",
        "-1",
        "1KiB",
        "1.2",
        "∞",
        "18446744073709551615k",
    ] {
        assert!(!cluster::has_kvm_devices(count), "{count}");
    }
}

#[tokio::test]
async fn cancelling_cdi_does_not_deadlock_pod_and_scratch_volume() {
    use axum::{
        Json, Router,
        body::Body,
        http::{Request, StatusCode},
        response::IntoResponse,
    };
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let (_dir, mut reg) = isolated();
    let disk = Uuid::new_v4();
    let dv = Uuid::new_v4();
    let namespace = reg.cluster.config.namespace_uid;
    let installation = reg.cluster.config.installation;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = Arc::get_mut(&mut reg.cluster.config).unwrap();
    cfg.api_server = format!("http://{}", listener.local_addr().unwrap());
    std::fs::write(&cfg.token_file, b"fixture").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cfg.token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    reg.begin(disk, spec()).unwrap();
    let mut r = reg.record(disk).unwrap();
    r.dv_uid = Some(dv);
    r.submitted = true;
    r.image.phase = Phase::Failed;
    reg.write(&r).unwrap();
    let removed = Arc::new(AtomicBool::new(false));
    let scratch = Arc::new(AtomicUsize::new(0));
    let deleted = removed.clone();
    let checks = scratch.clone();
    let app=Router::new().fallback(move |req:Request<Body>|{
        let gone=deleted.clone();
        let checks=checks.clone();
        async move{
            let path=req.uri().path().to_owned();
            let name=path.rsplit('/').next().unwrap();
            if name=="qemu-fixture"{
                return Json(json!({"metadata":{"uid":namespace,"labels":{(cluster::PREFIX):installation}},"status":{"phase":"Active"}})).into_response()
            }
            if req.method()=="DELETE" {
                assert!(path.contains("/datavolumes/"));
                let options:Value=serde_json::from_slice(&axum::body::to_bytes(req.into_body(),4096).await.unwrap()).unwrap();
                assert_eq!(options["propagationPolicy"],"Background");
                assert_eq!(options["preconditions"]["uid"],dv.to_string());
                assert!(!gone.swap(true,Ordering::SeqCst));
                return Json(json!({})).into_response()
            }
            if !gone.load(Ordering::SeqCst) && path.contains("/datavolumes/"){
                return Json(json!({"metadata":{"name":name,"namespace":"qemu-fixture","uid":dv,
                    "labels":{(cluster::PREFIX):installation,(cluster::OWNER):disk,(cluster::INTENT):disk}}})).into_response()
            }
            if name.ends_with("-scratch") && checks.fetch_add(1,Ordering::SeqCst)==0 {
                return Json(json!({"metadata":{"name":name}})).into_response()
            }
            (StatusCode::NOT_FOUND,Json(json!({"kind":"Status","reason":"NotFound","details":{"name":name}}))).into_response()
        }
    });
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    assert_eq!(reg.cancel(disk).await.unwrap().phase, Phase::Cancelled);
    assert!(removed.load(Ordering::SeqCst));
    assert_eq!(scratch.load(Ordering::SeqCst), 2);
    assert!(reg.list().unwrap().is_empty());
    task.abort();
    let _ = task.await;
}

#[test]
fn concurrent_startup_shares_only_matching_registry() {
    // Child invocations deliberately use distinct processes, as do API and worker.
    const PREFIX: &str = "GOLDENHOOP_REGISTRY_CHILD_TEST";
    if let Some(root) = std::env::var_os(PREFIX) {
        let (_temp, r) = isolated();
        let mut config = (*r.cluster.config).clone();
        config.root = PathBuf::from(root);
        config.installation = Uuid::from_u128(111);
        config.namespace_uid = Uuid::from_u128(222);
        Registry::initialize(&config).unwrap();
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let root = tmp.path().canonicalize().unwrap();
    let guard = lock(&root.join("registry.lock")).unwrap();
    let mut children = (0..4)
        .map(|_| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "qemu::tests::concurrent_startup_shares_only_matching_registry",
                ])
                .env(PREFIX, &root)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect::<Vec<_>>();
    std::thread::sleep(Duration::from_millis(140));
    drop(guard);
    for child in &mut children {
        assert!(child.wait().unwrap().success());
    }
    assert!(root.join("installation").is_file());
    let (_tmp, r) = isolated();
    let mut config = (*r.cluster.config).clone();
    config.root = root;
    config.installation = Uuid::from_u128(111);
    config.namespace_uid = Uuid::from_u128(222);
    let _writer = lock(&config.root.join("registry.lock")).unwrap();
    Registry::initialize(&config).unwrap();
    assert!(lock(&config.root.join("registry.lock")).is_err());
    config.namespace_uid = Uuid::from_u128(999);
    assert!(matches!(
        Registry::initialize(&config),
        Err(ApiError {
            code: ErrorCode::Conflict,
            ..
        })
    ));
}

#[test]
fn windows_tuning_requires_all_capabilities_on_the_same_node() {
    use windows::Policy;
    let (_d, r) = isolated();
    let mut image = r.begin(Uuid::new_v4(), spec()).unwrap();
    let id = image.id;
    let plan = |i: &Image| {
        r.cluster.plan(
            "win-check",
            id,
            id,
            Hardware {
                image: i,
                source: "test",
                writable: false,
                cpu: 2,
                mib: 4096,
            },
        )
    };
    let mut node = json!({"metadata":{"labels":{}}});
    for flag in [
        "base",
        "time",
        "vpindex",
        "synic",
        "synictimer",
        "frequencies",
        "runtime",
        "ipi",
        "tlbflush",
    ] {
        node["metadata"]["labels"][format!("hyperv.node.kubevirt.io/{flag}")] = json!("true");
    }
    let mut linux = plan(&image);
    Policy::Required
        .apply(&mut linux, std::slice::from_ref(&node))
        .unwrap();
    assert!(linux["spec"]["domain"]["clock"].is_null());
    image.spec.os = Guest::Windows;
    let mut win = plan(&image);
    let mut a = node.clone();
    let mut b = node.clone();
    a["metadata"]["labels"]["hyperv.node.kubevirt.io/synic"] = json!("false");
    b["metadata"]["labels"]["hyperv.node.kubevirt.io/ipi"] = Value::Null;
    assert_eq!(
        Policy::Auto.resolve(std::slice::from_ref(&node)),
        WindowsProfile::Optimized
    );
    assert_eq!(
        Policy::Off.resolve(std::slice::from_ref(&node)),
        WindowsProfile::Standard
    );
    assert_eq!(Policy::Auto.resolve(&[]), WindowsProfile::Standard);
    assert!(Policy::Required.resolve(&[]).check(Guest::Linux).is_ok());
    assert!(Policy::Required.resolve(&[]).check(Guest::Windows).is_err());
    assert!(Policy::Required.apply(&mut win, &[a, b]).is_err());
    Policy::Auto.apply(&mut win, &[]).unwrap();
    Policy::Off
        .apply(&mut win, std::slice::from_ref(&node))
        .unwrap();
    assert!(win["spec"]["domain"]["clock"].is_null());
    Policy::Auto.apply(&mut win, &[node]).unwrap();
    assert_eq!(
        win["spec"]["domain"]["clock"]["timer"]["hyperv"]["present"],
        true
    );
    assert_eq!(
        win["spec"]["domain"]["features"]["hyperv"]["synictimer"]["enabled"],
        true
    );
    assert_eq!(
        win["spec"]["domain"]["devices"]["autoattachPodInterface"],
        false
    );
    validate_plan(&win, &win).unwrap();
    assert_eq!(
        win["spec"]["domain"]["devices"]["inputs"][0]["type"],
        "tablet"
    );
    let mut relative = win.clone();
    relative["spec"]["domain"]["devices"]["inputs"] = Value::Null;
    assert!(validate_plan(&win, &relative).is_err());
    let mut changed = win.clone();
    changed["spec"]["domain"]["features"]["hyperv"]["vpindex"]["enabled"] = json!(false);
    assert!(validate_plan(&win, &changed).is_err());
    let mut changed = win.clone();
    changed["spec"]["nodeSelector"]["hyperv.node.kubevirt.io/time"] = Value::Null;
    assert!(validate_plan(&win, &changed).is_err());
}

#[test]
fn legacy_labels_require_exact_digest_and_leave_identity_and_access_intact() {
    let (_dir, r) = isolated();
    let id = Uuid::new_v4();
    let sha = "a".repeat(64);
    let old = r.begin(id, spec()).unwrap();
    let json = serde_json::to_value(&old).unwrap();
    assert!(json.get("image_version").is_none());
    assert!(
        serde_json::from_value::<Image>(json)
            .unwrap()
            .image_version
            .is_none()
    );
    assert!(r.label_version(id, &sha, "v4.0.1").is_err());
    let mut row = r.record(id).unwrap();
    row.image.phase = Phase::Review;
    row.image.admin_only = true;
    row.cleared = true;
    row.pv_uid = Some(Uuid::new_v4());
    row.image.sha256 = Some(sha.clone());
    r.write(&row).unwrap();
    let reference = row.image.reference().unwrap();
    for bad in [
        "",
        "../v1",
        "this is 1",
        "version",
        "-1",
        "1.",
        "2/3",
        "4\n",
        "<v1>",
    ] {
        assert!(r.label_version(id, &sha, bad).is_err());
    }
    assert!(r.label_version(id, &"b".repeat(64), "v4.0.1").is_err());
    assert!(r.record(id).unwrap().image.image_version.is_none());
    for _ in 0..2 {
        let saved = r.label_version(id, &sha, "v4.0.1").unwrap();
        assert_eq!(saved.reference().unwrap(), reference);
        assert!(saved.admin_only);
        assert_eq!(saved.phase, Phase::Review);
    }
    assert!(r.label_version(id, &sha, "v4.0.2").is_err());
    assert_eq!(
        r.selected(&environment(id), true)
            .unwrap()
            .image_version
            .as_deref(),
        Some("v4.0.1")
    );
    assert!(r.published(&environment(id)).is_err());
    assert_eq!(r.record(id).unwrap().pv_uid, row.pv_uid);
}

#[test]
fn desktop_network_preference_is_independent_and_cannot_overwrite_a_stale_edit() {
    use goldenhoop_protocol::WorkspaceNetwork::{Allowlist, Offline, Public};
    let (_dir, mut r) = isolated();
    let id = Uuid::new_v4();
    let sha = "8".repeat(64);
    r.begin(id, spec()).unwrap();
    let mut row = r.record(id).unwrap();
    row.image.spec.os = Guest::Windows;
    row.image.phase = Phase::Review;
    row.image.admin_only = true;
    row.cleared = true;
    row.pv_uid = Some(Uuid::new_v4());
    row.image.sha256 = Some(sha.clone());
    r.write(&row).unwrap();
    let defaults = Some(BootDefaults {
        cpu_millis: 2000,
        memory_mib: 2048,
    });
    assert!(
        r.set_launch_defaults(id, &sha, None, defaults, Some((Offline, Allowlist)))
            .is_err()
    );
    Arc::make_mut(&mut r.cluster.config).web =
        Some(web::Provider::parse("test-gh.control", "guests").unwrap());
    for _ in 0..2 {
        assert_eq!(
            r.set_launch_defaults(id, &sha, None, defaults, Some((Offline, Allowlist)))
                .unwrap(),
            (defaults, Allowlist)
        );
    }
    assert!(
        r.set_launch_defaults(id, &sha, defaults, None, Some((Offline, Public)))
            .is_err()
    );
    assert_eq!(r.launch_choices().unwrap()[0].boot, defaults);
    r.set_boot_defaults(id, &sha, defaults, None).unwrap();
    assert_eq!(r.launch_choices().unwrap()[0].network, Allowlist);
    assert_eq!(
        r.set_launch_defaults(id, &sha, None, None, Some((Allowlist, Offline)))
            .unwrap(),
        (None, Offline)
    );
    assert_eq!(r.record(id).unwrap().network_default, None);
    assert_eq!(r.record(id).unwrap().pv_uid, row.pv_uid);
}

#[test]
fn per_version_boot_defaults_are_guarded_and_do_not_change_disk_identity() {
    let (_dir, r) = isolated();
    let id = Uuid::new_v4();
    let sha = "a".repeat(64);
    let defaults = BootDefaults {
        cpu_millis: 2000,
        memory_mib: 2048,
    };
    r.begin(id, spec()).unwrap();
    assert!(r.set_boot_defaults(id, &sha, None, Some(defaults)).is_err());
    let mut record = r.record(id).unwrap();
    record.image.phase = Phase::Review;
    record.image.admin_only = true;
    record.cleared = true;
    record.pv_uid = Some(Uuid::new_v4());
    record.image.sha256 = Some(sha.clone());
    r.write(&record).unwrap();
    let original = std::fs::read(r.path(id)).unwrap();
    assert!(!String::from_utf8_lossy(&original).contains("boot_defaults"));
    for (cpu_millis, memory_mib) in [
        (0, 2048),
        (1500, 2048),
        (2000, 0),
        (2000, 257),
        (u32::MAX, 2048),
        (2000, u64::MAX),
    ] {
        let bad = BootDefaults {
            cpu_millis,
            memory_mib,
        };
        assert!(r.set_boot_defaults(id, &sha, None, Some(bad)).is_err());
    }
    assert!(
        r.set_boot_defaults(id, &"f".repeat(64), None, Some(defaults))
            .is_err()
    );
    for _ in 0..2 {
        assert_eq!(
            r.set_boot_defaults(id, &sha, None, Some(defaults)).unwrap(),
            Some(defaults)
        );
    }
    assert!(r.set_boot_defaults(id, &sha, None, None).is_err());
    assert_eq!(r.list_with_boot_defaults().unwrap()[0].1, Some(defaults));
    assert_eq!(
        r.selected_with_boot_defaults(&environment(id), true)
            .unwrap()
            .1,
        Some(defaults)
    );
    assert!(
        r.selected_with_boot_defaults(&environment(id), false)
            .is_err()
    );
    r.set_boot_defaults(id, &sha, Some(defaults), None).unwrap();
    assert_eq!(std::fs::read(r.path(id)).unwrap(), original);
}

#[test]
fn imports_keep_the_original_release_across_retries_and_truncated_indexes_fail() {
    let (_dir, r) = isolated();
    let id = Uuid::new_v4();
    let begin = |version: &str| r.begin_versioned(id, spec(), Some(version.to_owned()));
    assert!(begin("invalid").is_err());
    let a = begin("v4.0.4").unwrap();
    assert_eq!(a.image_version, begin("v4.0.4").unwrap().image_version);
    assert!(begin("v4.0.5").is_err());
    assert!(r.begin(id, spec()).is_err());
    let mut rec = r.record(id).unwrap();
    rec.image.received = rec.image.spec.bytes;
    std::fs::write(r.path(id).with_extension("parts"), [0; 79]).unwrap();
    assert!(r.parts(&rec).is_err());
    assert_eq!(r.list().unwrap()[0].image_version, a.image_version);
}

#[test]
fn automatic_imports_require_measurable_space_and_keep_explicit_caps() {
    let (_dir, mut r) = isolated();
    let cfg = Arc::get_mut(&mut r.cluster.config).unwrap();
    cfg.max_disk_gib = None;
    cfg.max_staging_gib = None;
    assert!(cfg.validate(cfg.installation).is_err());
    cfg.local_free_reserve_gib = Some(16);
    cfg.validate(cfg.installation).unwrap();
    assert!(r.max_size() > 512 * GIB && r.max_disk_size() > 512 * GIB);
    assert_eq!(r.max_staging_size(), MAX_DISK);
    assert_eq!(r.configured_limits()["disk_gib"], Value::Null);
    let mut disk = spec();
    disk.bytes = 80 * GIB;
    let available = r.local_budget(&[]).unwrap().unwrap();
    let admitted = r.begin(Uuid::new_v4(), disk.clone());
    if available >= 240 * GIB {
        assert!(admitted.is_ok());
    } else if available < 239 * GIB {
        assert_eq!(admitted.unwrap_err().code, ErrorCode::QuotaExceeded);
    }
    let cfg = Arc::get_mut(&mut r.cluster.config).unwrap();
    cfg.max_upload_gib = Some(24);
    assert_eq!(r.max_size(), 24 * GIB);
    assert_eq!(
        r.begin(Uuid::new_v4(), disk).unwrap_err().code,
        ErrorCode::QuotaExceeded
    );
}

#[tokio::test]
async fn separate_file_virtual_and_staging_limits_precede_storage() {
    let (_tmp, mut r) = isolated();
    let cfg = Arc::get_mut(&mut r.cluster.config).unwrap();
    cfg.max_disk_gib = Some(40);
    cfg.max_staging_gib = Some(24);
    cfg.max_upload_gib = Some(18);
    cfg.validate(cfg.installation).unwrap();
    assert_eq!(r.max_size(), 18 * GIB);
    assert_eq!(r.max_disk_size(), 40 * GIB);
    assert_eq!(r.max_staging_size(), 24 * GIB);
    let mut s = spec();
    s.format = Format::Qcow2;
    s.bytes = 1024 * 1024;
    let mut data = vec![0u8; s.bytes as usize];
    data[..4].copy_from_slice(b"QFI\xfb");
    for (i, k) in [
        (4, 3u32),
        (20, 16),
        (36, 1),
        (44, 65536),
        (52, 131072),
        (56, 1),
        (100, 112),
    ] {
        data[i..i + 4].copy_from_slice(&k.to_be_bytes())
    }
    let id = Uuid::new_v4();
    r.begin(id, s.clone()).unwrap();
    data[24..32].copy_from_slice(&(40 * GIB + 512).to_be_bytes());
    assert_eq!(
        r.part(id, 0, &digest(&data), &data).await.unwrap_err().code,
        ErrorCode::QuotaExceeded
    );
    assert!(r.blobs.ids().await.unwrap().is_empty());
    data[24..32].copy_from_slice(&(40 * GIB).to_be_bytes());
    let image = r.part(id, 0, &digest(&data), &data).await.unwrap();
    assert_eq!(image.virtual_bytes, Some(40 * GIB));
    assert!(r.verify_parts(&r.record(id).unwrap()).await.is_ok());
    s.bytes = 19 * GIB;
    assert_eq!(
        r.begin(Uuid::new_v4(), s.clone()).unwrap_err().code,
        ErrorCode::QuotaExceeded
    );
    s.bytes = 14 * GIB;
    r.begin(Uuid::new_v4(), s.clone()).unwrap();
    assert!(r.begin(Uuid::new_v4(), s).is_err());
    assert_eq!(
        Registry::staging_usage(&r.list().unwrap()),
        14 * GIB + 1024 * 1024
    );
    r.cancel(id).await.unwrap();
    let cfg = Arc::get_mut(&mut r.cluster.config).unwrap();
    cfg.local_free_reserve_gib = Some(8192);
    if fs2::available_space(&cfg.root).unwrap() < 8192 * GIB {
        assert_eq!(
            r.begin(Uuid::new_v4(), spec()).unwrap_err().code,
            ErrorCode::QuotaExceeded
        );
    }
}
