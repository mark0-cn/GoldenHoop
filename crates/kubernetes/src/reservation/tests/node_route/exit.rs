use k8s_openapi::api::admissionregistration::v1::{
    ValidatingAdmissionPolicy, ValidatingAdmissionPolicyBinding,
};
use kube::config::AuthInfo;

use super::*;
use crate::{
    ControlReservations, ReservationRequest, control::RECEIPT_HOLD, control_admission,
    control_identity, control_rbac, node_reader_identity, node_reader_rbac, operator_identity,
    operator_rbac, reservation::termination::terminal_receipt,
};

const ROOT: &str = "/run/goldenhoop-fixture-exit";
const ADMIN: &str = "/etc/kubernetes/admin.conf";
mod agent;
mod gateway;
#[cfg(feature = "postgres")]
mod mount;

fn fixture_node() -> String {
    let context = env::var("GH_KIND_FIXTURE_CONTEXT").unwrap();
    let cluster = context.strip_prefix("kind-gh-m5-res-").unwrap();
    assert!(
        !cluster.is_empty()
            && cluster
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
    );
    format!("gh-m5-res-{cluster}-control-plane")
}

fn using_bundle() -> bool {
    env::var_os("GH_KIND_INSTALLATION_BUNDLE").is_some()
}

async fn apply_bundle(node: &FixtureNode<'_>, manifest: &[u8]) {
    node.run(
        &[
            "kubectl",
            "--kubeconfig",
            ADMIN,
            "apply",
            "--server-side",
            "--field-manager=goldenhoop-package-fixture",
            "-f",
            "-",
        ],
        Some(manifest),
    )
    .await;
}

pub(in crate::reservation::tests) async fn install_bundled_crd() -> Option<String> {
    if !using_bundle() {
        return None;
    }
    assert!(env::var_os("GH_KIND_GATEWAY_BINARY").is_some());
    let executable = env::var("GH_KIND_EXIT_OPERATOR_BINARY").unwrap();
    assert_eq!(executable, "/usr/local/bin/goldenhoop-kube-operator");
    let node = fixture_node();
    let operator = FixtureNode {
        node: &node,
        binary: &executable,
    };
    let output = operator.run(&[&executable, "crd"], None).await;
    let crd: CustomResourceDefinition = serde_json::from_slice(&output.stdout).unwrap();
    let name = crd.name_any();
    assert_eq!(name, allocation_crd().name_any());
    apply_bundle(&operator, &output.stdout).await;
    Some(name)
}

async fn install_bundled_scope(node: &FixtureNode<'_>, executable: &str, scope: &Scope) {
    if let Some(script) = env::var_os("GH_KIND_GVISOR_WIZARD") {
        use std::process::Stdio;
        use tokio::io::AsyncWriteExt;
        // The real guest fixture supplies the original scope/UID, rather than
        // letting the installer or a second fixture invent another installation.
        let mut command = tokio::process::Command::new("python3");
        command.args(["-B", "tests/kubernetes_bundle.py", "--gvisor-wizard"]);
        command.arg(script);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("host wizard collector");
        let mut input = child.stdin.take().unwrap();
        input
            .write_all(&serde_json::to_vec(scope).unwrap())
            .await
            .unwrap();
        drop(input);
        let output = child.wait_with_output().await.unwrap();
        assert!(output.status.success(), "packaged gVisor wizard failed");
        let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(receipt["namespace_uid"], scope.namespace_uid);
        assert_eq!(receipt["scope_verified"], true);
        println!("goldenhoop-kubernetes-public-installation={receipt}");
        return;
    }

    let context = node
        .run(
            &[
                "kubectl",
                "--kubeconfig",
                ADMIN,
                "config",
                "current-context",
            ],
            None,
        )
        .await;
    let result = node
        .run(
            &[
                executable,
                "installation-manifests",
                "--profile",
                "pod",
                "--scope",
                &format!("{ROOT}/scope.json"),
                "--kubeconfig",
                ADMIN,
                "--context",
                str::from_utf8(&context.stdout).unwrap().trim(),
            ],
            None,
        )
        .await;
    let items: Value = serde_json::from_slice(&result.stdout).unwrap();
    let items = items["items"].as_array().unwrap();
    assert!(items.iter().all(|item| item["kind"] != "Secret"));
    apply_bundle(node, &result.stdout).await;
    println!(
        "goldenhoop-kubernetes-public-installation={}",
        json!({
            "operator_rendered_and_applied": true,
            "namespace_uid": scope.namespace_uid,
            "manifest_sha256": format!("{:x}", Sha256::digest(&result.stdout)),
            "applied_objects": items.len(),
        })
    );
}

