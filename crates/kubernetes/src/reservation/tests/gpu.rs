use super::*;
use crate::{
    AllocationIntent, ControlError, ControlReservations, GvisorNvidia, ReservationRequest,
    control::RECEIPT_HOLD,
    gpu::{NVIDIA_GPU, NVIDIA_POOL_LABEL, NVIDIA_POOL_VALUE},
};

fn scope(namespace_uid: String, class_uid: String) -> Scope {
    let class = "gh-nvidia-runsc".to_owned();
    Scope {
        namespace: "gh-nvidia-reservations".into(),
        namespace_uid,
        installation_id: Uuid::new_v4(),
        runtime_classes: BTreeMap::from([(class.clone(), class_uid)]),
        gvisor_loopback: Some(GvisorLoopback {
            runtime_class: class,
            guard_image: format!("example.invalid/guard@sha256:{}", "a3".repeat(32)),
        }),
        gvisor_nvidia: Some(GvisorNvidia { max_devices: 2 }),
        kata_detached: None,
        environments: Default::default(),
        agent_image: Some(format!("example.invalid/agent@sha256:{}", "4c".repeat(32))),
        managed_volumes: None,
    }
}

fn request(scope: &Scope, gpu_count: Option<u32>) -> ReservationRequest {
    ReservationRequest {
        sandbox_id: Uuid::new_v4(),
        generation: 1,
        expires_at: Utc::now() + TimeDelta::minutes(2),
        image: scope.agent_image.clone().unwrap(),
        cpu_millis: 250,
        memory_mib: 384,
        confirm_native_exit: true,
        supervised_agent: true,
        host_task_limit: Some(96),
        volume_mounts: Vec::new(),
        gpu_count,
    }
}

fn allocation(scope: &Scope, intent: &AllocationIntent) -> PodAllocation {
    let mut allocation = PodAllocation::new(&intent.name(), intent.spec.clone());
    allocation.metadata.namespace = Some(scope.namespace.clone());
    allocation.metadata.finalizers = Some(vec![FINALIZER.into(), RECEIPT_HOLD.into()]);
    allocation
}

fn set_devices(container: &mut Container, count: &str) {
    let res = container.resources.as_mut().unwrap();
    for limits in [&mut res.limits, &mut res.requests] {
        limits
            .as_mut()
            .unwrap()
            .insert(NVIDIA_GPU.into(), Quantity(count.into()));
    }
}

