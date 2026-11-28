//! Image provenance is independent of a live writable disk or preparation-job
//! availability. A restored disk keeps its admitted image origin through GC.
use super::*;
use crate::{
    machine::RootfsCapturePolicy,
    rootfs::{RootfsArtifact, RootfsBoot, RootfsOrigin},
};
use goldenhoop_images::PreparedImageReference;

impl DriverConfig {
    pub(super) fn rootfs_image_name(&self, origin: &RootfsOrigin) -> Result<String> {
        match origin {
            RootfsOrigin::Configured { disk } => {
                if disk.sha256 != self.artifacts.rootfs.sha256
                    || disk.size_bytes != self.artifacts.rootfs.size
                {
                    return Err(invalid("rootfs configured image origin differs").into());
                }
                Ok(self.image.clone())
            }
            RootfsOrigin::Prepared {
                image,
                generation,
                manifest_sha256,
                disk,
            } => {
                if disk.size_bytes > self.rootfs_prepared_policy()?.max_disk_bytes {
                    return Err(invalid("rootfs prepared origin exceeds its image policy").into());
                }
                let reference = PreparedImageReference {
                    id: *image,
                    generation: *generation,
                    manifest_sha256: manifest_sha256.clone(),
                };
                reference.validate()?;
                Ok(reference.to_string())
            }
        }
    }

    fn rootfs_prepared_policy(&self) -> Result<&PreparedImagePolicy> {
        let prepared = self
            .prepared_images
            .as_ref()
            .ok_or_else(|| invalid("rootfs prepared image policy is absent"))?;
        prepared.validate()?;
        let rootfs = self
            .rootfs
            .as_ref()
            .ok_or_else(|| invalid("rootfs policy is absent"))?;
        if prepared.inventory.agent != rootfs.inventory.agent
            || prepared.inventory.init != rootfs.inventory.init
            || prepared.inventory.builder_version != rootfs.inventory.builder_version
        {
            return Err(invalid("rootfs prepared image boot inventory differs").into());
        }
        Ok(prepared)
    }

    pub(super) fn validate_rootfs_image_name(&self, name: &str) -> Result<()> {
        if name == self.image {
            return Ok(());
        }
        self.rootfs_prepared_policy()?;
        name.parse::<PreparedImageReference>()?;
        Ok(())
    }

    pub(super) fn rootfs_source_origin(&self, record: &VmJournal) -> Result<RootfsOrigin> {
        if let Some(image) = &record.selected_image {
            self.rootfs_prepared_policy()?.validate_info(image)?;
            return Ok(RootfsOrigin::Prepared {
                image: image.reference.id,
                generation: image.reference.generation,
                manifest_sha256: image.reference.manifest_sha256.clone(),
                disk: RootfsArtifact {
                    sha256: image.manifest.disk.sha256.clone(),
                    size_bytes: image.manifest.disk.size_bytes,
                },
            });
        }
        if let Some(binding) = &record.rootfs_boot {
            // validate_journal_image already checks the entire original binding.
            // Never reinterpret its captured working disk as a configured image.
            self.rootfs_image_name(&binding.manifest.intent.origin)?;
            return Ok(binding.manifest.intent.origin.clone());
        }
        if let Some(origin) = record
            .restore
            .as_ref()
            .and_then(|b| b.intent.rootfs_origin.as_ref())
        {
            self.rootfs_image_name(origin)?;
            return Ok(origin.clone());
        }
        // Ordinary and configured memory-restored VMs share this original image
        // identity. Their current writable disk digest need not equal it.
        Ok(RootfsOrigin::Configured {
            disk: RootfsArtifact {
                sha256: self.artifacts.rootfs.sha256.clone(),
                size_bytes: self.artifacts.rootfs.size,
            },
        })
    }

    pub(super) fn rootfs_capture_policy(
        &self,
        origin: &RootfsOrigin,
    ) -> Result<RootfsCapturePolicy> {
        self.rootfs_image_name(origin)?;
        let mut policy = self
            .rootfs
            .clone()
            .ok_or_else(|| invalid("rootfs policy is absent"))?;
        if matches!(origin, RootfsOrigin::Prepared { .. }) {
            let bytes = goldenhoop_image_builder::PREPARED_GUEST_CONFIG;
            policy.guest = serde_json::from_slice(bytes)?;
            policy.guest_config = RootfsArtifact {
                sha256: format!("{:x}", Sha256::digest(bytes)),
                size_bytes: bytes.len() as u64,
            };
        }
        policy.validate()?;
        Ok(policy)
    }

    pub(crate) fn rootfs_boot_contract_for_origin(
        &self,
        origin: &RootfsOrigin,
    ) -> Result<RootfsBoot> {
        let policy = self.rootfs_capture_policy(origin)?;
        let mut boot = self.rootfs_boot_contract()?;
        boot.guest_config = policy.guest_config;
        boot.control_port = policy.guest.control_port;
        boot.workload_pids = policy.guest.pids;
        boot.validate().map_err(invalid)?;
        Ok(boot)
    }
}
