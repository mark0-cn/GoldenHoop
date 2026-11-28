//! A memory target uses captured content, never a new ordinary image input.
use super::*;
use crate::rootfs::{RootfsArtifact, RootfsBoot, RootfsOrigin};
use goldenhoop_images::PreparedImageReference;

impl DriverConfig {
    pub(super) fn validate_memory_image_name(&self, image: &str) -> Result<()> {
        if image != self.image {
            self.prepared_images
                .as_ref()
                .ok_or_else(|| invalid("memory prepared-image policy is absent"))?
                .validate()?;
            image.parse::<PreparedImageReference>()?;
        }
        Ok(())
    }

    pub(super) fn memory_image_name(&self, origin: Option<&RootfsOrigin>) -> Result<String> {
        match origin {
            None => Ok(self.image.clone()),
            Some(value @ RootfsOrigin::Configured { disk }) => {
                value.validate_for_disk(disk.size_bytes).map_err(invalid)?;
                if disk.sha256 != self.artifacts.rootfs.sha256
                    || disk.size_bytes != self.artifacts.rootfs.size
                {
                    return Err(invalid("memory configured image origin differs").into());
                }
                Ok(self.image.clone())
            }
            Some(
                value @ RootfsOrigin::Prepared {
                    image,
                    generation,
                    manifest_sha256,
                    disk,
                },
            ) => {
                value.validate_for_disk(disk.size_bytes).map_err(invalid)?;
                let policy = self
                    .prepared_images
                    .as_ref()
                    .ok_or_else(|| invalid("memory prepared-image policy is absent"))?;
                policy.validate()?;
                if disk.size_bytes > policy.max_disk_bytes {
                    return Err(invalid("memory prepared origin exceeds image policy").into());
                }
                Ok(PreparedImageReference {
                    id: *image,
                    generation: *generation,
                    manifest_sha256: manifest_sha256.clone(),
                }
                .to_string())
            }
        }
    }

    pub(super) fn memory_source_origin(&self, record: &VmJournal) -> Result<RootfsOrigin> {
        // This validates original selected inventory, rootfs boot provenance or
        // the previous restore binding without opening any image job or blob.
        self.validate_journal_image(record)?;
        let origin = if let Some(info) = &record.selected_image {
            RootfsOrigin::Prepared {
                image: info.reference.id,
                generation: info.reference.generation,
                manifest_sha256: info.reference.manifest_sha256.clone(),
                disk: RootfsArtifact {
                    sha256: info.manifest.disk.sha256.clone(),
                    size_bytes: info.manifest.disk.size_bytes,
                },
            }
        } else if let Some(binding) = &record.rootfs_boot {
            binding.manifest.intent.origin.clone()
        } else if let Some(origin) = record
            .restore
            .as_ref()
            .and_then(|b| b.intent.rootfs_origin.as_ref())
        {
            origin.clone()
        } else {
            RootfsOrigin::Configured {
                disk: RootfsArtifact {
                    sha256: self.artifacts.rootfs.sha256.clone(),
                    size_bytes: self.artifacts.rootfs.size,
                },
            }
        };
        origin
            .validate_for_disk(record.artifacts.rootfs.size)
            .map_err(invalid)?;
        self.memory_image_name(Some(&origin))?;
        Ok(origin)
    }

    pub(super) fn validate_memory_source_image(
        &self,
        source: &VmJournal,
        captured: Option<&RootfsOrigin>,
        image: &str,
    ) -> Result<()> {
        let actual = self.memory_source_origin(source)?;
        if captured.is_some_and(|origin| origin != &actual)
            || (captured.is_none() && matches!(actual, RootfsOrigin::Prepared { .. }))
            || self.memory_image_name(captured)? != image
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "native restore image differs from its captured source origin",
            )
            .into());
        }
        Ok(())
    }

    pub(super) fn memory_prepared_boot(&self) -> Result<RootfsBoot> {
        let policy = self
            .prepared_images
            .as_ref()
            .ok_or_else(|| invalid("memory prepared-image policy is absent"))?;
        policy.validate()?;
        let bytes = goldenhoop_image_builder::PREPARED_GUEST_CONFIG;
        let guest: goldenhoop_image_builder::RootfsGuestConfig = serde_json::from_slice(bytes)?;
        let content = |value: &goldenhoop_image_builder::Content| RootfsArtifact {
            sha256: value.sha256.clone(),
            size_bytes: value.size_bytes,
        };
        let boot = RootfsBoot {
            firecracker_version: crate::api::SUPPORTED_VMM_VERSION.into(),
            firecracker_sha256: self.artifacts.firecracker.sha256.clone(),
            jailer_sha256: self.artifacts.jailer.sha256.clone(),
            kernel: RootfsArtifact {
                sha256: self.artifacts.kernel.sha256.clone(),
                size_bytes: self.artifacts.kernel.size,
            },
            architecture: std::env::consts::ARCH.into(),
            guest_control_version: crate::control::GUEST_CONTROL_VERSION,
            agent: content(&policy.inventory.agent),
            init: content(&policy.inventory.init),
            guest_config: RootfsArtifact {
                sha256: format!("{:x}", Sha256::digest(bytes)),
                size_bytes: bytes.len() as u64,
            },
            control_port: guest.control_port,
            workload_pids: guest.pids,
        };
        boot.validate().map_err(invalid)?;
        Ok(boot)
    }

    pub(super) fn memory_restore_artifacts(&self, binding: &RestoreBinding) -> Result<BootInput> {
        self.memory_image_name(binding.intent.rootfs_origin.as_ref())?;
        let mut artifacts = self.artifacts.clone();
        match &binding.intent.rootfs_origin {
            Some(RootfsOrigin::Prepared { disk, .. }) => {
                let manifest = binding.source_manifest.as_ref().ok_or_else(|| {
                    invalid("memory prepared target has no sealed source manifest")
                })?;
                if manifest.reference().map_err(invalid)? != binding.intent.reference
                    || manifest.rootfs_origin != binding.intent.rootfs_origin
                    || manifest.runtime != binding.intent.runtime
                {
                    return Err(invalid(
                        "memory prepared target differs from its immutable source manifest",
                    )
                    .into());
                }
                if binding.prepared_boot.as_ref() != Some(&self.memory_prepared_boot()?) {
                    return Err(invalid(
                        "memory prepared boot contract differs from original admission",
                    )
                    .into());
                }
                artifacts.rootfs = Artifact {
                    path: self
                        .paths(binding.intent.generation)?
                        .jail
                        .join("rootfs.ext4"),
                    sha256: disk.sha256.clone(),
                    size: disk.size_bytes,
                };
            }
            _ if binding.prepared_boot.is_some() || binding.source_manifest.is_some() => {
                return Err(
                    invalid("configured memory target has a prepared boot contract").into(),
                );
            }
            _ => {}
        }
        Ok(artifacts)
    }
}

#[cfg(test)]
mod tests;
