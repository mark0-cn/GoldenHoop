//! Control-side reservation intents and acknowledgements. Only the operator
//! owns Pod effects; these receipts report Kubernetes objects, not node exit.

use std::{future::Future, time::Duration};

use chrono::{DateTime, Utc};
use kube::{
    Api, Config, ResourceExt,
    api::{
        DeleteParams, ObjectMeta, Patch, PatchParams, PostParams, Preconditions, PropagationPolicy,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;
use tokio::time::timeout;
use uuid::Uuid;

use crate::{
    AllocationSpec, AllocationStatus, Isolation, PodAllocation, ReconcileError, Reconciler, Scope,
    control_admission::missing_hold_denied,
    reservation::{FINALIZER, digest_pinned},
};

pub(crate) const RECEIPT_HOLD: &str = "goldenhoop.io/control-collection-receipt";
const API_BUDGET: Duration = Duration::from_secs(10);

#[derive(Debug, Error)]
pub enum ControlError {
    #[error("invalid prepared allocation intent")]
    Intent,
    #[error(
        "a reservation already occupies this name; recover the submitted intent by observation"
    )]
    AlreadyPresent,
    #[error("the original allocation is absent or cannot be identified")]
    OriginalUnavailable,
    #[error("Kubernetes admission does not confirm the control receipt hold")]
    Admission,
    #[error("the operator has not confirmed collection of the original Pod object")]
    CollectionPending,
    #[error("control reservation observation timed out")]
    Deadline,
    #[error("the allocation write ended without a confirmed result")]
    Unconfirmed,
    #[error("the original allocation changed before its conditional write")]
    ConcurrentChange,
    #[error(transparent)]
    Reconcile(#[from] ReconcileError),
}

impl From<kube::Error> for ControlError {
    fn from(error: kube::Error) -> Self {
        Self::Reconcile(ReconcileError::Api(error))
    }
}

#[derive(Clone, Debug)]
pub struct ReservationRequest {
    pub sandbox_id: Uuid,
    pub generation: u64,
    pub expires_at: DateTime<Utc>,
    pub image: String,
    pub cpu_millis: u32,
    pub memory_mib: u32,
    pub confirm_native_exit: bool,
    pub supervised_agent: bool,
    pub host_task_limit: Option<u32>,
    pub volume_mounts: Vec<crate::KubernetesVolumeMount>,
    pub gpu_count: Option<u32>,
}

/// Persist this prepared intent before sending its single dispatch. Recover
/// with this same value after a lost reply, rather than preparing a new one.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AllocationIntent {
    pub(crate) namespace_uid: String,
    pub(crate) spec: AllocationSpec,
}

impl AllocationIntent {
    pub fn name(&self) -> String {
        format!("ghp-{}", self.spec.sandbox_id.simple())
    }

    pub(crate) fn validate(&self, scope: &Scope) -> Result<(), ControlError> {
        let valid_profile = match self.spec.isolation {
            Isolation::Gvisor => self.spec.guest_task_limit.is_none(),
            Isolation::Kata => {
                self.spec.managed_kata()
                    && self.spec.supervised_agent
                    && self.spec.volume_mounts.is_empty()
                    && self.spec.valid_guest_agent(scope)
                    && scope.kata_detached.as_ref().is_some_and(|kata| {
                        kata.runtime_class == self.spec.runtime_class
                            && self.spec.loopback_guard_image.as_ref() == Some(&kata.guard_image)
                            && scope.runtime_classes.get(&kata.runtime_class)
                                == Some(&self.spec.runtime_class_uid)
                    })
            }
        };
        if self.namespace_uid != scope.namespace_uid
            || self.spec.installation_id != scope.installation_id
            || self.spec.sandbox_id.is_nil()
            || self.spec.submission_id.is_none_or(|id| id.is_nil())
            || !valid_profile
            || !self.spec.activate
            || !self
                .spec
                .loopback_guard_image
                .as_deref()
                .is_some_and(digest_pinned)
            || !digest_pinned(&self.spec.image)
            || (self.spec.supervised_agent && !self.spec.confirm_native_exit)
            || !self.spec.valid_host_task_limit()
            || !self.spec.valid_gpu(scope)
            || !crate::reservation::valid_volume_mounts(&self.spec, scope)
            || !(1..=9_007_199_254_740_991).contains(&self.spec.generation)
            || !(1..=64_000).contains(&self.spec.cpu_millis)
            || !(32..=262_144).contains(&self.spec.memory_mib)
        {
            return Err(ControlError::Intent);
        }
        Ok(())
    }