#[tokio::test]
async fn gpu_projection_uses_original_count_and_refuses_changed_bindings() {
    let config = Config::new("https://127.0.0.1:1".parse().unwrap());
    let scope = scope(Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
    let controller = ControlReservations::new(config.clone(), scope.clone()).unwrap();
    for count in [0, 3, u32::MAX] {
        assert!(matches!(
            controller.prepare(request(&scope, Some(count))),
            Err(ControlError::Intent)
        ));
    }
    let mut cpu_scope = scope.clone();
    cpu_scope.gvisor_nvidia = None;
    let cpu_only = ControlReservations::new(config, cpu_scope.clone()).unwrap();
    assert!(matches!(
        cpu_only.prepare(request(&scope, Some(1))),
        Err(ControlError::Intent)
    ));
    let cpu = cpu_only.prepare(request(&scope, None)).unwrap();
    assert!(
        serde_json::to_value(&cpu).unwrap()["spec"]
            .get("gpuCount")
            .is_none()
    );
    assert!(
        !serde_json::to_value(&cpu_scope)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("gvisorNvidia")
    );

    let original = controller.prepare(request(&scope, Some(2))).unwrap();
    let round_trip: AllocationIntent =
        serde_json::from_slice(&serde_json::to_vec(&original).unwrap()).unwrap();
    assert_eq!(round_trip.spec, original.spec);
    assert!(matches!(
        controller.submit_once(&original).await,
        Err(ControlError::Intent)
    ));
    let mut allocation = allocation(&scope, &round_trip);
    allocation.metadata.uid = Some(Uuid::new_v4().to_string());
    let intent = Intent::new(&allocation, &scope, &allocation.name_any()).unwrap();
    let pod = intent.pod(&allocation.spec);
    let spec = pod.spec.as_ref().unwrap();
    let workload = spec.containers[0].resources.as_ref().unwrap();
    assert_eq!(workload.requests, workload.limits);
    assert_eq!(workload.limits.as_ref().unwrap()[NVIDIA_GPU].0, "2");
    assert_eq!(
        spec.node_selector.as_ref().unwrap()[NVIDIA_POOL_LABEL],
        NVIDIA_POOL_VALUE
    );
    let guard = spec.init_containers.as_ref().unwrap()[0]
        .resources
        .as_ref()
        .unwrap();
    assert!(!guard.limits.as_ref().unwrap().contains_key(NVIDIA_GPU));
    intent.require_gate(&pod, &allocation.spec).unwrap();

    let mut altered = pod.clone();
    set_devices(&mut altered.spec.as_mut().unwrap().containers[0], "1");
    assert!(intent.require_gate(&altered, &allocation.spec).is_err());
    let mut altered = pod;
    altered.spec.as_mut().unwrap().node_selector = None;
    assert!(intent.require_gate(&altered, &allocation.spec).is_err());
    assert!(Intent::new(&allocation, &cpu_scope, &allocation.name_any()).is_err());
}

#[tokio::test]
#[ignore = "requires an owned Kind API server; no GPU scheduler or hardware is used"]
async fn real_api_dry_run_enforces_nvidia_allocation_and_pod_admission() {
    let context = env::var("GH_GPU_TEST_CONTEXT").unwrap();
    assert!(context.starts_with("kind-gh-gpu-adm-"));
    let kubeconfig = Kubeconfig::read_from(env::var("GH_GPU_TEST_KUBECONFIG").unwrap()).unwrap();
    assert_eq!(kubeconfig.contexts.len(), 1);
    assert_eq!(
        kubeconfig.current_context.as_deref(),
        Some(context.as_str())
    );
    let config = Config::from_custom_kubeconfig(
        kubeconfig,
        &KubeConfigOptions {
            context: Some(context),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(config.cluster_url.host(), Some("127.0.0.1"));
    timeout(Duration::from_secs(90), Box::pin(api_gate(config)))
        .await
        .unwrap();
}

async fn api_gate(admin: Config) {
    configure_kube_tls();
    let client = Client::try_from(admin.clone()).unwrap();
    let crds = Api::<CustomResourceDefinition>::all(client.clone());
    let crd = crds
        .create(&PostParams::default(), &allocation_crd())
        .await
        .unwrap();
    let crd_name = crd.name_any();
    while !crds
        .get(&crd_name)
        .await
        .unwrap()
        .status
        .and_then(|s| s.conditions)
        .is_some_and(|conditions| {
            conditions
                .iter()
                .any(|c| c.type_ == "Established" && c.status == "True")
        })
    {
        sleep(Duration::from_millis(100)).await;
    }
    let ns = Api::<Namespace>::all(client.clone())
        .create(
            &PostParams::default(),
            &Namespace {
                metadata: ObjectMeta {
                    name: Some("gh-nvidia-reservations".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let class = Api::<RuntimeClass>::all(client.clone())
        .create(
            &PostParams::default(),
            &RuntimeClass {
                metadata: ObjectMeta {
                    name: Some("gh-nvidia-runsc".into()),
                    ..Default::default()
                },
                handler: LOOPBACK_HANDLER.into(),
                scheduling: Some(k8s_openapi::api::node::v1::Scheduling {
                    node_selector: Some(BTreeMap::from([(
                        NVIDIA_POOL_LABEL.into(),
                        NVIDIA_POOL_VALUE.into(),
                    )])),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let scope = scope(ns.uid().unwrap(), class.uid().unwrap());
    admission::install(client.clone(), &scope).await;

    use k8s_openapi::api::admissionregistration::v1::{
        ValidatingAdmissionPolicy, ValidatingAdmissionPolicyBinding,
    };
    let manifest = crate::control_admission(&scope).unwrap();
    let policy: ValidatingAdmissionPolicy =
        serde_json::from_value(manifest["items"][0].clone()).unwrap();
    let binding: ValidatingAdmissionPolicyBinding =
        serde_json::from_value(manifest["items"][1].clone()).unwrap();
    Api::<ValidatingAdmissionPolicy>::all(client.clone())
        .create(&PostParams::default(), &policy)
        .await
        .unwrap();
    Api::<ValidatingAdmissionPolicyBinding>::all(client.clone())
        .create(&PostParams::default(), &binding)
        .await
        .unwrap();
    let mut writer = admin.clone();
    let token = operator::install_token(
        &admin,
        &scope,
        &crate::control_identity(&scope),
        &crate::control_rbac(&scope).unwrap(),
    )
    .await;
    writer.auth_info = kube::config::AuthInfo {
        token: Some(token.into()),
        ..Default::default()
    };
    let controller = ControlReservations::new(writer.clone(), scope.clone()).unwrap();
    let allocation_client = Api::<PodAllocation>::namespaced(
        Client::try_from(writer.clone()).unwrap(),
        &scope.namespace,
    );
    let operator = operator::service_account_config(admin, &scope).await;
    let pods = Api::<Pod>::namespaced(
        Client::try_from(operator.clone()).unwrap(),
        &scope.namespace,
    );

    let prepared = controller.prepare(request(&scope, Some(2))).unwrap();
    let original = allocation(&scope, &prepared);
    let mut excess = original.clone();
    excess.spec.gpu_count = Some(3);
    let dry = PostParams {
        dry_run: true,
        ..Default::default()
    };
    // Await the active binding before the positive dry run.
    loop {
        if let Err(kube::Error::Api(status)) = allocation_client.create(&dry, &excess).await
            && status.code == 403
            && status
                .message
                .contains("GoldenHoop control allocation requires")
        {
            break;
        }
        sleep(Duration::from_millis(150)).await;
    }
    let proposed = allocation_client.create(&dry, &original).await.unwrap();
    assert_eq!(proposed.spec, prepared.spec);
    let intent = Intent::new(&proposed, &scope, &proposed.name_any()).unwrap();
    let pod = intent.pod(&proposed.spec);
    let admitted = loop {
        match crate::admission::prove_admission(&scope, &pods, &pod).await {
            Ok(admitted) => break admitted,
            Err(ReconcileError::AdmissionUnverified) => sleep(Duration::from_millis(150)).await,
            Err(error) => panic!("{error:?}"),
        }
    };
    intent.require_gate(&admitted, &proposed.spec).unwrap();
    let mut removed = admitted.clone();
    let resources = removed.spec.as_mut().unwrap().containers[0]
        .resources
        .as_mut()
        .unwrap();
    resources.limits.as_mut().unwrap().remove(NVIDIA_GPU);
    resources.requests.as_mut().unwrap().remove(NVIDIA_GPU);
    assert!(intent.require_gate(&removed, &proposed.spec).is_err());

    let cpu_only = controller.prepare(request(&scope, None)).unwrap();
    let cpu_only = allocation_client
        .create(&dry, &allocation(&scope, &cpu_only))
        .await
        .unwrap();
    assert!(cpu_only.spec.gpu_count.is_none());
    let cpu_intent = Intent::new(&cpu_only, &scope, &cpu_only.name_any()).unwrap();
    let cpu = pods
        .create(&dry, &cpu_intent.pod(&cpu_only.spec))
        .await
        .unwrap();
    cpu_intent.require_gate(&cpu, &cpu_only.spec).unwrap();
    let spec = cpu.spec.as_ref().unwrap();
    let resources = spec.containers[0].resources.as_ref().unwrap();
    assert!(
        resources
            .requests
            .as_ref()
            .is_none_or(|requests| !requests.contains_key(NVIDIA_GPU))
    );
    assert!(
        resources
            .limits
            .as_ref()
            .is_none_or(|limits| !limits.contains_key(NVIDIA_GPU))
    );
    assert_eq!(
        spec.node_selector.as_ref().unwrap()[NVIDIA_POOL_LABEL],
        NVIDIA_POOL_VALUE
    );

    let mut excess = pod.clone();
    set_devices(&mut excess.spec.as_mut().unwrap().containers[0], "3");
    let mut crossed = pod;
    set_devices(
        &mut crossed
            .spec
            .as_mut()
            .unwrap()
            .init_containers
            .as_mut()
            .unwrap()[0],
        "1",
    );
    for changed in [excess, crossed] {
        assert!(
            matches!(pods.create(&dry, &changed).await, Err(kube::Error::Api(status))
            if status.code == 403 && status.message.contains(crate::admission::GPU_SHAPE_REQUIRED))
        );
    }
    let receipt = Box::pin(crate::verify_nvidia_admission(
        scope.clone(),
        writer,
        operator,
    ))
    .await
    .unwrap();
    let receipt = serde_json::to_value(receipt).unwrap();
    assert_eq!(
        receipt["outcomes"]["missing_gpu_binding"],
        "denied_before_scheduling"
    );
    assert_eq!(
        receipt["outcomes"]["changed_gpu_binding"],
        "denied_before_scheduling"
    );
    assert_eq!(receipt["outcomes"]["dry_run_objects_absent"], "confirmed");
    println!("NVIDIA live admission receipt: {receipt}");
    assert!(
        Api::<Pod>::namespaced(client.clone(), &scope.namespace)
            .list(&Default::default())
            .await
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        Api::<PodAllocation>::namespaced(client, &scope.namespace)
            .list(&Default::default())
            .await
            .unwrap()
            .items
            .is_empty()
    );
}
