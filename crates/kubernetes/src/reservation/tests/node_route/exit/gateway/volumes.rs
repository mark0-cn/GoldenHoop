//! Exercise the actual public HTTP volume lifecycle and persistent backing.
use k8s_openapi::api::core::v1::{PersistentVolume, PersistentVolumeClaim};

use super::*;

const SIZE: u64 = 4 * 1024 * 1024;
const MARKER: &str = "volumes/data/proof.bin";
const BYTES: &[u8] = b"original-public-csi-volume\x00\xff";

pub(super) async fn verify(
    node: &FixtureNode<'_>,
    fixture: &Fixture,
    api: &Gateway<'_>,
    executable: &str,
    image: &str,
    first_worker: &str,
) {
    let storage = fixture.scope.managed_volumes.as_ref().unwrap();
    let claims = Api::<PersistentVolumeClaim>::namespaced(
        fixture.reconciler.client.clone(),
        &storage.namespace,
    );
    let volumes = Api::<PersistentVolume>::all(fixture.reconciler.client.clone());
    assert!(
        claims
            .list(&ListParams::default())
            .await
            .unwrap()
            .items
            .is_empty(),
        "public profile was published before its private CSI probe was collected"
    );
    assert!(
        fixture
            .pods
            .list(&ListParams::default())
            .await
            .unwrap()
            .items
            .is_empty()
    );
    let profile = &api.get("/v1/profiles").await[0];
    let caps = profile["capabilities"].as_array().unwrap();
    assert!(caps.contains(&json!("managed_volumes")));
    assert!(!caps.contains(&json!("volume_snapshot")));

    let spec = json!({"profile":PROFILE, "capacity_bytes":SIZE});
    let key = Uuid::new_v4().to_string();
    let path = "/v1/volumes";
    assert_eq!(api.request("GET", path, "", None, false).await.0, 401);
    let (status, original) = api
        .request("POST", path, &key, Some(spec.clone()), true)
        .await;
    assert_eq!(status, 202, "{original}");
    let created: Value = serde_json::from_str(&original).unwrap();
    let id = created["id"].as_str().unwrap();
    let volume_path = format!("{path}/{id}");
    let ready = api.wait_field(&volume_path, "state", "ready", 35).await;
    assert_eq!(ready["capacity_bytes"], SIZE);
    for key in [
        "claimUid",
        "persistentVolume",
        "native_ref",
        "backend_ref",
        "generation",
    ] {
        assert!(ready.get(key).is_none());
    }
    let (status, retry) = api
        .request("POST", path, &key, Some(spec.clone()), true)
        .await;
    assert_eq!(status, 202, "{retry}");
    assert_eq!(serde_json::from_str::<Value>(&retry).unwrap()["id"], id);
    assert_eq!(
        api.request(
            "POST",
            path,
            &key,
            Some(json!({"profile":PROFILE,"capacity_bytes":2 * SIZE})),
            true
        )
        .await
        .0,
        409
    );
    let (limit_status, limit_error) = api
        .request(
            "POST",
            path,
            &Uuid::new_v4().to_string(),
            Some(spec.clone()),
            true,
        )
        .await;
    assert_eq!(limit_status, 429, "{limit_error}");

    let claim_name = format!("ghv-{}", Uuid::parse_str(id).unwrap().simple());
    let original_claim = claims.get(&claim_name).await.unwrap();
    let claim_uid = original_claim.uid().unwrap();
    let pv_name = original_claim.spec.unwrap().volume_name.unwrap();
    let original_pv = volumes.get(&pv_name).await.unwrap();
    let pv_uid = original_pv.uid().unwrap();
    let native_handle: Uuid = original_pv
        .spec
        .unwrap()
        .csi
        .unwrap()
        .volume_handle
        .parse()
        .unwrap();

    let rw = launch(api, image, id, false).await;
    let (rw_path, rw_id, _) = identifiers(&rw);
    let rw_name = allocation_name(rw_id);
    let rw_pod = fixture.pods.get(&rw_name).await.unwrap();
    let rw_uid = rw_pod.uid().unwrap();
    let rw_alloc = fixture.allocations.get(&rw_name).await.unwrap();
    let rw_allocation_uid = rw_alloc.uid().unwrap();
    assert_native_mount(rw_alloc, &rw_uid, &claim_uid, &pv_uid, false);
    let rw_file = format!("{rw_path}/files");
    let (status, response) = api
        .request(
            "PUT",
            &rw_file,
            "",
            Some(json!({
                "path":MARKER, "data_base64":STANDARD.encode(BYTES),
            })),
            true,
        )
        .await;
    assert_eq!(status, 204, "{response}");
    assert_marker(api, &rw_path).await;
    let (status, denied) = api
        .request(
            "POST",
            "/v1/sandboxes",
            &Uuid::new_v4().to_string(),
            Some(sandbox_request(image, id, true)),
            true,
        )
        .await;
    assert_eq!(status, 409, "{denied}");
    assert_eq!(
        fixture
            .pods
            .list(&ListParams::default())
            .await
            .unwrap()
            .items
            .len(),
        1
    );

    assert_eq!(stop_worker(node, executable, "-KILL").await, first_worker);
    let replacement = start_worker(node, api, executable).await;
    assert_ne!(replacement, first_worker);
    assert_eq!(
        fixture.pods.get(&rw_name).await.unwrap().uid().as_deref(),
        Some(rw_uid.as_str())
    );
    assert_eq!(
        claims.get(&claim_name).await.unwrap().uid().as_deref(),
        Some(claim_uid.as_str())
    );
    assert_marker(api, &rw_path).await;
    stop(api, &rw_path).await;
    assert!(
        fixture
            .allocations
            .get_opt(&rw_name)
            .await
            .unwrap()
            .is_none()
    );
    assert!(fixture.pods.get_opt(&rw_name).await.unwrap().is_none());
    assert_eq!(api.get(&volume_path).await["state"], "ready");

    let ro = launch(api, image, id, true).await;
    let (ro_path, ro_id, _) = identifiers(&ro);
    let ro_name = allocation_name(ro_id);
    let ro_uid = fixture.pods.get(&ro_name).await.unwrap().uid().unwrap();
    let ro_alloc = fixture.allocations.get(&ro_name).await.unwrap();
    let ro_allocation_uid = ro_alloc.uid().unwrap();
    assert_ne!(ro_uid, rw_uid);
    assert_native_mount(ro_alloc, &ro_uid, &claim_uid, &pv_uid, true);
    assert_marker(api, &ro_path).await;
    let (write_denied, detail) = api
        .request(
            "PUT",
            &format!("{ro_path}/files"),
            "",
            Some(json!({
                "path":MARKER, "data_base64":STANDARD.encode(b"not the original"),
            })),
            true,
        )
        .await;
    assert_eq!(write_denied, 403, "{detail}");
    let command = api.json("POST", &format!("{ro_path}/commands"), 202, Some(json!({
        "argv":["python3","-c",
          "import errno, os, sys\ntry:\n fd = os.open(sys.argv[1], os.O_WRONLY)\nexcept OSError as e:\n assert e.errno == errno.EROFS, e\nelse:\n os.close(fd)\n raise AssertionError('expected a read-only CSI bind')", MARKER],
        "timeout_seconds":10,
    }))).await;
    let execution = command["id"].as_str().unwrap();
    let final_execution = api
        .wait_field(
            &format!("/v1/executions/{execution}"),
            "state",
            "succeeded",
            25,
        )
        .await;
    assert_eq!(final_execution["exit_code"], 0);
    assert_eq!(final_execution["cleanup"], "complete");
    assert_marker(api, &ro_path).await;

    // The common store permits multiple readers. The selected CSI profile
    // can prove only one live holder and must close the unopened second boot.
    let contender = api
        .json(
            "POST",
            "/v1/sandboxes",
            202,
            Some(sandbox_request(image, id, true)),
        )
        .await;
    let (contender_path, contender_id, contender_operation) = identifiers(&contender);
    api.wait_field(
        &format!("/v1/operations/{contender_operation}"),
        "state",
        "failed",
        30,
    )
    .await;
    assert_eq!(api.get(&contender_path).await["cleanup"], "complete");
    let contender_name = allocation_name(contender_id);
    assert!(
        fixture
            .pods
            .get_opt(&contender_name)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        fixture
            .allocations
            .get_opt(&contender_name)
            .await
            .unwrap()
            .is_none()
    );

    let deleting = api.json("DELETE", &volume_path, 202, None).await;
    assert_eq!(deleting["state"], "deleting");
    assert_eq!(deleting["cleanup"], "pending");
    assert_eq!(
        claims.get(&claim_name).await.unwrap().uid().as_deref(),
        Some(claim_uid.as_str())
    );
    assert_eq!(
        fixture.pods.get(&ro_name).await.unwrap().uid().as_deref(),
        Some(ro_uid.as_str())
    );
    stop(api, &ro_path).await;
    api.wait_field(&volume_path, "state", "collected", 35).await;
    assert!(claims.get_opt(&claim_name).await.unwrap().is_none());
    assert!(volumes.get_opt(&pv_name).await.unwrap().is_none());
    assert!(fixture.pods.get_opt(&ro_name).await.unwrap().is_none());
    assert!(
        fixture
            .allocations
            .get_opt(&ro_name)
            .await
            .unwrap()
            .is_none()
    );
    node.run(
        &[
            "test",
            "!",
            "-e",
            &format!("/var/lib/csi-hostpath-data/{native_handle}"),
        ],
        None,
    )
    .await;

    let next = api.json("POST", path, 202, Some(spec)).await;
    let next_id = next["id"].as_str().unwrap();
    assert_ne!(next_id, id);
    let next_path = format!("{path}/{next_id}");
    api.wait_field(&next_path, "state", "ready", 30).await;
    api.json("DELETE", &next_path, 202, None).await;
    api.wait_field(&next_path, "state", "collected", 35).await;
    assert!(
        claims
            .list(&ListParams::default())
            .await
            .unwrap()
            .items
            .is_empty()
    );

    println!(
        "goldenhoop-kubernetes-public-csi={}",
        json!({
            "public_volume_id":id, "claim_uid":claim_uid, "persistent_volume_uid":pv_uid,
            "first_pod_uid":rw_uid, "next_pod_uid":ro_uid,
            "first_allocation_uid":rw_allocation_uid, "next_allocation_uid":ro_allocation_uid,
            "replacement_volume_id":next_id,
            "capability_after_collected_probe":true, "snapshot_not_advertised":true,
            "unauthenticated_refused":true, "idempotent_volume_retry":true, "changed_intent_refused":true,
            "quota_retained_and_released_after_cleanup":true, "conflicting_mount_refused":true,
        "concurrent_reader_refused_and_unopened_cleanup_confirmed":true,
            "worker_restart_preserved_original_backing":true, "data_retained_in_read_only_pod":true,
            "write_refused_by_public_api_and_guest":true, "volume_delete_waited_for_original_holder":true,
            "original_csi_backing_reclaimed":true,
        })
    );
}