    pub(crate) fn allocation(&self, scope: &Scope) -> PodAllocation {
        let mut value = PodAllocation::new(&self.name(), self.spec.clone());
        value.metadata.namespace = Some(scope.namespace.clone());
        value.metadata.finalizers = Some(vec![FINALIZER.into(), RECEIPT_HOLD.into()]);
        value
    }
}

/// Persist this exact Kubernetes identity when it is first observed.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AllocationReceipt {
    pub allocation: String,
    pub allocation_uid: String,
    pub namespace_uid: String,
    pub installation_id: Uuid,
    pub submission_id: Uuid,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AllocationObservation {
    pub receipt: AllocationReceipt,
    pub status: Option<AllocationStatus>,
    pub deletion_requested: bool,
    /// This covers only the original Pod's Kubernetes object. Command
    /// termination and reachable-node cleanup have their own evidence.
    pub pod_object_collected: bool,
}

pub struct ControlReservations(Reconciler);

impl ControlReservations {
    pub fn new(config: Config, scope: Scope) -> Result<Self, ControlError> {
        Ok(Self(Reconciler::new(config, scope)?))
    }

    pub fn prepare(&self, request: ReservationRequest) -> Result<AllocationIntent, ControlError> {
        self.prepare_for(request, Isolation::Gvisor)
    }

    pub fn prepare_kata(
        &self,
        request: ReservationRequest,
    ) -> Result<AllocationIntent, ControlError> {
        self.prepare_for(request, Isolation::Kata)
    }

    pub(crate) fn prepare_for(
        &self,
        request: ReservationRequest,
        isolation: Isolation,
    ) -> Result<AllocationIntent, ControlError> {
        let scope = &self.0.scope;
        let (runtime_class, guard_image, guest_task_limit) = match isolation {
            Isolation::Gvisor => {
                let guard = scope.gvisor_loopback.as_ref().ok_or(ControlError::Intent)?;
                if request.supervised_agent && !scope.supervised_image(&request.image) {
                    return Err(ControlError::Intent);
                }
                (&guard.runtime_class, &guard.guard_image, None)
            }
            Isolation::Kata => {
                let kata = scope.kata_detached.as_ref().ok_or(ControlError::Intent)?;
                let agent = kata.agent.as_ref().ok_or(ControlError::Intent)?;
                (
                    &kata.runtime_class,
                    &kata.guard_image,
                    Some(agent.guest_task_limit),
                )
            }
        };
        let intent = AllocationIntent {
            namespace_uid: scope.namespace_uid.clone(),
            spec: AllocationSpec {
                installation_id: scope.installation_id,
                sandbox_id: request.sandbox_id,
                submission_id: Some(Uuid::new_v4()),
                generation: request.generation,
                expires_at: request.expires_at,
                isolation,
                runtime_class: runtime_class.clone(),
                runtime_class_uid: scope.runtime_classes[runtime_class].clone(),
                loopback_guard_image: Some(guard_image.clone()),
                activate: true,
                confirm_native_exit: request.confirm_native_exit,
                supervised_agent: request.supervised_agent,
                host_task_limit: request.host_task_limit,
                guest_task_limit,
                volume_mounts: request.volume_mounts,
                gpu_count: request.gpu_count,
                image: request.image,
                cpu_millis: request.cpu_millis,
                memory_mib: request.memory_mib,
            },
        };
        intent.validate(scope)?;
        if intent.spec.expires_at <= Utc::now() {
            return Err(ControlError::Intent);
        }
        Ok(intent)
    }

    /// Submit exactly one create after proving the installation's active
    /// admission. A missing or lost response never triggers another create.
    /// Mounted, GPU and Kata allocations must go through the durable journal.
    pub async fn submit_once(
        &self,
        intent: &AllocationIntent,
    ) -> Result<AllocationObservation, ControlError> {
        if !intent.spec.volume_mounts.is_empty()
            || intent.spec.isolation == Isolation::Kata
            || intent.spec.gpu_count.is_some()
        {
            return Err(ControlError::Intent);
        }
        let proposed = Box::pin(self.verify_submission(intent)).await?;
        Box::pin(self.dispatch_verified(intent, &proposed)).await
    }

