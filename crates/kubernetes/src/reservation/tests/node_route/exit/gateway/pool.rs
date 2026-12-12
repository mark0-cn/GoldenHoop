//! A warm claim must resolve to the original Pod, and a used workspace
//! must never be offered again.
use super::*;

const POOLS: &str = "/v1/sandbox-pools";

struct Original {
    sandbox: Uuid,
    object: String,
    allocation_uid: String,
    pod_uid: String,
    expires_at: DateTime<Utc>,
}

pub(super) async fn verify(
    node: &FixtureNode<'_>,
    fixture: &Fixture,
    api: &Gateway<'_>,
    executable: &str,
    image: &str,
) {
    let invalid = api.json("POST", POOLS, 202, Some(spec(image, 255))).await;
    let invalid_route = format!("{POOLS}/{}", invalid["id"].as_str().unwrap());
    timeout(Duration::from_secs(15), async {
        loop {
            let info = api.get(&invalid_route).await;
            if info["refill_error"]["code"] == "invalid_request" {
                assert_eq!(info["starting"], 0);
                break;
            }
            sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .expect("expected template refusal before provisioning");
    assert!(originals(fixture).await.is_empty());
    api.json("DELETE", &invalid_route, 202, None).await;

    let cli = env::var("GH_KIND_BATCH_CLI").ok();
    let good = spec(image, 256);
    let created = if let Some(cli) = cli.as_deref() {
        put(
            node,
            "pool-request.json",
            &serde_json::to_vec(&good).unwrap(),
        )
        .await;
        invoke_cli(
            node,
            cli,
            "pool",
            &[
                "create",
                "--request",
                &format!("{ROOT}/pool-request.json"),
                "--idempotency-key",
                "fixture-warm-definition",
            ],
        )
        .await
    } else {
        api.json("POST", POOLS, 202, Some(good)).await
    };
    let pool_id = created["id"].as_str().unwrap();
    if let Some(cli) = cli.as_deref() {
        assert_eq!(
            invoke_cli(node, cli, "pool", &["get", pool_id]).await["id"],
            pool_id
        );
        assert!(
            invoke_cli(node, cli, "pool", &["list"]).await["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["id"] == pool_id)
        );
    }
    let pool_path = format!("{POOLS}/{pool_id}");
    let claims = format!("{pool_path}/claims");
    wait_count(api, &pool_path, "ready", 1, 35).await;
    let mut warm = originals(fixture).await;
    assert_eq!(warm.len(), 1);
    let first = warm.pop().unwrap();
    let first_path = format!("/v1/sandboxes/{}", first.sandbox);
    assert_eq!(api.request("GET", &first_path, "", None, true).await.0, 404);
    let hidden_write = api
        .request(
            "PUT",
            &format!("{first_path}/files"),
            "",
            Some(json!({
                "path":"before-claim","data_base64":"aGlkZGVu"
            })),
            true,
        )
        .await;
    assert_eq!(hidden_write.0, 404, "{}", hidden_write.1);
    assert!(
        !api.get("/v1/sandboxes").await["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == first.sandbox.to_string())
    );

    let paused = pause_between_writes(node, executable).await;
    wait_count(api, &pool_path, "ready", 0, 12).await;
    let stale = api
        .request("POST", &claims, "fixture-ready-worker-stopped", None, true)
        .await;
    assert!(matches!(stale.0, 429 | 503), "{stale:?}");
    assert_eq!(stop_worker(node, executable, "-KILL").await, paused);
    assert_ne!(start_worker(node, api, executable).await, paused);
    wait_count(api, &pool_path, "ready", 1, 35).await;
    assert_original(fixture, &first).await;

    let keys = ["fixture-warm-left", "fixture-warm-right"];
    let (left, right) = tokio::join!(
        api.request("POST", &claims, keys[0], None, true),
        api.request("POST", &claims, keys[1], None, true),
    );
    let (success, winner, loser) = match (left.0, right.0) {
        (200, 429) => (left.1, keys[0], keys[1]),
        (429, 200) => (right.1, keys[1], keys[0]),
        _ => panic!("one concurrent claim must win: {left:?}, {right:?}"),
    };
    let success: Value = serde_json::from_str(&success).unwrap();
    assert_eq!(success["pool_id"], pool_id);
    assert_claim(&success, &first);
    let first_binding = binding(&success);
    let first_file = format!("{first_path}/files");
    assert_eq!(
        api.request(
            "GET",
            &format!("{first_file}?path=before-claim"),
            "",
            None,
            true
        )
        .await
        .0,
        404
    );
    assert_eq!(
        api.request(
            "PUT",
            &first_file,
            "",
            Some(json!({
                "path":"claim-marker","data_base64":"b3RoZXI="
            })),
            true
        )
        .await
        .0,
        204
    );

    wait_count(api, &pool_path, "ready", 1, 45).await;
    let second = originals(fixture)
        .await
        .into_iter()
        .find(|entry| entry.sandbox != first.sandbox)
        .unwrap();
    let replay = api.request("POST", &claims, winner, None, true).await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    let replay: Value = serde_json::from_str(&replay.1).unwrap();
    assert_eq!(binding(&replay), first_binding);
    wait_count(api, &pool_path, "ready", 1, 10).await;
    let next = api.request("POST", &claims, loser, None, true).await;
    assert_eq!(next.0, 200, "{}", next.1);
    let next: Value = serde_json::from_str(&next.1).unwrap();
    assert_claim(&next, &second);
    assert_ne!(second.pod_uid, first.pod_uid);
    let second_path = format!("/v1/sandboxes/{}", second.sandbox);
    assert_eq!(
        api.request(
            "GET",
            &format!("{second_path}/files?path=claim-marker"),
            "",
            None,
            true
        )
        .await
        .0,
        404
    );

    wait_count(api, &pool_path, "ready", 1, 45).await;
    let idle = originals(fixture)
        .await
        .into_iter()
        .find(|entry| entry.sandbox != first.sandbox && entry.sandbox != second.sandbox)
        .unwrap();
    let retired = if let Some(cli) = cli.as_deref() {
        invoke_cli(
            node,
            cli,
            "pool",
            &[
                "retire",
                pool_id,
                "--idempotency-key",
                "fixture-warm-retire",
            ],
        )
        .await
    } else {
        api.json("DELETE", &pool_path, 202, None).await
    };
    assert!(retired["retired_at"].is_string());
    assert_eq!(retired["ready"], 0);
    assert_eq!(retired["claimed"], 2);
    wait_count(api, &pool_path, "collecting", 0, 45).await;
    wait_absent(fixture, &idle).await;
    assert_original(fixture, &first).await;
    assert_original(fixture, &second).await;
    assert_eq!(
        api.request("POST", &claims, "fresh-retired-key", None, true)
            .await
            .0,
        409
    );
    let replay = if let Some(cli) = cli.as_deref() {
        invoke_cli(
            node,
            cli,
            "pool",
            &["claim", pool_id, "--idempotency-key", winner],
        )
        .await
    } else {
        let reply = api.request("POST", &claims, winner, None, true).await;
        assert_eq!(reply.0, 200, "{}", reply.1);
        serde_json::from_str(&reply.1).unwrap()
    };
    assert_eq!(binding(&replay), first_binding);
    let (a, b) = tokio::join!(
        api.json("DELETE", &first_path, 202, None),
        api.json("DELETE", &second_path, 202, None),
    );
    assert_ne!(a["id"], b["id"]);
    tokio::join!(
        api.wait_field(&first_path, "cleanup", "complete", 45),
        api.wait_field(&second_path, "cleanup", "complete", 45),
    );
    wait_absent(fixture, &first).await;
    wait_absent(fixture, &second).await;
    assert!(originals(fixture).await.is_empty());
    println!(
        "goldenhoop-kubernetes-public-warm-pool={}",
        json!({
            "pool_id":pool_id,
            "template_refused_before_workload":true,
            "idle_sandbox_hidden_and_mutation_refused":true,
            "stale_worker_claim_refused_status":stale.0,
            "worker_restart_reused_original_reservation":true,
            "one_concurrent_claim_for_one_ready_slot":true,
            "same_key_preserved_original_without_consuming_refill":true,
            "new_claim_pod_and_workspace_distinct":true,
            "retirement_collected_only_unclaimed_standby":true,
            "post_retirement_replay_preserved_claim":true,
            "actual_rust_cli_exercised":cli.is_some(),
            "all_original_pods_and_allocations_collected":true,
            "first":{"sandbox":first.sandbox,"allocation_uid":first.allocation_uid,"pod_uid":first.pod_uid,"expires_at":first.expires_at},
            "second":{"sandbox":second.sandbox,"allocation_uid":second.allocation_uid,"pod_uid":second.pod_uid,"expires_at":second.expires_at},
            "retired_idle":{"sandbox":idle.sandbox,"allocation_uid":idle.allocation_uid,"pod_uid":idle.pod_uid},
        })
    );
}

// This case isolates stale readiness from a database outage. Even GET must
// commit its audit records. Freezing a writer mid-transaction would block the
// observer itself. A lock probe before SIGSTOP races with a queued write.
async fn pause_between_writes(node: &FixtureNode<'_>, executable: &str) -> String {
    let pid_file = format!("{ROOT}/gateway-worker.pid");
    let mut expected = String::new();
    for attempt in 0..12 {
        let paused = node
            .run(
                &[
                    "sh",
                    "-ec",
                    r#"pid=$(cat "$1")
test -z "$3" || test "$pid" = "$3"
test "$(readlink /proc/$pid/exe)" = "$2"
kill -STOP "$pid"
i=0
until grep -q '^State:[[:space:]]*T' "/proc/$pid/status"; do
    i=$((i+1))
    test "$i" -lt 100
    sleep 0.01
done
printf '%s' "$pid""#,
                    "fixture",
                    &pid_file,
                    executable,
                    &expected,
                ],
                None,
            )
            .await;
        expected = String::from_utf8(paused.stdout).unwrap();
        if !postgres::enabled() || postgres::paused_between_writes(node).await {
            return expected;
        }
        node.run(&[
            "sh", "-ec",
            r#"test "$(cat "$1")" = "$3"; test "$(readlink /proc/$3/exe)" = "$2"; kill -CONT "$3""#,
            "fixture", &pid_file, executable, &expected,
        ], None).await;
        sleep(Duration::from_millis(50 + attempt * 13)).await;
    }
    panic!("could not pause the original worker between PostgreSQL writes")
}

fn spec(image: &str, pids: u32) -> Value {
    json!({
        "idle_replicas":1,"min_remaining_seconds":60,
        "template":{"profile":PROFILE,"image":image,"ttl_seconds":240,
            "resources":{"cpu_millis":250,"memory_bytes":402653184,"pids":pids},
            "required_capabilities":["commands","files"]}
    })
}

fn assert_claim(reply: &Value, original: &Original) {
    let allocation = &reply["allocation"];
    assert_eq!(allocation["sandbox"]["id"], original.sandbox.to_string());
    assert_eq!(
        allocation["operation"]["resource_id"],
        original.sandbox.to_string()
    );
    assert_eq!(allocation["operation"]["state"], "succeeded");
    let expires: DateTime<Utc> = allocation["sandbox"]["expires_at"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(expires, original.expires_at);
}

fn binding(reply: &Value) -> Value {
    json!([
        reply["pool_id"],
        reply["claimed_at"],
        reply["allocation"]["sandbox"]["id"],
        reply["allocation"]["operation"]["id"],
    ])
}

async fn wait_count(api: &Gateway<'_>, route: &str, name: &str, count: u64, seconds: u64) {
    timeout(Duration::from_secs(seconds), async {
        loop {
            if api.get(route).await[name] == count {
                break;
            }
            sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{route} did not reach {name}={count}"));
}

async fn originals(fixture: &Fixture) -> Vec<Original> {
    let mut originals = Vec::new();
    for allocation in fixture
        .allocations
        .list(&ListParams::default())
        .await
        .unwrap()
        .items
    {
        let object = allocation.name_any();
        if let Some(pod) = fixture.pods.get_opt(&object).await.unwrap() {
            originals.push(Original {
                sandbox: allocation.spec.sandbox_id,
                object,
                allocation_uid: allocation.uid().unwrap(),
                pod_uid: pod.uid().unwrap(),
                expires_at: allocation.spec.expires_at,
            });
        }
    }
    originals
}

async fn assert_original(fixture: &Fixture, original: &Original) {
    let allocation = fixture.allocations.get(&original.object).await.unwrap();
    assert_eq!(allocation.uid().unwrap(), original.allocation_uid);
    assert_eq!(allocation.spec.expires_at, original.expires_at);
    let pod = fixture.pods.get(&original.object).await.unwrap();
    assert_eq!(pod.uid().unwrap(), original.pod_uid);
}

async fn wait_absent(fixture: &Fixture, original: &Original) {
    timeout(Duration::from_secs(25), async {
        loop {
            if fixture
                .pods
                .get_opt(&original.object)
                .await
                .unwrap()
                .is_none()
                && fixture
                    .allocations
                    .get_opt(&original.object)
                    .await
                    .unwrap()
                    .is_none()
            {
                break;
            }
            sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .expect("original pod and allocation were not collected");
}
