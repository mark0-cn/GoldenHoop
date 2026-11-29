//! A formatter result binds new data-disk content, not native volume ownership,
//! a guest mount, a fresh provider ACK or collection of the host-side builder.
use crate::{Content, invalid, valid_sha};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io;
use uuid::Uuid;

pub const MIN_VOLUME_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_VOLUME_BYTES: u64 = 16 * 1024 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeFormatInventory {
    pub format: u16,
    pub builder_version: String,
    pub mke2fs: Content,
    pub e2fsck: Content,
    pub debugfs: Content,
}
impl VolumeFormatInventory {
    pub fn validate(&self) -> io::Result<()> {
        if self.format != 1 || self.builder_version != env!("CARGO_PKG_VERSION") {
            return Err(invalid("unsupported volume formatter inventory"));
        }
        for tool in [&self.mke2fs, &self.e2fsck, &self.debugfs] {
            tool.validate(64 * 1024 * 1024)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeFormatRequest {
    pub installation: Uuid,
    pub volume: Uuid,
    pub generation: Uuid,
    pub creation: Uuid,
    /// Exact original managed-volume request fingerprint, checked by its parent.
    pub source_request_sha256: String,
    pub capacity_bytes: u64,
    pub inventory: VolumeFormatInventory,
}
impl VolumeFormatRequest {
    pub fn validate(&self) -> io::Result<()> {
        self.inventory.validate()?;
        let ids = [
            self.installation,
            self.volume,
            self.generation,
            self.creation,
        ];
        if ids.iter().any(Uuid::is_nil)
            || ids.iter().collect::<std::collections::BTreeSet<_>>().len() != ids.len()
            || !valid_sha(&self.source_request_sha256)
            || !(MIN_VOLUME_BYTES..=MAX_VOLUME_BYTES).contains(&self.capacity_bytes)
            || !self.capacity_bytes.is_multiple_of(4096)
        {
            return Err(invalid("volume formatter identity or capacity differs"));
        }
        Ok(())
    }
    pub fn fingerprint(&self) -> io::Result<String> {
        self.validate()?;
        let mut digest = Sha256::new();
        digest.update(b"goldenhoop.volume-format.v1\0");
        digest.update(serde_json::to_vec(self)?);
        Ok(format!("{:x}", digest.finalize()))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormattedVolume {
    pub format: u16,
    pub request_sha256: String,
    pub filesystem: String,
    pub filesystem_uuid: Uuid,
    pub block_bytes: u32,
    pub root_uid: u32,
    pub root_gid: u32,
    pub root_mode: u32,
    pub disk: Content,
    pub inventory: VolumeFormatInventory,
}
impl FormattedVolume {
    pub fn validate_for(&self, request: &VolumeFormatRequest) -> io::Result<()> {
        request.validate()?;
        self.disk.validate(MAX_VOLUME_BYTES)?;
        self.inventory.validate()?;
        if self.format != 1
            || self.request_sha256 != request.fingerprint()?
            || self.filesystem != "ext4"
            || self.filesystem_uuid != request.generation
            || self.block_bytes != 4096
            || self.root_uid != 1000
            || self.root_gid != 1000
            || self.root_mode != 0o700
            || self.disk.size_bytes != request.capacity_bytes
            || self.inventory != request.inventory
        {
            return Err(invalid(
                "formatted volume differs from its original request or pinned tools",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VolumeFormatReport {
    pub passed: bool,
    pub staging_absent: bool,
    pub tools_collected: bool,
    pub manifest: Option<FormattedVolume>,
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> VolumeFormatRequest {
        let tool = Content {
            sha256: "a".repeat(64),
            size_bytes: 512,
        };
        VolumeFormatRequest {
            installation: Uuid::new_v4(),
            volume: Uuid::new_v4(),
            generation: Uuid::new_v4(),
            creation: Uuid::new_v4(),
            source_request_sha256: "b".repeat(64),
            capacity_bytes: MIN_VOLUME_BYTES,
            inventory: VolumeFormatInventory {
                format: 1,
                builder_version: env!("CARGO_PKG_VERSION").into(),
                mke2fs: tool.clone(),
                e2fsck: tool.clone(),
                debugfs: tool,
            },
        }
    }
    #[test]
    fn original_owner_complete_request_tools_and_capacity_are_bound() {
        let original = request();
        let fingerprint = original.fingerprint().unwrap();
        let mut changed = original.clone();
        changed.inventory.debugfs.sha256 = "c".repeat(64);
        assert_ne!(changed.fingerprint().unwrap(), fingerprint);
        for size in [
            0,
            MIN_VOLUME_BYTES - 1,
            MIN_VOLUME_BYTES + 1,
            MAX_VOLUME_BYTES + 4096,
        ] {
            changed = original.clone();
            changed.capacity_bytes = size;
            assert!(changed.validate().is_err());
        }
        changed = original.clone();
        changed.creation = changed.volume;
        assert!(changed.validate().is_err());
        let mut value = serde_json::to_value(original).unwrap();
        value["host_path"] = "/etc".into();
        assert!(serde_json::from_value::<VolumeFormatRequest>(value).is_err());
    }
    #[test]
    fn formatted_manifest_cannot_change_original_content_geometry_owner_or_inventory() {
        let request = request();
        let manifest = FormattedVolume {
            format: 1,
            request_sha256: request.fingerprint().unwrap(),
            filesystem: "ext4".into(),
            filesystem_uuid: request.generation,
            block_bytes: 4096,
            root_uid: 1000,
            root_gid: 1000,
            root_mode: 0o700,
            disk: Content {
                sha256: "d".repeat(64),
                size_bytes: request.capacity_bytes,
            },
            inventory: request.inventory.clone(),
        };
        manifest.validate_for(&request).unwrap();
        for field in [
            "request_sha256",
            "filesystem_uuid",
            "block_bytes",
            "root_uid",
            "root_gid",
            "root_mode",
            "disk",
            "inventory",
        ] {
            let mut value = serde_json::to_value(&manifest).unwrap();
            match field {
                "request_sha256" => value[field] = serde_json::json!("e".repeat(64)),
                "filesystem_uuid" => value[field] = serde_json::json!(Uuid::new_v4()),
                "disk" => {
                    value[field]["size_bytes"] = serde_json::json!(request.capacity_bytes * 2)
                }
                "inventory" => value[field]["mke2fs"]["sha256"] = serde_json::json!("e".repeat(64)),
                _ => value[field] = serde_json::json!(0),
            }
            assert!(
                serde_json::from_value::<FormattedVolume>(value)
                    .unwrap()
                    .validate_for(&request)
                    .is_err(),
                "{field}"
            );
        }
    }
    #[test]
    fn host_permit_requires_this_installation_creation_generation_and_full_request() {
        let request = request();
        let mut permit = crate::HostPermit {
            format: 1,
            installation_id: request.installation,
            job_id: request.creation,
            generation: request.generation,
            nonce: Uuid::new_v4(),
            builder_image: format!("sha256:{}", "c".repeat(64)),
            request_sha256: request.fingerprint().unwrap(),
            runtime: crate::BuilderRuntime::RuncDevelopment,
            limits: crate::BuilderLimits {
                memory_max: 512 * 1024 * 1024,
                swap_max: 0,
                pids_max: 64,
                cpu_quota: 100000,
                cpu_period: 100000,
            },
        };
        permit.validate_volume(&request).unwrap();
        permit.installation_id = Uuid::new_v4();
        assert!(permit.validate_volume(&request).is_err());
        permit.installation_id = request.installation;
        permit.job_id = Uuid::new_v4();
        assert!(permit.validate_volume(&request).is_err());
        permit.job_id = request.creation;
        permit.generation = Uuid::new_v4();
        assert!(permit.validate_volume(&request).is_err());
    }
}
