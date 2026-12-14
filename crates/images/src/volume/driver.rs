//! Private daemon I/O. The caller holds its permanent native backing lease and
//! supplies an original empty descriptor and synchronous durable journal writer.
use super::*;
use bollard::{Docker, container::LogOutput, errors::Error as DockerError, query_parameters::*};
use futures_util::{StreamExt, TryStreamExt};
use std::{fs::File, future::Future, time::Duration};
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;

fn unknown(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!(
        "original volume formatter effect is unconfirmed; reconcile its durable operation: {}",
        error.to_string().chars().take(256).collect::<String>()
    ))
}
fn missing(error: &DockerError) -> bool {
    matches!(
        error,
        DockerError::DockerResponseServerError {
            status_code: 404,
            ..
        }
    )
}
async fn bounded<T>(call: impl Future<Output = Result<T, DockerError>>) -> io::Result<T> {
    tokio::time::timeout(Duration::from_secs(15), call)
        .await
        .map_err(unknown)?
        .map_err(unknown)
}
type Save<'a> = &'a mut dyn FnMut(&FormatState) -> io::Result<()>;
fn phase(state: &mut FormatState, next: FormatPhase, save: Save<'_>) -> io::Result<()> {
    state.phase = next;
    save(state)
}
fn dispatch(
    state: &mut FormatState,
    next: FormatPhase,
    effect: FormatEffect,
    save: Save<'_>,
) -> io::Result<()> {
    if state.pending.is_some() {
        return Err(invalid(
            "volume formatter earlier effect remains unconfirmed",
        ));
    }
    state.pending = Some(effect);
    phase(state, next, save)
}

