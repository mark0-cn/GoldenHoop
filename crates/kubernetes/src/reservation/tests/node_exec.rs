use std::process::{Output, Stdio};

use serde_json::Value;
use tokio::io::AsyncWriteExt;

use super::*;
use crate::{node_reader_identity, node_reader_rbac};

const CONFIG: &str = "/run/goldenhoop-fixture-exec-kubeconfig.json";

pub(super) async fn verify(
    admin: &Config,
    scope: &Scope,
    node: &str,
    name: &str,
    uid: &str,
    binary: &str,
    fixture: &Fixture,
) -> Value {
    let server = node_output(
        node,
        &[
            "kubectl",
            "--kubeconfig",
            "/etc/kubernetes/admin.conf",
            "config",
            "view",
            "--minify",
            "-o",
            "jsonpath={.clusters[0].cluster.server}",
        ],
        None,
    )
    .await;
    assert!(server.status.success());
    let url = str::from_utf8(&server.stdout).unwrap().trim();
    assert!(url.starts_with("https://"));
    let identity = node_reader_identity(scope);
    let token =
        operator::install_token(admin, scope, &identity, &node_reader_rbac(scope).unwrap()).await;
    let credentials = serde_json::to_vec(&json!({
        "apiVersion": "v1", "kind": "Config", "current-context": "fixture",
        "clusters": [{"name":"local", "cluster":{"server":url, "certificate-authority":"/etc/kubernetes/pki/ca.crt"}}],
        "users":[{"name":"reader", "user":{"token":token}}],
        "contexts":[{"name":"fixture", "context":{"cluster":"local", "user":"reader"}}],
    })).unwrap();
    let wrote = node_output(node, &["sh", "-ec", "umask 077; test ! -e /run/goldenhoop-fixture-exec-kubeconfig.json; cat > /run/goldenhoop-fixture-exec-kubeconfig.json"],
        Some(&credentials)).await;
    assert!(
        wrote.status.success(),
        "could not install fixture credential in the trusted control node"
    );

    timeout(Duration::from_secs(8), async {
        loop {
            let allowed = node_output(
                node,
                &[
                    "kubectl",
                    "--kubeconfig",
                    CONFIG,
                    "auth",
                    "can-i",
                    "get",
                    "pods",
                    "-n",
                    &scope.namespace,
                ],
                None,
            )
            .await;
            if allowed.status.success() && allowed.stdout.strip_suffix(b"\n") == Some(b"yes") {
                break;
            }
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .unwrap();
    for (verb, resource, tail) in [
        ("create", "pods", Some("--subresource=exec")),
        ("patch", "pods", None),
        ("get", "secrets", None),
    ] {
        let mut args = vec![
            "kubectl",
            "--kubeconfig",
            CONFIG,
            "auth",
            "can-i",
            verb,
            resource,
            "-n",
            &scope.namespace,
        ];
        args.extend(tail);
        let denied = node_output(node, &args, None).await;
        assert!(!denied.status.success() && str::from_utf8(&denied.stdout).unwrap().trim() == "no");
    }

    let scope = serde_json::to_vec(scope).unwrap();
    let command = NodeFixture {
        binary,
        node,
        name,
        scope: &scope,
    };
    let no = Uuid::new_v4().to_string();
    let foreign = command.run(&no, "3", "raise SystemExit(42)").await;
    assert!(!foreign.status.success() && foreign.stdout.is_empty());
    assert!(String::from_utf8_lossy(&foreign.stderr).contains("OriginalUnavailable"));

    let first = expect_exit(
        command
            .run(
                uid,
                "4",
                "import os; assert os.geteuid()==65532; os.write(1,b'first')",
            )
            .await,
    );
    assert_eq!(first["podUid"], uid);
    assert_eq!(first["exitCode"], 0);
    assert_eq!(first["stdoutBase64"], "Zmlyc3Q=");
    assert_eq!(first["stderrBase64"], "");
    let second = expect_exit(command.run(uid, "4", "import os; assert os.geteuid()==65532; os.write(1,bytes([0,255])); os.write(2,b'stderr'); raise SystemExit(7)").await);
    assert_eq!(second["podUid"], uid);
    assert_eq!(second["exitCode"], 7);
    assert_eq!(second["stdoutBase64"], "AP8=");
    assert_eq!(second["stderrBase64"], "c3RkZXJy");
    let oversized = command
        .run(
            uid,
            "4",
            "import sys; sys.stdout.buffer.write(b'x' * 1048577)",
        )
        .await;
    assert!(!oversized.status.success() && oversized.stdout.is_empty());
    assert!(String::from_utf8_lossy(&oversized.stderr).contains("OutputLimit"));
    let lost = command.run(uid, "1", "import time; time.sleep(4)").await;
    assert!(!lost.status.success() && lost.stdout.is_empty());
    assert!(String::from_utf8_lossy(&lost.stderr).contains("Unconfirmed"));
    let route = match env::var("GH_KIND_NODE_ROUTE_BINARY") {
        Ok(binary) => Some(
            Box::pin(super::node_route::verify(
                &binary,
                node,
                name,
                uid,
                &scope,
                &credentials,
                fixture,
            ))
            .await,
        ),
        Err(env::VarError::NotPresent) => None,
        Err(error) => panic!("invalid route fixture binary path: {error}"),
    };
    assert!(
        node_output(node, &["rm", "--", CONFIG], None)
            .await
            .status
            .success()
    );
    assert!(
        node_output(node, &["test", "!", "-e", CONFIG], None)
            .await
            .status
            .success()
    );

    json!({"uid": uid, "success":first, "nonzero":second,
        "foreign_uid_refused":true, "timeout_unconfirmed":true, "oversized_result_refused":true,
        "reader_cannot_patch_pods_read_secrets_or_use_pod_exec": true,
        "temporary_reader_kubeconfig_removed": true, "routed_execution": route })
}

struct NodeFixture<'a> {
    binary: &'a str,
    node: &'a str,
    name: &'a str,
    scope: &'a [u8],
}

impl NodeFixture<'_> {
    async fn run(&self, uid: &str, budget: &str, script: &str) -> Output {
        node_output(
            self.node,
            &[
                self.binary,
                "--kubeconfig",
                CONFIG,
                "--scope",
                "-",
                "--node",
                self.node,
                "--allocation",
                self.name,
                "--pod-uid",
                uid,
                "--timeout-seconds",
                budget,
                "--",
                "python3",
                "-c",
                script,
            ],
            Some(self.scope),
        )
        .await
    }
}

fn expect_exit(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

pub(super) async fn node_output(node: &str, args: &[&str], stdin: Option<&[u8]>) -> Output {
    timeout(Duration::from_secs(17), async {
        let mut child = tokio::process::Command::new("docker")
            .kill_on_drop(true)
            .args(["exec", "-i", node])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        if let Some(stdin) = stdin {
            input.write_all(stdin).await.unwrap();
        }
        drop(input);
        child.wait_with_output().await.unwrap()
    })
    .await
    .expect("trusted fixture node command expired")
}
