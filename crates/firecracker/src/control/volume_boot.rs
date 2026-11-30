//! Bounded boot-only volume mapping, separate from public sandbox API models.
//! A decoded plan is descriptive data, never an attached or guest-mounted ACK.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fmt::Write};
use uuid::Uuid;

pub const MAX_BOOT_VOLUMES: usize = 8;
pub const MAX_BOOT_VOLUME_ARGUMENT: usize = 1152;
const LEGACY_MAX_BOOT_VOLUME_ARGUMENT: usize = 3072;
const COMPACT_PREFIX: &str = "2,";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuestVolumeDevice {
    pub mount_name: String,
    /// Firecracker's bounded virtio block serial, distinct from drive_id.
    pub serial: String,
    pub filesystem_uuid: Uuid,
    pub capacity_bytes: u64,
    pub read_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuestVolumeBoot {
    pub format: u16,
    pub generation: Uuid,
    pub root_serial: String,
    pub devices: Vec<GuestVolumeDevice>,
}

/// Descriptive fresh PID1 observations. Saved reports never grant host lease
/// closure, alias collection or a new guest dispatch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuestVolumeMount {
    pub device: GuestVolumeDevice,
    pub major: u32,
    pub minor: u32,
    pub mount_id: u64,
    pub block_read_only: bool,
    pub no_suid: bool,
    pub no_device: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuestVolumeMountReport {
    pub plan: GuestVolumeBoot,
    pub anchor_mount_id: u64,
    pub anchor_read_only: bool,
    pub anchor_no_suid: bool,
    pub anchor_no_device: bool,
    pub anchor_no_exec: bool,
    pub mounts: Vec<GuestVolumeMount>,
}

impl GuestVolumeMountReport {
    pub fn validate(&self, expected: &GuestVolumeBoot) -> Result<(), &'static str> {
        expected.validate(expected.generation)?;
        if self.plan != *expected
            || self.anchor_mount_id == 0
            || !self.anchor_read_only
            || !self.anchor_no_suid
            || !self.anchor_no_device
            || !self.anchor_no_exec
            || self.mounts.len() != expected.devices.len()
        {
            return Err("guest volume mount plan or protected anchor differs");
        }
        let mut ids = BTreeSet::from([self.anchor_mount_id]);
        let mut devices = BTreeSet::new();
        for (mount, wanted) in self.mounts.iter().zip(&expected.devices) {
            if mount.device != *wanted
                || mount.mount_id == 0
                || !ids.insert(mount.mount_id)
                || !devices.insert((mount.major, mount.minor))
                || mount.major == 0
                || mount.block_read_only != wanted.read_only
                || !mount.no_suid
                || !mount.no_device
            {
                return Err("guest volume device, mount or access protection differs");
            }
        }
        Ok(())
    }
}

fn serial_valid(value: &str) -> bool {
    !value.is_empty() && value.len() <= 20 && value.bytes().all(|byte| byte.is_ascii_digit())
}

