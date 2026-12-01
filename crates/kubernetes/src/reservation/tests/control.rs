use k8s_openapi::api::{
    admissionregistration::v1::{ValidatingAdmissionPolicy, ValidatingAdmissionPolicyBinding},
    core::v1::Secret,
};
use kube::{api::PropagationPolicy, config::AuthInfo};

use super::*;
use crate::{
    AllocationIntent, AllocationObservation, AllocationReceipt, ControlError, ControlReservations,
    ReservationRequest, control::RECEIPT_HOLD, control_admission, control_identity, control_rbac,
};

pub(super) struct ControlFixture {
    #[cfg(feature = "postgres")]
    writer: Config,
    #[cfg(feature = "postgres")]
    operator: Config,
    #[cfg(feature = "postgres")]
    scope: Scope,
}

impl ControlFixture {
    #[cfg(feature = "postgres")]
    pub(super) async fn verify_postgres(self, fixture: &Fixture, image: &str, url: &str) {
        let (stop, task) = operator::start(self.operator, self.scope.clone());
        let allocations = fixture.allocations.clone();
        let (image, url) = (image.to_owned(), url.to_owned());
        let (done, completed) = tokio::sync::oneshot::channel();
        // The debug fixture composes two client stacks and concurrent SQL
        // transactions. Keep this explicit stack budget local to the test.
        let thread = std::thread::Builder::new()
            .name("goldenhoop-postgres-kind".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(Box::pin(crate::durable::tests::verify(
                    self.writer,
                    &self.scope,
                    &allocations,
                    &image,
                    &url,
                )));
                let _ = done.send(());
            })
            .unwrap();
        let outcome = completed.await;
        thread
            .join()
            .expect("PostgreSQL kind fixture thread failed");
        outcome.expect("PostgreSQL fixture outcome was not reported");
        operator::shutdown(stop, task).await;
    }
}

