//! Identify and collect only the converter and volumes owned by this job.
use super::*;

impl ImagePreparer {
    pub(super) async fn lookup(
        &self,
        key: &str,
    ) -> Result<Option<ContainerInspectResponse>, ApiError> {
        match tokio::time::timeout(
            Duration::from_secs(15),
            self.docker.inspect_container(key, None),
        )
        .await
        {
            Ok(Ok(value)) => Ok(Some(value)),
            Ok(Err(e)) if missing(&e) => Ok(None),
            _ => Err(unknown()),
        }
    }
    pub(super) fn owned(
        &self,
        actual: &ContainerInspectResponse,
        job: &ImageJob,
        request: &ImagePrepareRequest,
        builder: bool,
    ) -> Result<String, ApiError> {
        let part = if builder { "builder" } else { "seeder" };
        let id = actual
            .id
            .as_deref()
            .filter(|v| hex_id(v))
            .ok_or_else(conflict)?;
        let config = actual.config.as_ref().ok_or_else(conflict)?;
        let host = actual.host_config.as_ref().ok_or_else(conflict)?;
        let caps = host
            .cap_add
            .as_ref()
            .map(|v| {
                let mut v = v
                    .iter()
                    .map(|s| s.strip_prefix("CAP_").unwrap_or(s))
                    .collect::<Vec<_>>();
                v.sort();
                v
            })
            .unwrap_or_default();
        let expected_caps = if builder {
            vec!["CHOWN", "DAC_OVERRIDE", "FOWNER", "FSETID"]
        } else {
            vec![]
        };
        let runtime = if builder && request.runtime == BuilderRuntime::Runsc {
            "runsc"
        } else {
            "runc"
        };
        let expected_mounts = mounts(job, builder);
        let expected_command: Vec<String> = if builder {
            vec!["await-prepare".into()]
        } else {
            vec![]
        };
        let observed = actual.mounts.as_ref().ok_or_else(conflict)?;
        if actual.image.as_deref() != Some(&request.builder_image)
            || actual.name.as_deref() != Some(format!("/{}", resource(job, part)).as_str())
            || actual.restart_count.unwrap_or(0) != 0
            || config.user.as_deref() != Some("0:0")
            || config.tty == Some(true)
            || config.healthcheck.is_some()
            || config.entrypoint.as_deref()
                != Some(&[if builder {
                    "/usr/local/bin/goldenhoop-image-builder".into()
                } else {
                    "/goldenhoop-never-executed".into()
                }])
            || config.cmd.as_deref() != Some(expected_command.as_slice())
            || builder
                && (config.hostname.as_deref()
                    != Some(job.generation.simple().to_string().as_str())
                    || config.open_stdin != Some(true)
                    || config.stdin_once == Some(true))
            || !config.labels.as_ref().is_some_and(|actual| {
                labels(job, part)
                    .iter()
                    .all(|(k, v)| actual.get(k) == Some(v))
            })
            || host.runtime.as_deref() != Some(runtime)
            || host.network_mode.as_deref() != Some("none")
            || host.readonly_rootfs != Some(true)
            || host.privileged == Some(true)
            || host.pid_mode.as_deref().is_some_and(|v| !v.is_empty())
            || host.ipc_mode.as_deref() != Some("private")
            || host.uts_mode.as_deref().is_some_and(|v| !v.is_empty())
            || host.binds.as_ref().is_some_and(|v| !v.is_empty())
            || host.tmpfs.as_ref().is_some_and(|v| !v.is_empty())
            || host.devices.as_ref().is_some_and(|v| !v.is_empty())
            || caps != expected_caps
            || host.cap_drop.as_deref() != Some(&["ALL".into()])
            || !host.security_opt.as_ref().is_some_and(|v| {
                v.iter()
                    .any(|v| v == "no-new-privileges" || v == "no-new-privileges:true")
            })
            || observed.len() != expected_mounts.len()
            || !expected_mounts.iter().all(|mount| {
                observed.iter().any(|v| {
                    v.typ.as_deref() == Some("volume")
                        && v.name == mount.source
                        && v.destination == mount.target
                        && v.rw == Some(mount.read_only != Some(true))
                })
            })
            || !host.mounts.as_ref().is_some_and(|actual| {
                actual.len() == expected_mounts.len()
                    && expected_mounts.iter().all(|expected| {
                        actual.iter().any(|observed| same_mount(observed, expected))
                    })
            })
        {
            return Err(conflict());
        }
        let value: State = serde_json::from_value(job.payload.clone()).map_err(|_| conflict())?;
        if (if builder {
            value.builder_id
        } else {
            value.seeder_id
        })
        .as_deref()
        .is_some_and(|v| v != id)
        {
            return Err(conflict());
        }
        Ok(id.into())
    }
    pub(super) async fn inspect_owned(
        &self,
        job: &ImageJob,
        request: &ImagePrepareRequest,
        builder: bool,
    ) -> Result<ContainerInspectResponse, ApiError> {
        let actual = self
            .lookup(&resource(job, if builder { "builder" } else { "seeder" }))
            .await?
            .ok_or_else(unknown)?;
        self.owned(&actual, job, request, builder)?;
        Ok(actual)
    }
    pub(super) async fn volume_owned(&self, job: &ImageJob, part: &str) -> Result<(), ApiError> {
        let value = bounded(self.docker.inspect_volume(&resource(job, part))).await?;
        if value.name != resource(job, part)
            || value.driver != "local"
            || !value.options.is_empty()
            || !labels(job, part)
                .iter()
                .all(|(k, v)| value.labels.get(k) == Some(v))
        {
            return Err(conflict());
        }
        Ok(())
    }
    pub(super) async fn create_container(
        &self,
        job: &ImageJob,
        request: &ImagePrepareRequest,
        builder: bool,
    ) -> Result<String, ApiError> {
        let part = if builder { "builder" } else { "seeder" };
        let maximum = limits();
        let value = bounded(self.docker.create_container(
            Some(CreateContainerOptions {
                name: Some(resource(job, part)),
                ..Default::default()
            }),
            ContainerCreateBody {
                image: Some(request.builder_image.clone()),
                hostname: Some(job.generation.simple().to_string()),
                user: Some("0:0".into()),
                entrypoint: Some(vec![if builder {
                    "/usr/local/bin/goldenhoop-image-builder".into()
                } else {
                    "/goldenhoop-never-executed".into()
                }]),
                cmd: Some(if builder {
                    vec!["await-prepare".into()]
                } else {
                    vec![]
                }),
                labels: Some(labels(job, part)),
                env: Some(vec![
                    "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into(),
                    "LANG=C.UTF-8".into(),
                    "HOME=/".into(),
                ]),
                open_stdin: Some(builder),
                attach_stdin: Some(builder),
                attach_stdout: Some(builder),
                attach_stderr: Some(builder),
                stdin_once: Some(false),
                tty: Some(false),
                host_config: Some(HostConfig {
                    runtime: Some(if builder && request.runtime == BuilderRuntime::Runsc {
                        "runsc".into()
                    } else {
                        "runc".into()
                    }),
                    network_mode: Some("none".into()),
                    readonly_rootfs: Some(true),
                    ipc_mode: Some("private".into()),
                    cap_drop: Some(vec!["ALL".into()]),
                    cap_add: Some(if builder {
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
                    mounts: Some(mounts(job, builder)),
                    memory: Some(maximum.memory_max as i64),
                    memory_swap: Some(maximum.memory_max as i64),
                    pids_limit: Some(maximum.pids_max as i64),
                    cpu_quota: Some(maximum.cpu_quota as i64),
                    cpu_period: Some(maximum.cpu_period as i64),
                    restart_policy: Some(RestartPolicy {
                        name: Some(RestartPolicyNameEnum::NO),
                        maximum_retry_count: Some(0),
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        ))
        .await?;
        if !hex_id(&value.id) {
            return Err(conflict());
        }
        Ok(value.id)
    }
    pub(super) async fn remove_container(
        &self,
        job: &ImageJob,
        request: &ImagePrepareRequest,
        builder: bool,
    ) -> Result<(), ApiError> {
        let name = resource(job, if builder { "builder" } else { "seeder" });
        if let Some(actual) = self.lookup(&name).await? {
            let id = self.owned(&actual, job, request, builder)?;
            match bounded(self.docker.remove_container(
                &id,
                Some(RemoveContainerOptions {
                    force: true,
                    v: false,
                    link: false,
                }),
            ))
            .await
            {
                Ok(()) => (),
                Err(e) => {
                    if self.lookup(&id).await?.is_some() {
                        return Err(e);
                    }
                }
            }
            if self.lookup(&id).await?.is_some() {
                return Err(unknown());
            }
        }
        if self.lookup(&name).await?.is_some() {
            return Err(unknown());
        }
        let recorded: State =
            serde_json::from_value(job.payload.clone()).map_err(|_| conflict())?;
        let id = if builder {
            recorded.builder_id
        } else {
            recorded.seeder_id
        };
        if let Some(id) = id
            && self.lookup(&id).await?.is_some()
        {
            return Err(unknown());
        }
        Ok(())
    }
    pub(super) async fn providers_collected(
        &self,
        job: &ImageJob,
        request: &ImagePrepareRequest,
        value: &State,
    ) -> Result<(), ApiError> {
        self.remove_container(job, request, true).await?;
        self.remove_container(job, request, false).await?;
        if let Some(host) = &value.host {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            loop {
                if host
                    .collected(value.builder_id.as_deref().ok_or_else(conflict)?)
                    .map_err(bad_output)?
                {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(unknown());
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        } else if value.builder_id.is_some()
            && !matches!(
                value.phase,
                Phase::BuilderDispatched | Phase::BuilderObserved
            )
        {
            return Err(unknown());
        }
        for part in ["input", "output"] {
            match tokio::time::timeout(
                Duration::from_secs(15),
                self.docker.inspect_volume(&resource(job, part)),
            )
            .await
            {
                Ok(Ok(_)) => {
                    self.volume_owned(job, part).await?;
                    bounded(self.docker.remove_volume(
                        &resource(job, part),
                        Some(RemoveVolumeOptions { force: false }),
                    ))
                    .await?;
                }
                Ok(Err(e)) if missing(&e) => (),
                _ => return Err(unknown()),
            }
            match tokio::time::timeout(
                Duration::from_secs(15),
                self.docker.inspect_volume(&resource(job, part)),
            )
            .await
            {
                Ok(Err(e)) if missing(&e) => (),
                _ => return Err(unknown()),
            }
        }
        Ok(())
    }
}
