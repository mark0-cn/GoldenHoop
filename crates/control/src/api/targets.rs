//! Resolve private destinations from the authoritative operation inputs.
//! A URL, caller hint or previously cached endpoint cannot select a worker.
use super::*;
use goldenhoop_store::WorkerRegistration;

pub(super) trait WorkerTarget {
    fn resolve(
        &self,
        store: &Store,
    ) -> impl std::future::Future<Output = Result<WorkerRegistration, ApiError>> + Send;
}

macro_rules! sandbox_calls {
    ($($call:ty),+) => {$(impl WorkerTarget for $call {
        async fn resolve(&self,store:&Store)->Result<WorkerRegistration,ApiError>{
            store.worker_for_sandbox(self.sandbox_id).await
        }
    })+};
}
sandbox_calls!(
    crate::InternalFileCall,
    crate::InternalSandboxCall,
    crate::InternalSnapshotCall,
    crate::InternalWorkspaceCall
);

impl WorkerTarget for crate::InternalRestoreCall {
    async fn resolve(&self, store: &Store) -> Result<WorkerRegistration, ApiError> {
        store.worker_for_profile(&self.request.target.profile).await
    }
}
impl WorkerTarget for crate::InternalArtifactCall {
    async fn resolve(&self, store: &Store) -> Result<WorkerRegistration, ApiError> {
        store
            .worker_for_sandbox(store.artifact(self.artifact_id).await?.artifact.sandbox_id)
            .await
    }
}
impl WorkerTarget for crate::InternalVolumeCall {
    async fn resolve(&self, store: &Store) -> Result<WorkerRegistration, ApiError> {
        store.worker_for_profile(&self.request.profile).await
    }
}
impl WorkerTarget for crate::InternalTemplateAllocationCall {
    async fn resolve(&self, store: &Store) -> Result<WorkerRegistration, ApiError> {
        store
            .worker_for_profile(
                &store
                    .template_version(self.request.version_id)
                    .await?
                    .pin
                    .source
                    .profile,
            )
            .await
    }
}
impl WorkerTarget for () {
    async fn resolve(&self, store: &Store) -> Result<WorkerRegistration, ApiError> {
        store.worker().await
    }
}
