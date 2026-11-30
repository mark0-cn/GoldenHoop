use std::{future::Future, sync::Arc, time::Duration};

use chrono::Utc;
use futures_util::{StreamExt, pin_mut};
use k8s_openapi::api::core::v1::Pod;
use kube::{
    Api, Config, ResourceExt,
    api::ListParams,
    runtime::{
        Controller,
        controller::{Action, Config as ControllerConfig},
        watcher,
    },
};
use thiserror::Error;
use tokio::time::timeout;

use crate::{
    Outcome, PodAllocation, ReconcileError, Reconciler, Scope, reservation::INSTALLATION_LABEL,
};

const OBSERVATION_LIMIT: Duration = Duration::from_secs(20);
const EXIT_OBSERVATION_LIMIT: Duration = Duration::from_secs(62);
const MAX_IDLE: Duration = Duration::from_secs(300);

#[derive(Debug, Error)]
pub enum OperatorError {
    #[error(transparent)]
    Scope(#[from] ReconcileError),
    #[error("cannot list scoped Kubernetes objects: {0}")]
    List(#[from] kube::Error),
    #[error("operator startup timed out")]
    StartupTimeout,
}

/// Run the reservation controller for one explicitly bound namespace. A
/// graceful shutdown drains its bounded in-flight reconciliations.
pub async fn run_operator(
    config: Config,
    scope: Scope,
    shutdown: impl Future<Output = ()> + Send + Sync + 'static,
) -> Result<(), OperatorError> {
    run(Reconciler::new(config, scope)?, shutdown).await
}

#[cfg(target_os = "linux")]
pub async fn run_operator_with_node_router(
    config: Config,
    scope: Scope,
    router: crate::NodeRouter,
    shutdown: impl Future<Output = ()> + Send + Sync + 'static,
) -> Result<(), OperatorError> {
    run(
        Reconciler::new(config, scope)?.with_node_router(router)?,
        shutdown,
    )
    .await
}

async fn run(
    context: Reconciler,
    shutdown: impl Future<Output = ()> + Send + Sync + 'static,
) -> Result<(), OperatorError> {
    let context = Arc::new(context);
    let selector = format!("{INSTALLATION_LABEL}={}", context.scope.installation_id);
    let allocations: Api<PodAllocation> =
        Api::namespaced(context.client.clone(), &context.scope.namespace);
    let pods: Api<Pod> = Api::namespaced(context.client.clone(), &context.scope.namespace);
    timeout(OBSERVATION_LIMIT, async {
        context.bound_namespace().await?;
        // Check the CRD and the restricted API permissions before entering
        // the controller's watch and reconnect loop.
        allocations.list(&ListParams::default().limit(1)).await?;
        pods.list(&ListParams::default().limit(1).labels(&selector))
            .await?;
        Ok::<_, OperatorError>(())
    })
    .await
    .map_err(|_| OperatorError::StartupTimeout)??;

    let results = Controller::new(allocations, watcher::Config::default())
        .owns(pods, watcher::Config::default().labels(&selector))
        .with_config(ControllerConfig::default().concurrency(4))
        .graceful_shutdown_on(shutdown)
        .run(reconcile, retry, context);
    pin_mut!(results);
    while let Some(result) = results.next().await {
        if let Err(error) = result {
            eprintln!("Kubernetes reservation observation failed: {error}");
        }
    }
    Ok(())
}

async fn reconcile(
    allocation: Arc<PodAllocation>,
    context: Arc<Reconciler>,
) -> Result<Action, ReconcileError> {
    // The watch is an enqueue hint. Only the reconciler's own fresh reads
    // can authorize a change to the original allocation or Pod.
    if allocation.spec.installation_id != context.scope.installation_id {
        return Ok(Action::await_change());
    }
    let name = allocation.name_any();
    let budget = if allocation.spec.confirm_native_exit && context.has_exit_route() {
        EXIT_OBSERVATION_LIMIT
    } else {
        OBSERVATION_LIMIT
    };
    let outcome = timeout(budget, Box::pin(context.reconcile(&name)))
        .await
        .map_err(|_| ReconcileError::Deadline)??;
    Ok(match outcome {
        Outcome::AllocationAbsent | Outcome::ObjectCollected => Action::await_change(),
        Outcome::CollectionPending | Outcome::ActivationPending | Outcome::BindingPending => {
            Action::requeue(Duration::from_secs(1))
        }
        Outcome::DispatchUncertain => Action::requeue(Duration::from_secs(5)),
        Outcome::Gated | Outcome::Released | Outcome::OriginalAbsent => {
            let remaining = (allocation.spec.expires_at - Utc::now())
                .to_std()
                .unwrap_or_default();
            Action::requeue(remaining.clamp(Duration::from_millis(100), MAX_IDLE))
        }
    })
}

fn retry(_: Arc<PodAllocation>, error: &ReconcileError, _: Arc<Reconciler>) -> Action {
    let delay = match error {
        ReconcileError::Api(kube::Error::Api(response)) if response.code == 409 => {
            Duration::from_millis(300)
        }
        ReconcileError::Intent => return Action::await_change(),
        ReconcileError::Ownership
        | ReconcileError::Isolation
        | ReconcileError::NotGated
        | ReconcileError::ActivationUnverified
        | ReconcileError::AdmissionUnverified
        | ReconcileError::NetworkUnverified => Duration::from_secs(30),
        _ => Duration::from_secs(5),
    };
    Action::requeue(delay)
}
