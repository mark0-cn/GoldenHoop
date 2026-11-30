use std::collections::BTreeSet;

#[cfg(target_arch = "x86_64")]
use uuid::Uuid;

use super::*;
use crate::{NodeInventory, guard::GUARD_NAME, reservation::InventoryTarget};

const POD_UID: &str = "io.kubernetes.pod.uid";
const POD_NAMESPACE: &str = "io.kubernetes.pod.namespace";
const POD_NAME: &str = "io.kubernetes.pod.name";
const CONTAINER_NAME: &str = "io.kubernetes.container.name";
pub(crate) const INVENTORY_LIMIT: usize = 128;

impl Cri {
    #[cfg(target_arch = "x86_64")]
    pub(crate) async fn kata_objects_absent(
        &mut self,
        uid: Uuid,
        sandbox: &str,
    ) -> Result<bool, NodeExecError> {
        let labels = || HashMap::from([(POD_UID.to_owned(), uid.to_string())]);
        let by_uid: ListSandboxesResponse = self
            .call(
                "/runtime.v1.RuntimeService/ListPodSandbox",
                ListSandboxesRequest {
                    filter: Some(SandboxFilter { labels: labels() }),
                },
                INSPECT_LIMIT,
            )
            .await
            .map_err(|_| NodeExecError::RuntimeUnavailable)?;
        if !by_uid.items.is_empty() {
            return Ok(false);
        }
        let exact: Result<SandboxStatusResponse, _> = self
            .call(
                "/runtime.v1.RuntimeService/PodSandboxStatus",
                SandboxStatusRequest {
                    sandbox_id: sandbox.to_owned(),
                    verbose: false,
                },
                INSPECT_LIMIT,
            )
            .await;
        match exact {
            Err(status) if status.code() == tonic::Code::NotFound => {}
            Ok(_) => return Ok(false),
            Err(_) => return Err(NodeExecError::RuntimeUnavailable),
        }
        for filter in [
            ContainerFilter {
                labels: labels(),
                sandbox: String::new(),
            },
            ContainerFilter {
                labels: HashMap::new(),
                sandbox: sandbox.to_owned(),
            },
        ] {
            let containers: ListContainersResponse = self
                .call(
                    "/runtime.v1.RuntimeService/ListContainers",
                    ListContainersRequest {
                        filter: Some(filter),
                    },
                    INSPECT_LIMIT,
                )
                .await
                .map_err(|_| NodeExecError::RuntimeUnavailable)?;
            if !containers.items.is_empty() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(crate) async fn inventory(
        &mut self,
        target: &InventoryTarget,
    ) -> Result<NodeInventory, NodeExecError> {
        self.sample(target).await.map(|(inventory, _)| inventory)
    }

    pub(crate) async fn terminal_inventory(
        &mut self,
        target: &InventoryTarget,
    ) -> Result<bool, NodeExecError> {
        self.sample(target).await.map(|(_, terminal)| terminal)
    }

    async fn sample(
        &mut self,
        target: &InventoryTarget,
    ) -> Result<(NodeInventory, bool), NodeExecError> {
        let uid = target.pod_uid.to_string();
        // Select by UID, then check name and namespace independently. Narrowing
        // the server filter further would hide inconsistent identity records.
        let selector = || HashMap::from([(POD_UID.to_owned(), uid.clone())]);
        let sandboxes: ListSandboxesResponse = self
            .call(
                "/runtime.v1.RuntimeService/ListPodSandbox",
                ListSandboxesRequest {
                    filter: Some(SandboxFilter { labels: selector() }),
                },
                INSPECT_LIMIT,
            )
            .await
            .map_err(|_| NodeExecError::RuntimeUnavailable)?;
        let containers: ListContainersResponse = self
            .call(
                "/runtime.v1.RuntimeService/ListContainers",
                ListContainersRequest {
                    filter: Some(ContainerFilter {
                        labels: selector(),
                        sandbox: String::new(),
                    }),
                },
                INSPECT_LIMIT,
            )
            .await
            .map_err(|_| NodeExecError::RuntimeUnavailable)?;
        if sandboxes.items.len() > INVENTORY_LIMIT || containers.items.len() > INVENTORY_LIMIT {
            return Err(NodeExecError::OutputLimit);
        }
        let matches_labels = |labels: &HashMap<String, String>| {
            [
                (POD_UID, uid.as_str()),
                (POD_NAMESPACE, target.namespace.as_str()),
                (POD_NAME, target.allocation.as_str()),
            ]
            .iter()
            .all(|&(key, value)| labels.get(key).is_some_and(|label| label == value))
        };
        let mut ids = BTreeSet::new();
        let mut ready_sandboxes = 0;
        for sandbox in &sandboxes.items {
            if !native_id(&sandbox.id)
                || !ids.insert(sandbox.id.as_str())
                || sandbox.runtime_handler != LOOPBACK_HANDLER
                || sandbox.created_at <= 0
                || !matches!(sandbox.state, 0 | 1)
                || !matches_labels(&sandbox.labels)
                || !sandbox.metadata.as_ref().is_some_and(|meta| {
                    meta.uid == uid
                        && meta.namespace == target.namespace
                        && meta.name == target.allocation
                })
            {
                return Err(NodeExecError::RuntimeIdentity);
            }
            ready_sandboxes += u32::from(sandbox.state == SANDBOX_READY);
        }
        let mut running_containers = 0;
        let mut exited_containers = 0;
        for container in &containers.items {
            if !native_id(&container.id)
                || !ids.insert(container.id.as_str())
                || !native_id(&container.sandbox_id)
                || container.created_at <= 0
                || !matches!(container.state, 0..=3)
                || !matches_labels(&container.labels)
                || !container.metadata.as_ref().is_some_and(|meta| {
                    matches!(meta.name.as_str(), CONTAINER | GUARD_NAME)
                        && container.labels.get(CONTAINER_NAME) == Some(&meta.name)
                })
            {
                return Err(NodeExecError::RuntimeIdentity);
            }
            running_containers += u32::from(container.state == CONTAINER_RUNNING);
            exited_containers += usize::from(container.state == CONTAINER_EXITED);
        }
        let terminal = ready_sandboxes == 0 && containers.items.len() == exited_containers;
        Ok((
            NodeInventory {
                pod_uid: target.pod_uid,
                node: target.node.clone(),
                sandboxes: sandboxes.items.len() as u32,
                ready_sandboxes,
                containers: containers.items.len() as u32,
                running_containers,
            },
            terminal,
        ))
    }
}

#[derive(Message)]
struct ListSandboxesRequest {
    #[prost(message, optional, tag = "1")]
    filter: Option<SandboxFilter>,
}

#[derive(Message)]
struct SandboxFilter {
    #[prost(map = "string, string", tag = "3")]
    labels: HashMap<String, String>,
}

#[derive(Message)]
struct ListSandboxesResponse {
    #[prost(message, repeated, tag = "1")]
    items: Vec<ListedSandbox>,
}

#[derive(Message)]
struct ListedSandbox {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(message, optional, tag = "2")]
    metadata: Option<SandboxMetadata>,
    #[prost(int32, tag = "3")]
    state: i32,
    #[prost(int64, tag = "4")]
    created_at: i64,
    #[prost(map = "string, string", tag = "5")]
    labels: HashMap<String, String>,
    #[prost(string, tag = "7")]
    runtime_handler: String,
}

#[derive(Message)]
struct ListContainersRequest {
    #[prost(message, optional, tag = "1")]
    filter: Option<ContainerFilter>,
}

#[derive(Message)]
struct ContainerFilter {
    #[prost(string, tag = "3")]
    sandbox: String,
    #[prost(map = "string, string", tag = "4")]
    labels: HashMap<String, String>,
}

#[derive(Message)]
struct ListContainersResponse {
    #[prost(message, repeated, tag = "1")]
    items: Vec<ListedContainer>,
}

#[derive(Message)]
struct ListedContainer {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(string, tag = "2")]
    sandbox_id: String,
    #[prost(message, optional, tag = "3")]
    metadata: Option<ContainerMetadata>,
    #[prost(int32, tag = "6")]
    state: i32,
    #[prost(int64, tag = "7")]
    created_at: i64,
    #[prost(map = "string, string", tag = "8")]
    labels: HashMap<String, String>,
}
