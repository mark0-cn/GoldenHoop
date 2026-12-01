//! A bound Firecracker boot and the original node's private worker.
use std::{collections::BTreeMap, os::unix::fs::MetadataExt, time::Duration};

use chrono::{DateTime, Utc};
use goldenhoop_firecracker::{
    kvm::{KvmState, probe_kvm},
    lifecycle::{
        DriverConfig, FIXED_BOOT_BINDING_KEY, FirecrackerDriver, FixedBootClosure, PROFILE,
        VM_HOST_MEMORY_OVERHEAD_MIB,
    },
};
use goldenhoop_protocol::{
    AgentReply, AgentRequest, ApiError, CleanupState, CreateSandbox, DesiredState, ResourceLimits,
    Sandbox, SandboxState,
};
use goldenhoop_runtime::{
    AgentTransport, ObservedState, RuntimeDriver, RuntimeHandle, RuntimeObservation,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::*;

mod controller;
mod journal;
mod release;
mod request;
#[cfg(test)]
mod tests;

pub use controller::{NodeVmController, NodeVmProgress};
use journal::Mutation;
pub use journal::{NODE_VM_JOURNAL_SCHEMA, NodeVmJournal, NodeVmPhase, NodeVmRecord};
pub use request::{NodeVmLaunchRequest, NodeVmReservation, NodeVmReservationPhase};

const MIB: u64 = 1024 * 1024;
const HOLDER_MEMORY_MIB: u32 = 16;
const KUBERNETES_BUDGET: Duration = Duration::from_secs(12);

#[derive(Debug, Error)]
pub enum NodeVmWorkerError {
    #[error("invalid original Firecracker VM intent")]
    Intent,
    #[error("the original placement or local Firecracker manager is different")]
    Ownership,
    #[error("KVM or the original VM observation is unconfirmed")]
    Unconfirmed,
    #[error("no Firecracker boot was bound for this sandbox")]
    Missing,
    #[error("the Firecracker boot does not permit this operation")]
    Phase,
    #[error("the original Firecracker VM journal has conflicting identity")]
    Conflict,
    #[error("the Firecracker VM journal is not a writable durable PostgreSQL database")]
    DatabaseConfiguration,
    #[error("the Firecracker VM journal deadline expired")]
    DatabaseDeadline,
    #[error("the Firecracker VM journal database operation failed")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Placement(#[from] NodeVmPlacementError),
    #[error("the original native manager operation failed: {0}")]
    Native(#[from] ApiError),
}

/// All fields affecting native startup survive a controller restart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeVmBoot {
    pub intent: NodeVmIntent,
    pub placement: NodeVmPlacement,
    pub image: String,
    pub created_at: DateTime<Utc>,
    pub resources: ResourceLimits,
}

impl NodeVmBoot {
    fn ttl(&self) -> Result<u64, NodeVmWorkerError> {
        let lifetime = (self.intent.expires_at - self.created_at)
            .to_std()
            .map_err(|_| NodeVmWorkerError::Intent)?;
        if lifetime.subsec_nanos() != 0 || !(1..=86400).contains(&lifetime.as_secs()) {
            return Err(NodeVmWorkerError::Intent);
        }
        Ok(lifetime.as_secs())
    }

    fn validate(&self) -> Result<(), NodeVmWorkerError> {
        let p = &self.placement;
        let i = &self.intent;
        if p.sandbox != i.sandbox
            || p.submission != i.submission
            || p.generation != i.generation
            || ![
                p.installation,
                p.sandbox,
                p.submission,
                p.namespace_uid,
                p.pod_uid,
                p.node_uid,
                p.node_boot_id,
            ]
            .into_iter()
            .all(nonnil)
            || !dns_name(&p.node)
            || p.pod_resource_version.is_empty()
            || i.generation == 0
            || i.generation > 9_007_199_254_740_991
            || self.created_at > Utc::now()
            || !self.image.strip_prefix("sha256:").is_some_and(sha256_hex)
            || !self.resources.memory_bytes.is_multiple_of(MIB)
            || !(128..=16_384).contains(&(self.resources.memory_bytes / MIB))
            || !(16..=65535).contains(&self.resources.pids)
            || self.resources.cpu_millis == 0
            || !(self.resources.cpu_millis..=8000).contains(&i.host_cpu_millis)
            || !(self.resources.memory_bytes / MIB
                + u64::from(VM_HOST_MEMORY_OVERHEAD_MIB + HOLDER_MEMORY_MIB)
                ..=32768)
                .contains(&u64::from(i.host_memory_mib))
        {
            return Err(NodeVmWorkerError::Intent);
        }
        self.ttl().map(|_| ())
    }

    async fn verify_live(
        &self,
        read: &Client,
        scope: &NodeVmScope,
    ) -> Result<(), NodeVmWorkerError> {
        let original = &self.placement;
        let actual = tokio::time::timeout(
            KUBERNETES_BUDGET,
            scope.observe(read, &self.intent, original.pod_uid),
        )
        .await
        .map_err(|_| NodeVmWorkerError::Unconfirmed)??
        .ok_or(NodeVmWorkerError::Unconfirmed)?;
        if actual.installation != original.installation
            || actual.namespace_uid != original.namespace_uid
            || actual.sandbox != original.sandbox
            || actual.submission != original.submission
            || actual.generation != original.generation
            || actual.pod_uid != original.pod_uid
            || actual.node != original.node
            || actual.node_uid != original.node_uid
            || actual.node_boot_id != original.node_boot_id
        {
            return Err(NodeVmWorkerError::Ownership);
        }
        Ok(())
    }

    fn native(&self) -> Result<(Sandbox, CreateSandbox), NodeVmWorkerError> {
        // Submission, not the caller's public sandbox ID, is the private
        // idempotency key within the dedicated node manager's inventory.
        let mut binding = Sha256::new();
        binding.update(b"goldenhoop.kubernetes-firecracker.boot.v1\0");
        binding.update(serde_json::to_vec(self).map_err(|_| NodeVmWorkerError::Intent)?);
        let metadata = BTreeMap::from([(
            FIXED_BOOT_BINDING_KEY.into(),
            format!("{:x}", binding.finalize()),
        )]);
        let mut request = CreateSandbox::new(PROFILE, self.image.clone());
        request.ttl_seconds = self.ttl()?;
        request.resources = self.resources.clone();
        request.metadata = metadata.clone();
        let sandbox = Sandbox {
            id: self.placement.submission,
            profile: PROFILE.into(),
            image: self.image.clone(),
            state: SandboxState::Starting,
            desired_state: DesiredState::Running,
            cleanup: CleanupState::Pending,
            created_at: self.created_at,
            expires_at: self.intent.expires_at,
            observed_at: None,
            resources: self.resources.clone(),
            metadata,
            reason: None,
        };
        Ok((sandbox, request))
    }

    fn owns_handle(&self, handle: &RuntimeHandle) -> bool {
        let epoch = handle
            .backend_ref
            .strip_prefix("fc1:")
            .and_then(|v| v.split_once(':'));
        handle.profile == PROFILE
            && handle.sandbox_id == self.placement.submission
            && epoch.is_some_and(|(installation, generation)| {
                installation.parse().ok() == Some(self.placement.installation)
                    && object_uid(Some(generation)).is_some()
            })
    }
}

fn sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub struct NodeVmWorker {
    journal: NodeVmJournal,
    reader: Client,
    scope: NodeVmScope,
    node: String,
    node_uid: Uuid,
    cfg: DriverConfig,
    driver: FirecrackerDriver,
}

impl NodeVmWorker {
    pub fn new(
        journal: NodeVmJournal,
        reader: Client,
        scope: NodeVmScope,
        node: String,
        node_uid: Uuid,
        cfg: DriverConfig,
    ) -> Result<Self, NodeVmWorkerError> {
        if scope.eligible_nodes.get(&node) != Some(&node_uid)
            || !nonnil(node_uid)
            || cfg.installation_id != scope.installation
            || cfg.installation_id != journal.installation()
            || cfg.prepared_images.is_some()
            || cfg.checkpoints.is_some()
            || cfg.rootfs.is_some()
            || cfg.native_volumes.is_some()
        {
            return Err(NodeVmWorkerError::Ownership);
        }
        let driver =
            FirecrackerDriver::connect(cfg.clone()).map_err(|_| NodeVmWorkerError::Unconfirmed)?;
        Ok(Self {
            journal,
            reader,
            scope,
            node,
            node_uid,
            cfg,
            driver,
        })
    }

    pub(crate) async fn authorize_route(
        &self,
        target: &NodeVmPlacement,
    ) -> Result<(), NodeVmWorkerError> {
        let record = self.journal.read(target.sandbox).await?;
        if &record.boot.placement != target {
            return Err(NodeVmWorkerError::Ownership);
        }
        self.local_scope(&record.boot).map(|_| ())
    }

    fn local_scope(&self, boot: &NodeVmBoot) -> Result<String, NodeVmWorkerError> {
        let p = &boot.placement;
        let boot_id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()
            .and_then(|text| object_uid(Some(text.trim())));
        if p.node != self.node
            || p.node_uid != self.node_uid
            || boot_id != Some(p.node_boot_id)
            || p.namespace_uid != self.scope.namespace_uid
            || p.installation != self.scope.installation
            || boot.image != self.cfg.image
            || boot.ttl()? > self.cfg.max_ttl_seconds
            || boot.resources.memory_bytes > self.cfg.max_resources.memory_bytes
            || boot.resources.cpu_millis > self.cfg.max_resources.cpu_millis
            || boot.resources.pids > self.cfg.max_resources.pids
        {
            return Err(NodeVmWorkerError::Ownership);
        }
        let dir = std::fs::symlink_metadata(&self.cfg.data_root)
            .map_err(|_| NodeVmWorkerError::Unconfirmed)?;
        if !dir.is_dir() || dir.uid() != 0 || dir.mode() & 0o077 != 0 {
            return Err(NodeVmWorkerError::Ownership);
        }
        let mut digest = Sha256::new();
        digest.update(b"goldenhoop.kubernetes-firecracker.manager-scope.v1\0");
        digest.update(serde_json::to_vec(&self.cfg).map_err(|_| NodeVmWorkerError::Intent)?);
        digest.update(dir.dev().to_le_bytes());
        digest.update(dir.ino().to_le_bytes());
        Ok(format!("{:x}", digest.finalize()))
    }

    pub async fn start(&self, sandbox: Uuid) -> Result<RuntimeHandle, NodeVmWorkerError> {
        let record = self.journal.read(sandbox).await?;
        let pin = self.local_scope(&record.boot)?;
        record.boot.verify_live(&self.reader, &self.scope).await?;
        if probe_kvm().state != KvmState::Ready {
            return Err(NodeVmWorkerError::Unconfirmed);
        }
        let claimed = self.journal.mutate(sandbox, Mutation::Start(&pin)).await?;
        let (native, request) = claimed.boot.native()?;
        let handle = if let Some(bound) = &claimed.handle {
            if self
                .driver
                .fixed_boot_handle(&native, &request)
                .await?
                .as_ref()
                != Some(bound)
            {
                return Err(NodeVmWorkerError::Conflict);
            }
            bound.clone()
        } else {
            self.driver.create(&native, &request).await?
        };
        if !claimed.boot.owns_handle(&handle)
            || self.driver.inspect(&handle).await?.state != ObservedState::Running
        {
            return Err(NodeVmWorkerError::Unconfirmed);
        }
        claimed.boot.verify_live(&self.reader, &self.scope).await?;
        if self.local_scope(&claimed.boot)? != pin {
            return Err(NodeVmWorkerError::Ownership);
        }
        self.journal
            .mutate(sandbox, Mutation::Ready(&pin, &handle))
            .await?;
        Ok(handle)
    }

    async fn ready_handle(
        &self,
        sandbox: Uuid,
        guest_access: bool,
    ) -> Result<RuntimeHandle, NodeVmWorkerError> {
        let record = self.journal.read(sandbox).await?;
        let pin = self.local_scope(&record.boot)?;
        if record.phase != NodeVmPhase::Ready || record.manager_scope.as_ref() != Some(&pin) {
            return Err(NodeVmWorkerError::Phase);
        }
        if guest_access {
            record.boot.verify_live(&self.reader, &self.scope).await?;
        }
        let (native, request) = record.boot.native()?;
        let handle = record.handle.ok_or(NodeVmWorkerError::Conflict)?;
        if self
            .driver
            .fixed_boot_handle(&native, &request)
            .await?
            .as_ref()
            != Some(&handle)
        {
            return Err(NodeVmWorkerError::Conflict);
        }
        Ok(handle)
    }

    pub async fn inspect(&self, sandbox: Uuid) -> Result<RuntimeObservation, NodeVmWorkerError> {
        Ok(self
            .driver
            .inspect(&self.ready_handle(sandbox, false).await?)
            .await?)
    }

    pub async fn rpc(
        &self,
        sandbox: Uuid,
        request: &AgentRequest,
    ) -> Result<AgentReply, NodeVmWorkerError> {
        let handle = self.ready_handle(sandbox, true).await?;
        Ok(self.driver.rpc_reply(&handle, request).await?)
    }

    pub async fn collect(&self, sandbox: Uuid) -> Result<FixedBootClosure, NodeVmWorkerError> {
        let record = self.journal.read(sandbox).await?;
        let pin = self.local_scope(&record.boot)?;
        let collecting = self
            .journal
            .mutate(sandbox, Mutation::Collect(&pin))
            .await?;
        if let Some(receipt) = collecting.collection {
            return Ok(receipt);
        }
        let (native, request) = collecting.boot.native()?;
        let receipt = self.driver.collect_fixed_boot(&native, &request).await?;
        self.journal
            .mutate(sandbox, Mutation::Closed(&pin, &receipt))
            .await?;
        Ok(receipt)
    }

    pub async fn collect_expired(
        &self,
        sandbox: Uuid,
    ) -> Result<FixedBootClosure, NodeVmWorkerError> {
        let record = self.journal.read(sandbox).await?;
        self.local_scope(&record.boot)?;
        if record.boot.intent.expires_at > Utc::now() {
            return Err(NodeVmWorkerError::Phase);
        }
        self.journal.request_stop(sandbox).await?;
        self.collect(sandbox).await
    }
}
