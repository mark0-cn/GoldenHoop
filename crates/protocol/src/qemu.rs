//! Public metadata for QEMU disk imports. A version ID, never a customer
//! supplied PVC name or URL, selects the disk at allocation time.
use crate::{ApiError, ErrorCode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MANAGED: &str = "kubernetes-qemu";
pub const CONSOLE: &str = "kubernetes-qemu-console";
pub const PART: usize = 8 * 1024 * 1024;
pub const GIB: u64 = 1 << 30;
/// Largest whole GiB representable as an exact byte count in browser JSON.
/// Admission uses measured free space or a smaller explicit provider quota.
pub const MAX_DISK: u64 = ((1_u64 << 53) / GIB - 1) * GIB;

/// Business version shown alongside the immutable image ID. Never a selector,
/// a disk path, or evidence of a particular guest OS or software build.
pub fn valid_image_version(value: &str) -> bool {
    (1..=48).contains(&value.len())
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value.as_bytes()[value.len() - 1].is_ascii_alphanumeric()
        && value.bytes().any(|c| c.is_ascii_digit())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'+' | b'_' | b'-'))
}

pub fn profile(name: &str) -> bool {
    matches!(name, MANAGED | CONSOLE)
}
pub const DISK: &str = "goldenhoop.qemu.disk";
pub const ADMIN_TRIAL: &str = "goldenhoop.qemu.admin-review";
/// Internal placement intent bound to a workbench workspace. It never grants access on its own.
pub const WEB_WORKSPACE: &str = "goldenhoop.qemu.web-workspace";
/// Internal lease for an independent data disk or a suspendable system overlay.
pub const WINDOWS_LAYER: &str = "goldenhoop.qemu.windows-layer";

