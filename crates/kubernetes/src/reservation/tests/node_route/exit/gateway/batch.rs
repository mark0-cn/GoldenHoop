use std::collections::{BTreeMap, BTreeSet};

use super::*;

const ROUTE: &str = "/v1/sandbox-batches";
const REQUEST_FILE: &str = "batch-create.json";
const OPERATOR: &str = "/usr/local/bin/goldenhoop-kube-operator";

pub(super) async fn verify(
    node: &FixtureNode<'_>,
    fixture: &Fixture,
    api: &Gateway<'_>,
    worker: &str,
    cli: &str,
    image: &str,
) {
    // Pause the fixture operator to control the crash boundary. The API
    // can commit all native intents, but no user Pod can start yet.
    stop_operator(node, OPERATOR).await;
    let request = batch_request(image, 3);
    put(node, REQUEST_FILE, &serde_json::to_vec(&request).unwrap()).await;
    let key = "public-kind-batch-retry";
    let path = format!("{ROOT}/{REQUEST_FILE}");
    let create = [
        "create",
        "--request",
        path.as_str(),
        "--idempotency-key",
        key,
    ];
    let (left, right) = tokio::join!(
        invoke(node, cli, &create),
        api.request("POST", ROUTE, key, Some(request), true)
    );
    assert_eq!(right.0, 202, "{}", right.1);
    let right: Value = serde_json::from_str(&right.1).unwrap();
    let id = left["id"].as_str().unwrap();
    let binding = bindings(&left, "create_operation");
    assert_eq!(id, right["id"]);
    assert_eq!(binding, bindings(&right, "create_operation"));
    assert_eq!(binding.len(), 3);
    assert_eq!(
        binding
            .iter()
            .map(|(sandbox, _)| sandbox)
            .collect::<BTreeSet<_>>()
            .len(),
        3
    );
    assert_eq!(
        api.request("POST", ROUTE, key, Some(batch_request(image, 2)), true)
            .await
            .0,
        409
    );
    let route = format!("{ROUTE}/{id}");

    // Interrupt the public worker after at least one native allocation has
    // actually been sent. The replacement must bind the original allocation
    // for each existing member instead of provisioning a second one.
    let previous = timeout(Duration::from_secs(20), async {
        loop {
            let mut visible = BTreeMap::new();
            for (sid, _) in &binding {
                if let Some(allocation) = fixture
                    .allocations
                    .get_opt(&allocation_name(sid))
                    .await
                    .unwrap()
                {
                    visible.insert(sid.clone(), allocation.uid().unwrap());
                }
            }
            if visible.len() == binding.len() {
                break visible;
            }
            sleep(Duration::from_millis(180)).await;
        }
    })
    .await
    .expect("not all original members reached Kubernetes");
    assert!(
        fixture
            .pods
            .list(&ListParams::default())
            .await
            .unwrap()
            .items
            .is_empty()
    );
    let old = stop_worker(node, worker, "-KILL").await;
    start_operator(node, OPERATOR).await;
    let new = start_worker(node, api, worker).await;
    assert_ne!(old, new);
    for (_, op) in &binding {
        api.wait_field(&format!("/v1/operations/{op}"), "state", "succeeded", 40)
            .await;
    }
    let ready = invoke(node, cli, &["get", id]).await;
    assert_eq!(bindings(&ready, "create_operation"), binding);
    let page = invoke(node, cli, &["list", "--limit", "20"]).await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"], id);

    let mut original_pods = BTreeMap::new();
    let mut original_allocations = BTreeMap::new();
    for (sid, _) in &binding {
        let name = allocation_name(sid);
        let allocation = fixture.allocations.get(&name).await.unwrap();
        let allocation_uid = allocation.uid().unwrap();
        if let Some(prior) = previous.get(sid) {
            assert_eq!(prior, &allocation_uid);
        }
        let pod = fixture.pods.get(&name).await.unwrap();
        let pod_uid = pod.uid().unwrap();
        let native = allocation.status.unwrap().native_binding.unwrap();
        assert_eq!(native.pod_uid, pod_uid);
        original_pods.insert(sid.clone(), pod_uid);
        original_allocations.insert(sid.clone(), allocation_uid);
    }
    assert_eq!(original_pods.values().collect::<BTreeSet<_>>().len(), 3);
    assert_eq!(
        api.request(
            "POST",
            ROUTE,
            "public-kind-batch-over-quota",
            Some(batch_request(image, 14)),
            true
        )
        .await
        .0,
        429
    );
    assert_eq!(
        fixture
            .allocations
            .list(&ListParams::default())
            .await
            .unwrap()
            .items
            .len(),
        3
    );
    assert_eq!(
        fixture
            .pods
            .list(&ListParams::default())
            .await
            .unwrap()
            .items
            .len(),
        3
    );
    assert_eq!(api.get(ROUTE).await["items"].as_array().unwrap().len(), 1);

    let member = |i: usize| format!("/v1/sandboxes/{}", binding[i].0);
    let marker = "batch-owned.txt";
    assert_eq!(
        api.request(
            "PUT",
            &format!("{}/files", member(0)),
            "",
            Some(json!({"path":marker,"data_base64":STANDARD.encode(b"original member data")})),
            true
        )
        .await
        .0,
        204
    );
    let query = |i| format!("{}/files?path={marker}", member(i));
    assert_eq!(
        STANDARD
            .decode(api.get(&query(0)).await["data_base64"].as_str().unwrap())
            .unwrap(),
        b"original member data"
    );
    for i in [1, 2] {
        let (code, reply) = api.request("GET", &query(i), "", None, true).await;
        assert_eq!(code, 404, "workspace marker escaped: {reply}");
    }
    let stop = api.json("DELETE", &member(0), 202, None).await;
    api.wait_field(
        &format!("/v1/operations/{}", stop["id"].as_str().unwrap()),
        "state",
        "succeeded",
        40,
    )
    .await;
    assert!(
        fixture
            .pods
            .get_opt(&allocation_name(&binding[0].0))
            .await
            .unwrap()
            .is_none()
    );
    for (sid, _) in &binding[1..] {
        assert_eq!(
            fixture
                .pods
                .get(&allocation_name(sid))
                .await
                .unwrap()
                .uid()
                .as_ref(),
            original_pods.get(sid)
        );
    }

    let stopping = invoke(
        node,
        cli,
        &["terminate", id, "--idempotency-key", "stop-kind-batch"],
    )
    .await;
    let stop_ids = bindings(&stopping, "termination_operation");
    assert!(!stopping["termination_requested_at"].is_null());
    for (_, op) in &stop_ids {
        api.wait_field(&format!("/v1/operations/{op}"), "state", "succeeded", 45)
            .await;
    }
    let settled = api.json("DELETE", &route, 202, None).await;
    assert_eq!(stop_ids, bindings(&settled, "termination_operation"));
    assert_eq!(
        stopping["termination_requested_at"],
        settled["termination_requested_at"]
    );
    assert!(settled["members"].as_array().unwrap().iter().all(|member| {
        member["sandbox"]["cleanup"] == "complete"
            && member["termination_operation"]["state"] == "succeeded"
    }));
    assert!(
        fixture
            .pods
            .list(&ListParams::default())
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        fixture
            .allocations
            .list(&ListParams::default())
            .await
            .unwrap()
            .items
            .is_empty()
    );
    println!(
        "goldenhoop-kubernetes-public-batch={}",
        json!({
            "batch_id":id, "members":binding.len(), "ordered_create_bindings":binding,
            "original_pod_uids":original_pods,"original_allocation_uids":original_allocations,
        "confirmed_before_worker_restart":previous,"confirmed_reservations_without_pods_before_restart":true,
        "ordered_stop_bindings":stop_ids,
            "duplicate_create_returned_original_members":true,"changed_retry_refused":true,
            "aggregate_quota_refused_without_extra_reservations":true,
            "worker_restart_preserved_observed_kubernetes_allocations":true,
            "workspaces_distinct":true, "individual_delete_preserved_siblings":true,
            "all_original_pods_and_allocations_collected":true,
            "batch_stop_retry_returned_original_operations":true,
            "actual_rust_cli_create_get_list_and_terminate":true,
        })
    );
}

fn batch_request(image: &str, replicas: u32) -> Value {
    json!({
        "replicas":replicas,
        "template":{"profile":PROFILE,"image":image,"ttl_seconds":180,
            "resources":{"cpu_millis":250,"memory_bytes":402653184,"pids":256},
            "required_capabilities":["commands","files"]},
    })
}

fn bindings(batch: &Value, operation: &str) -> Vec<(String, String)> {
    batch["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|member| {
            let sid = member["sandbox"]["id"].as_str().unwrap();
            assert_eq!(member[operation]["resource_id"], sid);
            (sid.into(), member[operation]["id"].as_str().unwrap().into())
        })
        .collect()
}

async fn invoke(node: &FixtureNode<'_>, cli: &str, args: &[&str]) -> Value {
    let mut command = vec![
        "sh",
        "-ec",
        "f=$1; shift; export GOLDENHOOP_API_TOKEN=\"$(tr -d '\r\n' < \"$f\")\"; exec \"$@\"",
        "fixture",
        TOKEN,
        cli,
        "--endpoint",
        HTTP,
        "batch",
    ];
    command.extend_from_slice(args);
    let output = node.run(&command, None).await;
    serde_json::from_slice(&output.stdout).unwrap()
}