    pub(crate) async fn verify_submission(
        &self,
        intent: &AllocationIntent,
    ) -> Result<PodAllocation, ControlError> {
        let scope = &self.0.scope;
        intent.validate(scope)?;
        let namespace = bounded(self.0.bound_namespace()).await?;
        if namespace.metadata.deletion_timestamp.is_some() || Utc::now() >= intent.spec.expires_at {
            return Err(ControlError::Intent);
        }
        bounded(self.0.verify_class(&intent.spec)).await?;
        let api = self.api();
        let original = intent.allocation(scope);
        if bounded(api.get_opt(&intent.name())).await?.is_some() {
            return Err(ControlError::AlreadyPresent);
        }
        let dry_run = PostParams {
            dry_run: true,
            ..Default::default()
        };
        let mut invalid = original.clone();
        invalid.metadata.finalizers = Some(vec![FINALIZER.into()]);
        let result = bounded(api.create(&dry_run, &invalid)).await;
        if !matches!(result, Err(ControlError::Reconcile(ReconcileError::Api(kube::Error::Api(ref response)))
            ) if missing_hold_denied(scope, response))
        {
            return Err(ControlError::Admission);
        }
        let preview = bounded(api.create(&dry_run, &original)).await?;
        if !fresh_object_matches(&preview, &original)
            || bounded(self.0.bound_namespace())
                .await?
                .metadata
                .deletion_timestamp
                .is_some()
            || Utc::now() >= intent.spec.expires_at
        {
            return Err(ControlError::Admission);
        }

        Ok(original)
    }

    pub(crate) async fn dispatch_verified(
        &self,
        intent: &AllocationIntent,
        proposed: &PodAllocation,
    ) -> Result<AllocationObservation, ControlError> {
        let namespace = bounded(self.0.bound_namespace()).await?;
        if namespace.metadata.deletion_timestamp.is_some() || Utc::now() >= intent.spec.expires_at {
            return Err(ControlError::Intent);
        }
        let created = write(self.api().create(&PostParams::default(), proposed)).await?;
        if !fresh_object_matches(&created, proposed) {
            return Err(ControlError::Unconfirmed);
        }
        if bounded(self.0.bound_namespace()).await.is_err() {
            return Err(ControlError::Unconfirmed);
        }
        self.observation(intent, &created)
            .map_err(|_| ControlError::Unconfirmed)
    }

    #[cfg(feature = "postgres")]
    pub(crate) fn scope(&self) -> &Scope {
        &self.0.scope
    }

    #[cfg(feature = "postgres")]
    pub(crate) async fn original_api_object_absent(
        &self,
        intent: &AllocationIntent,
        receipt: &AllocationReceipt,
    ) -> Result<bool, ControlError> {
        let object = self.read(&self.api(), intent).await?;
        match object {
            None => Ok(true),
            Some(object) => {
                let uid = object
                    .uid()
                    .filter(|id| !id.is_empty())
                    .ok_or(ControlError::OriginalUnavailable)?;
                Ok(uid != receipt.allocation_uid)
            }
        }
    }

    /// Recover only the prepared, immutable intent. Observed absence does
    /// not say whether a previous request was sent or was collected.
    pub async fn recover(
        &self,
        intent: &AllocationIntent,
    ) -> Result<Option<AllocationObservation>, ControlError> {
        let api = self.api();
        let current = self.read(&api, intent).await?;
        current
            .as_ref()
            .map(|obj| self.observation(intent, obj))
            .transpose()
    }

    pub async fn observe(
        &self,
        intent: &AllocationIntent,
        receipt: &AllocationReceipt,
    ) -> Result<AllocationObservation, ControlError> {
        let (_, observed) = self.original(&self.api(), intent, receipt).await?;
        Ok(observed)
    }