pub fn environment(id: Uuid) -> String {
    format!("qemu-{}", id.simple())
}
/// Reject aliases so that every spelling identifies exactly one image.
pub fn version(name: &str) -> Option<Uuid> {
    let id = Uuid::parse_str(name.strip_prefix("qemu-")?).ok()?;
    (!id.is_nil() && environment(id) == name).then_some(id)
}
pub fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Raw,
    Qcow2,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Firmware {
    Bios,
    Uefi,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bus {
    Sata,
    Virtio,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Guest {
    Windows,
    Linux,
}

/// Signals are independent. A verified RFB connection does not establish
/// a user login or an available command channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmStatus {
    pub machine: MachineStatus,
    pub display: DisplayStatus,
    pub guest: GuestStatus,
    pub observed_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineStatus {
    Starting,
    Running,
    Stopped,
    Unknown,
}

/// Verified means the desktop enrollment completed a real display handshake.
/// The active browser owns the subsequent connection and disconnect events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayStatus {
    Disabled,
    Waiting,
    Verified,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuestStatus {
    Waiting,
    /// The Windows service returned a matching protocol version.
    AgentReady,
    /// KubeVirt reports a guest agent. This does not grant command access.
    GuestAgentConnected,
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    pub name: String,
    pub format: Format,
    pub os: Guest,
    pub firmware: Firmware,
    pub bus: Bus,
    pub managed: bool,
    /// Actual file length. Virtual capacity is checked independently.
    pub bytes: u64,
    /// Optional independent whole-file digest. All uploads are hashed server side.
    #[serde(default)]
    pub sha256: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Uploading,
    Verifying,
    Importing,
    Booting,
    Review,
    Published,
    Retired,
    Failed,
    Cancelling,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Image {
    pub id: Uuid,
    /// Operator-supplied release label. Unlabelled receipts remain readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_version: Option<String>,
    pub spec: Import,
    pub phase: Phase,
    /// Never available through public runtime APIs. In the personal workbench,
    /// the administrator may assign this exact version to named recipients.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub admin_only: bool,
    pub received: u64,
    pub virtual_bytes: Option<u64>,
    pub sha256: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub detail: Option<String>,
}
impl Image {
    /// Whether this exact image can be selected for a fresh workspace.
    pub fn selectable(&self, administrator: bool) -> bool {
        match self.phase {
            Phase::Published => !self.admin_only,
            Phase::Review => self.admin_only && administrator && !self.spec.managed,
            _ => false,
        }
    }

    pub fn profile(&self) -> &'static str {
        if self.spec.managed { MANAGED } else { CONSOLE }
    }
    /// Immutable reference used by the native sandbox and prewarm paths.
    pub fn reference(&self) -> Result<String, ApiError> {
        Ok(format!(
            "{}@sha256:{}",
            environment(self.id),
            self.sha256
                .as_deref()
                .filter(|s| digest(s))
                .ok_or_else(invalid)?
        ))
    }
}
fn invalid() -> ApiError {
    ApiError::new(
        ErrorCode::InvalidRequest,
        "Expected one independent raw or qcow2 system disk with valid size and no external data, encryption or snapshot chain",
    )
}
impl Import {
    pub fn validate(&self, maximum: u64) -> Result<(), ApiError> {
        if self.name.trim() != self.name
            || self.name.is_empty()
            || self.name.chars().count() > 60
            || self
                .name
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\'))
            || !(512..=maximum.min(MAX_DISK)).contains(&self.bytes)
            || self.sha256.as_deref().is_some_and(|s| !digest(s))
            || (self.managed && self.os != Guest::Windows)
        {
            return Err(invalid());
        }
        Ok(())
    }
    /// Read just the supplied header, without following attacker-controlled
    /// backing paths. Only CDI in an isolated importer parses the full disk.
    pub fn capacity(&self, header: &[u8], maximum: u64) -> Result<u64, ApiError> {
        self.capacity_with_limits(header, maximum, maximum)
    }
    /// Validate an upload against independent transfer and expanded disk budgets.
    /// Only a single self-contained image is allowed, even for a resumed import.
    pub fn capacity_with_limits(
        &self,
        header: &[u8],
        file_limit: u64,
        disk_limit: u64,
    ) -> Result<u64, ApiError> {
        self.validate(file_limit)?;
        let maximum = disk_limit.min(MAX_DISK);
        if header.len() < 512 {
            return Err(invalid());
        }
        let magic = header.starts_with(b"QFI\xfb");
        if self.format == Format::Raw {
            if magic
                || !self.bytes.is_multiple_of(512)
                || [
                    b"KDMV".as_slice(),
                    b"vhdxfile",
                    b"conectix",
                    b"<<< Oracle VM VirtualBox",
                ]
                .iter()
                .any(|s| header.starts_with(s))
            {
                return Err(invalid());
            }
            return checked_size(self.bytes, maximum);
        }
        let get32 = |i: usize| {
            u32::from_be_bytes(header[i..i + 4].try_into().expect("bounded fixed header"))
        };
        let get64 = |i: usize| {
            u64::from_be_bytes(header[i..i + 8].try_into().expect("bounded fixed header"))
        };
        let version = get32(4);
        let size = get64(24);
        let shift = get32(20);
        if !magic
            || !matches!(version, 2 | 3)
            || get64(8) != 0
            || get32(16) != 0
            || !(9..=21).contains(&shift)
            || get32(32) != 0
            || get32(60) != 0
            || get64(64) != 0
            || (version == 3 && (get64(72) != 0 || !(104..=1 << shift).contains(&get32(100))))
            || !size.is_multiple_of(512)
            || self.bytes < (1u64 << shift)
            || get64(40) >= self.bytes
            || get64(48) >= self.bytes
            || get32(36) == 0
            || get32(56) == 0
            || get64(40) == 0
            || get64(48) == 0
        {
            return Err(invalid());
        }
        checked_size(size, maximum)
    }
}
fn checked_size(size: u64, maximum: u64) -> Result<u64, ApiError> {
    if size < 512 {
        return Err(invalid());
    }
    if size > maximum {
        return Err(ApiError::new(
            ErrorCode::QuotaExceeded,
            format!("Virtual disk capacity {size} bytes exceeds limit {maximum} bytes"),
        ));
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readable_versions_are_bounded_and_not_free_text() {
        for valid in ["v4.0.1", "4.0.4+build.2", "2026.12-r3", "1", "v1_rc2"] {
            assert!(valid_image_version(valid));
        }
        assert!(valid_image_version(&"1".repeat(48)));
        assert!(!valid_image_version(&"1".repeat(49)));
        assert!(!valid_image_version("v4.0.1\n"));
    }

    #[test]
    fn disk_size_uses_policy_and_exact_byte_range_instead_of_old_gib_caps() {
        for gib in [40, 60, 80, 513, 1024] {
            assert_eq!(checked_size(gib * GIB, MAX_DISK).unwrap(), gib * GIB);
        }
        const { assert!(MAX_DISK < (1_u64 << 53)) };
        assert!(checked_size(MAX_DISK + 512, MAX_DISK).is_err());
        assert!(checked_size(80 * GIB, 40 * GIB).is_err());
    }
    #[test]
    fn reject_missing_backing_or_external_data_before_import() {
        let mut spec = Import {
            name: "Generic".into(),
            bytes: 1024 * 1024,
            os: Guest::Linux,
            managed: false,
            format: Format::Raw,
            firmware: Firmware::Bios,
            bus: Bus::Sata,
            sha256: None,
        };
        let mut buf = [0u8; 512];
        assert_eq!(spec.capacity(&buf, GIB).unwrap(), spec.bytes);
        buf[..4].copy_from_slice(b"QFI\xfb");
        assert!(spec.capacity(&buf, GIB).is_err());
        spec.format = Format::Qcow2;
        for (pos, v) in [
            (4, 3u32),
            (20, 16),
            (36, 1),
            (44, 65536),
            (52, 131072),
            (56, 1),
            (100, 112),
        ] {
            buf[pos..pos + 4].copy_from_slice(&v.to_be_bytes())
        }
        buf[24..32].copy_from_slice(&GIB.to_be_bytes());
        assert_eq!(spec.capacity(&buf, GIB).unwrap(), GIB);
        for index in [15, 19, 35, 63, 71, 79] {
            buf[index] = 4;
            assert!(spec.capacity(&buf, GIB).is_err());
            buf[index] = 0;
        }
        assert!(spec.capacity(&buf, GIB - 1).is_err());
        assert!(spec.capacity(&buf[..72], GIB).is_err());
        let id = Uuid::new_v4();
        assert_eq!(version(&environment(id)), Some(id));
        assert_eq!(version("qemu-../file"), None);
    }
}
