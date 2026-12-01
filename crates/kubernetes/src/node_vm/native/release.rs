//! Release only the original reservation after its native receipt is durable.
use kube::api::{DeleteParams, Patch, PatchParams, Preconditions};
use serde_json::json;

use super::*;

impl NodeVmJournal {
    /// Perform one bounded step. True means a fresh read confirmed the original
    /// UID is no longer present. Repeated calls never touch a replacement.
    pub async fn release_reservation(
        &self,
        writer: &Client,
        scope: &NodeVmScope,
        sandbox: Uuid,
    ) -> Result<bool, NodeVmWorkerError> {
        let closed = self.read(sandbox).await?;
        if closed.phase != NodeVmPhase::Closed || closed.collection.is_none() {
            return Err(NodeVmWorkerError::Phase);
        }
        let placement = &closed.boot.placement;
        if placement.installation != scope.installation
            || placement.namespace_uid != scope.namespace_uid
            || !dns_name(&scope.namespace)
        {
            return Err(NodeVmWorkerError::Ownership);
        }
        tokio::time::timeout(KUBERNETES_BUDGET, async {
            let namespace = Api::<Namespace>::all(writer.clone())
                .get(&scope.namespace)
                .await
                .map_err(NodeVmPlacementError::from)?;
            if object_uid(namespace.metadata.uid.as_deref()) != Some(placement.namespace_uid) {
                return Err(NodeVmWorkerError::Ownership);
            }
            let pods = Api::<Pod>::namespaced(writer.clone(), &scope.namespace);
            let name = reservation_name(placement.submission);
            let Some(pod) = pods
                .get_opt(&name)
                .await
                .map_err(NodeVmPlacementError::from)?
            else {
                return Ok(true);
            };
            let uid =
                object_uid(pod.metadata.uid.as_deref()).ok_or(NodeVmWorkerError::Ownership)?;
            if uid != placement.pod_uid {
                return Ok(true);
            }
            let version = pod
                .metadata
                .resource_version
                .filter(|value| !value.is_empty())
                .ok_or(NodeVmWorkerError::Ownership)?;
            if pod.metadata.deletion_timestamp.is_none() {
                original_write(
                    pods.delete(
                        &name,
                        &DeleteParams {
                            preconditions: Some(Preconditions {
                                uid: Some(placement.pod_uid.to_string()),
                                resource_version: Some(version),
                            }),
                            ..Default::default()
                        },
                    )
                    .await,
                )?;
                return Ok(false);
            }
            let mut finalizers = pod.metadata.finalizers.unwrap_or_default();
            if finalizers.iter().any(|f| f == RESERVATION_HOLD) {
                finalizers.retain(|f| f != RESERVATION_HOLD);
                original_write(
                    pods.patch(
                        &name,
                        &PatchParams::default(),
                        &Patch::Merge(json!({
                            "metadata": {
                                "uid":placement.pod_uid,
                                "resourceVersion": version,
                                "finalizers": finalizers
                            }
                        })),
                    )
                    .await,
                )?;
            }
            Ok(false)
        })
        .await
        .map_err(|_| NodeVmWorkerError::Unconfirmed)?
    }
}

fn original_write<T>(result: Result<T, kube::Error>) -> Result<(), NodeVmWorkerError> {
    match result {
        // A disappearing or changed object requires a fresh observation.
        Ok(_) => Ok(()),
        Err(kube::Error::Api(error)) if matches!(error.code, 404 | 409) => Ok(()),
        Err(error) => Err(NodeVmPlacementError::from(error).into()),
    }
}