fn sandbox_request(image: &str, id: &str, read_only: bool) -> Value {
    json!({
        "profile":PROFILE,"image":image,"ttl_seconds":180,
        "resources":{"cpu_millis":250,"memory_bytes":402653184,"pids":256},
        "required_capabilities":["commands","files","managed_volumes"],
        "volumes":[{"volume_id":id,"mount_name":"data","read_only":read_only}],
    })
}

async fn launch(api: &Gateway<'_>, image: &str, id: &str, read_only: bool) -> Value {
    let created = api
        .json(
            "POST",
            "/v1/sandboxes",
            202,
            Some(sandbox_request(image, id, read_only)),
        )
        .await;
    let (sandbox, _, operation) = identifiers(&created);
    api.wait_field(
        &format!("/v1/operations/{operation}"),
        "state",
        "succeeded",
        40,
    )
    .await;
    assert_eq!(api.get(&sandbox).await["state"], "running");
    created
}

async fn stop(api: &Gateway<'_>, sandbox: &str) {
    let stopped = api.json("DELETE", sandbox, 202, None).await;
    let operation = stopped["id"].as_str().unwrap();
    api.wait_field(
        &format!("/v1/operations/{operation}"),
        "state",
        "succeeded",
        40,
    )
    .await;
    assert_eq!(api.get(sandbox).await["cleanup"], "complete");
}

async fn assert_marker(api: &Gateway<'_>, sandbox: &str) {
    let reply = api.get(&format!("{sandbox}/files?path={MARKER}")).await;
    assert_eq!(
        STANDARD
            .decode(reply["data_base64"].as_str().unwrap())
            .unwrap(),
        BYTES
    );
}

fn assert_native_mount(
    allocation: PodAllocation,
    pod_uid: &str,
    pvc_uid: &str,
    pv_uid: &str,
    read_only: bool,
) {
    let [mount] = allocation.spec.volume_mounts.as_slice() else {
        panic!("missing original CSI mount")
    };
    let binding = allocation.status.unwrap().native_binding.unwrap();
    assert_eq!(binding.pod_uid, pod_uid);
    assert_eq!(mount.claim_uid.to_string(), pvc_uid);
    assert_eq!(mount.persistent_volume_uid.to_string(), pv_uid);
    assert_eq!(mount.read_only, read_only);
}
