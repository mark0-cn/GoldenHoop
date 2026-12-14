//! A registered KVM worker may only dispatch a desktop after Kubernetes
//! has scheduled its own reservation Pod on this exact boot of this Node.
use super::*;
use goldenhoop_store::fingerprint;

fn unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "desktop node placement is not confirmed",
    )
}

impl Worker {
    async fn placement_receipt(
        &self,
        sandbox: &Sandbox,
        create: bool,
    ) -> Result<Option<(Uuid, Uuid)>, ApiError> {
        let Some(placement) = self
            .desktop_placement
            .as_ref()
            .filter(|_| sandbox.profile == "local-firecracker")
        else {
            return Ok(None);
        };
        let id = sandbox.id;
        let digest = fingerprint(&(
            self.store.installation_id(),
            id,
            &sandbox.image,
            &sandbox.resources,
        ))?;
        let mut submission = self.store.vm_schedule_id(id, false, &digest, None).await?;
        if submission.is_none() && create {
            submission = self
                .store
                .vm_schedule_id(id, false, &digest, Some(Uuid::new_v4()))
                .await?;
        }
        let Some(submission) = submission else {
            return Ok(None);
        };
        let proof = fingerprint(&(submission, &digest))?;
        if let Some(uid) = self.store.vm_schedule_id(id, true, &proof, None).await? {
            return Ok(Some((submission, uid)));
        }
        let Some(uid) = placement.submit(sandbox, submission, create).await? else {
            return Ok(None);
        };
        if self
            .store
            .vm_schedule_id(id, true, &proof, Some(uid))
            .await?
            != Some(uid)
        {
            return Err(unavailable());
        }
        Ok(Some((submission, uid)))
    }

    pub(super) async fn require_placement(&self, sandbox: &Sandbox) -> Result<(), ApiError> {
        let Some(placement) = self
            .desktop_placement
            .as_ref()
            .filter(|_| sandbox.profile == "local-firecracker")
        else {
            return Ok(());
        };
        tokio::time::timeout(Duration::from_secs(45), async {
            let (submission, uid) = self
                .placement_receipt(sandbox, true)
                .await?
                .ok_or_else(unavailable)?;
            while self.store.effective_desired(sandbox.id).await? == DesiredState::Running {
                if placement.bound(sandbox, submission, uid).await? {
                    if self.store.effective_desired(sandbox.id).await? == DesiredState::Running {
                        return Ok(());
                    }
                    break;
                }
                tokio::time::sleep(Duration::from_millis(350)).await;
            }
            Err(unavailable())
        })
        .await
        .map_err(|_| {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                "desktop reservation was not confirmed in 45 seconds, check Pod scheduling events and node readiness",
            )
        })?
    }

    pub(super) async fn verify_placement(&self, sandbox: &Sandbox) -> Result<bool, ApiError> {
        let Some(placement) = self
            .desktop_placement
            .as_ref()
            .filter(|_| sandbox.profile == "local-firecracker")
        else {
            return Ok(true);
        };
        let Some((submission, uid)) = self.placement_receipt(sandbox, false).await? else {
            return Ok(false);
        };
        match placement.bound(sandbox, submission, uid).await {
            Err(e) if e.code == ErrorCode::Conflict => Ok(false),
            other => other,
        }
    }

    pub(super) async fn release_placement(&self, sandbox: &Sandbox) -> Result<(), ApiError> {
        if let Some(placement) = &self.desktop_placement
            && let Some((submission, uid)) = self.placement_receipt(sandbox, false).await?
        {
            placement.release(submission, uid).await?;
        }
        Ok(())
    }
}
