//! Trusted parent for new data-disk formatting. Native backing ownership,
//! attachment leases, guest mounts and public volume support remain separate.
mod driver;
mod output;
mod state;
#[cfg(test)]
mod tests;
pub use driver::VolumeFormatter;
pub use output::VerifiedVolumeDisk;
pub use state::{FormatEffect, FormatPhase, FormatState};

use crate::{
    hex_id,
    host::{HostGuard, HostObservation},
    image_id,
};
use bollard::models::*;
use goldenhoop_image_builder::{
    BuilderLimits, BuilderRuntime, HostPermit,
    volume::{VolumeFormatInventory, VolumeFormatReport, VolumeFormatRequest},
};
use goldenhoop_runtime::volumes::ManagedVolumeRequest;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, io};
use uuid::Uuid;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormatIntent {
    pub volume: ManagedVolumeRequest,
    /// Administrator-pinned local platform image ID, never a workload path/tag.
    pub image: String,
    pub runtime: BuilderRuntime,
    pub inventory: VolumeFormatInventory,
}
impl FormatIntent {
    pub fn request(&self) -> io::Result<VolumeFormatRequest> {
        self.volume.validate().map_err(io::Error::other)?;
        if !image_id(&self.image) {
            return Err(invalid("volume formatter image is not immutable"));
        }
        let request = VolumeFormatRequest {
            installation: self.volume.installation,
            volume: self.volume.volume,
            generation: self.volume.generation,
            creation: self.volume.creation,
            source_request_sha256: self.volume.fingerprint().map_err(io::Error::other)?,
            capacity_bytes: self.volume.spec.capacity_bytes,
            inventory: self.inventory.clone(),
        };
        request.validate()?;
        Ok(request)
    }
    pub fn fingerprint(&self) -> io::Result<String> {
        self.request()?;
        let mut hash = Sha256::new();
        hash.update(b"goldenhoop.volume-format-parent.v1\0");
        hash.update(serde_json::to_vec(self)?);
        Ok(format!("{:x}", hash.finalize()))
    }
    fn resource(&self, part: Part) -> String {
        format!(
            "ghvf-{}-{}-{}",
            self.volume.installation.simple(),
            self.volume.generation.simple(),
            part.name()
        )
    }
    pub fn labels(&self, part: &str) -> io::Result<HashMap<String, String>> {
        if !["input", "output", "seeder", "formatter"].contains(&part) {
            return Err(invalid("unknown volume formatter part"));
        }
        Ok(HashMap::from([
            (
                "dev.goldenhoop.installation".into(),
                self.volume.installation.to_string(),
            ),
            (
                "dev.goldenhoop.volume".into(),
                self.volume.volume.to_string(),
            ),
            (
                "dev.goldenhoop.creation".into(),
                self.volume.creation.to_string(),
            ),
            (
                "dev.goldenhoop.generation".into(),
                self.volume.generation.to_string(),
            ),
            ("dev.goldenhoop.role".into(), "volume-format".into()),
            ("dev.goldenhoop.request-sha256".into(), self.fingerprint()?),
            ("dev.goldenhoop.part".into(), part.into()),
        ]))
    }
    fn mounts(&self, formatter: bool) -> Vec<Mount> {
        let one = |part: Part, target: &str, readonly: bool| Mount {
            typ: Some(MountType::VOLUME),
            source: Some(self.resource(part)),
            target: Some(target.into()),
            read_only: Some(readonly),
            volume_options: Some(MountVolumeOptions {
                no_copy: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        };
        if formatter {
            vec![
                one(Part::Input, "/input", true),
                one(Part::Output, "/output", false),
            ]
        } else {
            vec![one(Part::Input, "/input", false)]
        }
    }
    pub fn container(&self, formatter: bool) -> io::Result<ContainerCreateBody> {
        self.request()?;
        let limits = limits();
        Ok(ContainerCreateBody {
            image: Some(self.image.clone()),
            user: Some("0:0".into()),
            hostname: Some(self.volume.generation.simple().to_string()),
            entrypoint: Some(vec![
                if formatter {
                    "/usr/local/bin/goldenhoop-image-builder"
                } else {
                    "/goldenhoop-never-executed"
                }
                .into(),
            ]),
            cmd: Some(if formatter {
                vec!["await-format-volume".into()]
            } else {
                vec![]
            }),
            labels: Some(self.labels(if formatter { "formatter" } else { "seeder" })?),
            env: Some(vec![
                "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into(),
                "LANG=C.UTF-8".into(),
                "HOME=/".into(),
            ]),
            open_stdin: Some(formatter),
            attach_stdin: Some(formatter),
            attach_stdout: Some(formatter),
            attach_stderr: Some(formatter),
            stdin_once: Some(false),
            tty: Some(false),
            host_config: Some(HostConfig {
                runtime: Some(
                    if formatter && self.runtime == BuilderRuntime::Runsc {
                        "runsc"
                    } else {
                        "runc"
                    }
                    .into(),
                ),
                network_mode: Some("none".into()),
                readonly_rootfs: Some(true),
                ipc_mode: Some("private".into()),
                cap_drop: Some(vec!["ALL".into()]),
                cap_add: Some(if formatter {
                    vec![
                        "CHOWN".into(),
                        "DAC_OVERRIDE".into(),
                        "FOWNER".into(),
                        "FSETID".into(),
                    ]
                } else {
                    vec![]
                }),
                security_opt: Some(vec!["no-new-privileges:true".into()]),
                mounts: Some(self.mounts(formatter)),
                memory: Some(limits.memory_max as i64),
                memory_swap: Some(limits.memory_max as i64),
                pids_limit: Some(limits.pids_max as i64),
                cpu_quota: Some(limits.cpu_quota as i64),
                cpu_period: Some(limits.cpu_period as i64),
                restart_policy: Some(RestartPolicy {
                    name: Some(RestartPolicyNameEnum::NO),
                    maximum_retry_count: Some(0),
                }),
                ..Default::default()
            }),
            ..Default::default()
        })
    }
    fn validate_container(
        &self,
        actual: &ContainerInspectResponse,
        formatter: bool,
        recorded: Option<&str>,
    ) -> io::Result<String> {
        let expected = self.container(formatter)?;
        let part = if formatter {
            Part::Formatter
        } else {
            Part::Seeder
        };
        let id = crate::isolated::validate_container(
            actual,
            &expected,
            &self.resource(part),
            recorded,
            "volume formatter",
        )?;
        let host = actual.host_config.as_ref().expect("validated placement");
        if host.restart_policy.as_ref().is_none_or(|p| {
            p.name != Some(RestartPolicyNameEnum::NO) || p.maximum_retry_count.unwrap_or(0) != 0
        }) || host.volumes_from.as_ref().is_some_and(|v| !v.is_empty())
            || host.links.as_ref().is_some_and(|v| !v.is_empty())
            || host.group_add.as_ref().is_some_and(|v| !v.is_empty())
        {
            return Err(invalid(
                "volume formatter automatic restart or extra authority differs",
            ));
        }
        Ok(id)
    }
    fn observe(&self, actual: &ContainerInspectResponse, recorded: &str) -> io::Result<LiveFormat> {
        let id = self.validate_container(actual, true, Some(recorded))?;
        let state = actual
            .state
            .as_ref()
            .ok_or_else(|| invalid("volume formatter runtime state absent"))?;
        if state.running != Some(true)
            || state.restarting == Some(true)
            || state.oom_killed == Some(true)
        {
            return Err(invalid("original volume formatter is not live"));
        }
        let pid = u32::try_from(
            state
                .pid
                .ok_or_else(|| invalid("volume formatter PID absent"))?,
        )
        .map_err(io::Error::other)?;
        Ok(LiveFormat {
            guard: HostGuard::observe(&id, pid, &limits())?,
            intent_sha256: self.fingerprint()?,
            id,
        })
    }
    fn permit(&self, live: &LiveFormat, nonce: Uuid) -> io::Result<HostPermit> {
        if nonce.is_nil() || !hex_id(&live.id) || live.intent_sha256 != self.fingerprint()? {
            return Err(invalid("original volume formatter permit differs"));
        }
        live.guard.still_live()?;
        let request = self.request()?;
        let permit = HostPermit {
            format: 1,
            installation_id: request.installation,
            job_id: request.creation,
            generation: request.generation,
            nonce,
            builder_image: self.image.clone(),
            request_sha256: request.fingerprint()?,
            runtime: self.runtime,
            limits: live.guard.observation.limits.clone(),
        };
        permit.validate_volume(&request)?;
        Ok(permit)
    }
    fn validate_report(&self, report: &VolumeFormatReport) -> io::Result<()> {
        if !report.passed
            || !report.staging_absent
            || !report.tools_collected
            || report.error.is_some()
        {
            return Err(invalid(
                "volume formatter result or internal tool collection is unconfirmed",
            ));
        }
        report
            .manifest
            .as_ref()
            .ok_or_else(|| invalid("volume formatter manifest absent"))?
            .validate_for(&self.request()?)
    }
}
struct LiveFormat {
    guard: HostGuard,
    intent_sha256: String,
    id: String,
}
#[derive(Clone, Copy)]
enum Part {
    Input,
    Output,
    Seeder,
    Formatter,
}
impl Part {
    fn name(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Output => "output",
            Self::Seeder => "seeder",
            Self::Formatter => "formatter",
        }
    }
}
fn limits() -> BuilderLimits {
    BuilderLimits {
        memory_max: 512 * 1024 * 1024,
        swap_max: 0,
        pids_max: 64,
        cpu_quota: 100000,
        cpu_period: 100000,
    }
}
