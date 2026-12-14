//! Implement lifecycle probes, runtime operations and authenticated guest RPC.
use super::*;

#[async_trait]
impl RuntimeDriver for NativeEngine {
    async fn probe(&self) -> RuntimeProfile {
        let _probe_guard = self.inner.probe_lock.lock().await;
        let memory_recovered = self.inner.cfg.checkpoints.is_some()
            && matches!(
                tokio::time::timeout(
                    Duration::from_secs(90),
                    self.collect_interrupted_memory_probes(),
                )
                .await,
                Ok(Ok(()))
            );
        let rootfs_recovered = self.inner.cfg.rootfs.is_some()
            && matches!(
                tokio::time::timeout(
                    Duration::from_secs(90),
                    self.collect_interrupted_rootfs_probes(),
                )
                .await,
                Ok(Ok(()))
            );
        let mut result = profile(&self.inner.cfg);
        let id = Uuid::new_v4();
        let now = Utc::now();
        let mut request = CreateSandbox::new(PROFILE, self.inner.cfg.image.clone());
        request.resources = ResourceLimits {
            cpu_millis: self.inner.cfg.max_resources.cpu_millis.min(1000),
            memory_bytes: self.inner.cfg.max_resources.memory_bytes.min(256 * MIB),
            pids: self.inner.cfg.max_resources.pids.min(32),
        };
        request.ttl_seconds = self.inner.cfg.max_ttl_seconds.min(240);
        let sandbox = Sandbox {
            gpu_count: None,
            id,
            profile: PROFILE.into(),
            image: request.image.clone(),
            state: SandboxState::Pending,
            desired_state: DesiredState::Running,
            cleanup: CleanupState::Pending,
            created_at: now,
            expires_at: now + chrono::Duration::seconds(request.ttl_seconds as i64),
            observed_at: None,
            resources: request.resources.clone(),
            metadata: Default::default(),
            reason: None,
        };
        let mut sessions = (false, false);
        let check = async {
            let handle = self.create(&sandbox, &request).await?;
            let agent_request = AgentRequest::WriteFile {
                path: "native-profile-probe".into(),
                data_base64: "bmF0aXZl".into(),
            };
            self.rpc(&handle, &agent_request).await?;
            if !matches!(self.rpc(&handle,&AgentRequest::ReadFile{path:"native-profile-probe".into(),max_bytes:32}).await?,AgentResponse::File{data_base64} if data_base64=="bmF0aXZl")
            {
                return Err(invalid("native probe file result mismatch").into());
            }
            let job = Uuid::new_v4();
            let nonce = Uuid::new_v4().to_string();
            let script = format!(
                "import os\nassert os.getuid()==1000\nassert sorted(os.listdir('/sys/class/net'))==['lo']\nprint({nonce:?},flush=True)"
            );
            let mut command = CommandSpec::new(["python3", "-c", &script]);
            command.timeout_seconds = 10;
            command.max_output_bytes = 4096;
            self.rpc(&handle, &AgentRequest::Start { id: job, command })
                .await?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            loop {
                let AgentResponse::Execution(execution) = self
                    .rpc(&handle, &AgentRequest::Inspect { id: job })
                    .await?
                else {
                    return Err(invalid("native execution result shape mismatch").into());
                };
                if execution.state.is_terminal() {
                    if execution.state != ExecutionState::Succeeded
                        || execution.exit_code != Some(0)
                        || execution.cleanup != CleanupState::Complete
                    {
                        return Err(
                            invalid("native execution or descendants did not complete").into()
                        );
                    }
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(invalid("native command probe deadline").into());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let AgentResponse::Events(events) = self
                .rpc(&handle, &AgentRequest::Events { id: job, after: 0 })
                .await?
            else {
                return Err(invalid("native event result shape mismatch").into());
            };
            use base64::Engine;
            let mut stdout = Vec::new();
            for event in events
                .iter()
                .filter(|event| event.kind == EventKind::Stdout)
            {
                if event.execution_id != job || event.data["encoding"] != "base64" {
                    return Err(invalid("native stdout identity mismatch").into());
                }
                stdout.extend(
                    base64::engine::general_purpose::STANDARD.decode(
                        event.data["data"]
                            .as_str()
                            .ok_or_else(|| invalid("native stdout bytes missing"))?,
                    )?,
                );
            }
            if String::from_utf8(stdout)?.trim() != nonce {
                return Err(invalid("native command stdout nonce mismatch").into());
            }
            // Only the desktop bundle has a user-facing interactive terminal.
            if self.inner.cfg.desktop_rootfs_sha256.is_some() {
                sessions = Box::pin(goldenhoop_runtime::probe_sessions(self, &handle)).await?;
            }
            self.pause(&handle).await?;
            if self.inspect(&handle).await?.state != ObservedState::Paused {
                return Err(invalid("native pause not observed").into());
            }
            self.resume(&handle).await?;
            self.remove(&handle).await?;
            Ok(())
        };
        let checked: Result<()> = check.await.and_then(|()| {
            let mut record = self.load(id)?;
            record.profile_probe_context_sha256 = Some(probe_context(&self.inner.cfg)?);
            record.validate(&self.inner.cfg, id)?;
            atomic_json(&self.inner.cfg.record_path(id), &record)
        });
        // Resource exhaustion is not loss of support for already-running VMs.
        // Reuse only an actual completed full probe for this exact config/boot,
        // and resample an authenticated live generation without mutating it.
        let recovered_probe = async {
            if !checked.as_ref().err().is_some_and(|error| {
                error
                    .downcast_ref::<ApiError>()
                    .is_some_and(|error| error.code == ErrorCode::QuotaExceeded)
            }) || self.inner.cfg.record_path(id).try_exists()?
                || probe_kvm().state != KvmState::Ready
            {
                return Ok::<bool, Box<dyn std::error::Error + Send + Sync>>(false);
            }
            let expected = probe_context(&self.inner.cfg)?;
            let boot = boot_id()?;
            if !self.records()?.iter().any(|record| {
                record.owner.host_boot_id == boot
                    && record.profile_probe_context_sha256.as_deref() == Some(expected.as_str())
            }) {
                return Ok(false);
            }
            Ok(self.observe_recovery().await?.iter().any(|observed| {
                observed.authenticated
                    && matches!(
                        observed.observed_state,
                        ObservedState::Running | ObservedState::Paused
                    )
            }))
        }
        .await
        .unwrap_or(false);
        if checked.is_ok() || recovered_probe {
            result.availability = Availability::Available;
            result.reason = None;
            result.capabilities.extend([
                Capability::Commands,
                Capability::Files,
                Capability::Pause,
                Capability::NetworkIsolation,
            ]);
            if checked.is_ok() && sessions.0 {
                result.capabilities.insert(Capability::ShellSessions);
                if sessions.1 {
                    result.capabilities.insert(Capability::Pty);
                }
            }
            if self.inner.cfg.checkpoints.is_some() && memory_recovered {
                match self.probe_memory().await {
                    Ok(()) => {
                        result.capabilities.insert(Capability::MemorySnapshot);
                    }
                    Err(_) => {
                        result.reason = Some(
                            "basic native lifecycle verified; actual memory continuation or its collection is unconfirmed"
                                .into(),
                        );
                    }
                }
            } else if self.inner.cfg.checkpoints.is_some() {
                result.reason = Some(
                    "basic native lifecycle verified; an interrupted memory probe still requires collection"
                        .into(),
                );
            }
            if self.inner.cfg.rootfs.is_some() {
                let checked = rootfs_recovered && self.probe_rootfs().await.is_ok();
                if checked {
                    result.capabilities.insert(Capability::RootfsSnapshot);
                    if self.template_startup_probed().await.unwrap_or(false) {
                        result.capabilities.insert(Capability::TemplateStartup);
                    }
                } else {
                    let reason = if rootfs_recovered {
                        "actual rootfs capture/inspection/independent boot or its collection is unconfirmed"
                    } else {
                        "an interrupted rootfs probe still requires collection"
                    };
                    result.reason = Some(match result.reason.take() {
                        Some(previous) => format!("{previous}; {reason}"),
                        None => format!("basic native lifecycle verified; {reason}"),
                    });
                }
            }
            if self.inner.cfg.native_volumes.is_some() {
                if self.probe_managed_volumes().await.is_ok() {
                    result.capabilities.insert(Capability::ManagedVolumes);
                    if self.inner.cfg.volume_snapshots.is_some() {
                        if self.probe_volume_snapshots().await.is_ok() {
                            result.capabilities.insert(Capability::VolumeSnapshot);
                        } else {
                            let reason = "actual volume capture, independent restore, or original collection is unconfirmed";
                            result.reason = Some(match result.reason.take() {
                                Some(previous) => format!("{previous}; {reason}"),
                                None => format!("basic native lifecycle verified; {reason}"),
                            });
                        }
                    }
                } else {
                    let reason =
                        "actual managed volume read, write, mount or collection is unconfirmed";
                    result.reason = Some(match result.reason.take() {
                        Some(previous) => format!("{previous}; {reason}"),
                        None => format!("basic native lifecycle verified; {reason}"),
                    });
                }
            }
        } else {
            let lock = self.vm_lock(id).await;
            let _guard = lock.lock().await;
            if let Ok(record) = self.load(id) {
                let _ = self.remove_owned(&record).await;
            }
            result.availability = Availability::Unavailable;
            result.reason =
                Some("actual native create/agent/pause/resume/collection probe failed".into());
        }
        *self.inner.profile.write().await = result.clone();
        result
    }
    async fn create(
        &self,
        sandbox: &Sandbox,
        request: &CreateSandbox,
    ) -> std::result::Result<RuntimeHandle, ApiError> {
        self.create_with_input(sandbox, request, None, None, None, None)
            .await
    }
    async fn inspect(
        &self,
        handle: &RuntimeHandle,
    ) -> std::result::Result<RuntimeObservation, ApiError> {
        let lock = self.vm_lock(handle.sandbox_id).await;
        let _guard = lock.lock().await;
        let record = self.for_handle(handle).map_err(unavailable)?;
        let state = if self.physical_absence(&record).map_err(unavailable)? {
            ObservedState::Missing
        } else if self.supervisor_alive(&record).map_err(unavailable)? {
            self.supervisor_call(&record, SupervisorOperation::Status)
                .await
                .map_err(|error| {
                    crate::volumes::retryable_metadata_error(error.as_ref())
                        .unwrap_or_else(|| unavailable(error))
                })?
        } else {
            ObservedState::Unknown
        };
        Ok(RuntimeObservation {
            state,
            exit_code: None,
            oom_killed: None,
            observed_at: Utc::now(),
        })
    }
    async fn remove(&self, handle: &RuntimeHandle) -> std::result::Result<(), ApiError> {
        let lock = self.vm_lock(handle.sandbox_id).await;
        let _guard = lock.lock().await;
        let record = self.for_handle(handle).map_err(unavailable)?;
        self.remove_owned(&record).await.map_err(unavailable)
    }
    async fn discover(&self) -> std::result::Result<Vec<RuntimeHandle>, ApiError> {
        let _guard = self.inner.operations.lock().await;
        Ok(self
            .records()
            .map_err(unavailable)?
            .iter()
            .filter(|record| record.phase != "collected")
            .map(|record| self.handle(record))
            .collect())
    }
    async fn pause(&self, handle: &RuntimeHandle) -> std::result::Result<(), ApiError> {
        let lock = self.vm_lock(handle.sandbox_id).await;
        let _guard = lock.lock().await;
        let record = self.for_handle(handle).map_err(unavailable)?;
        if record.expired().map_err(unavailable)? {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "native sandbox lifetime elapsed",
            ));
        }
        self.supervisor_call(&record, SupervisorOperation::Pause)
            .await
            .map_err(|error| {
                error
                    .downcast_ref::<ApiError>()
                    .cloned()
                    .unwrap_or_else(|| unavailable(error))
            })?;
        Ok(())
    }
    async fn resume(&self, handle: &RuntimeHandle) -> std::result::Result<(), ApiError> {
        let lock = self.vm_lock(handle.sandbox_id).await;
        let _guard = lock.lock().await;
        let record = self.for_handle(handle).map_err(unavailable)?;
        if record.capture_hold.is_some()
            || record.rootfs_hold.is_some()
            || record.volume_snapshot_hold.is_some()
        {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "captured source cannot resume",
            ));
        }
        if record.expired().map_err(unavailable)? {
            return Err(ApiError::new(
                ErrorCode::InvalidState,
                "native sandbox lifetime elapsed",
            ));
        }
        self.supervisor_call(&record, SupervisorOperation::Resume)
            .await
            .map_err(|error| {
                error
                    .downcast_ref::<ApiError>()
                    .cloned()
                    .unwrap_or_else(|| unavailable(error))
            })?;
        Ok(())
    }
}

#[async_trait]
impl AgentTransport for NativeEngine {
    async fn rpc(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> std::result::Result<AgentResponse, ApiError> {
        self.rpc_reply(handle, request).await?.into_result()
    }
    async fn rpc_reply(
        &self,
        handle: &RuntimeHandle,
        request: &AgentRequest,
    ) -> std::result::Result<AgentReply, ApiError> {
        let lock = self.vm_lock(handle.sandbox_id).await;
        let _guard = lock.lock().await;
        let record = self.for_handle(handle).map_err(unavailable)?;
        let agent = self.live_agent(&record).await.map_err(|error| {
            error
                .downcast_ref::<ApiError>()
                .cloned()
                .unwrap_or_else(|| unavailable(error))
        })?;
        let reply = agent
            .rpc_reply(request)
            .await
            .map_err(|error| error.error)?;
        if record.expired().map_err(unavailable)?
            || !self.supervisor_alive(&record).map_err(unavailable)?
        {
            return Err(unavailable("native response arrived after absolute expiry"));
        }
        Ok(reply)
    }
}