impl GuestVolumeBoot {
    pub fn validate(&self, generation: Uuid) -> Result<(), &'static str> {
        if self.format != 1
            || generation.is_nil()
            || self.generation != generation
            || !serial_valid(&self.root_serial)
            || self.devices.is_empty()
            || self.devices.len() > MAX_BOOT_VOLUMES
        {
            return Err("guest volume boot identity or bounds differ");
        }
        let mut serials = BTreeSet::from([self.root_serial.as_str()]);
        let mut names = BTreeSet::new();
        for device in &self.devices {
            if device.mount_name.is_empty()
                || device.mount_name.len() > 48
                || !device
                    .mount_name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                || !device.mount_name.as_bytes()[0].is_ascii_alphanumeric()
                || !serial_valid(&device.serial)
                || !serials.insert(device.serial.as_str())
                || !names.insert(device.mount_name.as_str())
                || device.filesystem_uuid.is_nil()
                || !(4 * 1024 * 1024..=1024 * 1024 * 1024 * 1024).contains(&device.capacity_bytes)
                || !device.capacity_bytes.is_multiple_of(4096)
            {
                return Err("guest volume name, device identity or geometry differs");
            }
        }
        Ok(())
    }

    /// Only the payload, without a kernel argument name or arbitrary paths.
    pub fn encode(&self, generation: Uuid) -> Result<String, &'static str> {
        self.validate(generation)?;
        // The name and decimal serial alphabets exclude both separators.
        let mut encoded = format!(
            "{COMPACT_PREFIX}{},{}",
            self.generation.simple(),
            self.root_serial
        );
        for slot in &self.devices {
            write!(
                encoded,
                ",{}:{}:{}:{}:{}",
                slot.mount_name,
                slot.serial,
                slot.filesystem_uuid.simple(),
                slot.capacity_bytes,
                if slot.read_only { "r" } else { "w" }
            )
            .expect("formatting into a String cannot fail");
        }
        if encoded.len() > MAX_BOOT_VOLUME_ARGUMENT {
            return Err("guest volume boot payload exceeds its command-line budget");
        }
        Ok(encoded)
    }

    pub fn decode(encoded: &str, generation: Uuid) -> Result<Self, &'static str> {
        if let Some(body) = encoded.strip_prefix(COMPACT_PREFIX) {
            if encoded.len() > MAX_BOOT_VOLUME_ARGUMENT {
                return Err("guest volume boot payload exceeds its command-line budget");
            }
            let plan = Self::decode_compact(body)?;
            if plan.encode(generation)? != encoded {
                return Err("guest volume boot payload is not canonical");
            }
            return Ok(plan);
        }
        if encoded.is_empty() || encoded.len() > LEGACY_MAX_BOOT_VOLUME_ARGUMENT {
            return Err("guest volume boot payload exceeds its command-line budget");
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|_| "invalid guest volume payload encoding")?;
        let plan: Self =
            serde_json::from_slice(&bytes).map_err(|_| "invalid guest volume boot plan")?;
        plan.validate(generation)?;
        let canonical = serde_json::to_vec(&plan).map_err(|_| "guest volume encoding failed")?;
        if URL_SAFE_NO_PAD.encode(canonical) != encoded {
            return Err("guest volume boot payload is not canonical");
        }
        Ok(plan)
    }

    fn decode_compact(body: &str) -> Result<Self, &'static str> {
        let mut fields = body.split(',');
        let generation = fields
            .next()
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or("invalid guest volume generation")?;
        let root_serial = fields.next().ok_or("missing guest volume root serial")?;
        let mut devices = Vec::new();
        for device in fields {
            if devices.len() == MAX_BOOT_VOLUMES {
                return Err("guest volume boot identity or bounds differ");
            }
            let fields: Vec<_> = device.splitn(6, ':').collect();
            let [name, serial, filesystem_uuid, capacity, mode] = fields.as_slice() else {
                return Err("invalid guest volume slot");
            };
            let read_only = match *mode {
                "r" => true,
                "w" => false,
                _ => return Err("invalid guest volume access mode"),
            };
            devices.push(GuestVolumeDevice {
                mount_name: (*name).into(),
                serial: (*serial).into(),
                filesystem_uuid: Uuid::parse_str(filesystem_uuid)
                    .map_err(|_| "invalid guest volume filesystem UUID")?,
                capacity_bytes: capacity
                    .parse()
                    .map_err(|_| "invalid guest volume capacity")?,
                read_only,
            });
        }
        Ok(Self {
            format: 1,
            generation,
            root_serial: root_serial.into(),
            devices,
        })
    }
}

