//! The import and its unused-ID closure share one permanent name.
use super::*;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Closed {
    binding: VolumeRestoreBinding,
    receipt: VolumeRestoreRefusalReceipt,
}
impl Closed {
    pub(super) fn into_volumes(self) -> Vec<ManagedVolumeRequest> {
        self.binding
            .slots
            .into_iter()
            .map(|slot| slot.volume)
            .collect()
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Claim {
    Import(Box<Header>),
    Closed(Box<Closed>),
}

impl Claim {
    pub(super) fn id(&self) -> Uuid {
        match self {
            Self::Import(header) => header.id(),
            Self::Closed(closed) => closed.binding.restore,
        }
    }

    pub(super) fn validate(
        &self,
        store: &NativeVolumeStore,
        scope: &Scope,
        id: Uuid,
    ) -> Result<()> {
        if !scope.contains(id) || self.id() != id {
            return Err(invalid("native restore claim differs from its original scope").into());
        }
        match self {
            Self::Import(header) => header.validate(&store.root, scope),
            Self::Closed(closed) => {
                closed.receipt.validate_for(&closed.binding)?;
                if closed.receipt.installation != store.root.installation()
                    || closed.receipt.store != store.root.store()
                    || store.root.version() != 2
                {
                    return Err(
                        invalid("closed restore does not belong to its original store").into(),
                    );
                }
                store.require_unused_restore_files(scope, &closed.binding)
            }
        }
    }
}

impl NativeVolumeStore {
    pub(super) fn restore_claim(&self, scope: &Scope, id: Uuid) -> Result<Option<Claim>> {
        let claim: Option<Claim> = scope.read(&mutex_name(id))?;
        if let Some(claim) = &claim {
            claim.validate(self, scope, id)?;
        }
        Ok(claim)
    }

    fn require_unused_restore_files(
        &self,
        scope: &Scope,
        binding: &VolumeRestoreBinding,
    ) -> Result<()> {
        if scope.exists(&state_name(binding.restore))? {
            return Err(invalid("unacknowledged native restore state is preserved").into());
        }
        for slot in &binding.slots {
            let volume = slot.volume.volume;
            let member = self.root.scope(volume)?;
            if member.exists(&volume_mutex(volume))?
                || member.exists(&volume_record(volume))?
                || member.exists(&volume_disk(volume))?
            {
                return Err(invalid("unacknowledged original restore member is preserved").into());
            }
            let lease = self.root.scope(slot.attachment)?;
            if lease.exists(&lease_mutex(slot.attachment))?
                || lease.exists(&lease_record(slot.attachment))?
            {
                return Err(invalid("unacknowledged original restore lease is preserved").into());
            }
        }
        Ok(())
    }

    fn require_no_restore_leases(&self, binding: &VolumeRestoreBinding) -> Result<()> {
        let members = binding
            .slots
            .iter()
            .map(|slot| slot.volume.volume)
            .collect::<std::collections::BTreeSet<_>>();
        if self.lease_headers()?.iter().any(|(header, _)| {
            let request = &header.request;
            request.target == binding.target || members.contains(&request.volume.volume)
        }) {
            return Err(
                invalid("unused restore must not have original native lease history").into(),
            );
        }
        Ok(())
    }

    pub(super) fn close_unstarted_restore(
        &self,
        binding: &VolumeRestoreBinding,
        request: &VolumeRestoreRequest,
    ) -> Result<Option<VolumeRestoreRefusalReceipt>> {
        let receipt = VolumeRestoreRefusalReceipt::for_binding(binding)?;
        let id = binding.restore;
        let _quota = self.root.quota(true)?;
        self.recover_all_headers()?;
        let scope = self.root.scope(id)?;
        self.recover(&scope, &[&state_name(id)])?;
        let closed = Closed {
            binding: binding.clone(),
            receipt,
        };
        if closed.receipt.store != self.root.store()
            || closed.receipt.installation != self.root.installation()
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "original volume restore store differs",
            )
            .into());
        }
        match self.restore_claim(&scope, id)? {
            Some(Claim::Import(header)) => {
                header.require_request(request, Some(&closed.receipt.binding_sha256))?;
                Ok(None)
            }
            Some(Claim::Closed(original)) if *original == closed => {
                self.require_no_restore_leases(binding)?;
                Ok(Some(original.receipt))
            }
            Some(Claim::Closed(_)) => Err(ApiError::new(
                ErrorCode::Conflict,
                "original volume restore ID was closed for a different binding",
            )
            .into()),
            None => {
                self.require_unused_restore_files(&scope, binding)?;
                self.require_no_restore_leases(binding)?;
                let (_, _, history) = self.inventory()?;
                if history.len() + request.volumes.len() > MAX_VOLUMES {
                    return Err(ApiError::new(
                        ErrorCode::QuotaExceeded,
                        "native restore history is full",
                    )
                    .into());
                }
                for member in &request.volumes {
                    self.request(member)?;
                    admit_history(member, &history)?;
                    if history.iter().any(|old| old.volume == member.volume) {
                        return Err(
                            invalid("original restore output already has native history").into(),
                        );
                    }
                }
                scope.write(&mutex_name(id), &closed, false)?;
                self.root.current()?;
                match self.restore_claim(&scope, id)? {
                    Some(Claim::Closed(original)) if *original == closed => {
                        Ok(Some(original.receipt))
                    }
                    _ => Err(invalid("original restore closure was not durably observed").into()),
                }
            }
        }
    }
}
