//! Account for uploads, scratch files and expanded disks on shared local storage.
//! The storage backend remains authoritative for actual allocations and quotas.
use super::*;

fn pending(image: &Image) -> bool {
    !image.admin_only
        && !matches!(
            image.phase,
            Phase::Published | Phase::Retired | Phase::Cancelled
        )
}

// A complete (but unpublished) import already occupies space on disk. Its
// staged file still counts against the staging quota until release.
/// CDI allocates whole GiB units, including before the copy Pod observes
/// the padded length. Charge pending orders and completed disks identically.
pub(super) fn provisioned_bytes(bytes: u64) -> u64 {
    bytes.div_ceil(GIB).saturating_mul(GIB)
}
fn allocation(bytes: u64, virtual_bytes: u64, received: u64) -> u64 {
    let disk = provisioned_bytes(virtual_bytes);
    bytes
        .saturating_sub(received)
        .saturating_add(bytes)
        .saturating_add(disk)
}

fn remaining(image: &Image) -> u64 {
    if !pending(image) || image.phase == Phase::Review {
        return 0;
    }
    let disk = image
        .virtual_bytes
        .unwrap_or(if image.spec.format == Format::Raw {
            image.spec.bytes
        } else {
            0
        });
    allocation(image.spec.bytes, disk, image.received)
}

impl Registry {
    pub(super) fn layer_limit(&self, image: &Image) -> u64 {
        provisioned_bytes(image.virtual_bytes.unwrap_or_else(|| self.max_disk_size()))
    }
    fn growth_budget(&self, images: &[Image]) -> Result<u64> {
        let counts = self.active_layers(images, true)?;
        Ok(images.iter().fold(0u64, |total, image| {
            let count = counts.get(&image.id).copied().unwrap_or_default();
            total.saturating_add(count.saturating_mul(self.layer_limit(image)))
        }))
    }
    /// Count whole file reservations, including uploads paused between parts.
    pub fn staging_usage(images: &[Image]) -> u64 {
        images
            .iter()
            .filter(|i| pending(i))
            .fold(0u64, |sum, i| sum.saturating_add(i.spec.bytes))
    }
    /// Additional space after accounting for the configured reserve, outstanding
    /// transfers, scratch files and imports. None means independent storage.
    pub fn local_budget(&self, images: &[Image]) -> Result<Option<u64>> {
        let Some(reserve) = self.cluster.config.local_free_reserve_gib else {
            return Ok(None);
        };
        let free = fs2::available_space(self.root()).map_err(io)?;
        Ok(Some(
            images.iter().fold(
                free.saturating_sub(reserve * GIB)
                    .saturating_sub(self.growth_budget(images)?)
                    .saturating_sub(self.private_growth()?)
                    .saturating_sub(self.copy_reservations()?),
                |n, i| n.saturating_sub(remaining(i)),
            ),
        ))
    }
    pub(super) fn check_free(&self, image: &Image, existing: &[Image]) -> Result<()> {
        if self.cluster.config.local_free_reserve_gib.is_none() {
            return Ok(());
        }
        let others: Vec<_> = existing
            .iter()
            .filter(|x| x.id != image.id)
            .cloned()
            .collect();
        if self
            .local_budget(&others)?
            .is_some_and(|n| remaining(image) > n)
        {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "Not enough shared disk space for the transfer, temporary copy and expanded disk",
            ));
        }
        Ok(())
    }
    // Other host activity can consume free space during a large upload or a
    // pause. Check the remaining cost without rescanning all registry files.
    pub(super) fn check_upload_headroom(&self, image: &Image) -> Result<()> {
        if let Some(reserve) = self.cluster.config.local_free_reserve_gib
            && fs2::available_space(self.root())
                .map_err(io)?
                .saturating_sub(reserve * GIB)
                < remaining(image)
        {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "Not enough shared disk space to resume this upload",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserve_overlay_growth_per_live_run_without_counting_retained_or_released_disks() {
        let (_dir, registry) = crate::qemu::tests::isolated();
        let image_id = Uuid::new_v4();
        let image = Image {
            id: image_id,
            image_version: None,
            phase: Phase::Published,
            admin_only: false,
            spec: Import {
                name: "gold".into(),
                format: Format::Raw,
                os: Guest::Windows,
                firmware: Firmware::Bios,
                bus: Bus::Sata,
                managed: false,
                bytes: GIB,
                sha256: None,
            },
            virtual_bytes: Some(40 * GIB),
            received: GIB,
            sha256: Some("a".repeat(64)),
            created_at: chrono::Utc::now(),
            detail: None,
        };
        for i in 0..4 {
            let id = Uuid::new_v4();
            let binding = json!({"id":id,"intent":Uuid::new_v4(),"image":image.reference().unwrap(),
                "profile":image.profile(),"vmi":Uuid::new_v4(),"released":i==2,
                "disk":if i==3{Some((Uuid::new_v4(),Uuid::new_v4()))}else{None}});
            super::super::registry::atomic(
                &registry.root().join(format!("run-{id}.json")),
                &binding,
            )
            .unwrap();
        }
        let versions = vec![image];
        assert_eq!(registry.layer_counts(&versions).unwrap()[&image_id], 2);
        assert_eq!(registry.growth_budget(&versions).unwrap(), 80 * GIB);
        assert_eq!(registry.local_budget(&versions).unwrap(), None);
        assert!(registry.layer_counts(&[]).is_err());
    }
    #[test]
    fn storage_budget_counts_only_remaining_transfer_and_rounds_up_disk() {
        assert_eq!(allocation(10 * GIB, 40 * GIB, 0), 60 * GIB);
        assert_eq!(allocation(10 * GIB, 40 * GIB, 10 * GIB), 50 * GIB);
        assert_eq!(allocation(10 * GIB, 40 * GIB + 512, 3 * GIB), 58 * GIB);
    }
}
