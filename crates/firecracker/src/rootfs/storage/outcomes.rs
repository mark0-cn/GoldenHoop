//! Durable source-bound decisions before disk reservation. An absent record
//! cannot itself authorize source release or successful collection.
use super::*;
use goldenhoop_protocol::{ApiError, ErrorCode};
use std::collections::HashSet;

pub(super) fn admission_name(id: Uuid) -> String {
    format!("admission-{id}.json")
}
pub(super) fn refusal_name(id: Uuid) -> String {
    format!("refusal-{id}.json")
}
fn source_valid(source: &CaptureIdentity, root: &Directory) -> Result<()> {
    if source.installation != root.installation()
        || [
            source.installation,
            source.sandbox,
            source.source_generation,
            source.capture,
        ]
        .iter()
        .any(Uuid::is_nil)
        || !valid_sha(&source.request_sha256)
    {
        return Err(invalid("rootfs outcome source identity differs").into());
    }
    Ok(())
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Admission {
    format: u16,
    store: Uuid,
    source: CaptureIdentity,
    intent_sha256: String,
}
impl Admission {
    fn validate(&self, root: &Directory) -> Result<()> {
        source_valid(&self.source, root)?;
        if self.format != 1 || self.store != root.store() || !valid_sha(&self.intent_sha256) {
            return Err(invalid("rootfs admission receipt differs").into());
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RootfsRefusalReceipt {
    pub(crate) format: u16,
    pub(crate) store: Uuid,
    pub(crate) source: CaptureIdentity,
    pub(crate) reason: ApiError,
}
impl RootfsRefusalReceipt {
    fn validate(&self, root: &Directory) -> Result<()> {
        source_valid(&self.source, root)?;
        if self.format != 1
            || self.store != root.store()
            || self.reason.message.len() > 1024
            || self.reason.code != ErrorCode::InvalidState
        {
            return Err(invalid("rootfs closed-ID receipt differs").into());
        }
        Ok(())
    }
    pub(crate) fn matches_source(&self, expected: &CaptureIdentity) -> bool {
        self.format == 1
            && !self.store.is_nil()
            && self.source == *expected
            && self.reason.code == ErrorCode::InvalidState
    }
    pub(super) fn status(&self) -> serde_json::Value {
        serde_json::json!({"capture":self.source.capture,"phase":"refused","capture_outcome":"not_started",
            "reserved_bytes":0,"objects_absent":true,"source_released":true,"source_resumed":false,
            "producer_settled":true,"inspection_verified":false,"manifest":null,"reference":null,
            "error":self.reason,"refusal":self})
    }
}
pub(super) fn validate_pending(root: &Directory, name: &str, bytes: &[u8]) -> Result<()> {
    if name.starts_with("admission-") {
        let value: Admission = serde_json::from_slice(bytes)?;
        value.validate(root)?;
        if admission_name(value.source.capture) != name {
            return Err(invalid("rootfs admission filename differs").into());
        }
    } else {
        let value: RootfsRefusalReceipt = serde_json::from_slice(bytes)?;
        value.validate(root)?;
        if refusal_name(value.source.capture) != name {
            return Err(invalid("rootfs refusal filename differs").into());
        }
    }
    Ok(())
}
impl Directory {
    pub(super) fn validate_admission(&self, record: &Record) -> Result<()> {
        let id = record.intent.source.capture;
        let digest = record.intent.fingerprint().map_err(invalid)?;
        if self.exists(&refusal_name(id))?
            || self
                .admission(id)?
                .is_some_and(|a| a.source != record.intent.source || digest != a.intent_sha256)
        {
            return Err(
                invalid("rootfs record contradicts its immutable admission or closure").into(),
            );
        }
        Ok(())
    }
    fn admission(&self, id: Uuid) -> Result<Option<Admission>> {
        let name = admission_name(id);
        if !self.exists(&name)? {
            return Ok(None);
        }
        let value: Admission = self.read_json(&name)?;
        value.validate(self)?;
        if value.source.capture != id {
            return Err(invalid("rootfs admission ID differs").into());
        }
        Ok(Some(value))
    }
    pub(super) fn refusal(&self, id: Uuid) -> Result<Option<RootfsRefusalReceipt>> {
        let name = refusal_name(id);
        if !self.exists(&name)? {
            return Ok(None);
        }
        let value: RootfsRefusalReceipt = self.read_json(&name)?;
        value.validate(self)?;
        if value.source.capture != id
            || self.exists(&files::record_name(id))?
            || self
                .admission(id)?
                .is_some_and(|a| a.source != value.source)
        {
            return Err(
                invalid("rootfs refusal contradicts its original admission/reservation").into(),
            );
        }
        Ok(Some(value))
    }
    pub(super) fn require_history_room(&self, id: Uuid) -> Result<()> {
        let mut ids: HashSet<Uuid> = self
            .records()?
            .into_iter()
            .map(|r| r.intent.source.capture)
            .collect();
        for entry in std::fs::read_dir(&self.path)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| invalid("rootfs history entry is not UTF8"))?;
            for prefix in ["admission-", "refusal-"] {
                if let Some(raw) = name
                    .strip_prefix(prefix)
                    .and_then(|s| s.strip_suffix(".json"))
                {
                    let capture = Uuid::parse_str(raw)?;
                    if capture.is_nil() || format!("{prefix}{capture}.json") != name {
                        return Err(invalid("rootfs history filename differs").into());
                    }
                    if prefix == "admission-" {
                        self.admission(capture)?;
                    } else {
                        self.refusal(capture)?;
                    }
                    ids.insert(capture);
                }
            }
        }
        if !ids.contains(&id) && ids.len() >= 8192 {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "rootfs capture history is full; closed identities are retained",
            )
            .into());
        }
        Ok(())
    }
    pub(super) fn admit(&self, intent: &RootfsCaptureIntent) -> Result<()> {
        let digest = intent.fingerprint().map_err(invalid)?;
        if let Some(previous) = self.admission(intent.source.capture)? {
            if previous.source != intent.source || previous.intent_sha256 != digest {
                return Err(invalid("rootfs ID has another immutable admission").into());
            }
            return Ok(());
        }
        let value = Admission {
            format: 1,
            store: self.store(),
            source: intent.source.clone(),
            intent_sha256: digest,
        };
        value.validate(self)?;
        metadata::initial_json(
            &self.path.join(admission_name(intent.source.capture)),
            &value,
        )
    }
}
impl RootfsStore {
    /// Caller holds the original native VM mutex and has positively excluded a
    /// hold for this ID. Existing reservations must be recovered, never refused.
    pub(crate) fn close_unstarted(
        &self,
        source: CaptureIdentity,
    ) -> Result<Option<serde_json::Value>> {
        source_valid(&source, &self.root)?;
        self.root.current()?;
        let _quota = self.root.quota(true)?;
        self.root.recover_capture(source.capture)?;
        if let Some(record) = self
            .root
            .records()?
            .into_iter()
            .find(|r| r.intent.source.capture == source.capture)
        {
            if record.intent.source != source {
                return Err(invalid("rootfs reservation belongs to another source").into());
            }
            return Ok(None);
        }
        if let Some(value) = self.root.refusal(source.capture)? {
            if value.source != source {
                return Err(invalid("rootfs closed ID belongs to another source").into());
            }
            return Ok(Some(value.status()));
        }
        let admission = self.root.admission(source.capture)?;
        if let Some(value) = &admission
            && value.source != source
        {
            return Err(invalid("rootfs admission belongs to another source").into());
        }
        // Old mutex headers contain only an intent hash. Without a bound
        // admission, the original source of an interrupted reservation is unknown.
        if self.root.exists(&files::job_name(source.capture))? {
            let header: serde_json::Value =
                self.root.read_json(&files::job_name(source.capture))?;
            let expected=admission.as_ref().map(|a|serde_json::json!({"format":1,"store":self.root.store(),"capture":source.capture,"intent_sha256":a.intent_sha256}));
            if expected.as_ref() != Some(&header) {
                return Err(invalid("unbound rootfs mutex prevents closure proof").into());
            }
        }
        self.root.require_history_room(source.capture)?;
        let value = RootfsRefusalReceipt {
            format: 1,
            store: self.root.store(),
            source: source.clone(),
            reason: ApiError::new(
                ErrorCode::InvalidState,
                "native rootfs capture closed before reservation",
            ),
        };
        value.validate(&self.root)?;
        metadata::initial_json(&self.root.path.join(refusal_name(source.capture)), &value)?;
        Ok(Some(value.status()))
    }
    pub(crate) fn refusal_for(
        &self,
        source: &CaptureIdentity,
    ) -> Result<Option<serde_json::Value>> {
        source_valid(source, &self.root)?;
        self.root.current()?;
        self.root.recover_capture(source.capture)?;
        self.root
            .refusal(source.capture)?
            .map(|r| {
                if !r.matches_source(source) {
                    return Err(invalid("rootfs refusal belongs to another source").into());
                }
                Ok(r.status())
            })
            .transpose()
    }
}