pub(super) async fn verify(admin: Config, fixture: &Fixture, image: &str) -> ControlFixture {
    let scope = Scope {
        installation_id: Uuid::new_v4(),
        ..fixture.scope.clone()
    };
    let client = Client::try_from(admin.clone()).unwrap();
    admission::install(client.clone(), &scope).await;
    let admission = control_admission(&scope).unwrap();
    let policy: ValidatingAdmissionPolicy =
        serde_json::from_value(admission["items"][0].clone()).unwrap();
    let binding: ValidatingAdmissionPolicyBinding =
        serde_json::from_value(admission["items"][1].clone()).unwrap();
    let policies = Api::<ValidatingAdmissionPolicy>::all(client.clone());
    let bindings = Api::<ValidatingAdmissionPolicyBinding>::all(client);
    policies
        .create(&PostParams::default(), &policy)
        .await
        .unwrap();
    let mut writer = admin.clone();
    writer.auth_info = AuthInfo {
        token: Some(
            operator::install_token(
                &admin,
                &scope,
                &control_identity(&scope),
                &control_rbac(&scope).unwrap(),
            )
            .await
            .into(),
        ),
        ..Default::default()
    };
    let raw_writer = Client::try_from(writer.clone()).unwrap();
    let writable = Api::<PodAllocation>::namespaced(raw_writer.clone(), &scope.namespace);
    let control = ControlReservations::new(writer.clone(), scope.clone()).unwrap();
    let intent = control
        .prepare(ReservationRequest {
            sandbox_id: Uuid::new_v4(),
            generation: 3,
            expires_at: Utc::now() + TimeDelta::minutes(3),
            image: image.into(),
            cpu_millis: 250,
            memory_mib: 128,
            confirm_native_exit: false,
            supervised_agent: false,
            host_task_limit: None,
            volume_mounts: Vec::new(),
            gpu_count: None,
        })
        .unwrap();
    let name = intent.name();
    let saved_intent = serde_json::to_vec(&intent).unwrap();
    let original_submission = original_request(&intent, &scope);
    timeout(Duration::from_secs(10), async {
        while writable.get_opt(&name).await.is_err() {
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();

    assert!(matches!(
        Box::pin(control.submit_once(&intent)).await,
        Err(ControlError::Admission)
    ));
    assert!(fixture.allocations.get_opt(&name).await.unwrap().is_none());
    assert!(fixture.pods.get_opt(&name).await.unwrap().is_none());
    bindings
        .create(&PostParams::default(), &binding)
        .await
        .unwrap();
    await_admission(&writable, &scope, &original_submission).await;

    let pods = Api::<Pod>::namespaced(raw_writer.clone(), &scope.namespace);
    assert!(matches!(pods.get(&name).await, Err(kube::Error::Api(err)) if err.code == 403));
    assert!(
        matches!(pods.create(&dry_run(), &Pod::default()).await, Err(kube::Error::Api(err)) if err.code == 403)
    );
    assert!(
        matches!(Api::<Secret>::namespaced(raw_writer, &scope.namespace).list(&Default::default()).await,
            Err(kube::Error::Api(err)) if err.code == 403)
    );

    // Do not use the write response as the durable receipt. Recover from
    // serialized intent with a fresh, separately constructed client.
    drop(Box::pin(control.submit_once(&intent)).await.unwrap());
    drop(control);
    #[cfg(feature = "postgres")]
    let durable_writer = writer.clone();
    let writer = ControlReservations::new(writer, scope.clone()).unwrap();
    let intent: AllocationIntent = serde_json::from_slice(&saved_intent).unwrap();
    let recovered = writer.recover(&intent).await.unwrap().unwrap();
    let receipt = recovered.receipt;
    let original_api = fixture.allocations.get(&name).await.unwrap();
    assert_eq!(
        original_api.uid().as_deref(),
        Some(receipt.allocation_uid.as_str())
    );
    assert_eq!(original_api.finalizers(), [FINALIZER, RECEIPT_HOLD]);
    assert!(recovered.status.is_none());
    assert!(matches!(
        Box::pin(writer.submit_once(&intent)).await,
        Err(ControlError::AlreadyPresent)
    ));
    assert!(matches!(
        writable.patch_status(&name, &PatchParams::default(), &Patch::Merge(json!({"status":{"phase":"collected"}}))).await,
        Err(kube::Error::Api(err)) if err.code == 403
    ));
    deny_hold_removal(&writable, &original_api).await;

    // A raw DELETE with a foreign UID must not modify this allocation.
    let wrong_uid = writable
        .delete(
            &name,
            &DeleteParams {
                preconditions: Some(Preconditions {
                    uid: Some(Uuid::new_v4().to_string()),
                    resource_version: original_api.resource_version(),
                }),
                propagation_policy: Some(PropagationPolicy::Background),
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(wrong_uid, Err(kube::Error::Api(err)) if err.code == 409));
    admission::await_active(fixture, &scope, &original_api).await;
    let operator_config = operator::service_account_config(admin, &scope).await;
    let (stop, task) = operator::start(operator_config.clone(), scope.clone());
    let running = await_observation(&writer, &intent, &receipt, |observation| {
        observation
            .status
            .as_ref()
            .is_some_and(|s| s.phase == AllocationPhase::Released)
    })
    .await;
    let pod_uid = running.status.unwrap().pod_uid.unwrap();
    let pod = activation::await_running(fixture, &name, &pod_uid).await;
    let node = pod.spec.as_ref().unwrap().node_name.clone().unwrap();
    let cluster = env::var("GH_KIND_FIXTURE_CONTEXT").unwrap();
    assert_eq!(
        node,
        format!("{}-control-plane", cluster.strip_prefix("kind-").unwrap())
    );
    let container = activation::running_container(&pod)
        .unwrap()
        .strip_prefix("containerd://")
        .unwrap();
    let sandboxes = activation::cri(
        &node,
        &["pods", "--namespace", &scope.namespace, "-o", "json"],
    )
    .await;
    let native = sandboxes["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["metadata"]["uid"] == pod_uid)
        .unwrap();
    assert_eq!(native["state"], "SANDBOX_READY");
    let sandbox = native["id"].as_str().unwrap();
    let native_info = activation::cri(&node, &["inspectp", sandbox]).await;
    assert_eq!(native_info["info"]["runtimeType"], "io.containerd.runsc.v1");
    let processes = activation::cri(&node, &["ps", "--pod", sandbox, "-o", "json"]).await;
    assert!(
        processes["containers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == container)
    );

    operator::shutdown(stop, task).await;
    writer.request_collection(&intent, &receipt).await.unwrap();
    let pending = writer.observe(&intent, &receipt).await.unwrap();
    assert!(pending.deletion_requested && !pending.pod_object_collected);
    assert_eq!(
        fixture.pods.get(&name).await.unwrap().uid().as_deref(),
        Some(pod_uid.as_str())
    );
    assert!(matches!(
        writer.acknowledge_api_collection(&intent, &receipt).await,
        Err(ControlError::CollectionPending)
    ));
    deny_hold_removal(&writable, &fixture.allocations.get(&name).await.unwrap()).await;

    let (stop, task) = operator::start(operator_config.clone(), scope.clone());
    let complete = await_observation(&writer, &intent, &receipt, |o| o.pod_object_collected).await;
    assert_eq!(
        complete.status.as_ref().unwrap().pod_uid.as_deref(),
        Some(pod_uid.as_str())
    );
    assert!(fixture.pods.get_opt(&name).await.unwrap().is_none());
    let terminal_native = timeout(Duration::from_secs(10), async {
        loop {
            let running = activation::cri(&node, &["ps", "--pod", sandbox, "-o", "json"]).await;
            let pods = activation::cri(
                &node,
                &["pods", "--namespace", &scope.namespace, "-o", "json"],
            )
            .await;
            let state = pods["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == sandbox)
                .map(|item| item["state"].as_str().unwrap())
                .unwrap_or("absent");
            if running["containers"].as_array().unwrap().is_empty()
                && matches!(state, "absent" | "SANDBOX_NOTREADY")
            {
                break state.to_owned();
            }
            sleep(Duration::from_millis(120)).await;
        }
    })
    .await
    .expect("original node process did not stop");
    assert_eq!(
        fixture.allocations.get(&name).await.unwrap().finalizers(),
        [RECEIPT_HOLD]
    );
    let stored_observation = serde_json::to_vec(&complete).unwrap();
    let persisted: AllocationObservation = serde_json::from_slice(&stored_observation).unwrap();
    writer
        .acknowledge_api_collection(&intent, &persisted.receipt)
        .await
        .unwrap();
    await_absent(fixture, &name).await;
    operator::shutdown(stop, task).await;

    // The raw trusted fixture creates an exact spec copy under the old name.
    // Even the same intent must not authorize effects using the old UID.
    let replacement = writable
        .create(&PostParams::default(), &original_submission)
        .await
        .unwrap();
    assert_ne!(replacement.uid(), original_api.uid());
    assert!(matches!(
        writer.request_collection(&intent, &receipt).await,
        Err(ControlError::OriginalUnavailable)
    ));
    assert!(matches!(
        writer.acknowledge_api_collection(&intent, &receipt).await,
        Err(ControlError::OriginalUnavailable)
    ));
    let replacement_unchanged = fixture.allocations.get(&name).await.unwrap();
    assert_eq!(
        replacement.resource_version(),
        replacement_unchanged.resource_version()
    );
    assert!(replacement_unchanged.metadata.deletion_timestamp.is_none());
    let fresh = writer.recover(&intent).await.unwrap().unwrap().receipt;
    writer.request_collection(&intent, &fresh).await.unwrap();
    #[cfg(feature = "postgres")]
    let postgres_operator = operator_config.clone();
    #[cfg(feature = "postgres")]
    let postgres_scope = scope.clone();
    let (stop, task) = operator::start(operator_config, scope);
    let undispatched =
        await_observation(&writer, &intent, &fresh, |o| o.pod_object_collected).await;
    assert!(undispatched.status.unwrap().pod_uid.is_none());
    assert!(fixture.pods.get_opt(&name).await.unwrap().is_none());
    writer
        .acknowledge_api_collection(&intent, &fresh)
        .await
        .unwrap();
    await_absent(fixture, &name).await;
    operator::shutdown(stop, task).await;

    println!(
        "goldenhoop-control-reservation={}",
        json!({
            "installation_id":receipt.installation_id,
            "allocation":name, "original_allocation_uid":receipt.allocation_uid,
            "replacement_allocation_uid":fresh.allocation_uid, "original_pod_uid":pod_uid,
            "node":node, "native_container":container, "cri_runtime_type":native_info["info"]["runtimeType"],
            "cri_after_restarted_operator_collection":terminal_native,
            "inactive_binding_refused_without_creating":true,
            "writer_cannot_manage_pods_secrets_or_status":true,
            "restart_recovered_exact_prepared_intent":true,
            "wrong_uid_cas_rejected":true,
            "live_receipt_hold_cannot_be_removed":true,
            "explicit_collection_persisted_with_operator_offline":true,
            "original_pod_and_native_process_collected":true,
            "collection_receipt_retained_until_acknowledgement":true,
            "copied_spec_replacement_untouched_by_old_receipt":true,
            "original_and_fixture_replacement_receipts_removed":true
        })
    );
    ControlFixture {
        #[cfg(feature = "postgres")]
        writer: durable_writer,
        #[cfg(feature = "postgres")]
        operator: postgres_operator,
        #[cfg(feature = "postgres")]
        scope: postgres_scope,
    }
}

fn dry_run() -> PostParams {
    PostParams {
        dry_run: true,
        ..Default::default()
    }
}

fn original_request(intent: &AllocationIntent, scope: &Scope) -> PodAllocation {
    let spec = serde_json::to_value(intent).unwrap()["spec"].clone();
    let mut original = PodAllocation::new(&intent.name(), serde_json::from_value(spec).unwrap());
    original.metadata.namespace = Some(scope.namespace.clone());
    original.metadata.finalizers = Some(vec![FINALIZER.into(), RECEIPT_HOLD.into()]);
    original
}

async fn await_admission(api: &Api<PodAllocation>, scope: &Scope, original: &PodAllocation) {
    let mut missing = original.clone();
    missing.metadata.finalizers = Some(vec![FINALIZER.into()]);
    timeout(Duration::from_secs(10), async {
        loop {
            let proof = api.create(&dry_run(), &missing).await;
            if matches!(proof, Err(kube::Error::Api(ref denied)) if crate::control_admission::missing_hold_denied(scope, denied)) {
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
    }).await.expect("control admission policy did not become active");
}

async fn deny_hold_removal(api: &Api<PodAllocation>, original: &PodAllocation) {
    let result = api.patch(&original.name_any(), &PatchParams { dry_run: true, ..Default::default() },
        &Patch::Merge(json!({"metadata":{"uid":original.uid(),"resourceVersion":original.resource_version(),"finalizers":[]}}))).await;
    assert!(
        matches!(result, Err(kube::Error::Api(ref denied)) if denied.code == 403 && denied.message.contains("receipt hold changes only after original collection")),
        "control admission unexpectedly allowed live receipt mutation: {result:?}",
    );
}

async fn await_observation(
    writer: &ControlReservations,
    intent: &AllocationIntent,
    receipt: &AllocationReceipt,
    test: impl Fn(&AllocationObservation) -> bool,
) -> AllocationObservation {
    timeout(Duration::from_secs(25), async {
        loop {
            let observation = writer.observe(intent, receipt).await.unwrap();
            if test(&observation) {
                break observation;
            }
            sleep(Duration::from_millis(120)).await;
        }
    })
    .await
    .expect("original reservation did not reach its expected observation")
}

async fn await_absent(fixture: &Fixture, name: &str) {
    timeout(Duration::from_secs(10), async {
        while fixture.allocations.get_opt(name).await.unwrap().is_some() {
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("acknowledged fixture receipt was not removed");
}
