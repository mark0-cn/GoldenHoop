//! Read-only acceptance of the installed NVIDIA allocation and Pod policies.

use chrono::{TimeDelta, Utc};
use kube::{Api, Client, Config, ResourceExt, api::PostParams};
use serde::Serialize;
use thiserror::Error;
use tokio::time::{Duration, timeout};
use uuid::Uuid;

use super::{Container, Intent, Pod, PodAllocation, Quantity, ReconcileError, Scope};
use crate::{
    ControlError, ControlReservations, ReservationRequest,
    admission::{nvidia_shape_denied, prove_admission},
    control_admission::missing_hold_denied,
    gpu::NVIDIA_GPU,
};

#[derive(Debug, Error)]
pub enum NvidiaAdmissionError {
    #[error(transparent)]
    Control(#[from] ControlError),
    #[error(transparent)]
    Reconcile(#[from] ReconcileError),
    #[error(transparent)]
    Api(#[from] kube::Error),
    #[error("NVIDIA admission observation did not settle before its deadline")]
    Timeout,
    #[error("NVIDIA admission is unconfirmed: {0}")]
    Evidence(&'static str),
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NvidiaAdmissionReceipt {
    protocol: u8,
    installation_id: Uuid,
    namespace: String,
    namespace_uid: String,
    runtime_class: String,
    runtime_class_uid: String,
    image: String,
    max_devices: u32,
    kubernetes_version: String,
    outcomes: std::collections::BTreeMap<&'static str, &'static str>,
}

fn evidence(ok: bool, message: &'static str) -> Result<(), NvidiaAdmissionError> {
    ok.then_some(())
        .ok_or(NvidiaAdmissionError::Evidence(message))
}

/// Exercise the existing writer and operator admission rules using only
/// server dry-runs. A positive response never authorizes scheduling.
pub async fn verify_nvidia_admission(
    scope: Scope,
    writer: Config,
    operator: Config,
) -> Result<NvidiaAdmissionReceipt, NvidiaAdmissionError> {
    evidence(
        writer.cluster_url == operator.cluster_url
            && writer.cluster_url.scheme_str() == Some("https")
            && !writer.accept_invalid_certs
            && !operator.accept_invalid_certs,
        "credentials must address the same certificate-verified Kubernetes server",
    )?;
    timeout(
        Duration::from_secs(75),
        Box::pin(verify(scope, writer, operator)),
    )
    .await
    .map_err(|_| NvidiaAdmissionError::Timeout)?
}

async fn verify(
    scope: Scope,
    writer: Config,
    operator: Config,
) -> Result<NvidiaAdmissionReceipt, NvidiaAdmissionError> {
    let Some((gpu, gvisor)) = scope
        .gvisor_nvidia
        .as_ref()
        .zip(scope.gvisor_loopback.as_ref())
    else {
        return Err(NvidiaAdmissionError::Evidence(
            "a guarded NVIDIA scope is required",
        ));
    };
    let image = scope
        .agent_image
        .clone()
        .ok_or(NvidiaAdmissionError::Evidence(
            "a pinned supervisor image is required",
        ))?;
    let control = ControlReservations::new(writer.clone(), scope.clone())?;
    let allocations = Api::<PodAllocation>::namespaced(Client::try_from(writer)?, &scope.namespace);
    let operator = Client::try_from(operator)?;
    let version = operator.apiserver_version().await?.git_version;
    let pods = Api::<Pod>::namespaced(operator, &scope.namespace);
    let request = |gpu_count| ReservationRequest {
        sandbox_id: Uuid::new_v4(),
        generation: 1,
        expires_at: Utc::now() + TimeDelta::minutes(2),
        image: image.clone(),
        cpu_millis: 250,
        memory_mib: 384,
        confirm_native_exit: true,
        supervised_agent: true,
        host_task_limit: Some(96),
        volume_mounts: Vec::new(),
        gpu_count,
    };
    let dry = PostParams {
        dry_run: true,
        ..Default::default()
    };
    let prepared = control.prepare(request(Some(gpu.max_devices)))?;
    let original = Box::pin(control.verify_submission(&prepared)).await?;
    let mut outcomes = std::collections::BTreeMap::new();
    let mut over = original.clone();
    over.spec.gpu_count = Some(gpu.max_devices + 1);
    let rejected = allocations.create(&dry, &over).await;
    let rejection = match rejected {
        Err(kube::Error::Api(ref response)) if missing_hold_denied(&scope, response) => {
            "admission_denied"
        }
        Err(kube::Error::Api(ref response))
            if gpu.max_devices == goldenhoop_protocol::MAX_SANDBOX_GPUS
                && response.code == 422
                && response.message.contains("spec.gpuCount") =>
        {
            "schema_denied"
        }
        _ => {
            return Err(NvidiaAdmissionError::Evidence(
                "allocation above the original GPU limit was not denied",
            ));
        }
    };
    outcomes.insert("allocation_above_limit", rejection);

    let accepted = allocations.create(&dry, &original).await?;
    evidence(
        accepted.spec == prepared.spec,
        "admission changed the original GPU allocation",
    )?;
    let intent = Intent::new(&accepted, &scope, &accepted.name_any())?;
    let pod = intent.pod(&accepted.spec);
    let gated = Box::pin(prove_admission(&scope, &pods, &pod)).await?;
    intent.require_gate(&gated, &accepted.spec)?;
    outcomes.insert("original_gpu_pod", "accepted_with_gate");

    let cpu = control.prepare(request(None))?;
    let cpu = allocations.create(&dry, &cpu.allocation(&scope)).await?;
    evidence(
        cpu.spec.gpu_count.is_none(),
        "CPU allocation acquired a device count",
    )?;
    let cpu_intent = Intent::new(&cpu, &scope, &cpu.name_any())?;
    let cpu_pod = pods.create(&dry, &cpu_intent.pod(&cpu.spec)).await?;
    cpu_intent.require_gate(&cpu_pod, &cpu.spec)?;
    outcomes.insert("cpu_only_pod", "accepted_without_devices");

    let mut over = pod.clone();
    devices(
        &mut over.spec.as_mut().unwrap().containers[0],
        Some(gpu.max_devices + 1),
    );
    let mut guard = pod.clone();
    devices(
        &mut guard
            .spec
            .as_mut()
            .unwrap()
            .init_containers
            .as_mut()
            .unwrap()[0],
        Some(1),
    );
    for (case, altered) in [("pod_above_limit", over), ("gpu_on_guard", guard)] {
        let response = pods.create(&dry, &altered).await;
        evidence(
            matches!(response, Err(kube::Error::Api(ref status)) if nvidia_shape_denied(&scope, status)),
            case,
        )?;
        outcomes.insert(case, "admission_denied");
    }
    let mut changed = vec![("missing_gpu_binding", None)];
    if gpu.max_devices > 1 {
        changed.push(("changed_gpu_binding", Some(gpu.max_devices - 1)));
    }
    for (case, count) in changed {
        let mut altered = pod.clone();
        devices(&mut altered.spec.as_mut().unwrap().containers[0], count);
        let result = match pods.create(&dry, &altered).await {
            Ok(preview) => {
                evidence(intent.require_gate(&preview, &accepted.spec).is_err(), case)?;
                "denied_before_scheduling"
            }
            Err(kube::Error::Api(ref status)) if nvidia_shape_denied(&scope, status) => {
                "admission_denied"
            }
            Err(error) => return Err(error.into()),
        };
        outcomes.insert(case, result);
    }
    for name in [accepted.name_any(), cpu.name_any()] {
        evidence(
            allocations.get_opt(&name).await?.is_none() && pods.get_opt(&name).await?.is_none(),
            "a dry-run allocation or Pod was persisted",
        )?;
    }
    outcomes.insert("dry_run_objects_absent", "confirmed");
    Ok(NvidiaAdmissionReceipt {
        protocol: 1,
        installation_id: scope.installation_id,
        namespace: scope.namespace.clone(),
        namespace_uid: scope.namespace_uid.clone(),
        runtime_class: gvisor.runtime_class.clone(),
        runtime_class_uid: scope.runtime_classes[&gvisor.runtime_class].clone(),
        image,
        max_devices: gpu.max_devices,
        kubernetes_version: version,
        outcomes,
    })
}

fn devices(container: &mut Container, count: Option<u32>) {
    let resources = container
        .resources
        .as_mut()
        .expect("canonical guarded container resources");
    for quantities in [&mut resources.requests, &mut resources.limits] {
        let quantities = quantities.get_or_insert_with(Default::default);
        if let Some(count) = count {
            quantities.insert(NVIDIA_GPU.into(), Quantity(count.to_string()));
        } else {
            quantities.remove(NVIDIA_GPU);
        }
    }
}