    #[cfg(all(target_os = "linux", feature = "runtime"))]
    pub(crate) async fn workspace_request(
        &self,
        intent: &AllocationIntent,
        receipt: &AllocationReceipt,
        binding: &crate::NativePodBinding,
        observed: u32,
        desired: Option<u32>,
    ) -> Result<(u32, u32), ControlError> {
        use crate::reservation::growth::{CEILING, Growth, PREVIOUS, TARGET, budget};
        let api = self.api();
        let (object, current) = self.original(&api, intent, receipt).await?;
        let memory = budget(&object.spec, &self.0.scope).ok_or(ControlError::Intent)?;
        let maximum = memory.min(CEILING);
        let status = current
            .status
            .as_ref()
            .ok_or(ControlError::OriginalUnavailable)?;
        if current.deletion_requested
            || status.phase != crate::AllocationPhase::Released
            || object.spec.expires_at <= Utc::now()
            || status.native_binding.as_ref() != Some(binding)
            || status.pod_uid.as_ref() != Some(&binding.pod_uid)
            || status.termination.is_some()
        {
            return Err(ControlError::OriginalUnavailable);
        }
        let version = bounded(self.0.client.apiserver_version()).await?;
        if version.major != "1"
            || version
                .minor
                .trim_end_matches('+')
                .parse::<u32>()
                .unwrap_or_default()
                < 37
        {
            return Err(ControlError::Intent);
        }
        let change = Growth::read(&object, &self.0.scope)?;
        let requested = change.map_or_else(
            || crate::supervisor::initial_workspace_mib(memory),
            |g| g.to,
        );
        if observed != requested && change.is_none_or(|g| g.from != observed) {
            return Err(ControlError::OriginalUnavailable);
        }
        let Some(to) = desired else {
            return Ok((requested, maximum));
        };
        if to == requested {
            return Ok((to, maximum));
        }
        if requested != observed {
            return Err(ControlError::ConcurrentChange);
        }
        let g = Growth::new(memory, observed, to).map_err(|_| ControlError::Intent)?;
        let patch = json!({"metadata":{"uid":receipt.allocation_uid,
            "resourceVersion":resource_version(&object.metadata)?,
            "annotations":{(PREVIOUS):g.from.to_string(),(TARGET):g.to.to_string()}}});
        let accepted = write_original(api.patch(
            &receipt.allocation,
            &PatchParams::default(),
            &Patch::Merge(patch),
        ))
        .await?;
        if self.observation(intent, &accepted)?.receipt != *receipt
            || Growth::read(&accepted, &self.0.scope)? != Some(g)
        {
            return Err(ControlError::Unconfirmed);
        }
        Ok((to, maximum))
    }

    /// The operator independently observes deletionTimestamp and collects
    /// the Pod. Background propagation and the finalizers preserve the
    /// original receipt until the observation is acknowledged.
    pub async fn request_collection(
        &self,
        intent: &AllocationIntent,
        receipt: &AllocationReceipt,
    ) -> Result<(), ControlError> {
        let api = self.api();
        let (original, observed) = self.original(&api, intent, receipt).await?;
        if !observed.deletion_requested {
            let version = resource_version(&original.metadata)?;
            write_original(api.delete(
                &receipt.allocation,
                &DeleteParams {
                    propagation_policy: Some(PropagationPolicy::Background),
                    preconditions: Some(Preconditions {
                        uid: Some(receipt.allocation_uid.clone()),
                        resource_version: Some(version.to_owned()),
                    }),
                    ..Default::default()
                },
            ))
            .await?;
        }
        Ok(())
    }

    /// Only call after persisting the original API collection observation.
    /// A successful acknowledgement removes its audit hold, not a Pod.
    pub async fn acknowledge_api_collection(
        &self,
        intent: &AllocationIntent,
        receipt: &AllocationReceipt,
    ) -> Result<(), ControlError> {
        let api = self.api();
        let (original, observed) = self.original(&api, intent, receipt).await?;
        if !observed.deletion_requested
            || !observed.pod_object_collected
            || original.finalizers() != [RECEIPT_HOLD]
        {
            return Err(ControlError::CollectionPending);
        }
        let version = resource_version(&original.metadata)?;
        write_original(api.patch(
            &receipt.allocation,
            &PatchParams::default(),
            &Patch::Merge(json!({"metadata": {
                "uid": receipt.allocation_uid,
                "resourceVersion": version,
                "finalizers": [],
            }})),
        ))
        .await?;
        Ok(())
    }

