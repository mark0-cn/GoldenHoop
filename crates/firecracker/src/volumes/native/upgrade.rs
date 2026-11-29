//! Explicit no-reformat root-version fencing before any named alias authority.
use super::*;

impl NativeVolumeStore {
    /// Upgrade a settled format1 store without changing any backing inode,
    /// reference, formatter lineage or permanent request history. Existing
    /// cached format1 roots subsequently fail their original binding checks.
    /// This alone does not dispatch a mount or enable a public capability.
    pub fn upgrade(path: &Path, installation: Uuid, policy: NativeVolumePolicy) -> Result<Self> {
        policy.validate()?;
        let store = Self {
            root: Root::open_for_upgrade(path, installation)?,
            policy,
        };
        if store.root.version() == 2 {
            return Ok(store);
        }
        let quota = store.root.quota(true)?;
        store.recover_all_headers()?;
        // Validate the complete bounded cross-volume and attachment history,
        // including original disk receipts and charged uncertain reservations.
        store.inventory()?;
        for scope in store.root.scopes()? {
            for id in scope.names("volume-", ".lock")? {
                let header: VolumeHeader = scope
                    .read(&volume_mutex(id))?
                    .ok_or_else(|| invalid("legacy volume header disappeared"))?;
                store.validate_volume_header(&scope, &volume_mutex(id), &header)?;
                store.recover(&scope, &[&volume_mutex(id), &volume_record(id)])?;
                let old = store
                    .load(&scope, &header.request)?
                    .ok_or_else(|| invalid("legacy volume reservation remains unconfirmed"))?;
                let (_volume, record) = store.locked_record(&scope, &header.request, old)?;
                if !record.producer_settled {
                    return Err(invalid("legacy volume producer is not positively settled").into());
                }
                match record.phase {
                    NativeVolumePhase::Ready => {
                        store.ready(&scope, &record)?;
                    }
                    NativeVolumePhase::Collected => {
                        if scope.exists(&volume_disk(id))? {
                            return Err(invalid(
                                "legacy collected backing reappeared; preserve it",
                            )
                            .into());
                        }
                    }
                    _ => {
                        return Err(invalid(
                            "legacy volume must be ready or collected before upgrade",
                        )
                        .into());
                    }
                }
            }
        }
        for (header, record) in store.lease_headers()? {
            let record = record
                .ok_or_else(|| invalid("legacy attachment reservation remains unconfirmed"))?;
            if !record.closed || record.dispatched {
                return Err(
                    invalid("all legacy attachments must be closed before root upgrade").into(),
                );
            }
            let scope = store.root.scope(header.request.attachment)?;
            let _original = scope.mutex(
                &lease_mutex(header.request.attachment),
                &header,
                Some(&record.mutex),
            )?;
        }
        let root = store.root.publish_upgrade(&quota)?;
        drop(quota);
        Ok(Self {
            root,
            policy: store.policy,
        })
    }
}
