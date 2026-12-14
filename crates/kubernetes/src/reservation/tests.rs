use std::{env, time::Duration};

use chrono::TimeDelta;
use k8s_openapi::api::core::v1::ServiceAccount;
use kube::config::{KubeConfigOptions, Kubeconfig};
use tokio::time::{sleep, timeout};

use super::*;

mod activation;
mod admission;
mod control;
mod gpu;
mod network;
mod node_exec;
mod node_route;
mod operator;

#[test]
fn verifies_only_pinned_isolation_intent() {
    let digest = "ab".repeat(32);
    assert!(digest_pinned(&format!(
        "registry.example:5000/repo@sha256:{digest}"
    )));
    assert!(!digest_pinned("registry.example/repo:latest"));
    assert!(!digest_pinned(&format!(
        "registry.example/repo@sha256:{digest}\n"
    )));
    assert!(!Isolation::Gvisor.allows("runc"));
    assert!(!Isolation::Kata.allows("runsc"));
    assert!(!Isolation::Kata.allows("kata"));
    assert!(!Isolation::Kata.allows("kata-qemu"));
    assert!(Isolation::Gvisor.allows("runsc"));
    assert!(Isolation::Kata.allows("kata-qemu-runtime-rs"));
}

struct Fixture {
    scope: Scope,
    reconciler: Reconciler,
    allocations: Api<PodAllocation>,
    pods: Api<Pod>,
}

impl Fixture {
    async fn allocation(&self, expires_at: DateTime<Utc>) -> PodAllocation {
        create_allocation(&self.allocations, &self.scope, expires_at).await
    }
}

async fn create_allocation(
    api: &Api<PodAllocation>,
    scope: &Scope,
    expires_at: DateTime<Utc>,
) -> PodAllocation {
    let sandbox = Uuid::new_v4();
    let (class, uid) = scope.runtime_classes.iter().next().unwrap();
    let allocation = PodAllocation::new(
        &format!("ghp-{}", sandbox.simple()),
        AllocationSpec {
            submission_id: None,
            installation_id: scope.installation_id,
            sandbox_id: sandbox,
            generation: 1,
            expires_at,
            isolation: Isolation::Gvisor,
            runtime_class: class.clone(),
            runtime_class_uid: uid.clone(),
            loopback_guard_image: scope
                .gvisor_loopback
                .as_ref()
                .map(|profile| profile.guard_image.clone()),
            activate: false,
            confirm_native_exit: false,
            supervised_agent: false,
            host_task_limit: None,
            guest_task_limit: None,
            volume_mounts: Vec::new(),
            gpu_count: None,
            // No image has to exist: a real scheduler must leave it unbound.
            image: format!("example.invalid/unused@sha256:{}", "01".repeat(32)),
            cpu_millis: 1000,
            memory_mib: 1024,
        },
    );
    api.create(&PostParams::default(), &allocation)
        .await
        .unwrap()
}

