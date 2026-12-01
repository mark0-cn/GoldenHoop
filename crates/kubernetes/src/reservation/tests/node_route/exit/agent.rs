use base64::{Engine, engine::general_purpose::STANDARD};
use goldenhoop_protocol::{
    AgentReply, AgentRequest, AgentResponse, CleanupState, CommandSpec, EventKind, ExecutionState,
};

use super::*;

const TASK: &str = r#"
import os, pathlib, socket, time
assert (os.geteuid(), os.getegid()) == (1000, 1000)
assert not pathlib.Path('/var/run/secrets/kubernetes.io/serviceaccount/token').exists()
with open('/proc/net/dev') as interfaces:
    assert [s.split(':', 1)[0].strip() for s in interfaces.read().splitlines()[2:]] == ['lo']
with socket.socket(socket.AF_UNIX) as stream:
    try:
        stream.connect('/run/goldenhoop/agent.sock')
    except PermissionError:
        pass
    else:
        raise AssertionError('untrusted task reached the agent socket')
time.sleep(0.5)
os.write(1, bytes([0, 255, 10]))
os.write(2, b'routed-agent-stderr')
raise SystemExit(7)
"#;

pub(super) async fn verify(
    worker: &FixtureNode<'_>,
    name: &str,
    uid: &str,
    native: &Value,
    task_limit: Option<u32>,
) {
    let client = Client { worker, name, uid };
    let version = match client.rpc(&AgentRequest::Ping).await.into_result().unwrap() {
        AgentResponse::Pong { version } => version,
        other => panic!("expected the actual agent protocol: {other:?}"),
    };
    assert_eq!(version, goldenhoop_protocol::AGENT_WIRE_ID);
    if let Some(tasks) = task_limit {
        let pid = native["info"]["pid"].as_u64().unwrap().to_string();
        let sandbox = native["info"]["sandboxID"].as_str().unwrap();
        let suffix = format!(
            "kubepods-pod{}.slice/cri-containerd-{sandbox}.scope",
            uid.replace('-', "_")
        );
        let script = r#"
path=$(sed -n 's/^0:://p' "/proc/$1/cgroup")
case "$path" in /*"$2") ;; *) exit 1 ;; esac
dir="/sys/fs/cgroup${path%/*}"
test "$(cat "$dir/pids.max")" = "$3"
test "$(cat "$dir/cpu.max")" = "25000 100000"
test "$(cat "$dir/memory.max")" = "402653184"
printf '%s\n' "$4" > "$dir/pids.max"
test "$(cat "$dir/pids.max")" = "$4"
"#;
        let original = tasks.to_string();
        let wider = (tasks + 1).to_string();
        worker
            .run(
                &[
                    "sh", "-ec", script, "fixture", &pid, &suffix, &original, &wider,
                ],
                None,
            )
            .await;
        let denied = client
            .request(
                "agent-rpc",
                uid,
                "controller",
                &[],
                Some(&AgentRequest::Ping),
            )
            .await;
        worker
            .run(
                &[
                    "sh", "-ec", script, "fixture", &pid, &suffix, &wider, &original,
                ],
                None,
            )
            .await;
        refused(denied, &["Denied"]);
        assert!(matches!(
            client.rpc(&AgentRequest::Ping).await,
            AgentReply::Success(AgentResponse::Pong { .. })
        ));
        println!(
            "goldenhoop-agent-host-budget={}",
            json!({
                "pod_uid":uid, "host_tasks":tasks, "cpu_millis":250, "memory_mib":384,
                "widened_tasks":tasks+1, "widened_binding_denied":true, "restored_binding_available":true,
            })
        );
    }
    refused(
        client
            .request(
                "agent-rpc",
                &Uuid::new_v4().to_string(),
                "controller",
                &[],
                Some(&AgentRequest::Ping),
            )
            .await,
        &["Placement"],
    );
    refused(
        client
            .request("agent-rpc", uid, "foreign", &[], Some(&AgentRequest::Ping))
            .await,
        &["Denied"],
    );
    refused(
        client
            .request("exec", uid, "controller", &["--", "/usr/bin/id"], None)
            .await,
        &["Denied"],
    );
    let binary: Vec<_> = (0..196_608).map(|i| (i % 251) as u8).collect();
    let path = "cri-agent-rpc.bin".to_owned();
    let put = AgentRequest::WriteFile {
        path: path.clone(),
        data_base64: STANDARD.encode(&binary),
    };
    assert!(matches!(
        client.rpc(&put).await,
        AgentReply::Success(AgentResponse::Ok)
    ));
    assert!(matches!(
        client.rpc(&AgentRequest::ReadFile{ path: path.clone(), max_bytes: 1024 }).await,
        AgentReply::Error(error) if error.code == goldenhoop_protocol::ErrorCode::QuotaExceeded
    ));
    let AgentReply::Success(AgentResponse::File { data_base64 }) = client
        .rpc(&AgentRequest::ReadFile {
            path: path.clone(),
            max_bytes: binary.len() as u64,
        })
        .await
    else {
        panic!("agent did not return its file")
    };
    assert_eq!(STANDARD.decode(data_base64).unwrap(), binary);
    assert!(matches!(
        client.rpc(&AgentRequest::RemoveFile { path }).await,
        AgentReply::Success(AgentResponse::Ok)
    ));

    let id = Uuid::new_v4();
    let command = CommandSpec::new(["python3", "-c", TASK]);
    let start = client.rpc(&AgentRequest::Start { id, command }).await;
    assert!(
        matches!(start, AgentReply::Success(AgentResponse::Execution(record)) if record.id == id)
    );
    let record = timeout(Duration::from_secs(10), async {
        loop {
            let AgentResponse::Execution(record) = client
                .rpc(&AgentRequest::Inspect { id })
                .await
                .into_result()
                .unwrap()
            else {
                panic!("agent did not retain its execution");
            };
            if record.state.is_terminal() {
                return record;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the original command did not finish");
    assert_eq!(record.state, ExecutionState::Failed);
    assert_eq!(record.exit_code, Some(7));
    assert_eq!(record.cleanup, CleanupState::Complete);
    let AgentResponse::Events(events) = client
        .rpc(&AgentRequest::Events { id, after: 0 })
        .await
        .into_result()
        .unwrap()
    else {
        panic!("agent did not retain its events");
    };
    let output = |kind| {
        events
            .iter()
            .filter(|e| e.kind == kind)
            .flat_map(|event| {
                STANDARD
                    .decode(event.data["data"].as_str().unwrap())
                    .unwrap()
            })
            .collect::<Vec<u8>>()
    };
    assert_eq!(output(EventKind::Stdout), [0, 255, 10]);
    assert_eq!(output(EventKind::Stderr), b"routed-agent-stderr");
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == EventKind::Completed)
            .count(),
        1
    );
    println!(
        "goldenhoop-agent-stream={}",
        json!({
            "agent_version":version, "original_pod_uid":uid, "execution_id":id, "confirmed_command_exit":7,
            "stdout_base64": STANDARD.encode(output(EventKind::Stdout)),
            "stderr_base64": STANDARD.encode(output(EventKind::Stderr)),
            "multi_frame_file_roundtrip_bytes":binary.len(),
            "command_uid":1000, "agent_socket_denied_to_workload":true, "no_workload_api_credentials":true, "loopback_only":true,
            "typed_agent_error_received":true, "raw_supervisor_exec_denied":true,
            "foreign_uid_and_unregistered_certificate_refused":true, "command_cleanup_complete":true,
        })
    );
}

pub(super) struct Client<'a> {
    pub(super) worker: &'a FixtureNode<'a>,
    pub(super) name: &'a str,
    pub(super) uid: &'a str,
}

impl Client<'_> {
    async fn request(
        &self,
        action: &str,
        uid: &str,
        identity: &str,
        tail: &[&str],
        input: Option<&AgentRequest>,
    ) -> std::process::Output {
        let scope = format!("{ROOT}/scope.json");
        let reader = format!("{DIR}/reader.json");
        let routes = format!("{ROOT}/client-routes.json");
        let ca = format!("{ROOT}/node-ca.pem");
        let cert = format!("{ROOT}/{identity}.pem");
        let key = format!("{ROOT}/{identity}.key");
        let mut args = vec![
            self.worker.binary,
            "--scope",
            &scope,
            "--kubeconfig",
            &reader,
            action,
            "--routes",
            &routes,
            "--node-ca",
            &ca,
            "--certificate",
            &cert,
            "--key",
            &key,
            "--allocation",
            self.name,
            "--pod-uid",
            uid,
        ];
        args.extend_from_slice(tail);
        let input = input.map(|input| serde_json::to_vec(input).unwrap());
        node_output(self.worker.node, &args, input.as_deref()).await
    }

    pub(super) async fn rpc(&self, input: &AgentRequest) -> AgentReply {
        let output = self
            .request("agent-rpc", self.uid, "controller", &[], Some(input))
            .await;
        assert!(
            output.status.success(),
            "agent route failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}