pub(in crate::reservation::tests) async fn verify(admin: Config, fixture: &Fixture, image: &str) {
    let scope = &fixture.scope;
    let supervised_agent = scope.agent_image.is_some();
    let node = fixture_node();
    let worker_binary = env::var("GH_KIND_NODE_ROUTE_BINARY").unwrap();
    let operator_binary = env::var("GH_KIND_EXIT_OPERATOR_BINARY").unwrap();
    assert_eq!(worker_binary, "/usr/local/bin/goldenhoop-kube-node-route");
    assert_eq!(operator_binary, "/usr/local/bin/goldenhoop-kube-operator");
    let worker = FixtureNode {
        node: &node,
        binary: &worker_binary,
    };
    let client = Client::try_from(admin.clone()).unwrap();
    let installed = using_bundle();
    worker.run(&["mkdir", "-m", "700", ROOT], None).await;
    let scoped = serde_json::to_vec(scope).unwrap();
    put(&worker, "scope.json", &scoped).await;
    if installed {
        install_bundled_scope(&worker, &operator_binary, scope).await;
    } else {
        admission::install(client.clone(), scope).await;
        let policy = control_admission(scope).unwrap();
        Api::<ValidatingAdmissionPolicy>::all(client.clone())
            .create(
                &PostParams::default(),
                &serde_json::from_value(policy["items"][0].clone()).unwrap(),
            )
            .await
            .unwrap();
        Api::<ValidatingAdmissionPolicyBinding>::all(client.clone())
            .create(
                &PostParams::default(),
                &serde_json::from_value(policy["items"][1].clone()).unwrap(),
            )
            .await
            .unwrap();
        let net = crate::operator_network_policy(scope).unwrap();
        Api::<k8s_openapi::api::networking::v1::NetworkPolicy>::namespaced(
            client.clone(),
            &scope.namespace,
        )
        .create(&PostParams::default(), &net)
        .await
        .unwrap();
    }

    let api_endpoint = worker
        .run(
            &[
                "kubectl",
                "--kubeconfig",
                ADMIN,
                "config",
                "view",
                "--minify",
                "-o",
                "jsonpath={.clusters[0].cluster.server}",
            ],
            None,
        )
        .await;
    let api_endpoint = str::from_utf8(&api_endpoint.stdout).unwrap().trim();
    assert!(api_endpoint.starts_with("https://"));
    let kubeconfig = |token: String| {
        serde_json::to_vec(&json!({
        "apiVersion": "v1", "kind": "Config", "current-context": "fixture",
        "clusters": [{"name":"local", "cluster":{"server":api_endpoint, "certificate-authority":"/etc/kubernetes/pki/ca.crt"}}],
        "users":[{"name":"account", "user":{"token":token}}],
        "contexts":[{"name":"fixture", "context":{"cluster":"local", "user":"account"}}],
    })).unwrap()
    };
    let accounts = Api::<ServiceAccount>::namespaced(client, &scope.namespace);
    let mut tokens = Vec::new();
    for (identity, manifest) in [
        (operator_identity(scope), operator_rbac as fn(&Scope) -> _),
        (node_reader_identity(scope), node_reader_rbac),
        (control_identity(scope), control_rbac),
    ] {
        let token = if installed {
            operator::request_token(&accounts, &identity).await
        } else {
            operator::install_token(&admin, scope, &identity, &manifest(scope).unwrap()).await
        };
        tokens.push(token);
    }
    let [operator_token, node_token, control_token]: [String; 3] = tokens.try_into().unwrap();
    let mut writer_config = admin.clone();
    writer_config.auth_info = AuthInfo {
        token: Some(control_token.clone().into()),
        ..Default::default()
    };
    let control = ControlReservations::new(writer_config, scope.clone()).unwrap();
    let intent = control
        .prepare(ReservationRequest {
            sandbox_id: Uuid::new_v4(),
            generation: 1,
            expires_at: Utc::now() + TimeDelta::minutes(3),
            image: image.to_owned(),
            cpu_millis: 250,
            memory_mib: if supervised_agent { 384 } else { 128 },
            confirm_native_exit: true,
            supervised_agent,
            host_task_limit: std::env::var("GH_KIND_SUPERVISED_TASK_LIMIT")
                .ok()
                .map(|limit| limit.parse().unwrap()),
            volume_mounts: Vec::new(),
            gpu_count: None,
        })
        .unwrap();
    let name = intent.name();
    timeout(Duration::from_secs(12), async {
        while control.verify_submission(&intent).await.is_err() {
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .expect("control submission admission never became active");

    worker.run(&["mkdir", "-m", "700", DIR], None).await;
    let node_reader = kubeconfig(node_token);
    worker.put("scope.json", &scoped).await;
    worker.put("reader.json", &node_reader).await;
    let (nodes_ca, node_issuer) = issuer("native exit node CA");
    let (controllers_ca, controller_issuer) = issuer("native exit controller CA");
    let node_leaf = leaf(&node_issuer, TLS_NAME, ExtendedKeyUsagePurpose::ServerAuth);
    let controller = leaf(
        &controller_issuer,
        "native-exit.goldenhoop.test",
        ExtendedKeyUsagePurpose::ClientAuth,
    );
    let entries = json!([{"node":node,"address":format!("127.0.0.1:{PORT}"),"tlsName":TLS_NAME,"certificateSha256":node_leaf.pin}]);
    let client_routes = serde_json::to_vec(&entries).unwrap();
    let routes = serde_json::to_vec(&json!({
        "routes":entries,
        "nodeCa":format!("{ROOT}/node-ca.pem"),
        "certificate":format!("{ROOT}/controller.pem"),
        "key":format!("{ROOT}/controller.key"),
    }))
    .unwrap();
    for (file, data) in [
        ("routes.json", routes.as_slice()),
        ("client-routes.json", client_routes.as_slice()),
        ("node-ca.pem", nodes_ca.as_bytes()),
        ("controller.pem", controller.pem.as_bytes()),
        ("controller.key", controller.key.as_bytes()),
        ("operator.json", kubeconfig(operator_token).as_slice()),
    ] {
        put(&worker, file, data).await;
    }
    worker
        .start(&node_leaf, &controllers_ca, &controller.pin)
        .await;
    start_operator(&worker, &operator_binary).await;
    if scope.managed_volumes.is_some() && env::var_os("GH_KIND_GATEWAY_BINARY").is_none() {
        #[cfg(feature = "postgres")]
        {
            Box::pin(mount::verify(&worker, fixture, admin, control, image)).await;
            worker.stop().await;
            stop_operator(&worker, &operator_binary).await;
            worker.run(&["rm", "-r", "--", ROOT], None).await;
            worker.run(&["test", "!", "-e", ROOT], None).await;
            return;
        }
        #[cfg(not(feature = "postgres"))]
        panic!("native CSI mount fixture requires the postgres feature");
    }
    if let Ok(executable) = env::var("GH_KIND_GATEWAY_BINARY") {
        assert!(supervised_agent && intent.spec.host_task_limit == Some(256));
        put(&worker, "writer.json", &kubeconfig(control_token)).await;
        if let Some(storage) = &scope.managed_volumes {
            let volume_token = if installed {
                let identity = crate::volume_writer_identity(storage);
                operator::request_token(&accounts, &identity).await
            } else {
                install_volume_writer(&admin, scope).await
            };
            put(&worker, "volume-writer.json", &kubeconfig(volume_token)).await;
        }
        Box::pin(gateway::verify(&worker, fixture, &executable, image)).await;
        if env::var_os("GH_KIND_GVISOR_WIZARD").is_some() {
            // Original gateway worker has exited; original verified node route,
            // operator and metadata are still alive for the packaged supervisor.
            let (mut service_test, seconds) =
                if let Some(driver) = env::var_os("GH_KIND_GVISOR_MENU_DRIVER") {
                    let mut cmd = tokio::process::Command::new("python3");
                    cmd.arg("-B")
                        .arg(driver)
                        .args(["--overlap-node", worker.node]);
                    (cmd, 940)
                } else {
                    let mut cmd = tokio::process::Command::new("docker");
                    cmd.args([
                        "exec",
                        worker.node,
                        "python3",
                        "-I",
                        "/run/goldenhoop-gateway-contract/service-test.py",
                    ]);
                    (cmd, 660)
                };
            let obs = timeout(
                Duration::from_secs(seconds),
                service_test.kill_on_drop(true).output(),
            )
            .await
            .expect("service fixture expired")
            .expect("run service fixture");
            assert!(
                obs.status.success(),
                "service fixture: {}",
                String::from_utf8_lossy(&obs.stderr)
            );
            let seen: Value = serde_json::from_slice(&obs.stdout).unwrap();
            assert_eq!(seen["namespace_uid"], scope.namespace_uid);
            assert_eq!(seen["public_workload_probe"], "passed");
            println!("goldenhoop-kubernetes-public-installer-service={seen}");
        }
        worker.stop().await;
        stop_operator(&worker, &operator_binary).await;
        worker.run(&["rm", "-r", "--", ROOT], None).await;
        worker.run(&["test", "!", "-e", ROOT], None).await;
        return;
    }
    let initial = control.submit_once(&intent).await.unwrap();
    let running = timeout(Duration::from_secs(25), async {
        loop {
            if let Some(pod) = fixture.pods.get_opt(&name).await.unwrap() {
                let observed = control.observe(&intent, &initial.receipt).await.unwrap();
                if pod.status.as_ref().and_then(|s| s.phase.as_deref()) == Some("Running")
                    && observed.status.is_some_and(|status| {
                        status.phase == AllocationPhase::Released
                            && status.node_name.as_deref() == Some(&node)
                            && status.native_binding.is_some()
                    })
                {
                    break pod;
                }
            }
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .expect("held gVisor Pod did not run");
    let uid = running.uid().unwrap();
    assert!(running.finalizers().iter().any(|f| f == EXIT_FINALIZER));
    let container = running.status.unwrap().container_statuses.unwrap()[0]
        .container_id
        .clone()
        .unwrap();
    let container_id = container.strip_prefix("containerd://").unwrap();
    let original_native = activation::cri(&node, &["inspect", container_id]).await;
    assert_eq!(original_native["status"]["state"], "CONTAINER_RUNNING");
    let bound = control
        .observe(&intent, &initial.receipt)
        .await
        .unwrap()
        .status
        .unwrap()
        .native_binding
        .unwrap();
    assert_eq!(bound.pod_uid, uid);
    assert_eq!(bound.container_id, container_id);
    assert_eq!(bound.certificate_sha256, node_leaf.pin);
    if supervised_agent {
        let foreign = leaf(
            &controller_issuer,
            "unregistered.goldenhoop.test",
            ExtendedKeyUsagePurpose::ClientAuth,
        );
        put(&worker, "foreign.pem", foreign.pem.as_bytes()).await;
        put(&worker, "foreign.key", foreign.key.as_bytes()).await;
        Box::pin(agent::verify(
            &worker,
            &name,
            &uid,
            &original_native,
            intent.spec.host_task_limit,
        ))
        .await;
    }
    worker.stop().await;
    control
        .request_collection(&intent, &initial.receipt)
        .await
        .unwrap();
    let held = timeout(Duration::from_secs(25), async {
        loop {
            let pod = fixture.pods.get(&name).await.unwrap();
            if terminal_receipt(&pod, Some(&node)).is_some() {
                break pod;
            }
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .expect("kubelet did not report a terminating workload exit");
    assert_eq!(held.uid().as_deref(), Some(uid.as_str()));
    assert!(held.finalizers().iter().any(|f| f == EXIT_FINALIZER));
    let expected = terminal_receipt(&held, Some(&node)).unwrap();
    assert!(matches!(
        fixture.pods.patch(&name, &PatchParams { dry_run: true, ..PatchParams::default() },
            &Patch::Merge(json!({"metadata":{"finalizers":[]}}))).await,
        Err(kube::Error::Api(status)) if status.code == 403 && status.message.contains("native exit requires")
    ));
    stop_operator(&worker, &operator_binary).await;
    start_operator(&worker, &operator_binary).await;
    sleep(Duration::from_millis(1200)).await;
    let pending = control.observe(&intent, &initial.receipt).await.unwrap();
    assert!(pending.deletion_requested && !pending.pod_object_collected);
    let pending_status = pending.status.unwrap();
    assert_eq!(pending_status.native_binding.as_ref(), Some(&bound));
    assert!(pending_status.termination.is_none());
    assert!(
        control
            .acknowledge_api_collection(&intent, &initial.receipt)
            .await
            .is_err()
    );
    assert_eq!(
        fixture.pods.get(&name).await.unwrap().uid().as_deref(),
        Some(uid.as_str())
    );

    // Kubelet can GC the exited CRI record before the held Pod leaves the API.
    // Observe that particular cut before reconnecting the worker.
    let label = format!("io.kubernetes.pod.uid={uid}");
    timeout(Duration::from_secs(20), async {
        loop {
            let remaining =
                activation::cri(&node, &["ps", "-a", "--label", &label, "-o", "json"]).await;
            if !remaining["containers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["id"] == container_id)
            {
                break;
            }
            sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("kubelet did not collect the original CRI record");
    assert!(
        fixture
            .pods
            .get(&name)
            .await
            .unwrap()
            .finalizers()
            .iter()
            .any(|f| f == EXIT_FINALIZER)
    );
    worker.run(&["mkdir", "-m", "700", DIR], None).await;
    worker.put("scope.json", &scoped).await;
    worker.put("reader.json", &node_reader).await;
    worker
        .start(&node_leaf, &controllers_ca, &controller.pin)
        .await;
    let collected = timeout(Duration::from_secs(15), async {
        loop {
            let observed = control.observe(&intent, &initial.receipt).await.unwrap();
            if observed.pod_object_collected {
                break observed;
            }
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .expect("authenticated exit did not release the original Pod");
    let status = collected.status.unwrap();
    assert_eq!(status.native_binding.as_ref(), Some(&bound));
    assert_eq!(status.termination, Some(expected.clone()));
    assert_eq!(expected.exit.as_ref().unwrap().container_id, container_id);
    let code = expected.exit.as_ref().unwrap().exit_code;
    if supervised_agent {
        // The agent is PID 1; kubelet may force termination after its bounded grace.
        assert!(matches!(code, 0 | 137 | 143));
    } else {
        assert_eq!(code, 0);
    }
    assert!(fixture.pods.get_opt(&name).await.unwrap().is_none());
    assert_eq!(
        fixture.allocations.get(&name).await.unwrap().finalizers(),
        [RECEIPT_HOLD]
    );
    control
        .acknowledge_api_collection(&intent, &initial.receipt)
        .await
        .unwrap();
    assert!(fixture.allocations.get_opt(&name).await.unwrap().is_none());
    worker.stop().await;
    stop_operator(&worker, &operator_binary).await;
    worker.run(&["rm", "-r", "--", ROOT], None).await;
    worker.run(&["test", "!", "-e", ROOT], None).await;
    println!(
        "goldenhoop-native-exit={}",
        json!({
            "pod_uid": uid, "allocation_uid": initial.receipt.allocation_uid,
            "runtime": original_native["info"]["runtimeType"],
            "live_native_binding": bound,
            "native_record_reclaimed_before_worker_reconnected": true,
            "terminal_api_state_without_worker_retained": true,
            "operator_restart_without_worker_retained": true,
            "unauthorized_hold_removal_denied": true,
            "early_control_acknowledgement_denied":true,
            "receipt": expected, "pod_absent_before_ack": true,
            "acknowledged_allocation_absent": true,
            "owned_listeners_and_credentials_removed": true,
        })
    );
}

async fn install_volume_writer(admin: &Config, scope: &Scope) -> String {
    let storage = scope.managed_volumes.as_ref().unwrap();
    let client = Client::try_from(admin.clone()).unwrap();
    for item in crate::volume_admission(storage).unwrap()["items"]
        .as_array()
        .unwrap()
    {
        match item["kind"].as_str().unwrap() {
            "ValidatingAdmissionPolicy" => {
                Api::<ValidatingAdmissionPolicy>::all(client.clone())
                    .create(
                        &PostParams::default(),
                        &serde_json::from_value(item.clone()).unwrap(),
                    )
                    .await
                    .unwrap();
            }
            "ValidatingAdmissionPolicyBinding" => {
                Api::<ValidatingAdmissionPolicyBinding>::all(client.clone())
                    .create(
                        &PostParams::default(),
                        &serde_json::from_value(item.clone()).unwrap(),
                    )
                    .await
                    .unwrap();
            }
            other => panic!("unexpected fixture volume policy {other}"),
        }
    }
    operator::install_token(
        admin,
        scope,
        &crate::volume_writer_identity(storage),
        &crate::volume_writer_rbac(storage).unwrap(),
    )
    .await
}

async fn put(node: &FixtureNode<'_>, name: &str, data: &[u8]) {
    node.run(
        &[
            "sh",
            "-ec",
            "umask 077; set -C; cat > \"$1\"",
            "fixture",
            &format!("{ROOT}/{name}"),
        ],
        Some(data),
    )
    .await;
}

async fn start_operator(node: &FixtureNode<'_>, executable: &str) {
    let setup = format!(
        "umask 077; echo \"$$\" > {ROOT}/operator.pid; exec \"$@\" >> {ROOT}/operator.log 2>&1"
    );
    let start = tokio::process::Command::new("docker")
        .args([
            "exec",
            "-d",
            node.node,
            "sh",
            "-ec",
            &setup,
            "fixture",
            executable,
            "run",
            "--scope",
            &format!("{ROOT}/scope.json"),
            "--kubeconfig",
            &format!("{ROOT}/operator.json"),
            "--exit-routes",
            &format!("{ROOT}/routes.json"),
        ])
        .output()
        .await
        .unwrap();
    assert!(start.status.success());
    let check = format!("test \"$(readlink /proc/$(cat {ROOT}/operator.pid)/exe)\" = \"$1\"");
    timeout(Duration::from_secs(5), async {
        loop {
            if node_output(
                node.node,
                &["sh", "-ec", &check, "fixture", executable],
                None,
            )
            .await
            .status
            .success()
            {
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("exit operator did not start");
}

async fn stop_operator(node: &FixtureNode<'_>, executable: &str) {
    let stop = format!(
        "pid=$(cat {ROOT}/operator.pid); test \"$(readlink /proc/$pid/exe)\" = \"$1\"; kill -TERM \"$pid\"; i=0; while test -d \"/proc/$pid\"; do i=$((i+1)); test \"$i\" -lt 100; sleep 0.1; done; rm -- {ROOT}/operator.pid"
    );
    node.run(&["sh", "-ec", &stop, "fixture", executable], None)
        .await;
}