#[test]
#[ignore = "requires a disposable kind cluster and GH_KIND_FIXTURE_KUBECONFIG"]
fn real_api_preserves_original_reservation_and_collects_only_owned_uid() {
    // The debug client and the nested real-runtime cases exceed the default
    // Windows test stack. Keep the larger stack local to this test harness.
    std::thread::Builder::new()
        .name("real-kind-reservations".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(Box::pin(run_fixture()));
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn run_fixture() {
    let config_path =
        env::var("GH_KIND_FIXTURE_KUBECONFIG").expect("provide a disposable fixture's kubeconfig");
    let kubeconfig = Kubeconfig::read_from(config_path).unwrap();
    let expected_context = env::var("GH_KIND_FIXTURE_CONTEXT").unwrap();
    assert!(
        expected_context.starts_with("kind-gh-m5-res-")
            || expected_context.starts_with("kind-gh-m5-route-")
    );
    assert_eq!(kubeconfig.contexts.len(), 1);
    assert_eq!(
        kubeconfig.current_context.as_deref(),
        Some(expected_context.as_str())
    );
    let config = Config::from_custom_kubeconfig(
        kubeconfig,
        &KubeConfigOptions {
            context: Some(expected_context),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(config.cluster_url.host(), Some("127.0.0.1"));
    let seconds = if env::var_os("GH_KIND_WARM_POOL").is_some() {
        380
    } else if env::var_os("GH_KIND_GATEWAY_BINARY").is_some()
        || env::var_os("GH_KIND_CSI_MOUNT").is_some()
    {
        240
    } else {
        120
    };
    timeout(
        Duration::from_secs(seconds),
        Box::pin(verify_fixture(config)),
    )
    .await
    .expect("fixture exhausted its time limit");
}

async fn verify_fixture(config: Config) {
    configure_kube_tls();
    let guard_image = env::var("GH_KIND_LOOPBACK_GUARD_IMAGE").ok();
    let agent_image = env::var("GH_KIND_SUPERVISED_AGENT_IMAGE").ok();
    let client = Client::try_from(config.clone()).unwrap();
    let crds: Api<CustomResourceDefinition> = Api::all(client.clone());
    let crd_name = if let Some(name) = node_route::install_bundled_crd().await {
        name
    } else {
        crds.create(&PostParams::default(), &allocation_crd())
            .await
            .unwrap()
            .name_any()
    };
    loop {
        if crds
            .get(&crd_name)
            .await
            .unwrap()
            .status
            .is_some_and(|status| {
                status.conditions.is_some_and(|conditions| {
                    conditions
                        .iter()
                        .any(|c| c.type_ == "Established" && c.status == "True")
                })
            })
        {
            break;
        }
        sleep(Duration::from_millis(150)).await;
    }
    let ns = Api::<Namespace>::all(client.clone())
        .create(
            &PostParams::default(),
            &Namespace {
                metadata: ObjectMeta {
                    name: Some("gh-reservations".into()),
                    labels: Some(BTreeMap::from([(
                        "pod-security.kubernetes.io/enforce".into(),
                        if agent_image.is_some() {
                            "baseline"
                        } else {
                            "restricted"
                        }
                        .into(),
                    )])),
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
                    name: Some("gh-reservation-gvisor".into()),
                    ..Default::default()
                },
                handler: if guard_image.is_some() {
                    LOOPBACK_HANDLER.into()
                } else {
                    "runsc".into()
                },
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let mut scope = Scope {
        namespace: ns.name_any(),
        namespace_uid: ns.uid().unwrap(),
        installation_id: if env::var_os("GH_KIND_GATEWAY_BINARY").is_some() {
            env::var("GH_KIND_GATEWAY_INSTALLATION")
                .unwrap()
                .parse()
                .unwrap()
        } else {
            Uuid::new_v4()
        },
        runtime_classes: BTreeMap::from([(class.name_any(), class.uid().unwrap())]),
        gvisor_nvidia: None,
        gvisor_loopback: guard_image.map(|guard_image| GvisorLoopback {
            runtime_class: class.name_any(),
            guard_image,
        }),
        kata_detached: None,
        environments: Default::default(),
        agent_image: agent_image.clone(),
        managed_volumes: None,
    };
    if env::var_os("GH_KIND_CSI_MOUNT").is_some() {
        assert!(agent_image.is_some());
        scope.managed_volumes = Some(fixture_storage(client.clone(), &scope).await);
    }
    let accounts: Api<ServiceAccount> = Api::namespaced(client.clone(), &scope.namespace);
    while accounts.get_opt("default").await.unwrap().is_none() {
        sleep(Duration::from_millis(150)).await;
    }
    let fixture = Fixture {
        reconciler: Reconciler::new(config.clone(), scope.clone()).unwrap(),
        allocations: Api::namespaced(client.clone(), &scope.namespace),
        pods: Api::namespaced(client.clone(), &scope.namespace),
        scope,
    };
    if let Some(image) = agent_image.or_else(|| env::var("GH_KIND_NATIVE_EXIT_IMAGE").ok()) {
        Box::pin(node_route::verify_exit(config, &fixture, &image)).await;
        return;
    }
    let mut foreign_scope = fixture.scope.clone();
    foreign_scope.namespace_uid = Uuid::new_v4().to_string();
    let foreign_reconciler = Reconciler::new(config.clone(), foreign_scope).unwrap();
    let deadline = Utc::now() + TimeDelta::minutes(2);
    let first = fixture.allocation(deadline).await;
    let first_name = first.name_any();
    assert!(matches!(
        foreign_reconciler.reconcile(&first_name).await,
        Err(ReconcileError::Ownership)
    ));
    let mutation = fixture
        .allocations
        .patch(
            &first_name,
            &PatchParams::default(),
            &Patch::Merge(json!({"spec": {"cpuMillis": 201}})),
        )
        .await;
    assert!(matches!(mutation, Err(kube::Error::Api(response)) if response.code == 422));

    network::install_and_verify(client.clone(), &fixture, &first_name).await;
    assert!(matches!(
        fixture.reconciler.reconcile(&first_name).await,
        Err(ReconcileError::AdmissionUnverified)
    ));
    assert!(fixture.pods.get_opt(&first_name).await.unwrap().is_none());
    assert!(
        fixture
            .allocations
            .get(&first_name)
            .await
            .unwrap()
            .status
            .is_none()
    );
    admission::install(client, &fixture.scope).await;
    admission::await_active(&fixture, &fixture.scope, &first).await;

    if fixture.scope.gvisor_loopback.is_some() {
        let mut omitted = first.spec.clone();
        omitted.sandbox_id = Uuid::new_v4();
        omitted.loopback_guard_image = None;
        let omitted_name = format!("ghp-{}", omitted.sandbox_id.simple());
        fixture
            .allocations
            .create(
                &PostParams::default(),
                &PodAllocation::new(&omitted_name, omitted),
            )
            .await
            .unwrap();
        assert!(matches!(
            fixture.reconciler.reconcile(&omitted_name).await,
            Err(ReconcileError::Isolation)
        ));
        assert!(fixture.pods.get_opt(&omitted_name).await.unwrap().is_none());
        assert!(
            fixture
                .allocations
                .get(&omitted_name)
                .await
                .unwrap()
                .status
                .is_none()
        );
        fixture
            .allocations
            .delete(&omitted_name, &DeleteParams::default())
            .await
            .unwrap();
        assert_eq!(
            fixture.reconciler.reconcile(&omitted_name).await.unwrap(),
            Outcome::ObjectCollected
        );
        println!("the real controller refused loopback reservation without its pinned guard image");
    }

    let (left, right) = tokio::join!(
        fixture.reconciler.reconcile(&first_name),
        fixture.reconciler.reconcile(&first_name)
    );
    assert!(
        matches!(left, Ok(Outcome::Gated)) || matches!(right, Ok(Outcome::Gated)),
        "{left:?}; {right:?}"
    );
    let first_uid = loop {
        let observed = fixture.pods.get(&first_name).await.unwrap();
        assert!(observed.spec.as_ref().unwrap().node_name.is_none());
        if observed.status.as_ref().is_some_and(|status| {
            status.conditions.as_ref().is_some_and(|conditions| {
                conditions.iter().any(|c| {
                    c.type_ == "PodScheduled"
                        && c.status == "False"
                        && c.reason.as_deref() == Some("SchedulingGated")
                })
            })
        }) {
            break observed.uid().unwrap();
        }
        sleep(Duration::from_millis(150)).await;
    };
    if let Some(profile) = &fixture.scope.gvisor_loopback {
        let observed = fixture.pods.get(&first_name).await.unwrap();
        assert_eq!(observed.uid().as_deref(), Some(first_uid.as_str()));
        let init = observed.spec.unwrap().init_containers.unwrap();
        assert_eq!(init, vec![init_container(&profile.guard_image)]);
        println!(
            "goldenhoop-loopback-init={}",
            serde_json::to_string(&init[0]).unwrap()
        );
    }
    let status = fixture
        .allocations
        .get(&first_name)
        .await
        .unwrap()
        .status
        .unwrap();
    assert_eq!(status.phase, AllocationPhase::Recorded);
    assert_eq!(status.pod_uid.as_deref(), Some(first_uid.as_str()));
    admission::verify_updates(&fixture, &first_name, &first_uid).await;
    fixture
        .allocations
        .delete(&first_name, &DeleteParams::default())
        .await
        .unwrap();
    assert_eq!(
        fixture.reconciler.reconcile(&first_name).await.unwrap(),
        Outcome::CollectionPending
    );
    while fixture.pods.get_opt(&first_name).await.unwrap().is_some() {
        sleep(Duration::from_millis(150)).await;
    }
    assert_eq!(
        fixture.reconciler.reconcile(&first_name).await.unwrap(),
        Outcome::ObjectCollected
    );
    assert!(
        fixture
            .allocations
            .get_opt(&first_name)
            .await
            .unwrap()
            .is_none()
    );

    let expired = fixture.allocation(Utc::now() - TimeDelta::seconds(1)).await;
    assert_eq!(
        fixture
            .reconciler
            .reconcile(&expired.name_any())
            .await
            .unwrap(),
        Outcome::ObjectCollected
    );
    assert!(
        fixture
            .pods
            .get_opt(&expired.name_any())
            .await
            .unwrap()
            .is_none()
    );

    let mut unresolved = fixture.allocation(deadline).await;
    let name = unresolved.name_any();
    unresolved = set_finalizers(&fixture.allocations, &unresolved, vec![FINALIZER.into()])
        .await
        .unwrap();
    write_status(
        &fixture.allocations,
        &mut unresolved,
        AllocationPhase::Dispatching,
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        fixture.reconciler.reconcile(&name).await.unwrap(),
        Outcome::DispatchUncertain
    );
    fixture
        .allocations
        .delete(&name, &DeleteParams::default())
        .await
        .unwrap();
    assert_eq!(
        fixture.reconciler.reconcile(&name).await.unwrap(),
        Outcome::DispatchUncertain
    );
    assert_eq!(
        fixture.allocations.get(&name).await.unwrap().finalizers(),
        [FINALIZER]
    );
    assert!(fixture.pods.get_opt(&name).await.unwrap().is_none());

    let mut recovered = fixture.allocation(deadline).await;
    let name = recovered.name_any();
    recovered = set_finalizers(&fixture.allocations, &recovered, vec![FINALIZER.into()])
        .await
        .unwrap();
    write_status(
        &fixture.allocations,
        &mut recovered,
        AllocationPhase::Dispatching,
        None,
    )
    .await
    .unwrap();
    let intent = Intent::new(&recovered, &fixture.scope, &name).unwrap();
    let projection = intent.pod(&recovered.spec);
    let original = fixture
        .pods
        .create(&PostParams::default(), &projection)
        .await
        .unwrap();
    assert_eq!(
        fixture.reconciler.reconcile(&name).await.unwrap(),
        Outcome::Gated
    );
    assert_eq!(
        fixture
            .allocations
            .get(&name)
            .await
            .unwrap()
            .status
            .unwrap()
            .pod_uid,
        original.uid()
    );
    fixture
        .pods
        .delete(&name, &DeleteParams::default())
        .await
        .unwrap();
    while fixture.pods.get_opt(&name).await.unwrap().is_some() {
        sleep(Duration::from_millis(150)).await;
    }
    let mut foreign = projection;
    foreign.metadata.owner_references = None;
    foreign.metadata.labels = None;
    let foreign = fixture
        .pods
        .create(&PostParams::default(), &foreign)
        .await
        .unwrap();
    assert_ne!(foreign.uid(), original.uid());
    assert_eq!(
        fixture.reconciler.reconcile(&name).await.unwrap(),
        Outcome::OriginalAbsent
    );
    fixture
        .allocations
        .delete(&name, &DeleteParams::default())
        .await
        .unwrap();
    assert_eq!(
        fixture.reconciler.reconcile(&name).await.unwrap(),
        Outcome::ObjectCollected
    );
    assert_eq!(fixture.pods.get(&name).await.unwrap().uid(), foreign.uid());
    println!(
        "namespace UID, immutable intent, scheduler gate, concurrent dispatch, exact cleanup, TTL, unknown dispatch, recovery and replacement passed"
    );
    operator::verify(config.clone(), &fixture).await;
    if let Ok(image) = env::var("GH_KIND_CONTROL_WORKLOAD_IMAGE") {
        let _control = Box::pin(control::verify(config.clone(), &fixture, &image)).await;
        #[cfg(feature = "postgres")]
        if let Ok(url) = env::var("GH_KIND_POSTGRES_FIXTURE_URL") {
            Box::pin(_control.verify_postgres(&fixture, &image, &url)).await;
        }
    }
    if let Ok(image) = env::var("GH_KIND_ACTIVATION_WORKLOAD_IMAGE") {
        Box::pin(activation::verify(config, &fixture, &image)).await;
    }
}

async fn fixture_storage(client: Client, scope: &Scope) -> crate::KubernetesVolumeScope {
    use k8s_openapi::api::storage::v1::{CSIDriver, StorageClass};
    let driver = Api::<CSIDriver>::all(client.clone())
        .get("hostpath.csi.k8s.io")
        .await
        .expect("fixture requires its CSI driver");
    let class = Api::<StorageClass>::all(client)
        .create(
            &PostParams::default(),
            &StorageClass {
                metadata: ObjectMeta {
                    name: Some("gh-fixture-mount-immediate".into()),
                    ..Default::default()
                },
                provisioner: driver.name_any(),
                volume_binding_mode: Some("Immediate".into()),
                reclaim_policy: Some("Delete".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    crate::KubernetesVolumeScope {
        installation_id: scope.installation_id,
        namespace: scope.namespace.clone(),
        namespace_uid: scope.namespace_uid.parse().unwrap(),
        storage_class: class.name_any(),
        storage_class_uid: class.uid().unwrap().parse().unwrap(),
        provisioner: driver.name_any(),
        mount_driver_uid: Some(driver.uid().unwrap().parse().unwrap()),
    }
}
