use super::output::{OutputIdentity, SealedOutput};
use super::*;
use goldenhoop_image_builder::volume::FormattedVolume;
use std::fs::File;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormatPhase {
    Reserved,
    VolumesDispatched,
    VolumesReady,
    SeederDispatched,
    SeederObserved,
    InputUploadDispatched,
    InputReady,
    SeederRemoved,
    FormatterDispatched,
    FormatterObserved,
    StartDispatched,
    RunningObserved,
    AuthorizationDispatched,
    ResultObserved,
    CopyDispatched,
    OutputVerified,
    Collecting,
    Collected,
    Unconfirmed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormatEffect {
    CreateInput,
    CreateOutput,
    CreateSeeder,
    UploadInput,
    RemoveSeeder,
    CreateFormatter,
    StartFormatter,
    AuthorizeFormatter,
    CopyOutput,
    RemoveFormatter,
    RemoveInput,
    RemoveOutput,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormatState {
    pub format: u16,
    pub intent: FormatIntent,
    pub engine_id: String,
    pub host_boot_id: Uuid,
    pub nonce: Uuid,
    actor: crate::coordination::Producer,
    pub(super) output: OutputIdentity,
    pub(super) sealed: Option<SealedOutput>,
    pub phase: FormatPhase,
    pub pending: Option<FormatEffect>,
    pub input_created: bool,
    pub output_created: bool,
    pub seeder_id: Option<String>,
    pub formatter_id: Option<String>,
    pub start_dispatched: bool,
    pub copy_dispatched: bool,
    pub host: Option<HostObservation>,
    pub report: Option<VolumeFormatReport>,
    pub error: Option<String>,
}
impl FormatState {
    pub(super) fn reserve(
        intent: FormatIntent,
        engine_id: String,
        host_boot_id: Uuid,
        output: &File,
    ) -> io::Result<Self> {
        let state = Self {
            format: 1,
            intent,
            engine_id,
            host_boot_id,
            nonce: Uuid::new_v4(),
            actor: crate::coordination::Producer::current().map_err(io::Error::other)?,
            output: OutputIdentity::empty(output)?,
            sealed: None,
            phase: FormatPhase::Reserved,
            pending: None,
            input_created: false,
            output_created: false,
            seeder_id: None,
            formatter_id: None,
            start_dispatched: false,
            copy_dispatched: false,
            host: None,
            report: None,
            error: None,
        };
        state.validate(&state.intent, &state.engine_id, host_boot_id)?;
        Ok(state)
    }
    pub fn validate(&self, intent: &FormatIntent, engine: &str, boot: Uuid) -> io::Result<()> {
        if self.format != 1
            || self.intent.fingerprint()? != intent.fingerprint()?
            || self.engine_id != engine
            || engine.is_empty()
            || engine.len() > 128
            || !engine.bytes().all(|v| v.is_ascii_graphic())
            || self.host_boot_id != boot
            || boot.is_nil()
            || self.nonce.is_nil()
            || self.seeder_id.as_deref().is_some_and(|v| !hex_id(v))
            || self.formatter_id.as_deref().is_some_and(|v| !hex_id(v))
            || self.start_dispatched && self.formatter_id.is_none()
            || self.host.is_some() && (self.formatter_id.is_none() || !self.start_dispatched)
            || self.report.is_some()
                && (self.host.is_none() || self.formatter_id.is_none() || !self.start_dispatched)
            || self.copy_dispatched && self.report.is_none()
            || self.sealed.is_some() && !self.copy_dispatched
            || self
                .error
                .as_ref()
                .is_some_and(|v| v.is_empty() || v.len() > 2048)
            || self.phase == FormatPhase::Collected
                && (self.pending.is_some() || self.input_created || self.output_created)
            || serde_json::to_vec(self)?.len() > 65536
        {
            return Err(invalid(
                "volume formatter original operation, host or output state differs",
            ));
        }
        if let Some(report) = &self.report {
            self.intent.validate_report(report)?;
            if let Some(sealed) = &self.sealed {
                sealed.validate_binding(
                    &self.output,
                    &report.manifest.as_ref().expect("validated manifest").disk,
                )?;
            }
        }
        Ok(())
    }
    pub fn same_operation(&self, earlier: &Self) -> io::Result<()> {
        if self.intent.fingerprint()? != earlier.intent.fingerprint()?
            || self.engine_id != earlier.engine_id
            || self.host_boot_id != earlier.host_boot_id
            || self.nonce != earlier.nonce
            || self.output != earlier.output
            || serde_json::to_vec(&self.actor)? != serde_json::to_vec(&earlier.actor)?
            || earlier.seeder_id.is_some() && self.seeder_id != earlier.seeder_id
            || earlier.formatter_id.is_some() && self.formatter_id != earlier.formatter_id
            || earlier.host.is_some()
                && serde_json::to_vec(&self.host)? != serde_json::to_vec(&earlier.host)?
            || earlier.report.is_some()
                && serde_json::to_vec(&self.report)? != serde_json::to_vec(&earlier.report)?
            || earlier.sealed.is_some() && self.sealed != earlier.sealed
            || earlier.start_dispatched && !self.start_dispatched
            || earlier.copy_dispatched && !self.copy_dispatched
            || earlier.phase == FormatPhase::Collected && self.phase != FormatPhase::Collected
        {
            return Err(invalid(
                "volume formatter original identities or spent effects changed",
            ));
        }
        Ok(())
    }
    pub fn require_original_actor_absent(&self) -> io::Result<()> {
        self.actor.require_gone().map_err(io::Error::other)
    }
    pub(super) fn require_original_actor(&self) -> io::Result<()> {
        let current = crate::coordination::Producer::current().map_err(io::Error::other)?;
        if serde_json::to_vec(&current)? != serde_json::to_vec(&self.actor)? {
            return Err(invalid("volume formatter original actor differs"));
        }
        Ok(())
    }
    pub fn ready_result(&self) -> io::Result<&FormattedVolume> {
        if self.phase != FormatPhase::Collected
            || self.pending.is_some()
            || self.error.is_some()
            || self.sealed.is_none()
        {
            return Err(invalid(
                "volume formatter output or host collection remains unconfirmed",
            ));
        }
        let report = self
            .report
            .as_ref()
            .ok_or_else(|| invalid("volume formatter result absent"))?;
        self.intent.validate_report(report)?;
        Ok(report.manifest.as_ref().expect("validated manifest"))
    }
}
