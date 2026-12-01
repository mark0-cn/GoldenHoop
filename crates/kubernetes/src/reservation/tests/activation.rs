use k8s_openapi::api::admissionregistration::v1::ValidatingAdmissionPolicyBinding;
use kube::api::LogParams;
use serde_json::Value;

use super::*;
use crate::{
    admission::{gate_denied, prove_release, release_patch},
    operator_admission,
};

pub(super) async fn verify(admin: Config, fixture: &Fixture, image: &str) {
    let scope = Scope {
        installation_id: Uuid::new_v4(),
        ..fixture.scope.clone()
    };
    let client = Client::try_from(admin.clone()).unwrap();
    admission::install(client.clone(), &scope).await;
    let account = operator::service_account_config(admin.clone(), &scope).await;
    let reconciler = Reconciler::new(account.clone(), scope.clone()).unwrap();
    let account_pods = Api::<Pod>::namespaced(reconciler.client.clone(), &scope.namespace);
    timeout(Duration::from_secs(10), async {
        while reconciler.bound_namespace().await.is_err() {
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();

    let replacement_case = allocation(fixture, &scope, image, 120).await;
    admission::await_active(fixture, &scope, &replacement_case).await;
    Box::pin(verify_replacement(fixture, &reconciler, &replacement_case)).await;

    let ttl = if env::var_os("GH_KIND_NODE_ROUTE_BINARY").is_some() {
        80
    } else {
        45
    };
    let original = allocation(fixture, &scope, image, ttl).await;
    let name = original.name_any();
    assert_eq!(reconciler.reconcile(&name).await.unwrap(), Outcome::Gated);
    let gated = fixture.pods.get(&name).await.unwrap();
    let uid = gated.uid().unwrap();
    let dry_run = PatchParams {
        dry_run: true,
        ..Default::default()
    };
    let release = release_patch(&gated, &uid).unwrap();
    let unauthorized = fixture
        .pods
        .patch(&name, &dry_run, &Patch::Merge(&release))
        .await;
    assert!(
        matches!(unauthorized, Err(kube::Error::Api(ref denied)) if gate_denied(&scope, denied))
    );
    let mut init = gated
        .spec
        .as_ref()
        .unwrap()
        .init_containers
        .clone()
        .unwrap();
    init[0].image = Some(format!("example.invalid/other@sha256:{}", "34".repeat(32)));
    let replaced_guard = fixture
        .pods
        .patch(
            &name,
            &dry_run,
            &Patch::Merge(json!({"spec": {"initContainers": init}})),
        )
        .await;
    assert!(
        matches!(replaced_guard, Err(kube::Error::Api(ref denied)) if denied.code == 403
        && denied.message.contains("activation intent and container specifications are immutable")),
        "{replaced_guard:?}"
    );

    assert_eq!(
        reconciler.reconcile(&name).await.unwrap(),
        Outcome::ActivationPending
    );
    assert_eq!(
        status(fixture, &name).await.phase,
        AllocationPhase::Releasing
    );
    let still_gated = fixture.pods.get(&name).await.unwrap();
    assert_eq!(still_gated.uid().as_deref(), Some(uid.as_str()));
    assert!(still_gated.spec.as_ref().unwrap().node_name.is_none());
    assert!(
        !still_gated
            .annotations()
            .contains_key(RELEASE_UID_ANNOTATION)
    );

    verify_inactive_binding(fixture, &scope, &reconciler, &account_pods, &name, client).await;
    assert_eq!(
        reconciler.reconcile(&name).await.unwrap(),
        Outcome::ActivationPending
    );
    // Stop this reconciler after the actual Pod update, before an observation
    // could write Released. The next controller starts with empty local state.
    assert_eq!(
        status(fixture, &name).await.phase,
        AllocationPhase::Releasing
    );
    drop(reconciler);

    let running = await_running(fixture, &name, &uid).await;
    let node = running.spec.as_ref().unwrap().node_name.clone().unwrap();
    let context = env::var("GH_KIND_FIXTURE_CONTEXT").unwrap();
    let fixture_cluster = context.strip_prefix("kind-").unwrap();
    assert_eq!(node, format!("{fixture_cluster}-control-plane"));
    let container = running_container(&running).unwrap().to_owned();
    let container_id = container.strip_prefix("containerd://").unwrap();
    let pods_before = cri(
        &node,
        &[
            "pods",
            "--namespace",
            &fixture.scope.namespace,
            "-o",
            "json",
        ],
    )
    .await;
    let sandbox = pods_before["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["metadata"]["uid"] == uid)
        .unwrap();
    assert_eq!(sandbox["state"], "SANDBOX_READY");
    let sandbox_id = sandbox["id"].as_str().unwrap();
    let physical = cri(&node, &["inspectp", sandbox_id]).await;
    assert_eq!(physical["info"]["runtimeType"], "io.containerd.runsc.v1");
    let started = cri(&node, &["ps", "--pod", sandbox_id, "-o", "json"]).await;
    assert!(
        started["containers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == container_id)
    );
    let (stop, task) = operator::start(account, scope.clone());
    timeout(Duration::from_secs(10), async {
        loop {
            let observation = status(fixture, &name).await;
            if observation.phase == AllocationPhase::Released
                && observation.node_name.as_deref() == Some(node.as_str())
            {
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    let resumed = fixture.pods.get(&name).await.unwrap();
    assert_eq!(resumed.uid().as_deref(), Some(uid.as_str()));
    assert_eq!(running_container(&resumed), Some(container.as_str()));
    assert_eq!(
        status(fixture, &name).await.pod_uid.as_deref(),
        Some(uid.as_str())
    );
    let node_execution = match env::var("GH_KIND_NODE_EXEC_BINARY") {
        Ok(binary) => Some(
            Box::pin(node_exec::verify(
                &admin, &scope, &node, &name, &uid, &binary, fixture,
            ))
            .await,
        ),
        Err(env::VarError::NotPresent) => None,
        Err(error) => panic!("invalid fixture binary path: {error}"),
    };
    timeout(Duration::from_secs(ttl as u64 + 13), async {
        loop {
            if status(fixture, &name).await.phase == AllocationPhase::Collected {
                assert!(fixture.pods.get_opt(&name).await.unwrap().is_none());
                assert_eq!(
                    status(fixture, &name).await.pod_uid.as_deref(),
                    Some(uid.as_str())
                );
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("released workload did not reach TTL collection");
    let ending = timeout(Duration::from_secs(10), async {
        loop {
            let remaining = cri(
                &node,
                &[
                    "pods",
                    "--namespace",
                    &fixture.scope.namespace,
                    "-o",
                    "json",
                ],
            )
            .await;
            let result = remaining["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["metadata"]["uid"] == uid)
                .map(|item| item["state"].as_str().unwrap().to_owned());
            let running = cri(&node, &["ps", "--pod", sandbox_id, "-o", "json"]).await;
            if running["containers"].as_array().unwrap().is_empty()
                && matches!(result.as_deref(), None | Some("SANDBOX_NOTREADY"))
            {
                break result.unwrap_or_else(|| "absent".into());
            }
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .expect("original CRI process did not stop");
    operator::shutdown(stop, task).await;
    println!(
        "goldenhoop-managed-activation={}",
        json!({
            "namespace": fixture.scope.namespace, "uid": uid, "node": node, "container": container,
            "original_guard_completed": true, "workload_socket_activity_observed": true,
            "unauthorized_and_guard_change_denied": true, "inactive_binding_kept_gate": true,
            "restarted_controller_observed_same_workload": true, "original_UID_collected_at_TTL": true,
            "same_name_replacement_untouched": true,
        "cri_runtime_type": physical["info"]["runtimeType"], "cri_sandbox_after_TTL": ending,
        "original_running_cri_containers_remaining": 0,
        "node_execution": node_execution,
        })
    );
}

pub(super) async fn cri(node: &str, arguments: &[&str]) -> Value {
    let mut command = tokio::process::Command::new("docker");
    command
        .kill_on_drop(true)
        .args(["exec", node, "crictl"])
        .args(arguments);
    let output = timeout(Duration::from_secs(6), command.output())
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

async fn allocation(fixture: &Fixture, scope: &Scope, image: &str, ttl: i64) -> PodAllocation {
    let id = Uuid::new_v4();
    let profile = scope.gvisor_loopback.as_ref().unwrap();
    let allocation = PodAllocation::new(
        &format!("ghp-{}", id.simple()),
        AllocationSpec {
            submission_id: None,
            installation_id: scope.installation_id,
            sandbox_id: id,
            generation: 1,
            expires_at: Utc::now() + TimeDelta::seconds(ttl),
            isolation: Isolation::Gvisor,
            runtime_class: profile.runtime_class.clone(),
            runtime_class_uid: scope.runtime_classes[&profile.runtime_class].clone(),
            loopback_guard_image: Some(profile.guard_image.clone()),
            activate: true,
            confirm_native_exit: false,
            supervised_agent: false,
            host_task_limit: None,
            guest_task_limit: None,
            volume_mounts: Vec::new(),
            gpu_count: None,
            image: image.into(),
            cpu_millis: 200,
            memory_mib: 128,
        },
    );
    fixture
        .allocations
        .create(&PostParams::default(), &allocation)
        .await
        .unwrap()
}

async fn status(fixture: &Fixture, name: &str) -> AllocationStatus {
    fixture.allocations.get(name).await.unwrap().status.unwrap()
}

async fn verify_replacement(
    fixture: &Fixture,
    controller: &Reconciler,
    allocation: &PodAllocation,
) {
    let name = allocation.name_any();
    assert_eq!(controller.reconcile(&name).await.unwrap(), Outcome::Gated);
    assert_eq!(
        controller.reconcile(&name).await.unwrap(),
        Outcome::ActivationPending
    );
    let original = fixture.pods.get(&name).await.unwrap();
    let uid = original.uid().unwrap();
    fixture
        .pods
        .delete(
            &name,
            &DeleteParams {
                preconditions: Some(Preconditions {
                    uid: Some(uid.clone()),
                    resource_version: None,
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    timeout(Duration::from_secs(10), async {
        while fixture.pods.get_opt(&name).await.unwrap().is_some() {
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    let replacement = fixture
        .pods
        .create(
            &PostParams::default(),
            &Pod {
                metadata: ObjectMeta {
                    name: Some(name.clone()),
                    namespace: Some(fixture.scope.namespace.clone()),
                    ..Default::default()
                },
                spec: original.spec,
                status: None,
            },
        )
        .await
        .unwrap();
    assert_ne!(replacement.uid().as_deref(), Some(uid.as_str()));
    assert_eq!(
        controller.reconcile(&name).await.unwrap(),
        Outcome::OriginalAbsent
    );
    fixture
        .allocations
        .delete(&name, &DeleteParams::default())
        .await
        .unwrap();
    assert_eq!(
        controller.reconcile(&name).await.unwrap(),
        Outcome::ObjectCollected
    );
    let current = fixture.pods.get(&name).await.unwrap();
    assert_eq!(current.uid(), replacement.uid());
    assert!(current.spec.unwrap().scheduling_gates.is_some());
    fixture
        .pods
        .delete(
            &name,
            &DeleteParams {
                preconditions: Some(Preconditions {
                    uid: replacement.uid(),
                    resource_version: None,
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
}

async fn verify_inactive_binding(
    fixture: &Fixture,
    scope: &Scope,
    controller: &Reconciler,
    pods: &Api<Pod>,
    name: &str,
    client: Client,
) {
    let global = Api::<ValidatingAdmissionPolicyBinding>::all(client);
    let desired = operator_admission(scope).unwrap();
    let binding_name = desired["items"][1]["metadata"]["name"].as_str().unwrap();
    let mut binding = global.get(binding_name).await.unwrap();
    let old = binding.spec.validation_actions.clone();
    binding.spec.validation_actions = vec!["Audit".into()];
    binding = global
        .replace(binding_name, &PostParams::default(), &binding)
        .await
        .unwrap();
    await_release_preview(fixture, scope, pods, name, false).await;
    assert!(matches!(
        controller.reconcile(name).await,
        Err(ReconcileError::AdmissionUnverified)
    ));
    assert!(
        fixture
            .pods
            .get(name)
            .await
            .unwrap()
            .spec
            .unwrap()
            .scheduling_gates
            .is_some()
    );
    binding.spec.validation_actions = old;
    global
        .replace(binding_name, &PostParams::default(), &binding)
        .await
        .unwrap();
    await_release_preview(fixture, scope, pods, name, true).await;
}

async fn await_release_preview(
    fixture: &Fixture,
    scope: &Scope,
    pods: &Api<Pod>,
    name: &str,
    active: bool,
) {
    timeout(Duration::from_secs(10), async {
        loop {
            let pod = fixture.pods.get(name).await.unwrap();
            let patch = release_patch(&pod, &pod.uid().unwrap()).unwrap();
            match prove_release(scope, pods, &pod, &patch).await {
                Ok(_) if active => break,
                Err(ReconcileError::AdmissionUnverified) if !active => break,
                Ok(_) | Err(ReconcileError::AdmissionUnverified) => {}
                Err(ReconcileError::Api(kube::Error::Api(status))) if status.code == 409 => {}
                Err(error) => panic!("unexpected release dry run: {error}"),
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("activation policy mode did not converge");
}

pub(super) async fn await_running(fixture: &Fixture, name: &str, uid: &str) -> Pod {
    timeout(Duration::from_secs(22), async {
        loop {
            let current = fixture.pods.get(name).await.unwrap();
            assert_eq!(current.uid().as_deref(), Some(uid));
            assert_eq!(
                current
                    .annotations()
                    .get(RELEASE_UID_ANNOTATION)
                    .map(String::as_str),
                Some(uid)
            );
            assert!(
                current
                    .spec
                    .as_ref()
                    .unwrap()
                    .scheduling_gates
                    .as_ref()
                    .is_none_or(Vec::is_empty)
            );
            if running_container(&current).is_some()
                && let Ok(log) = fixture
                    .pods
                    .logs(
                        name,
                        &LogParams {
                            container: Some(CONTAINER.into()),
                            ..Default::default()
                        },
                    )
                    .await
                && log.trim()
                    == "goldenhoop managed workload verified loopback without service credentials"
            {
                let init = current
                    .status
                    .as_ref()
                    .unwrap()
                    .init_container_statuses
                    .as_ref()
                    .unwrap();
                assert_eq!(init.len(), 1);
                assert_eq!(
                    init[0]
                        .state
                        .as_ref()
                        .unwrap()
                        .terminated
                        .as_ref()
                        .unwrap()
                        .exit_code,
                    0
                );
                return current;
            }
            assert_ne!(
                current.status.as_ref().and_then(|s| s.phase.as_deref()),
                Some("Failed"),
                "{:?}",
                current.status
            );
            sleep(Duration::from_millis(150)).await;
        }
    })
    .await
    .expect("the protected workload did not perform its startup probe")
}

pub(super) fn running_container(pod: &Pod) -> Option<&str> {
    let containers = pod.status.as_ref()?.container_statuses.as_ref()?;
    let [container] = containers.as_slice() else {
        return None;
    };
    if container.name != CONTAINER || container.restart_count != 0 {
        return None;
    }
    container.state.as_ref()?.running.as_ref()?;
    container.container_id.as_deref()
}
