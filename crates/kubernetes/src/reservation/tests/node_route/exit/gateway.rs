//! Public HTTP contract against the installed Linux worker and actual Pod.
use base64::{Engine, engine::general_purpose::STANDARD};
use kube::api::ListParams;

use super::*;

mod batch;
mod pool;
mod postgres;
mod volumes;

const HTTP: &str = "http://127.0.0.1:38182";
const PUBLIC_ROOT: &str = "/run/goldenhoop-gateway-contract";
const STORE: &str = "/run/goldenhoop-gateway-contract/public.sqlite";
const TOKEN: &str = "/run/goldenhoop-gateway-contract/token";
const DATABASE_URL: &str = "/run/goldenhoop-gateway-contract/journal-url";
const PROFILE: &str = "kubernetes-gvisor";
const COMMAND: &str = r#"
import os, pathlib, time
assert (os.geteuid(), os.getegid()) == (1000, 1000)
assert not pathlib.Path('/var/run/secrets/kubernetes.io/serviceaccount/token').exists()
with open('once.txt', 'ab') as output:
    output.write(b'x')
time.sleep(5)
os.write(1, bytes([0, 255, 10]))
os.write(2, b'gateway-stderr')
raise SystemExit(7)
"#;

pub(super) async fn verify(
    node: &FixtureNode<'_>,
    fixture: &Fixture,
    executable: &str,
    image: &str,
) {
    assert_eq!(executable, "/usr/local/bin/goldenhoopd");
    let mut config = json!({
        "scope":format!("{ROOT}/scope.json"),
        "writerKubeconfig":format!("{ROOT}/writer.json"),
        "readerKubeconfig":format!("{DIR}/reader.json"),
        "routes":format!("{ROOT}/client-routes.json"),
        "nodeCa":format!("{ROOT}/node-ca.pem"),
        "certificate":format!("{ROOT}/controller.pem"),
        "key":format!("{ROOT}/controller.key"),
        "journalUrlFile":DATABASE_URL,
        "podPidLimit":256,
    });
    if fixture.scope.managed_volumes.is_some() {
        config["managedVolumes"] = json!({
            "writerKubeconfig":format!("{ROOT}/volume-writer.json"),
            "limits":{"count":1,"capacity_bytes":4 * 1024 * 1024},
        });
    }
    put(node, "gateway.json", &serde_json::to_vec(&config).unwrap()).await;
    let api = Gateway(node);
    assert_eq!(
        api.request("GET", "/v1/profiles", "", None, false).await.0,
        401
    );
    let first_worker = start_worker(node, &api, executable).await;
    assert!(
        fixture
            .allocations
            .list(&ListParams::default())
            .await
            .unwrap()
            .items
            .is_empty()
    );

    if fixture.scope.managed_volumes.is_some() {
        Box::pin(volumes::verify(
            node,
            fixture,
            &api,
            executable,
            image,
            &first_worker,
        ))
        .await;
        stop_worker(node, executable, "-INT").await;
        return;
    }
    assert!(
        fixture
            .pods
            .list(&ListParams::default())
            .await
            .unwrap()
            .items
            .is_empty()
    );

    let rejected = api.create(image, 255, 150).await;
    let (_, rejected_id, rejected_op) = identifiers(&rejected);
    api.wait_field(
        &format!("/v1/operations/{rejected_op}"),
        "state",
        "failed",
        20,
    )
    .await;
    let rejected_name = allocation_name(rejected_id);
    assert!(
        fixture
            .allocations
            .get_opt(&rejected_name)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        fixture
            .pods
            .get_opt(&rejected_name)
            .await
            .unwrap()
            .is_none()
    );

    let created = api.create(image, 256, 150).await;
    let (sandbox, sandbox_id, operation) = identifiers(&created);
    assert_eq!(created["sandbox"]["state"], "pending");
    api.wait_field(
        &format!("/v1/operations/{operation}"),
        "state",
        "succeeded",
        35,
    )
    .await;
    let name = allocation_name(sandbox_id);
    let original = fixture.pods.get(&name).await.unwrap();
    let uid = original.uid().unwrap();
    let allocation = fixture.allocations.get(&name).await.unwrap();
    let allocation_uid = allocation.uid().unwrap();
    assert_eq!(allocation.spec.host_task_limit, Some(256));
    let native = allocation.status.unwrap().native_binding.unwrap();
    assert_eq!(native.pod_uid, uid);
    assert!(original.spec.unwrap().automount_service_account_token == Some(false));

    let files = format!("{sandbox}/files");
    let path = format!("{files}?path=probe.bin");
    let bytes = (0..196_608).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    let encoded = STANDARD.encode(&bytes);
    assert_eq!(
        api.request(
            "PUT",
            &files,
            "",
            Some(json!({"path":"probe.bin", "data_base64":encoded})),
            true
        )
        .await
        .0,
        204
    );
    let read = api.get(&path).await;
    assert_eq!(
        STANDARD
            .decode(read["data_base64"].as_str().unwrap())
            .unwrap(),
        bytes
    );
    assert_eq!(api.request("DELETE", &path, "", None, true).await.0, 204);

    let retained = if postgres::enabled() {
        Some(postgres::capture(&api, &sandbox).await)
    } else {
        None
    };
    let command = api
        .json(
            "POST",
            &format!("{sandbox}/commands"),
            202,
            Some(json!({"argv":["python3","-c",COMMAND],"timeout_seconds":20})),
        )
        .await;
    let execution = command["id"].as_str().unwrap();
    let route = format!("/v1/executions/{execution}");
    api.wait_field(&route, "state", "running", 20).await;
    if postgres::enabled() {
        postgres::stop_session(node, executable, &first_worker).await;
    } else {
        let stopped = stop_worker(node, executable, "-KILL").await;
        assert_eq!(stopped, first_worker);
    }
    let restarted = start_worker(node, &api, executable).await;
    assert_ne!(first_worker, restarted);
    let result = api.wait_field(&route, "state", "failed", 35).await;
    assert_eq!(result["exit_code"], 7);
    assert_eq!(result["cleanup"], "complete");
    assert_eq!(
        fixture.pods.get(&name).await.unwrap().uid().as_deref(),
        Some(uid.as_str())
    );
    assert_eq!(
        fixture
            .allocations
            .get(&name)
            .await
            .unwrap()
            .uid()
            .as_deref(),
        Some(allocation_uid.as_str())
    );
    let once = api.get(&format!("{files}?path=once.txt")).await;
    assert_eq!(
        STANDARD
            .decode(once["data_base64"].as_str().unwrap())
            .unwrap(),
        b"x"
    );
    let events_path = format!("{route}/events");
    let events = api.events(&events_path).await;
    let output = |kind| {
        events
            .iter()
            .filter(|event| event["kind"] == kind)
            .flat_map(|event| {
                STANDARD
                    .decode(event["data"]["data"].as_str().unwrap())
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(output("stdout"), [0, 255, 10]);
    assert_eq!(output("stderr"), b"gateway-stderr");
    assert_eq!(
        events
            .iter()
            .filter(|event| event["kind"] == "completed")
            .count(),
        1
    );
    let first = events[0]["sequence"].as_u64().unwrap();
    assert_eq!(
        api.events(&format!("{events_path}?after={first}")).await,
        events[1..]
    );
    let stopped = api.json("DELETE", &sandbox, 202, None).await;
    api.wait_field(
        &format!("/v1/operations/{}", stopped["id"].as_str().unwrap()),
        "state",
        "succeeded",
        35,
    )
    .await;
    assert_eq!(api.get(&sandbox).await["cleanup"], "complete");
    assert!(fixture.pods.get_opt(&name).await.unwrap().is_none());
    assert!(fixture.allocations.get_opt(&name).await.unwrap().is_none());
    if let Some(artifact) = &retained {
        postgres::verify_and_collect(&api, artifact).await;
        postgres::no_sqlite(node).await;
    }

    let expiry = api.create(image, 256, 35).await;
    let (expiring, expiry_id, expiry_op) = identifiers(&expiry);
    api.wait_field(
        &format!("/v1/operations/{expiry_op}"),
        "state",
        "succeeded",
        20,
    )
    .await;
    let expiry_name = allocation_name(expiry_id);
    let expired_uid = fixture.pods.get(&expiry_name).await.unwrap().uid().unwrap();
    let expired = api.wait_field(&expiring, "cleanup", "complete", 65).await;
    assert_eq!(expired["state"], "terminated");
    assert!(fixture.pods.get_opt(&expiry_name).await.unwrap().is_none());
    assert!(
        fixture
            .allocations
            .get_opt(&expiry_name)
            .await
            .unwrap()
            .is_none()
    );
    if let Ok(cli) = env::var("GH_KIND_BATCH_CLI") {
        assert_eq!(cli, "/usr/local/bin/goldenhoop");
        Box::pin(batch::verify(node, fixture, &api, executable, &cli, image)).await;
    }
    if env::var("GH_KIND_WARM_POOL").as_deref() == Ok("1") {
        Box::pin(pool::verify(node, fixture, &api, executable, image)).await;
    }
    stop_worker(node, executable, "-INT").await;
    println!(
        "goldenhoop-kubernetes-public-gateway={}",
        json!({
            "sandbox_id":sandbox_id, "pod_uid":uid, "allocation_uid":allocation_uid,
            "bootstrap_canary_collected_before_availability":true,
            "public_auth_required":true, "fixed_task_limit_rejected_before_reservation":true,
            "rejected_sandbox_id":rejected_id, "runtime":"kubernetes-gvisor",
            "files_roundtrip_bytes":bytes.len(), "command_exit_code":7,
            "stdout_base64":STANDARD.encode(output("stdout")), "stderr_base64":STANDARD.encode(output("stderr")),
            "worker_restart_kept_original_and_no_command_replay":true, "execution_id":execution,
            "event_resume_matches_original_history":true, "public_delete_collected_original":true,
            "ttl_sandbox_id":expiry_id, "ttl_pod_uid":expired_uid, "ttl_collected_original":true,
            "metadata_backend":if postgres::enabled() {"postgres"} else {"sqlite"},
            "postgres_session_loss":retained.is_some(),
            "s3_artifact_recovered_and_collected":retained.is_some()
        })
    );
}

async fn start_worker(node: &FixtureNode<'_>, api: &Gateway<'_>, executable: &str) -> String {
    let pid = format!("{ROOT}/gateway-worker.pid");
    let log = format!("{ROOT}/gateway-worker.log");
    let (flag, path) = postgres::options();
    let output = tokio::process::Command::new("docker")
        .args([
            "exec",
            "-d",
            node.node,
            "sh",
            "-ec",
            r#"umask 077; pid=$1; log=$2; pg=$3; shift 3
if test -n "$pg"; then
    cd "$pg"
    export GOLDENHOOP_ARTIFACT_BACKEND=s3 GOLDENHOOP_ARTIFACT_ENDPOINT=http://127.0.0.1:9000
    export GOLDENHOOP_ARTIFACT_BUCKET="$(cat artifact-bucket)"
    export GOLDENHOOP_ARTIFACT_ACCESS_KEY="$(cat artifact-access)"
    export GOLDENHOOP_ARTIFACT_SECRET_KEY="$(cat artifact-secret)"
fi
echo "$$" > "$pid"
exec "$@" > "$log" 2>&1"#,
            "fixture",
            &pid,
            &log,
            if postgres::enabled() { PUBLIC_ROOT } else { "" },
            executable,
            flag,
            path,
            "worker",
            "--runtime",
            "kubernetes",
            "--kubernetes-config",
            &format!("{ROOT}/gateway.json"),
        ])
        .output()
        .await
        .unwrap();
    assert!(output.status.success());
    let started = timeout(Duration::from_secs(75), async {
        loop {
            let owned = node_output(
                node.node,
                &[
                    "sh",
                    "-ec",
                    r#"pid=$(cat "$1")
if test ! -d "/proc/$pid" && test -f "$3"; then tail -n 20 "$3" >&2; exit 2; fi
test "$(readlink "/proc/$pid/exe")" = "$2"
grep -q 'worker_started' "$3"
printf '%s' "$pid""#,
                    "fixture",
                    &pid,
                    executable,
                    &log,
                ],
                None,
            )
            .await;
            assert_ne!(
                owned.status.code(),
                Some(2),
                "gateway worker exited during startup: {}",
                String::from_utf8_lossy(&owned.stderr)
            );
            let (status, profiles) = api.request("GET", "/v1/profiles", "", None, true).await;
            if owned.status.success()
                && status == 200
                && let Ok(profiles) = serde_json::from_str::<Vec<Value>>(&profiles)
            {
                assert_eq!(profiles.len(), 1);
                assert_eq!(profiles[0]["id"], PROFILE);
                assert_eq!(profiles[0]["placement"], "kubernetes");
                if profiles[0]["availability"] == "available" {
                    let caps = profiles[0]["capabilities"].as_array().unwrap();
                    assert!(caps.contains(&json!("commands")) && caps.contains(&json!("files")));
                    if postgres::enabled() {
                        assert!(caps.contains(&json!("artifacts")));
                        node.run(
                            &["grep", "-Fq", r#""metadata_backend":"postgres""#, &log],
                            None,
                        )
                        .await;
                    }
                    return String::from_utf8(owned.stdout).unwrap();
                }
            }
            sleep(Duration::from_millis(300)).await;
        }
    })
    .await;
    match started {
        Ok(pid) => pid,
        Err(_) => {
            let diagnostics = node_output(node.node, &["tail", "-40", &log], None).await;
            panic!(
                "Kubernetes profile did not become available: {}",
                String::from_utf8_lossy(&diagnostics.stdout)
            );
        }
    }
}

async fn stop_worker(node: &FixtureNode<'_>, executable: &str, signal: &str) -> String {
    let output = node.run(&["sh","-ec",
        "pid=$(cat \"$1\"); test \"$(readlink /proc/$pid/exe)\" = \"$2\"; kill \"$3\" \"$pid\"; i=0; while test -d \"/proc/$pid\"; do i=$((i+1)); test \"$i\" -lt 200; sleep 0.1; done; rm -- \"$1\"; printf '%s' \"$pid\"",
        "fixture", &format!("{ROOT}/gateway-worker.pid"), executable, signal], None).await;
    String::from_utf8(output.stdout).unwrap()
}

fn identifiers(created: &Value) -> (String, &str, &str) {
    let id = created["sandbox"]["id"].as_str().unwrap();
    (
        format!("/v1/sandboxes/{id}"),
        id,
        created["operation"]["id"].as_str().unwrap(),
    )
}

fn allocation_name(id: &str) -> String {
    format!("ghp-{}", Uuid::parse_str(id).unwrap().simple())
}

async fn invoke_cli(node: &FixtureNode<'_>, cli: &str, group: &str, args: &[&str]) -> Value {
    let mut command = vec![
        "sh",
        "-ec",
        "f=$1; shift; export GOLDENHOOP_API_TOKEN=\"$(tr -d '\r\n' < \"$f\")\"; exec \"$@\"",
        "fixture",
        TOKEN,
        cli,
        "--endpoint",
        HTTP,
        group,
    ];
    command.extend_from_slice(args);
    let output = node.run(&command, None).await;
    serde_json::from_slice(&output.stdout).unwrap()
}

struct Gateway<'a>(&'a FixtureNode<'a>);

impl Gateway<'_> {
    async fn create(&self, image: &str, pids: u32, ttl: u32) -> Value {
        self.json(
            "POST",
            "/v1/sandboxes",
            202,
            Some(json!({
                "profile":PROFILE,"image":image,"ttl_seconds":ttl,
                "resources":{"cpu_millis":250,"memory_bytes":402653184,"pids":pids},
                "required_capabilities":["commands","files"]
            })),
        )
        .await
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        key: &str,
        body: Option<Value>,
        auth: bool,
    ) -> (u16, String) {
        assert!(path.starts_with("/v1/"));
        let request = body.map(|value| serde_json::to_vec(&value).unwrap());
        let args = [
            "sh",
            "-ec",
            r#"address=$1; method=$2; token_file=$3; key=$4; auth=$5; data=$6
set -- --silent --show-error --noproxy '*' --max-time 24 --request "$method" --write-out '\n%{http_code}'
if test "$auth" = yes; then set -- "$@" -H "Authorization: Bearer $(tr -d '\r\n' < "$token_file")"; fi
if test -n "$key"; then set -- "$@" -H "Idempotency-Key: $key"; fi
if test "$data" = yes; then set -- "$@" -H 'Content-Type: application/json' --data-binary @-; fi
exec curl "$@" "$address""#,
            "fixture",
            &format!("{HTTP}{path}"),
            method,
            TOKEN,
            key,
            if auth { "yes" } else { "no" },
            if request.is_some() { "yes" } else { "no" },
        ];
        let output = self.0.run(&args, request.as_deref()).await;
        let decoded = String::from_utf8(output.stdout).unwrap();
        let (body, code) = decoded.rsplit_once('\n').unwrap();
        (code.parse().unwrap(), body.into())
    }

    async fn json(&self, method: &str, path: &str, expected: u16, body: Option<Value>) -> Value {
        let (status, reply) = self
            .request(method, path, &Uuid::new_v4().to_string(), body, true)
            .await;
        assert_eq!(status, expected, "{method} {path}: {reply}");
        serde_json::from_str(&reply).unwrap()
    }

    async fn get(&self, path: &str) -> Value {
        self.json("GET", path, 200, None).await
    }

    async fn wait_field(&self, path: &str, field: &str, expected: &str, seconds: u64) -> Value {
        timeout(Duration::from_secs(seconds), async {
            loop {
                let value = self.get(path).await;
                if value[field] == expected {
                    return value;
                }
                if field == "state" && value[field] == "failed" {
                    panic!("{path} failed while waiting for {expected}: {value}");
                }
                sleep(Duration::from_millis(300)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{path} did not reach {field}={expected}"))
    }

    async fn events(&self, path: &str) -> Vec<Value> {
        let (status, body) = self.request("GET", path, "", None, true).await;
        assert_eq!(status, 200);
        body.lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}