pub struct VolumeFormatter {
    docker: Docker,
    engine: String,
    boot: Uuid,
    allow_runc_development: bool,
}
impl VolumeFormatter {
    pub async fn connect(allow_runc_development: bool) -> io::Result<Self> {
        if unsafe { libc::geteuid() } != 0 {
            return Err(invalid(
                "volume formatting requires the trusted root host parent",
            ));
        }
        let docker = Docker::connect_with_local_defaults().map_err(unknown)?;
        let engine = bounded(docker.info())
            .await?
            .id
            .ok_or_else(|| invalid("volume formatter provider identity absent"))?;
        let boot =
            Uuid::parse_str(std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?.trim())
                .map_err(unknown)?;
        Ok(Self {
            docker,
            engine,
            boot,
            allow_runc_development,
        })
    }
    pub fn reserve(&self, intent: FormatIntent, output: &File) -> io::Result<FormatState> {
        self.runtime(&intent)?;
        FormatState::reserve(intent, self.engine.clone(), self.boot, output)
    }
    fn runtime(&self, intent: &FormatIntent) -> io::Result<&'static str> {
        intent.request()?;
        match intent.runtime {
            BuilderRuntime::Runsc => Ok("runsc"),
            BuilderRuntime::RuncDevelopment if self.allow_runc_development => Ok("runc"),
            _ => Err(invalid(
                "development volume formatting requires explicit host opt-in",
            )),
        }
    }
    /// Read-only cache binding. A configured image or runtime name alone never
    /// proves inspection; the caller still needs a previously completed probe.
    pub async fn capability_context(&self, intent: &FormatIntent) -> io::Result<String> {
        let image = &intent.image;
        let runtime = self.runtime(intent)?;
        if !image_id(image) {
            return Err(invalid("volume formatter image is not immutable"));
        }
        let info = bounded(self.docker.info()).await?;
        let runtimes = info
            .runtimes
            .ok_or_else(|| invalid("volume formatter runtimes are absent"))?;
        if info.id.as_deref() != Some(self.engine.as_str())
            || !runtimes.contains_key("runc")
            || !runtimes.contains_key(runtime)
        {
            return Err(invalid("volume formatter provider or runtimes differ"));
        }
        let actual = bounded(self.docker.inspect_image(
            image,
            None::<bollard::query_parameters::InspectImageOptions>,
        ))
        .await?;
        if actual.id.as_deref() != Some(image.as_str())
            || actual.os.as_deref() != Some("linux")
            || actual.architecture.as_deref() != Some("amd64")
            || actual.config.as_ref().is_none_or(|config| {
                config
                    .labels
                    .as_ref()
                    .and_then(|labels| labels.get("dev.goldenhoop.image-builder"))
                    .map(String::as_str)
                    != Some("offline-ext4-v1")
                    || config.entrypoint.as_deref()
                        != Some(&["/usr/local/bin/goldenhoop-image-builder".into()])
                    || config.volumes.as_ref().is_some_and(|v| !v.is_empty())
                    || config.healthcheck.is_some()
            })
        {
            return Err(invalid("volume formatter pinned image is absent"));
        }
        let mut digest = Sha256::new();
        digest.update(b"goldenhoop.volume-formatter-provider.v1\0");
        digest.update(
            serde_json::to_vec(&(
                &self.engine,
                self.boot,
                image,
                info.server_version,
                &runtimes["runc"],
                &runtimes[runtime],
                intent.fingerprint()?,
            ))
            .map_err(io::Error::other)?,
        );
        Ok(format!("{:x}", digest.finalize()))
    }
    async fn container(
        &self,
        state: &FormatState,
        formatter: bool,
    ) -> io::Result<Option<ContainerInspectResponse>> {
        let key = if formatter {
            state.formatter_id.as_deref()
        } else {
            state.seeder_id.as_deref()
        };
        let Some(key) = key else { return Ok(None) };
        match tokio::time::timeout(
            Duration::from_secs(15),
            self.docker.inspect_container(key, None),
        )
        .await
        {
            Ok(Ok(value)) => {
                state
                    .intent
                    .validate_container(&value, formatter, Some(key))?;
                Ok(Some(value))
            }
            Ok(Err(error)) if missing(&error) => Ok(None),
            _ => Err(unknown("container observation")),
        }
    }
    async fn volume(&self, state: &FormatState, part: Part) -> io::Result<bool> {
        let value = match tokio::time::timeout(
            Duration::from_secs(15),
            self.docker.inspect_volume(&state.intent.resource(part)),
        )
        .await
        {
            Ok(Ok(value)) => value,
            Ok(Err(error)) if missing(&error) => return Ok(false),
            _ => return Err(unknown("volume observation")),
        };
        if value.name != state.intent.resource(part)
            || value.driver != "local"
            || !value.options.is_empty()
            || !state
                .intent
                .labels(part.name())?
                .iter()
                .all(|(k, v)| value.labels.get(k) == Some(v))
        {
            return Err(invalid(
                "volume formatter volume ownership or placement differs",
            ));
        }
        Ok(true)
    }
    async fn named_container(&self, state: &FormatState, part: Part) -> io::Result<bool> {
        match tokio::time::timeout(
            Duration::from_secs(15),
            self.docker
                .inspect_container(&state.intent.resource(part), None),
        )
        .await
        {
            Ok(Ok(_)) => Ok(true),
            Ok(Err(error)) if missing(&error) => Ok(false),
            _ => Err(unknown("original formatter named object observation")),
        }
    }
    async fn require_namespace_absent(&self, state: &FormatState) -> io::Result<()> {
        for part in [Part::Input, Part::Output] {
            if self.volume(state, part).await? {
                return Err(unknown(
                    "formatter generation volume remains; use its original journal",
                ));
            }
        }
        for part in [Part::Seeder, Part::Formatter] {
            if self.named_container(state, part).await? {
                return Err(unknown(
                    "formatter generation container remains; use its original journal",
                ));
            }
        }
        Ok(())
    }
    async fn create_volume(&self, state: &FormatState, part: Part) -> io::Result<()> {
        let value = bounded(self.docker.create_volume(VolumeCreateRequest {
            name: Some(state.intent.resource(part)),
            driver: Some("local".into()),
            labels: Some(state.intent.labels(part.name())?),
            ..Default::default()
        }))
        .await?;
        if value.name != state.intent.resource(part) || !self.volume(state, part).await? {
            return Err(invalid("volume formatter volume creation unconfirmed"));
        }
        Ok(())
    }
    async fn create_container(&self, state: &FormatState, formatter: bool) -> io::Result<String> {
        let part = if formatter {
            Part::Formatter
        } else {
            Part::Seeder
        };
        let actual = bounded(self.docker.create_container(
            Some(CreateContainerOptions {
                name: Some(state.intent.resource(part)),
                ..Default::default()
            }),
            state.intent.container(formatter)?,
        ))
        .await?;
        if !hex_id(&actual.id) {
            return Err(invalid("invalid volume formatter daemon ID"));
        }
        Ok(actual.id)
    }
    async fn remove_container(&self, state: &FormatState, formatter: bool) -> io::Result<()> {
        let key = if formatter {
            state.formatter_id.as_deref()
        } else {
            state.seeder_id.as_deref()
        };
        let Some(key) = key else { return Ok(()) };
        if self.container(state, formatter).await?.is_some() {
            bounded(self.docker.remove_container(
                key,
                Some(RemoveContainerOptions {
                    force: true,
                    ..Default::default()
                }),
            ))
            .await?;
        }
        if self.container(state, formatter).await?.is_some() {
            return Err(unknown("container removal"));
        }
        Ok(())
    }
    /// Called after the original producer has stopped I/O. Never authorize or
    /// rerun an earlier tool. Unacknowledged create effects retain their fence.
    pub async fn reconcile(
        &self,
        state: &mut FormatState,
        mut save: impl FnMut(&FormatState) -> io::Result<()>,
    ) -> io::Result<()> {
        state.validate(&state.intent, &self.engine, self.boot)?;
        if state.phase == FormatPhase::Collected {
            return Ok(());
        }
        state.require_original_actor_absent()?;
        if state.report.is_none() && state.error.is_none() {
            state.error = Some(
                "original inspection producer stopped before an acknowledged result; no replay"
                    .into(),
            );
            save(state)?;
        }
        self.collect(state, &mut save).await
    }
    /// Rust's exclusive mutable borrow excludes a concurrent run. This path
    /// closes a dropped/erroring original future; it never reauthorizes tools.
    pub async fn abort(
        &self,
        state: &mut FormatState,
        mut save: impl FnMut(&FormatState) -> io::Result<()>,
    ) -> io::Result<()> {
        state.validate(&state.intent, &self.engine, self.boot)?;
        state.require_original_actor()?;
        if state.phase == FormatPhase::Collected {
            return Ok(());
        }
        if state.error.is_none() {
            state.error = Some("original volume formatting aborted; no replay".into());
            save(state)?;
        }
        self.collect(state, &mut save).await
    }
    /// Saved success is insufficient: reobserve the exact provider/host absence
    /// and original sealed inode/content before returning a private descriptor.
    pub async fn verified_output(
        &self,
        state: &FormatState,
        output: File,
    ) -> io::Result<VerifiedVolumeDisk> {
        state.validate(&state.intent, &self.engine, self.boot)?;
        self.runtime(&state.intent)?;
        state.ready_result()?;
        self.require_namespace_absent(state).await?;
        for formatter in [true, false] {
            if self.container(state, formatter).await?.is_some() {
                return Err(unknown("original volume formatter container remains"));
            }
        }
        for part in [Part::Input, Part::Output] {
            if self.volume(state, part).await? {
                return Err(unknown("original volume formatter volume remains"));
            }
        }
        let host = state
            .host
            .as_ref()
            .ok_or_else(|| invalid("volume formatter host receipt absent"))?;
        let id = state
            .formatter_id
            .as_deref()
            .ok_or_else(|| invalid("volume formatter original ID absent"))?;
        if !host.collected(id)? {
            return Err(unknown(
                "original volume formatter process/cgroup collection",
            ));
        }
        VerifiedVolumeDisk::from_collected(state, output)
    }
    async fn settle_original_create(
        &self,
        state: &mut FormatState,
        save: Save<'_>,
    ) -> io::Result<()> {
        let Some(effect) = state.pending else {
            return Ok(());
        };
        let part = match effect {
            FormatEffect::CreateInput => Part::Input,
            FormatEffect::CreateOutput => Part::Output,
            FormatEffect::CreateSeeder => Part::Seeder,
            FormatEffect::CreateFormatter => Part::Formatter,
            _ => return Ok(()),
        };
        match part {
            Part::Input | Part::Output => {
                if !self.volume(state, part).await? {
                    return Err(unknown(
                        "unacknowledged original volume create; absence does not settle a late write",
                    ));
                }
                if matches!(part, Part::Input) {
                    state.input_created = true;
                } else {
                    state.output_created = true;
                }
            }
            Part::Seeder | Part::Formatter => {
                let name = state.intent.resource(part);
                let actual = bounded(self.docker.inspect_container(&name, None)).await?;
                let formatter = matches!(part, Part::Formatter);
                let id = state.intent.validate_container(&actual, formatter, None)?;
                if actual.state.as_ref().is_none_or(|v| {
                    v.status != Some(ContainerStateStatusEnum::CREATED)
                        || v.running == Some(true)
                        || v.pid != Some(0)
                }) {
                    return Err(unknown(
                        "unacknowledged original create was unexpectedly started",
                    ));
                }
                let recorded = if formatter {
                    &mut state.formatter_id
                } else {
                    &mut state.seeder_id
                };
                if recorded.as_ref().is_some_and(|v| v != &id) {
                    return Err(invalid("original volume formatter ID changed"));
                }
                *recorded = Some(id);
            }
        }
        state.pending = None;
        save(state)
    }
    async fn collect(&self, state: &mut FormatState, save: Save<'_>) -> io::Result<()> {
        // A positive matching object can acknowledge the original late create.
        // A read-side absence never permits another create or releases its fence.
        self.settle_original_create(state, save).await?;
        phase(state, FormatPhase::Collecting, save)?;
        if state.formatter_id.is_some() && state.host.is_none() {
            let observed = self.container(state, true).await?;
            if observed.is_none() && state.start_dispatched {
                return Err(unknown(
                    "original started formatter has no host collection receipt",
                ));
            }
            if let Some(actual) = observed {
                let runtime = actual
                    .state
                    .as_ref()
                    .ok_or_else(|| invalid("formatter state absent during collection"))?;
                if runtime.running == Some(true) {
                    let live = state.intent.observe(
                        &actual,
                        state.formatter_id.as_deref().expect("recorded formatter"),
                    )?;
                    state.host = Some(live.guard.observation.clone());
                    save(state)?;
                } else if runtime.status != Some(ContainerStateStatusEnum::CREATED)
                    || runtime.pid != Some(0)
                {
                    return Err(unknown(
                        "started formatter has no original host observation",
                    ));
                }
            }
        }
        self.remove_container(state, true).await?;
        self.remove_container(state, false).await?;
        if let Some(host) = &state.host {
            let id = state
                .formatter_id
                .as_deref()
                .ok_or_else(|| invalid("formatter ID absent for host collection"))?;
            let until = tokio::time::Instant::now() + Duration::from_secs(15);
            while !host.collected(id)? {
                if tokio::time::Instant::now() >= until {
                    return Err(unknown("original formatter host process/cgroup collection"));
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        for (part, created) in [
            (Part::Output, state.output_created),
            (Part::Input, state.input_created),
        ] {
            if created && self.volume(state, part).await? {
                bounded(self.docker.remove_volume(
                    &state.intent.resource(part),
                    Some(RemoveVolumeOptions { force: false }),
                ))
                .await?;
            }
            if created && self.volume(state, part).await? {
                return Err(unknown("original inspection volume absence"));
            }
        }
        if matches!(
            state.pending,
            Some(
                FormatEffect::CreateInput
                    | FormatEffect::CreateOutput
                    | FormatEffect::CreateSeeder
                    | FormatEffect::CreateFormatter
            )
        ) {
            // A late named create can outlive a read-side absence. Keep the
            // exact original dispatch intent rather than reporting collection.
            return Err(unknown("unacknowledged original resource creation"));
        }
        self.require_namespace_absent(state).await?;
        state.pending = None;
        state.input_created = false;
        state.output_created = false;
        if state.sealed.is_some() {
            // The acknowledged validated result survived. A prior collection
            // error is settled only after all original resources are absent.
            state.error = None;
        }
        phase(state, FormatPhase::Collected, save)
    }
    pub async fn run(
        &self,
        state: &mut FormatState,
        mut output: File,
        mut save: impl FnMut(&FormatState) -> io::Result<()>,
    ) -> io::Result<VerifiedVolumeDisk> {
        state.validate(&state.intent, &self.engine, self.boot)?;
        state.require_original_actor()?;
        state.output.require(&output)?;
        output::OutputIdentity::empty(&output)?;
        if state.phase != FormatPhase::Reserved
            || state.pending.is_some()
            || state.start_dispatched
            || state.copy_dispatched
        {
            return Err(invalid("volume formatting is not a new original operation"));
        }
        save(state)?;
        let outcome = self.execute(state, &mut output, &mut save).await;
        if let Err(error) = &outcome {
            state.error = Some(error.to_string().chars().take(512).collect());
            save(state)?;
        }
        let collection = self.collect(state, &mut save).await;
        match (outcome, collection) {
            (Ok(()), Ok(())) => self.verified_output(state, output).await,
            (Err(error), Ok(())) => Err(error),
            (_, Err(error)) => {
                let original = state
                    .error
                    .as_deref()
                    .unwrap_or("output collection interrupted");
                state.error = Some(
                    format!("{original}; collection: {error}")
                        .chars()
                        .take(512)
                        .collect(),
                );
                phase(state, FormatPhase::Unconfirmed, &mut save)?;
                Err(error)
            }
        }
    }
    async fn execute(
        &self,
        state: &mut FormatState,
        output: &mut File,
        save: Save<'_>,
    ) -> io::Result<()> {
        self.capability_context(&state.intent).await?;
        // Docker volume creation returns an existing named volume. A new run
        // must not silently adopt one; only reconciliation of a spent original
        // create may acknowledge a positive matching object.
        self.require_namespace_absent(state).await?;
        dispatch(
            state,
            FormatPhase::VolumesDispatched,
            FormatEffect::CreateInput,
            save,
        )?;
        self.create_volume(state, Part::Input).await?;
        state.input_created = true;
        state.pending = None;
        save(state)?;
        dispatch(
            state,
            FormatPhase::VolumesDispatched,
            FormatEffect::CreateOutput,
            save,
        )?;
        self.create_volume(state, Part::Output).await?;
        state.output_created = true;
        state.pending = None;
        phase(state, FormatPhase::VolumesReady, save)?;
        dispatch(
            state,
            FormatPhase::SeederDispatched,
            FormatEffect::CreateSeeder,
            save,
        )?;
        state.seeder_id = Some(self.create_container(state, false).await?);
        state.pending = None;
        phase(state, FormatPhase::SeederObserved, save)?;
        let actual = self
            .container(state, false)
            .await?
            .ok_or_else(|| unknown("seeder absent"))?;
        if actual.state.as_ref().is_none_or(|v| {
            v.status != Some(ContainerStateStatusEnum::CREATED)
                || v.running == Some(true)
                || v.pid != Some(0)
        }) {
            return Err(invalid("volume input seeder was started"));
        }
        dispatch(
            state,
            FormatPhase::InputUploadDispatched,
            FormatEffect::UploadInput,
            save,
        )?;
        let (writer, reader) = tokio::io::duplex(128 * 1024);
        let id = state.seeder_id.as_deref().expect("recorded seeder");
        let upload = self.docker.upload_to_container(
            id,
            Some(UploadToContainerOptions {
                path: "/input".into(),
                no_overwrite_dir_non_dir: Some("true".into()),
                copy_uidgid: Some("true".into()),
            }),
            bollard::body_try_stream(ReaderStream::new(reader)),
        );
        let request = state.intent.request()?;
        let produce = crate::transfer::volume_format_input(writer, &request);
        let (uploaded, produced) = tokio::time::timeout(Duration::from_secs(300), async {
            tokio::join!(upload, produce)
        })
        .await
        .map_err(unknown)?;
        state.pending = None;
        save(state)?;
        uploaded.map_err(unknown)?;
        produced?;
        phase(state, FormatPhase::InputReady, save)?;
        dispatch(
            state,
            FormatPhase::InputReady,
            FormatEffect::RemoveSeeder,
            save,
        )?;
        self.remove_container(state, false).await?;
        state.pending = None;
        phase(state, FormatPhase::SeederRemoved, save)?;
        dispatch(
            state,
            FormatPhase::FormatterDispatched,
            FormatEffect::CreateFormatter,
            save,
        )?;
        state.formatter_id = Some(self.create_container(state, true).await?);
        state.pending = None;
        phase(state, FormatPhase::FormatterObserved, save)?;
        let id = state
            .formatter_id
            .as_deref()
            .expect("recorded formatter")
            .to_owned();
        self.container(state, true)
            .await?
            .ok_or_else(|| unknown("formatter absent"))?;
        let mut attached = bounded(self.docker.attach_container(
            &id,
            Some(AttachContainerOptions {
                stdin: true,
                stdout: true,
                stderr: true,
                stream: true,
                ..Default::default()
            }),
        ))
        .await?;
        state.start_dispatched = true;
        dispatch(
            state,
            FormatPhase::StartDispatched,
            FormatEffect::StartFormatter,
            save,
        )?;
        bounded(self.docker.start_container(&id, None)).await?;
        let actual = self
            .container(state, true)
            .await?
            .ok_or_else(|| unknown("formatter absent after start"))?;
        let live = state.intent.observe(&actual, &id)?;
        state.host = Some(live.guard.observation.clone());
        state.pending = None;
        phase(state, FormatPhase::RunningObserved, save)?;
        let mut permit = serde_json::to_vec(&state.intent.permit(&live, state.nonce)?)?;
        permit.push(b'\n');
        dispatch(
            state,
            FormatPhase::AuthorizationDispatched,
            FormatEffect::AuthorizeFormatter,
            save,
        )?;
        live.guard.still_live()?;
        tokio::time::timeout(Duration::from_secs(5), async {
            attached.input.write_all(&permit).await?;
            attached.input.flush().await
        })
        .await
        .map_err(unknown)??;
        state.pending = None;
        save(state)?;
        let drain = async {
            let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
            while let Some(item) = attached.output.next().await {
                let (target, bytes) = match item.map_err(unknown)? {
                    LogOutput::StdOut { message } => (&mut stdout, message),
                    LogOutput::StdErr { message } => (&mut stderr, message),
                    _ => return Err(invalid("unexpected formatter output frame")),
                };
                if target.len() + bytes.len() > 65536 {
                    return Err(invalid("volume formatter output limit"));
                }
                target.extend_from_slice(&bytes);
            }
            Ok::<_, io::Error>(stdout)
        };
        let wait = async {
            self.docker
                .wait_container(
                    &id,
                    Some(WaitContainerOptions {
                        condition: "not-running".into(),
                    }),
                )
                .try_next()
                .await
                .map_err(unknown)?
                .ok_or_else(|| unknown("formatter exit observation absent"))
        };
        let (exit, stdout) = tokio::time::timeout(Duration::from_secs(660), async {
            tokio::try_join!(wait, drain)
        })
        .await
        .map_err(unknown)??;
        let actual = self
            .container(state, true)
            .await?
            .ok_or_else(|| unknown("formatter exit state absent"))?;
        if exit.status_code != 0
            || actual.state.as_ref().is_none_or(|v| {
                v.status != Some(ContainerStateStatusEnum::EXITED)
                    || v.running == Some(true)
                    || v.restarting == Some(true)
                    || v.oom_killed == Some(true)
                    || v.exit_code != Some(0)
                    || v.pid != Some(0)
            })
        {
            return Err(invalid("volume formatter execution did not succeed"));
        }
        let result: VolumeFormatReport = serde_json::from_slice(&stdout)?;
        state.intent.validate_report(&result)?;
        state.report = Some(result);
        phase(state, FormatPhase::ResultObserved, save)?;
        state.copy_dispatched = true;
        dispatch(
            state,
            FormatPhase::CopyDispatched,
            FormatEffect::CopyOutput,
            save,
        )?;
        let sealed = tokio::time::timeout(
            Duration::from_secs(600),
            output::copy_output(&self.docker, &id, state, output),
        )
        .await
        .map_err(unknown)??;
        state.sealed = Some(sealed);
        state.pending = None;
        phase(state, FormatPhase::OutputVerified, save)
    }
}
