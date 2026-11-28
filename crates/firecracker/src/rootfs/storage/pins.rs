//! Durable future-use references. Process death never retires a template version.
use super::*;
use goldenhoop_protocol::{ApiError, ErrorCode};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootfsContentPin {
    pub reference: RootfsReference,
    pub template: Uuid,
    pub version: Uuid,
    pub publication: Uuid,
    pub version_sha256: String,
}
impl RootfsContentPin {
    pub fn validate(&self) -> Result<()> {
        if [
            self.reference.installation,
            self.reference.capture,
            self.template,
            self.version,
            self.publication,
        ]
        .iter()
        .any(Uuid::is_nil)
            || !valid_sha(&self.reference.manifest_sha256)
            || !valid_sha(&self.version_sha256)
        {
            return Err(invalid("rootfs content-pin identity differs").into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootfsContentPinPhase {
    Held,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootfsContentPinStatus {
    pub pin: RootfsContentPin,
    pub phase: RootfsContentPinPhase,
    pub manifest: RootfsManifest,
    /// Fresh observation only. A persisted pin or an inspection is not a hash check.
    pub content_verified: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PinRecord {
    format: u16,
    store: Uuid,
    pin: RootfsContentPin,
    phase: RootfsContentPinPhase,
}
fn name(version: Uuid) -> String {
    format!("pin-{version}.json")
}
fn conflict(message: &str) -> Box<dyn std::error::Error + Send + Sync> {
    ApiError::new(ErrorCode::Conflict, message).into()
}
impl PinRecord {
    fn manifest(&self, root: &Directory) -> Result<RootfsManifest> {
        root.require_content_pins()?;
        self.pin.validate()?;
        let source = root.record(self.pin.reference.capture)?;
        let manifest = source
            .manifest
            .ok_or_else(|| invalid("rootfs pinned source manifest absent"))?;
        if self.format != 1
            || self.store != root.store()
            || self.pin.reference.installation != root.installation()
            || self.pin.reference != manifest.reference().map_err(invalid)?
            || self.phase == RootfsContentPinPhase::Held && source.phase != Phase::Ready
        {
            return Err(invalid("rootfs content-pin source or store binding differs").into());
        }
        Ok(manifest)
    }
    fn status(&self, root: &Directory) -> Result<RootfsContentPinStatus> {
        Ok(RootfsContentPinStatus {
            pin: self.pin.clone(),
            phase: self.phase,
            manifest: self.manifest(root)?,
            content_verified: false,
        })
    }
}
pub(super) fn validate_pending(root: &Directory, filename: &str, bytes: &[u8]) -> Result<()> {
    let record: PinRecord = serde_json::from_slice(bytes)?;
    record.manifest(root)?;
    if name(record.pin.version) != filename {
        return Err(invalid("pending rootfs content-pin filename differs").into());
    }
    Ok(())
}

impl RootfsStore {
    fn pin_records(&self) -> Result<Vec<PinRecord>> {
        self.root.recover(&[])?;
        let mut records = Vec::new();
        for (count, entry) in std::fs::read_dir(&self.root.path)?.enumerate() {
            if count >= 32768 {
                return Err(invalid("rootfs pin inventory exceeds bound").into());
            }
            let filename = entry?.file_name();
            let filename = filename
                .to_str()
                .ok_or_else(|| invalid("rootfs pin entry is not UTF8"))?;
            if let Some(raw) = filename
                .strip_prefix("pin-")
                .and_then(|v| v.strip_suffix(".json"))
            {
                let version = Uuid::parse_str(raw)?;
                if version.is_nil() || name(version) != filename || records.len() >= 8192 {
                    return Err(
                        invalid("rootfs content-pin inventory differs or exceeds bound").into(),
                    );
                }
                let record: PinRecord = self.root.read_json(filename)?;
                record.manifest(&self.root)?;
                if record.pin.version != version {
                    return Err(invalid("rootfs content-pin filename differs").into());
                }
                records.push(record);
            }
        }
        Ok(records)
    }
    fn pin_record(&self, pin: &RootfsContentPin) -> Result<PinRecord> {
        pin.validate()?;
        self.root.recover(&[&name(pin.version)])?;
        if !self.root.exists(&name(pin.version))? {
            return Err(ApiError::new(ErrorCode::NotFound, "rootfs content pin is absent").into());
        }
        let record: PinRecord = self.root.read_json(&name(pin.version))?;
        record.manifest(&self.root)?;
        if record.pin != *pin {
            return Err(conflict("rootfs version already has another immutable pin"));
        }
        Ok(record)
    }
    fn require_pin_room(&self, held: bool) -> Result<()> {
        let records = self.pin_records()?;
        if records.len() >= 8192
            || held
                && records
                    .iter()
                    .filter(|r| r.phase == RootfsContentPinPhase::Held)
                    .count()
                    >= 128
        {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "rootfs content-pin references are exhausted",
            )
            .into());
        }
        Ok(())
    }
    pub fn reserve_content_pin(
        &self,
        pin: &RootfsContentPin,
        boot: &RootfsBoot,
    ) -> Result<RootfsContentPinStatus> {
        self.root.current()?;
        pin.validate()?;
        let _quota = self.root.quota(true)?;
        self.root.recover_capture(pin.reference.capture)?;
        self.root.recover(&[&name(pin.version)])?;
        if self.root.exists(&name(pin.version))? {
            let status = self.pin_record(pin)?.status(&self.root)?;
            if status.phase == RootfsContentPinPhase::Held {
                status
                    .manifest
                    .admit(&pin.reference, boot, status.manifest.disk.size_bytes)
                    .map_err(invalid)?;
            }
            return Ok(status);
        }
        let source = self.root.record(pin.reference.capture)?;
        let manifest = source
            .manifest
            .as_ref()
            .ok_or_else(|| invalid("rootfs pin source manifest absent"))?;
        manifest
            .admit(&pin.reference, boot, source.intent.disk_bytes)
            .map_err(invalid)?;
        if source.phase != Phase::Ready {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "rootfs content pin requires Ready source",
            )
            .into());
        }
        self.require_pin_room(true)?;
        self.root.enable_content_pins()?;
        let record = PinRecord {
            format: 1,
            store: self.root.store(),
            pin: pin.clone(),
            phase: RootfsContentPinPhase::Held,
        };
        record.manifest(&self.root)?;
        metadata::initial_json(&self.root.path.join(name(pin.version)), &record)?;
        record.status(&self.root)
    }
    pub fn inspect_content_pin(&self, pin: &RootfsContentPin) -> Result<RootfsContentPinStatus> {
        self.root.current()?;
        let _quota = self.root.quota(false)?;
        self.pin_record(pin)?.status(&self.root)
    }
    pub fn verify_content_pin(
        &self,
        pin: &RootfsContentPin,
        boot: &RootfsBoot,
    ) -> Result<RootfsContentPinStatus> {
        self.root.current()?;
        // Keep closure/GC excluded while checking the actual held object bytes.
        let _quota = self.root.quota(false)?;
        let mut status = self.pin_record(pin)?.status(&self.root)?;
        if status.phase == RootfsContentPinPhase::Held {
            let reader = self.read(&pin.reference, boot)?;
            if reader.manifest != status.manifest {
                return Err(conflict("rootfs pin changed during verification"));
            }
            status.content_verified = true;
        }
        Ok(status)
    }
    pub fn close_content_pin(&self, pin: &RootfsContentPin) -> Result<RootfsContentPinStatus> {
        self.root.current()?;
        pin.validate()?;
        let _quota = self.root.quota(true)?;
        self.root.recover_capture(pin.reference.capture)?;
        self.root.recover(&[&name(pin.version)])?;
        if self.root.exists(&name(pin.version))? {
            let mut record = self.pin_record(pin)?;
            if record.phase != RootfsContentPinPhase::Closed {
                record.phase = RootfsContentPinPhase::Closed;
                record.manifest(&self.root)?;
                metadata::atomic_json(&self.root.path.join(name(pin.version)), &record)?;
            }
            return record.status(&self.root);
        }
        let source = self.root.record(pin.reference.capture)?;
        if source
            .manifest
            .as_ref()
            .ok_or_else(|| invalid("rootfs pin closure source absent"))?
            .reference()
            .map_err(invalid)?
            != pin.reference
        {
            return Err(conflict("rootfs pin closure reference differs"));
        }
        self.require_pin_room(false)?;
        self.root.enable_content_pins()?;
        let record = PinRecord {
            format: 1,
            store: self.root.store(),
            pin: pin.clone(),
            phase: RootfsContentPinPhase::Closed,
        };
        record.manifest(&self.root)?;
        metadata::initial_json(&self.root.path.join(name(pin.version)), &record)?;
        record.status(&self.root)
    }
    pub(super) fn require_no_content_pins(&self, capture: Uuid) -> Result<()> {
        if self
            .pin_records()?
            .iter()
            .any(|r| r.pin.reference.capture == capture && r.phase == RootfsContentPinPhase::Held)
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "rootfs content has published-version references",
            )
            .into());
        }
        Ok(())
    }
}