    fn api(&self) -> Api<PodAllocation> {
        Api::namespaced(self.0.client.clone(), &self.0.scope.namespace)
    }

    async fn read(
        &self,
        api: &Api<PodAllocation>,
        intent: &AllocationIntent,
    ) -> Result<Option<PodAllocation>, ControlError> {
        intent.validate(&self.0.scope)?;
        bounded(self.0.bound_namespace()).await?;
        bounded(api.get_opt(&intent.name())).await
    }

    async fn original(
        &self,
        api: &Api<PodAllocation>,
        intent: &AllocationIntent,
        receipt: &AllocationReceipt,
    ) -> Result<(PodAllocation, AllocationObservation), ControlError> {
        let current = self
            .read(api, intent)
            .await?
            .ok_or(ControlError::OriginalUnavailable)?;
        let observed = self.observation(intent, &current)?;
        if &observed.receipt != receipt {
            return Err(ControlError::OriginalUnavailable);
        }
        Ok((current, observed))
    }

    fn observation(
        &self,
        intent: &AllocationIntent,
        observed: &PodAllocation,
    ) -> Result<AllocationObservation, ControlError> {
        if observed.spec != intent.spec
            || observed.metadata.namespace.as_deref() != Some(self.0.scope.namespace.as_str())
            || observed.name_any() != intent.name()
            || !observed.owner_references().is_empty()
            || !observed
                .finalizers()
                .iter()
                .any(|name| name == RECEIPT_HOLD)
        {
            return Err(ControlError::OriginalUnavailable);
        }
        let allocation_uid = observed
            .uid()
            .filter(|uid| !uid.is_empty())
            .ok_or(ControlError::OriginalUnavailable)?;
        let pod_object_collected = observed
            .status
            .as_ref()
            .is_some_and(|status| status.closed(&intent.spec))
            && !observed.finalizers().iter().any(|name| name == FINALIZER);
        if !pod_object_collected && !observed.finalizers().iter().any(|name| name == FINALIZER) {
            return Err(ControlError::OriginalUnavailable);
        }
        Ok(AllocationObservation {
            receipt: AllocationReceipt {
                allocation: intent.name(),
                allocation_uid,
                namespace_uid: intent.namespace_uid.clone(),
                installation_id: intent.spec.installation_id,
                submission_id: intent.spec.submission_id.ok_or(ControlError::Intent)?,
            },
            status: observed.status.clone(),
            deletion_requested: observed.metadata.deletion_timestamp.is_some(),
            pod_object_collected,
        })
    }
}

fn fresh_object_matches(observed: &PodAllocation, request: &PodAllocation) -> bool {
    observed.metadata.name == request.metadata.name
        && observed.metadata.namespace == request.metadata.namespace
        && observed.spec == request.spec
        && observed.metadata.deletion_timestamp.is_none()
        && observed.owner_references().is_empty()
        && observed.status.is_none()
        && observed.finalizers().len() == 2
        && observed.finalizers().iter().any(|name| name == FINALIZER)
        && observed
            .finalizers()
            .iter()
            .any(|name| name == RECEIPT_HOLD)
}

fn resource_version(meta: &ObjectMeta) -> Result<&str, ControlError> {
    meta.resource_version
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or(ControlError::OriginalUnavailable)
}

async fn bounded<T, E: Into<ControlError>>(
    call: impl Future<Output = Result<T, E>>,
) -> Result<T, ControlError> {
    timeout(API_BUDGET, call)
        .await
        .map_err(|_| ControlError::Deadline)?
        .map_err(Into::into)
}

async fn write<T>(call: impl Future<Output = Result<T, kube::Error>>) -> Result<T, ControlError> {
    timeout(API_BUDGET, call)
        .await
        .map_err(|_| ControlError::Unconfirmed)?
        .map_err(|_| ControlError::Unconfirmed)
}

pub(crate) async fn write_original<T>(
    call: impl Future<Output = Result<T, kube::Error>>,
) -> Result<T, ControlError> {
    timeout(API_BUDGET, call)
        .await
        .map_err(|_| ControlError::Unconfirmed)?
        .map_err(|error| match error {
            kube::Error::Api(response) if response.code == 409 => ControlError::ConcurrentChange,
            _ => ControlError::Unconfirmed,
        })
}
