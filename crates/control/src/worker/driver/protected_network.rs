//! Workload operations available only on a quarantined, managed network.
use async_trait::async_trait;
use goldenhoop_docker::{
    ControllerSession, DockerDriver, QuarantineProtection, ResourceCreateObserver,
    VerifiedPolicyLease, WorkloadEndpoint, WorkloadNetworkPlan,
};
use goldenhoop_egress::{Config, ProtectedBindingReceipt, SourceBindingReceipt};
use goldenhoop_protocol::{ApiError, CreateSandbox, Sandbox};
use goldenhoop_runtime::RuntimeHandle;

#[async_trait]
pub(in crate::worker) trait ProtectedNetwork: Send + Sync {
    async fn prepare_quarantined_observed(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
        observer: &dyn ResourceCreateObserver,
    ) -> Result<RuntimeHandle, ApiError>;
    async fn start_quarantined(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
    ) -> Result<WorkloadEndpoint, ApiError>;
    async fn bind_quarantined_source(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
    ) -> Result<SourceBindingReceipt, ApiError>;
    async fn protect_quarantined_network(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
        source: &SourceBindingReceipt,
        protection: &QuarantineProtection,
    ) -> Result<ProtectedBindingReceipt, ApiError>;
    async fn validate_recovered_network_create(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        request_sha256: &str,
    ) -> Result<(), ApiError>;
    async fn recover_quarantined_network(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
        frozen: &ProtectedBindingReceipt,
        intent: &QuarantineProtection,
    ) -> Result<ProtectedBindingReceipt, ApiError>;
    async fn apply_protected_policy(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
        frozen: &ProtectedBindingReceipt,
        config: &Config,
    ) -> Result<VerifiedPolicyLease, ApiError>;
    async fn replace_protected_policy(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
        previous: &VerifiedPolicyLease,
        config: &Config,
    ) -> Result<VerifiedPolicyLease, ApiError>;
    async fn renew_protected_policy(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
        previous: &VerifiedPolicyLease,
    ) -> Result<VerifiedPolicyLease, ApiError>;
}

#[async_trait]
impl ProtectedNetwork for DockerDriver {
    async fn prepare_quarantined_observed(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
        observer: &dyn ResourceCreateObserver,
    ) -> Result<RuntimeHandle, ApiError> {
        DockerDriver::prepare_quarantined_observed(
            self, sandbox, request, network, session, observer,
        )
        .await
    }
    async fn start_quarantined(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
    ) -> Result<WorkloadEndpoint, ApiError> {
        DockerDriver::start_quarantined(self, handle, network, session).await
    }
    async fn bind_quarantined_source(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
    ) -> Result<SourceBindingReceipt, ApiError> {
        DockerDriver::bind_quarantined_source(self, handle, network, session).await
    }
    async fn protect_quarantined_network(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
        source: &SourceBindingReceipt,
        protection: &QuarantineProtection,
    ) -> Result<ProtectedBindingReceipt, ApiError> {
        DockerDriver::protect_quarantined_network(
            self, handle, network, session, source, protection,
        )
        .await
    }
    async fn validate_recovered_network_create(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        request_sha256: &str,
    ) -> Result<(), ApiError> {
        DockerDriver::validate_recovered_network_create(self, handle, network, request_sha256).await
    }
    async fn recover_quarantined_network(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
        frozen: &ProtectedBindingReceipt,
        intent: &QuarantineProtection,
    ) -> Result<ProtectedBindingReceipt, ApiError> {
        DockerDriver::recover_quarantined_network(self, handle, network, session, frozen, intent)
            .await
    }
    async fn apply_protected_policy(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
        frozen: &ProtectedBindingReceipt,
        config: &Config,
    ) -> Result<VerifiedPolicyLease, ApiError> {
        DockerDriver::apply_protected_policy(self, handle, network, session, frozen, config).await
    }
    async fn replace_protected_policy(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
        previous: &VerifiedPolicyLease,
        config: &Config,
    ) -> Result<VerifiedPolicyLease, ApiError> {
        DockerDriver::replace_protected_policy(self, handle, network, session, previous, config)
            .await
    }
    async fn renew_protected_policy(
        &self,
        handle: &RuntimeHandle,
        network: &WorkloadNetworkPlan,
        session: &mut ControllerSession,
        previous: &VerifiedPolicyLease,
    ) -> Result<VerifiedPolicyLease, ApiError> {
        DockerDriver::renew_protected_policy(self, handle, network, session, previous).await
    }
}
