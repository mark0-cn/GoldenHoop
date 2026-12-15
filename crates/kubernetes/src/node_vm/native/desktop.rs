//! Gate local Firecracker launches on a real Kubernetes scheduler binding.
//! The worker and the kubelet must share a boot ID. The sandbox store holds
//! the submission nonce and original Pod UID across process restarts.
use super::{NodeVmLaunchRequest, release::release_original_pod};
use crate::gateway::config::{json, kubeconfig};
use crate::node_vm::{NodeVmScope, reservation_name, reservation_uid};
use goldenhoop_protocol::{ApiError, ErrorCode, Sandbox};
use k8s_openapi::api::core::v1::{Namespace, Pod};
use kube::{Api, Client, api::PostParams};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Settings {
    scope: NodeVmScope,
    reader_kubeconfig: PathBuf,
    writer_kubeconfig: PathBuf,
    node: String,
}

pub struct DesktopPlacement {
    reader: Client,
    writer: Client,
    scope: NodeVmScope,
    node: String,
    boot: Uuid,
}

fn lost() -> ApiError {
    ApiError::new(
        ErrorCode::Conflict,
        "original desktop Kubernetes placement could not be confirmed",
    )
}
fn unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "Kubernetes desktop reservation unavailable",
    )
}

impl DesktopPlacement {
    /// Open two scoped Kubernetes clients and verify the dedicated namespace.
    pub async fn connect(path: &Path, installation: Uuid) -> Result<Self, ApiError> {
        let cfg: Settings = json(path)?;
        cfg.scope.validate().map_err(|_| lost())?;
        if cfg.scope.installation != installation
            || cfg.scope.eligible_nodes.len() != 1
            || !cfg.scope.eligible_nodes.contains_key(&cfg.node)
            || cfg.reader_kubeconfig == cfg.writer_kubeconfig
        {
            return Err(lost());
        }
        crate::reservation::configure_kube_tls();
        let (mut read, mut write) = tokio::try_join!(
            kubeconfig(&cfg.reader_kubeconfig),
            kubeconfig(&cfg.writer_kubeconfig)
        )?;
        if read.cluster_url != write.cluster_url {
            return Err(lost());
        }
        read.default_retry = false;
        write.default_retry = false;
        let this = Self {
            reader: Client::try_from(read).map_err(|_| unavailable())?,
            writer: Client::try_from(write).map_err(|_| unavailable())?,
            scope: cfg.scope,
            node: cfg.node,
            boot: std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .map_err(|_| lost())?
                .trim()
                .parse()
                .map_err(|_| lost())?,
        };
        this.namespace().await?;
        Ok(this)
    }
    async fn namespace(&self) -> Result<(), ApiError> {
        let ns = Api::<Namespace>::all(self.reader.clone())
            .get(&self.scope.namespace)
            .await
            .map_err(|_| unavailable())?;
        if ns.metadata.deletion_timestamp.is_some()
            || ns.metadata.uid.as_deref() != Some(self.scope.namespace_uid.to_string().as_str())
        {
            return Err(lost());
        }
        Ok(())
    }

    /// Identity pinned at worker startup for matching a read-only capacity
    /// sample to its node. This never authorizes a launch or proves a binding.
    pub fn observation_target(&self) -> Option<(&str, Uuid, Uuid, &str)> {
        Some((
            &self.node,
            *self.scope.eligible_nodes.get(&self.node)?,
            self.boot,
            &self.scope.pool,
        ))
    }

    /// Submit an unbound reservation once. A lost reply can only recover the
    /// same random name and complete resource shape, never a replacement.
    pub async fn submit(
        &self,
        sandbox: &Sandbox,
        submission: Uuid,
        create: bool,
    ) -> Result<Option<Uuid>, ApiError> {
        self.namespace().await?;
        let intent = launch(sandbox).intent(submission).map_err(|_| lost())?;
        let shape = self.scope.reservation_shape(&intent).map_err(|_| lost())?;
        let pods = Api::<Pod>::namespaced(self.reader.clone(), &self.scope.namespace);
        let name = reservation_name(submission);
        let current = match pods.get_opt(&name).await.map_err(|_| unavailable())? {
            Some(current) => current,
            None if !create => return Ok(None),
            None => {
                let pod = self.scope.reservation_pod(&intent).map_err(|_| lost())?;
                let created = Api::<Pod>::namespaced(self.writer.clone(), &self.scope.namespace)
                    .create(&PostParams::default(), &pod)
                    .await
                    .map_err(|_| unavailable())?;
                if created
                    .spec
                    .as_ref()
                    .is_none_or(|spec| spec.node_name.is_some())
                {
                    return Err(lost());
                }
                created
            }
        };
        reservation_uid(&current, &shape)
            .map(Some)
            .map_err(|_| lost())
    }

    /// A pending Pod cannot launch a VM. Verify the scheduler's binding,
    /// running holder, pinned namespace, Node UID and local kernel boot.
    pub async fn bound(
        &self,
        sandbox: &Sandbox,
        submission: Uuid,
        uid: Uuid,
    ) -> Result<bool, ApiError> {
        let intent = launch(sandbox).intent(submission).map_err(|_| lost())?;
        let observed = self
            .scope
            .observe(&self.reader, &intent, uid)
            .await
            .map_err(|error| match error {
                crate::NodeVmPlacementError::Api(kube::Error::Api(ref e)) if e.code == 404 => {
                    lost()
                }
                crate::NodeVmPlacementError::Api(_) => unavailable(),
                _ => lost(),
            })?;
        let Some(p) = observed else { return Ok(false) };
        if p.node != self.node || p.node_boot_id != self.boot {
            return Err(lost());
        }
        Ok(true)
    }

    /// Invoke only after the native VM is confirmed absent. Keep the local
    /// reservation charged until Kubernetes confirms deletion of the Pod.
    pub async fn release(&self, submission: Uuid, uid: Uuid) -> Result<(), ApiError> {
        for _ in 0..24 {
            if release_original_pod(&self.writer, &self.scope, submission, uid)
                .await
                .map_err(|_| unavailable())?
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Err(unavailable())
    }
}

fn launch(sandbox: &Sandbox) -> NodeVmLaunchRequest {
    NodeVmLaunchRequest {
        sandbox: sandbox.id,
        generation: 1,
        created_at: sandbox.created_at,
        expires_at: sandbox.expires_at,
        image: sandbox.image.clone(),
        resources: sandbox.resources.clone(),
    }
}