/// Match the pinned Firecracker1.18 file identity algorithm exactly. Callers
/// must obtain these numbers from the original opened backing and must reject
/// all root/data collisions after this 20-byte truncation.
pub fn firecracker_file_serial(device: u64, special_device: u64, inode: u64) -> String {
    let mut serial = format!("{device}{special_device}{inode}");
    serial.truncate(20);
    serial
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> GuestVolumeBoot {
        GuestVolumeBoot {
            format: 1,
            generation: Uuid::new_v4(),
            root_serial: "120034".into(),
            devices: vec![GuestVolumeDevice {
                mount_name: "data".into(),
                serial: "120056".into(),
                filesystem_uuid: Uuid::new_v4(),
                capacity_bytes: 4 * 1024 * 1024,
                read_only: true,
            }],
        }
    }

    #[test]
    fn boot_mapping_is_generation_bound_canonical_and_refuses_untrusted_paths() {
        let original = plan();
        let encoded = original.encode(original.generation).unwrap();
        assert_eq!(
            GuestVolumeBoot::decode(&encoded, original.generation).unwrap(),
            original
        );
        assert!(GuestVolumeBoot::decode(&encoded, Uuid::new_v4()).is_err());
        let mut noncanonical = serde_json::to_vec(&original).unwrap();
        let legacy = URL_SAFE_NO_PAD.encode(&noncanonical);
        assert_eq!(
            GuestVolumeBoot::decode(&legacy, original.generation).unwrap(),
            original
        );
        noncanonical.push(b' ');
        assert!(
            GuestVolumeBoot::decode(&URL_SAFE_NO_PAD.encode(noncanonical), original.generation)
                .is_err()
        );
        for name in [
            "", "../data", "/data", "a/b", "a\\b", "_data", "a b", "数据",
        ] {
            let mut changed = original.clone();
            changed.devices[0].mount_name = name.into();
            assert!(changed.encode(changed.generation).is_err(), "{name}");
        }
        for bad in [
            format!(
                "{COMPACT_PREFIX}{}",
                "a".repeat(MAX_BOOT_VOLUME_ARGUMENT + 1)
            ),
            "a".repeat(LEGACY_MAX_BOOT_VOLUME_ARGUMENT + 1),
            encoded.replacen(":4194304:", ":04194304:", 1),
            format!("{encoded},"),
            encoded.replacen(":r", ":1", 1),
        ] {
            assert!(GuestVolumeBoot::decode(&bad, original.generation).is_err());
        }
    }

    #[test]
    fn root_data_name_and_truncated_serial_collisions_are_refused() {
        let mut original = plan();
        let mut other = original.devices[0].clone();
        other.mount_name = "other".into();
        original.devices.push(other);
        assert!(original.validate(original.generation).is_err());
        original.devices[1].serial = original.root_serial.clone();
        assert!(original.validate(original.generation).is_err());
        original.devices[1].serial = "120078".into();
        original.devices[1].mount_name = original.devices[0].mount_name.clone();
        assert!(original.validate(original.generation).is_err());
        let first = firecracker_file_serial(u64::MAX, 0, 111);
        let second = firecracker_file_serial(u64::MAX, 0, 222);
        assert_eq!(first.len(), 20);
        assert_eq!(first, second);
        assert_eq!(firecracker_file_serial(12, 0, 56), "12056");
    }

    #[test]
    fn maximum_boot_mapping_remains_bounded_and_geometry_cannot_be_forged() {
        let mut original = plan();
        original.root_serial = "99999999999999999999".into();
        original.devices = (0..MAX_BOOT_VOLUMES)
            .map(|index| GuestVolumeDevice {
                mount_name: format!("d{index}{}", "x".repeat(46)),
                serial: format!("1234567890123456789{index}"),
                filesystem_uuid: Uuid::new_v4(),
                capacity_bytes: 1024 * 1024 * 1024 * 1024,
                read_only: index % 2 == 0,
            })
            .collect();
        let encoded = original.encode(original.generation).unwrap();
        assert!(encoded.len() <= MAX_BOOT_VOLUME_ARGUMENT);
        assert_eq!(
            GuestVolumeBoot::decode(&encoded, original.generation).unwrap(),
            original
        );
        // The old representation fails in the pinned 2,048-byte x86 VMM.
        assert!(
            URL_SAFE_NO_PAD
                .encode(serde_json::to_vec(&original).unwrap())
                .len()
                > 2048
        );
        original.devices.push(original.devices[0].clone());
        assert!(original.validate(original.generation).is_err());
        for capacity in [
            0,
            4096,
            4 * 1024 * 1024 - 1,
            1024 * 1024 * 1024 * 1024 + 4096,
        ] {
            let mut changed = plan();
            changed.devices[0].capacity_bytes = capacity;
            assert!(changed.validate(changed.generation).is_err());
        }
    }

    #[test]
    fn guest_boot_parser_requires_one_generation_bound_volume_argument() {
        let original = plan();
        let encoded = original.encode(original.generation).unwrap();
        let argument = format!("goldenhoop.volumes={encoded}");
        let line = format!(
            "console=ttyS0 {argument} goldenhoop.generation={} goldenhoop.pids=64",
            original.generation
        );
        let identity = crate::control::GuestBootIdentity::from_cmdline(&line, 256).unwrap();
        assert_eq!(identity.volumes, Some(original.clone()));
        assert_eq!(identity.pids, 64);
        for bad in [
            argument.clone(),
            format!("{line} {argument}"),
            format!("{argument} goldenhoop.generation={}", Uuid::new_v4()),
        ] {
            assert!(crate::control::GuestBootIdentity::from_cmdline(&bad, 256).is_err());
        }
        assert!(
            crate::control::GuestBootIdentity::from_cmdline("console=ttyS0", 256)
                .unwrap()
                .volumes
                .is_none()
        );
    }

    #[test]
    fn descriptive_guest_report_must_match_each_original_device_and_protected_mount() {
        let plan = plan();
        let original = GuestVolumeMountReport {
            plan: plan.clone(),
            anchor_mount_id: 5,
            anchor_read_only: true,
            anchor_no_suid: true,
            anchor_no_device: true,
            anchor_no_exec: true,
            mounts: vec![GuestVolumeMount {
                device: plan.devices[0].clone(),
                major: 252,
                minor: 16,
                mount_id: 6,
                block_read_only: true,
                no_suid: true,
                no_device: true,
            }],
        };
        original.validate(&plan).unwrap();
        let mut changed = original.clone();
        changed.mounts[0].mount_id = changed.anchor_mount_id;
        assert!(changed.validate(&plan).is_err());
        let mut changed = original.clone();
        changed.mounts[0].block_read_only = false;
        assert!(changed.validate(&plan).is_err());
        let mut changed = original.clone();
        changed.mounts[0].device.filesystem_uuid = Uuid::new_v4();
        assert!(changed.validate(&plan).is_err());
        let mut changed = original;
        changed.anchor_read_only = false;
        assert!(changed.validate(&plan).is_err());
    }
}
