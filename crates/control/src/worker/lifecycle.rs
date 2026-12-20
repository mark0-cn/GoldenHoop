use super::*;
use goldenhoop_store::VolumeRestorationPhase as VolumeRestorePhase;

fn recent_live_observation(
    stored: &StoredSandbox,
    observed: SandboxState,
    now: chrono::DateTime<Utc>,
) -> bool {
    stored.ever_running
        && stored.sandbox.state == observed
        && stored.sandbox.cleanup == CleanupState::Pending
        && stored.sandbox.reason.is_none()
        && stored.sandbox.observed_at.is_some_and(|previous| {
            (now - previous)
                .to_std()
                .is_ok_and(|age| age < Duration::from_secs(2))
        })
}

impl Worker {
    pub(super) fn runtime_request(
        &self,
        stored: &StoredSandbox,
    ) -> Result<CreateSandbox, ApiError> {
        let profile = self
            .registration
            .profiles
            .iter()
            .find(|profile| profile.id == stored.request.profile)
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::UnsupportedCapability,
                    "runtime profile is not registered",
                )
            })?;
        project_runtime_request(profile, &stored.request)
    }
    pub(super) async fn recovered_handle(
        &self,
        stored: &StoredSandbox,
        driver: &dyn WorkerDriver,
    ) -> Result<Option<RuntimeHandle>, ApiError> {
        if let Some(handle) = &stored.handle {
            return Ok(Some(handle.clone()));
        }
        driver.recover_runtime(stored.sandbox.id).await
    }

    pub(super) async fn reconcile(&self, id: Uuid) -> Result<(), ApiError> {
        let mut stored = self.store.sandbox(id).await?;
        if !self.store.worker_role().accepts(&stored.sandbox.profile) {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "sandbox belongs to a different worker role",
            ));
        }
        let driver = self
            .drivers
            .get(&stored.sandbox.profile)
            .cloned()
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::UnsupportedCapability,
                    "worker has no matching runtime driver",
                )
            })?;
        let rootfs = self.store.rootfs_restoration(id).await?;
        let mut ordinary =
            rootfs.is_none() && stored.handle.is_some() && stored.request.volumes.is_empty();
        if let Some(restoration) = rootfs
            && !restoration.active
        {
            return self
                .reconcile_rootfs_restoration(stored, restoration, driver.as_ref())
                .await;
        }
        let memory = self.store.restoration(id).await?;
        ordinary &= memory.is_none();
        if let Some(restoration) = memory
            && !restoration.active
        {
            return self
                .reconcile_restoration(stored, restoration, driver.as_ref())
                .await;
        }
        let volumes = self.store.volume_restoration(id).await?;
        ordinary &= volumes.is_none();
        if let Some(restoration) = volumes
            && !matches!(
                restoration.phase,
                VolumeRestorePhase::Materialized | VolumeRestorePhase::Active
            )
        {
            return self
                .reconcile_volume_restoration(stored, restoration, driver.as_ref())
                .await;
        }
        if let Some(startup) = self.store.template_startup(id).await? {
            ordinary = false;
            let execution = self.store.execution(startup.execution).await?.execution;
            if execution.state.is_terminal() && execution.state != ExecutionState::Succeeded {
                return self
                    .stop(
                        stored,
                        driver.as_ref(),
                        "startup failed; retry original target collection",
                        ExecutionState::Failed,
                    )
                    .await;
            }
        }
        // Only explicitly staged complete allocations enter live control.
        // Partial/legacy journals cannot fall through to none-network creation.
        match self.store.network_allocation(id).await {
            Ok(network) if stored.sandbox.desired_state != DesiredState::Terminated => {
                match self.store.network_policy(id).await {
                    Ok(_) => {
                        let driver = self
                            .drivers
                            .get(&stored.sandbox.profile)
                            .cloned()
                            .ok_or_else(|| {
                                ApiError::new(
                                    ErrorCode::UnsupportedCapability,
                                    "worker has no matching runtime driver",
                                )
                            })?;
                        return self.reconcile_network(stored, driver).await;
                    }
                    Err(error) if error.code == ErrorCode::NotFound => {}
                    Err(error) => return Err(error),
                }
                self.store
                    .set_desired(
                        id,
                        DesiredState::Terminated,
                        &format!("network-recovery-{}", network.generation),
                    )
                    .await?;
                stored = self.store.sandbox(id).await?;
            }
            Ok(_) => {}
            Err(error) if error.code == ErrorCode::NotFound => {
                if self.network_options.is_some()
                    && driver.protected_network().is_ok()
                    && !stored.ever_running
                    && stored.sandbox.desired_state == DesiredState::Running
                    && !matches!(
                        stored.sandbox.state,
                        SandboxState::Failed | SandboxState::Terminated
                    )
                {
                    if stored.sandbox.state != SandboxState::Pending {
                        return self.stop(stored, driver.as_ref(), "uncertain protected bootstrap has no allocation; refusing none-network creation", ExecutionState::Failed).await;
                    }
                    let profile = self
                        .registration
                        .profiles
                        .iter()
                        .find(|p| p.id == stored.sandbox.profile)
                        .ok_or_else(|| {
                            ApiError::new(
                                ErrorCode::UnsupportedCapability,
                                "protected runtime profile is absent",
                            )
                        })?;
                    require_capability(profile, Capability::NetworkPolicy)?;
                    Box::pin(self.bootstrap_network(stored, driver.as_ref())).await?;
                    return self
                        .reconcile_network(self.store.sandbox(id).await?, driver)
                        .await;
                }
            }
            Err(error) => return Err(error),
        }
        let driver = self
            .drivers
            .get(&stored.sandbox.profile)
            .map(Arc::as_ref)
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::UnsupportedCapability,
                    "worker has no matching runtime driver",
                )
            })?;
        // An observed failure already closes admission. Let its original
        // operation fail after cleanup instead of synthesizing cancellation.
        if stored.sandbox.state != SandboxState::Failed
            && stored.sandbox.desired_state != DesiredState::Terminated
            && self.store.effective_desired(id).await? == DesiredState::Terminated
        {
            self.store
                .set_desired(id, DesiredState::Terminated, &format!("tree-close-{id}"))
                .await?;
            stored = self.store.sandbox(id).await?;
        }
        if stored.sandbox.desired_state == DesiredState::Terminated
            || matches!(
                stored.sandbox.state,
                SandboxState::Failed | SandboxState::Terminated
            )
        {
            let state = if stored.sandbox.state == SandboxState::Failed {
                ExecutionState::Failed
            } else {
                ExecutionState::Cancelled
            };
            return self
                .stop(stored, driver, "sandbox termination requested", state)
                .await;
        }
        // Snapshot ownership fences ordinary resume/agent synchronization.
        // Absolute expiry and explicit termination still collect the source.
        if self.store.snapshot_source_fenced(id).await? && !expired(&stored.sandbox, Utc::now()) {
            return Ok(());
        }
        stored.handle = self.recovered_handle(&stored, driver).await?;
        #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
        if stored.handle.is_some() && !self.verify_placement(&stored.sandbox).await? {
            return self
                .stop(
                    stored,
                    driver,
                    "Kubernetes desktop reservation was withdrawn",
                    ExecutionState::Failed,
                )
                .await;
        }
        let observation = if let Some(handle) = &stored.handle {
            match driver.inspect(handle).await {
                Ok(observed) => Some(observed),
                Err(error)
                    if stored.ever_running
                        && !stored.request.volumes.is_empty()
                        && matches!(
                            stored.sandbox.state,
                            SandboxState::Running | SandboxState::Paused
                        )
                        && goldenhoop_firecracker::volumes::volume_metadata_busy(&error) =>
                {
                    // The read was deferred before any runtime effect. Keep
                    // the last confirmed state until this generation is read
                    // again. Dispatch still checks the native mount bindings.
                    eprintln!(
                        "{}",
                        serde_json::json!({
                            "event": "native_volume_observation_deferred",
                            "sandbox_id": id,
                        })
                    );
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        match observation.as_ref().map(|observation| observation.state) {
            state @ (None | Some(ObservedState::Missing | ObservedState::Starting))
                if !stored.ever_running =>
            {
                return self
                    .reconcile_initial_start(stored, driver, state == Some(ObservedState::Starting))
                    .await;
            }
            None | Some(ObservedState::Missing | ObservedState::Exited) => {
                // The native owner can honor the deadline while inspect is
                // in flight. Resolve current closure intent before deciding
                // that a disappeared runtime was an unexpected failure.
                if self.store.effective_desired(id).await? == DesiredState::Terminated {
                    return self
                        .stop(
                            stored,
                            driver,
                            "sandbox deadline or termination requested",
                            ExecutionState::Cancelled,
                        )
                        .await;
                }
                if stored.ever_running
                    && observation
                        .as_ref()
                        .is_some_and(|o| o.state == ObservedState::Exited)
                    && let Some(handle) = stored.handle.as_ref()
                    && driver.guest_powered_off(handle).await?
                {
                    // Commit the shutdown intent before cleanup. Active commands
                    // are cancelled, never inferred to have succeeded.
                    self.store
                        .set_desired(
                            id,
                            DesiredState::Terminated,
                            &format!("guest-shutdown-{id}"),
                        )
                        .await?;
                    let terminal = self.store.sandbox(id).await?;
                    return self
                        .stop(
                            terminal,
                            driver,
                            "guest powered off",
                            ExecutionState::Cancelled,
                        )
                        .await;
                }
                let reason = match &observation {
                    Some(observation) if observation.state == ObservedState::Exited => format!(
                        "runtime exited before a terminal result was collected; exit_code={:?}, oom_killed={:?}",
                        observation.exit_code, observation.oom_killed
                    ),
                    _ => "runtime disappeared before a terminal result was collected".into(),
                };
                return self
                    .stop(stored, driver, &reason, ExecutionState::Failed)
                    .await;
            }
            Some(ObservedState::Starting | ObservedState::Unknown) => {
                self.save(stored,SandboxState::Unknown,CleanupState::Unknown,Some("runtime observation is uncertain; an existing workload will not be recreated".into())).await?;
                return Ok(());
            }
            Some(observed @ (ObservedState::Running | ObservedState::Paused)) => {
                self.verify_workload_mounts(&stored, driver).await?;
                let state = if observed == ObservedState::Running {
                    SandboxState::Running
                } else {
                    SandboxState::Paused
                };
                stored = if ordinary && recent_live_observation(&stored, state, Utc::now()) {
                    // A command poll need not rewrite the same observation.
                    // Always reread intent, including a concurrent delete.
                    self.store.sandbox(id).await?
                } else {
                    self.save(stored, state, CleanupState::Pending, None)
                        .await?
                };
            }
        }
        let (pending, standby) = self.store.pending_lifecycle_with_warm_slot(id).await?;
        // A sandbox first observed paused may still need its initial create
        // confirmed after resume. Otherwise confirm it here only once.
        let create_after_resume = pending.create && !stored.ever_running;
        if pending.create && stored.ever_running {
            self.store
                .finish_operations(id, "create", OperationState::Succeeded, None)
                .await?;
        }
        if standby
            && let Some(observed) =
                observation.filter(|observation| observation.state == ObservedState::Running)
            && self.registration.profiles.iter().any(|profile| {
                profile.id == stored.sandbox.profile
                    && profile.capabilities.contains(&Capability::WarmPool)
            })
            && driver.validate_warm_template(&stored.request).is_ok()
        {
            self.store
                .mark_warm_sandbox_ready(id, self.registration.id, observed.observed_at)
                .await?;
        }
        let effective = self.store.effective_desired(id).await?;
        if effective == DesiredState::Terminated {
            return self
                .stop(
                    stored,
                    driver,
                    "sandbox deadline or termination requested",
                    ExecutionState::Cancelled,
                )
                .await;
        }
        let handle = stored.handle.clone().ok_or_else(|| {
            ApiError::new(ErrorCode::BackendUnavailable, "runtime handle is absent")
        })?;
        if effective == DesiredState::Paused {
            if stored.sandbox.state != SandboxState::Paused {
                stored = self
                    .save(stored, SandboxState::Pausing, CleanupState::Pending, None)
                    .await?;
                driver.pause(&handle).await?;
                self.save(stored, SandboxState::Paused, CleanupState::Pending, None)
                    .await?;
            }
            if pending.pause && self.store.subtree_settled(id).await? {
                self.store
                    .finish_operations(id, "pause", OperationState::Succeeded, None)
                    .await?;
            }
            return Ok(());
        }
        if stored.sandbox.state == SandboxState::Paused {
            stored = self
                .save(stored, SandboxState::Resuming, CleanupState::Pending, None)
                .await?;
            driver.resume(&handle).await?;
            self.save(stored, SandboxState::Running, CleanupState::Pending, None)
                .await?;
        }
        if create_after_resume {
            self.store
                .finish_operations(id, "create", OperationState::Succeeded, None)
                .await?;
        }
        if pending.resume && self.store.subtree_settled(id).await? {
            self.store
                .finish_operations(id, "resume", OperationState::Succeeded, None)
                .await?;
        }
        self.retry_output_acks(&handle, driver).await;
        if !self.sync_contexts(&handle, driver).await? {
            return Ok(());
        }
        self.sync_execution_batch(&handle, driver, false).await
    }

    async fn reconcile_initial_start(
        &self,
        mut stored: StoredSandbox,
        driver: &dyn WorkerDriver,
        starting: bool,
    ) -> Result<(), ApiError> {
        let id = stored.sandbox.id;
        if (stored.sandbox.state != SandboxState::Pending || stored.handle.is_some())
            && self.finish_closed_initial_boot(&stored, driver).await?
        {
            return Ok(());
        }
        let mounts = self.start_volume_bindings(&stored).await?;
        let first_dispatch = stored.sandbox.state == SandboxState::Pending;
        if !starting {
            stored.handle = None;
        }
        stored = self
            .save(stored, SandboxState::Starting, CleanupState::Pending, None)
            .await?;
        self.store
            .finish_operations(id, "create", OperationState::Running, None)
            .await?;
        let started = Instant::now();
        if first_dispatch {
            self.metrics
                .dispatch("create_dispatch", stored.sandbox.created_at);
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
        self.require_placement(&stored.sandbox).await?;
        let placement = self.start_workload(&stored, driver, mounts).await;
        if stored.sandbox.profile.starts_with("kubernetes-") {
            self.metrics
                .observe("placement", started.elapsed(), placement.is_ok());
        }
        match placement {
            Ok(handle) => stored.handle = Some(handle),
            Err(error) => {
                return if self.finish_closed_initial_boot(&stored, driver).await? {
                    Ok(())
                } else {
                    Err(error)
                };
            }
        }
        if driver.create_requires_observation() {
            self.save(stored, SandboxState::Starting, CleanupState::Pending, None)
                .await?;
            return Ok(());
        }
        self.verify_workload_mounts(&stored, driver).await?;
        self.save(stored, SandboxState::Running, CleanupState::Pending, None)
            .await?;
        self.store
            .finish_operations(id, "create", OperationState::Succeeded, None)
            .await
    }

    async fn finish_closed_initial_boot(
        &self,
        stored: &StoredSandbox,
        driver: &dyn WorkerDriver,
    ) -> Result<bool, ApiError> {
        let id = stored.sandbox.id;
        let attachments = if stored.request.volumes.is_empty() {
            Vec::new()
        } else {
            let rows = self.store.sandbox_volume_attachments(id).await?;
            if rows.len() != stored.request.volumes.len() || rows.iter().any(|v| !v.dispatched) {
                return Ok(false);
            }
            rows.into_iter().map(|v| v.request).collect()
        };
        // This checks a persisted intent, even if the current profile no
        // longer permits creating one. Dispatch still validates that profile.
        let request = workload_projection(&stored.request);
        let Some(closed) = driver
            .observe_initial_boot_closure(&stored.sandbox, &request, attachments)
            .await?
        else {
            return Ok(false);
        };
        if closed.handle.sandbox_id != id
            || closed.handle.profile != stored.sandbox.profile
            || stored
                .handle
                .as_ref()
                .is_some_and(|original| original != &closed.handle)
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "closed startup evidence refers to a different runtime generation",
            ));
        }
        let mut stored = stored.clone();
        stored.handle = Some(closed.handle);
        let (reason, outcome) =
            if self.store.effective_desired(id).await? == DesiredState::Terminated {
                ("sandbox termination requested", ExecutionState::Cancelled)
            } else if closed.ever_ready {
                (
                    "original runtime exited before sandbox creation completed",
                    ExecutionState::Failed,
                )
            } else {
                (
                    "original runtime stopped before acknowledging guest readiness",
                    ExecutionState::Failed,
                )
            };
        self.stop(stored, driver, reason, outcome).await?;
        Ok(true)
    }

    pub(super) async fn stop(
        &self,
        mut stored: StoredSandbox,
        driver: &dyn WorkerDriver,
        reason: &str,
        execution_state: ExecutionState,
    ) -> Result<(), ApiError> {
        let id = stored.sandbox.id;
        self.execution_offsets.lock().await.remove(&id);
        // Expiry or ancestor closure can become effective after reconcile's
        // first intent check. Persist it before collection: observations retain
        // desired state, and a completely collected node can leave the work scan.
        if stored.sandbox.state != SandboxState::Failed
            && stored.sandbox.desired_state != DesiredState::Terminated
            && self.store.effective_desired(id).await? == DesiredState::Terminated
        {
            self.store
                .set_desired(id, DesiredState::Terminated, &format!("tree-close-{id}"))
                .await?;
            stored = self.store.sandbox(id).await?;
        }
        let expired = expired(&stored.sandbox, Utc::now());
        let failed = stored.sandbox.state == SandboxState::Failed
            || execution_state == ExecutionState::Failed;
        let previous_failure = if stored.sandbox.state == SandboxState::Failed {
            stored.sandbox.reason.clone()
        } else {
            None
        };
        let reason = previous_failure.as_deref().unwrap_or(reason);
        self.collect_restoration(id, driver).await?;
        self.stop_network_task(id).await?;
        stored.handle = self.recovered_handle(&stored, driver).await?;
        self.settle_create_dispatches(&stored, driver).await?;
        self.store.require_network_creates_settled(id).await?;
        if !matches!(
            stored.sandbox.state,
            SandboxState::Failed | SandboxState::Terminated
        ) {
            stored = self
                .save(
                    stored,
                    if failed {
                        SandboxState::Failed
                    } else {
                        SandboxState::Stopping
                    },
                    CleanupState::Pending,
                    Some(reason.into()),
                )
                .await?;
        }
        if let Some(handle) = &stored.handle {
            driver.remove(handle).await?;
        } else {
            driver.fence_unopened_runtime(id).await?;
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
        self.release_placement(&stored.sandbox).await?;
        self.close_workload_mounts(&stored, driver).await?;
        stored.handle = None;
        if self
            .store
            .volume_restoration(id)
            .await?
            .is_some_and(|r| r.phase == VolumeRestorePhase::Materialized)
        {
            self.store.discard_volume_restoration(id).await?;
            let phase = stored.sandbox.state;
            self.save(stored, phase, CleanupState::Pending, Some(reason.into()))
                .await?;
            return Ok(());
        }
        for execution in self.store.execution_work(id).await? {
            self.store
                .finish_execution(
                    execution.execution.id,
                    if expired {
                        ExecutionState::TimedOut
                    } else {
                        execution_state
                    },
                    reason,
                )
                .await?;
            self.cancellations
                .lock()
                .await
                .remove(&execution.execution.id);
        }
        if !self.store.children_collected(id).await? {
            self.save(
                stored,
                if failed {
                    SandboxState::Failed
                } else {
                    SandboxState::Stopping
                },
                CleanupState::Pending,
                Some(if failed {
                    reason.into()
                } else {
                    format!("{reason}; awaiting child collection")
                }),
            )
            .await?;
            return Ok(());
        }
        self.collect_network(&stored).await?;
        self.save(
            stored,
            if failed {
                SandboxState::Failed
            } else {
                SandboxState::Terminated
            },
            CleanupState::Complete,
            Some(reason.into()),
        )
        .await?;
        // Whole-runtime context completion must follow the durable source
        // cleanup observation. A crash here remains in Store::work while any
        // context is unsettled, even though the source is already collected.
        for context in self.store.code_context_work(id).await? {
            if expired || !failed {
                self.store
                    .close_code_context(context.context.id, &format!("source-stop-{id}"))
                    .await?;
            }
            let outcome = if expired {
                CodeRunState::TimedOut
            } else if failed {
                CodeRunState::Unknown
            } else {
                CodeRunState::Cancelled
            };
            self.store
                .finish_code_context_absent_with_state(context.context.id, reason, outcome)
                .await?;
            self.context_closures
                .lock()
                .await
                .remove(&context.context.id);
        }
        let error = Some(ApiError::new(ErrorCode::InvalidState, reason));
        for kind in ["create", "snapshot_restore", "pause", "resume"] {
            self.store
                .finish_operations(id, kind, OperationState::Failed, error.clone())
                .await?;
        }
        self.store
            .finish_operations(id, "terminate", OperationState::Succeeded, None)
            .await?;
        Ok(())
    }

    pub(super) async fn record_error(&self, id: Uuid, error: &ApiError) -> Result<(), ApiError> {
        let mut stored = self.store.sandbox(id).await?;
        if stored.sandbox.cleanup == CleanupState::Complete {
            return Ok(());
        }
        if stored.sandbox.state == SandboxState::Failed {
            let reason = stored
                .sandbox
                .reason
                .clone()
                .unwrap_or_else(|| error.message.clone());
            self.save(
                stored,
                SandboxState::Failed,
                CleanupState::Unknown,
                Some(reason),
            )
            .await?;
            return Ok(());
        }
        if let Some(restore) = self.store.volume_restoration(id).await?
            && restore.phase != VolumeRestorePhase::Active
        {
            if restore.phase != VolumeRestorePhase::Materialized {
                // Before import settles, generic create errors cannot retire
                // its native authority, quota or source reference.
                return Ok(());
            }
            if !stored.ever_running
                && matches!(
                    error.code,
                    ErrorCode::InvalidRequest
                        | ErrorCode::UnsupportedCapability
                        | ErrorCode::NotFound
                        | ErrorCode::QuotaExceeded
                )
            {
                let driver = self
                    .drivers
                    .get(&stored.sandbox.profile)
                    .map(Arc::as_ref)
                    .ok_or_else(|| error.clone())?;
                return self
                    .stop(
                        stored,
                        driver,
                        "restored sandbox boot was refused",
                        ExecutionState::Failed,
                    )
                    .await;
            }
            self.save(
                stored,
                SandboxState::Unknown,
                CleanupState::Unknown,
                Some("original restored sandbox boot remains unresolved".into()),
            )
            .await?;
            return Ok(());
        }
        if !stored.ever_running {
            match self.store.network_allocation(id).await {
                Ok(_) => {
                    let driver = self
                        .drivers
                        .get(&stored.sandbox.profile)
                        .map(Arc::as_ref)
                        .ok_or_else(|| error.clone())?;
                    // An interrupted create is already being collected when
                    // termination is effective. A temporary absence-check
                    // failure must not turn that cancellation into a failed
                    // creation. stop() retains any previously observed Failed
                    // state and still requires actual resource collection.
                    let outcome =
                        if self.store.effective_desired(id).await? == DesiredState::Terminated {
                            ExecutionState::Cancelled
                        } else {
                            ExecutionState::Failed
                        };
                    return self.stop(stored, driver, &error.message, outcome).await;
                }
                Err(error) if error.code == ErrorCode::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        if !stored.ever_running
            && matches!(
                error.code,
                ErrorCode::InvalidRequest
                    | ErrorCode::UnsupportedCapability
                    | ErrorCode::NotFound
                    | ErrorCode::QuotaExceeded
            )
        {
            let driver = self
                .drivers
                .get(&stored.sandbox.profile)
                .map(Arc::as_ref)
                .ok_or_else(|| error.clone())?;
            stored.handle = self.recovered_handle(&stored, driver).await?;
            if let Some(handle) = &stored.handle {
                driver.remove(handle).await?;
            } else {
                driver.fence_unopened_runtime(id).await?;
            }
            #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
            self.release_placement(&stored.sandbox).await?;
            self.close_workload_mounts(&stored, driver).await?;
            stored.handle = None;
            self.save(
                stored,
                SandboxState::Failed,
                CleanupState::Complete,
                Some(error.message.clone()),
            )
            .await?;
            self.store
                .finish_operations(id, "create", OperationState::Failed, Some(error.clone()))
                .await?;
            self.store
                .finish_operations(id, "terminate", OperationState::Succeeded, None)
                .await?;
        } else {
            self.save(
                stored,
                SandboxState::Unknown,
                CleanupState::Unknown,
                Some(error.message.clone()),
            )
            .await?;
        }
        Ok(())
    }
}

fn project_runtime_request(
    profile: &RuntimeProfile,
    request: &CreateSandbox,
) -> Result<CreateSandbox, ApiError> {
    goldenhoop_core::validate_create(profile, request)?;
    Ok(workload_projection(request))
}

fn workload_projection(request: &CreateSandbox) -> CreateSandbox {
    let mut native = request.clone();
    // Artifact retention is implemented by the probed host storage worker.
    // Its availability is checked above; the native driver owns file capture.
    native.required_capabilities.remove(&Capability::Artifacts);
    // The verified protected host broker supplies credentials. Docker owns
    // the workload, not this composed capability; admission was checked above.
    native
        .required_capabilities
        .remove(&Capability::SecretInjection);
    // Hierarchy allocation and feature ceilings are enforced by the host.
    // The native runtime receives only this node's workload hard limits.
    native
        .required_capabilities
        .remove(&Capability::IsolatedSessions);
    native.child_budget = None;
    native.feature_limit = None;
    native
}

#[cfg(test)]
mod tests {
    use super::*;

    use async_trait::async_trait;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct ClosingRuntime {
        profile: RuntimeProfile,
        original: Uuid,
        inspect_deadline: Option<chrono::DateTime<Utc>>,
        shutdown: Option<bool>,
        inspected: AtomicBool,
        collections: AtomicUsize,
    }

    #[async_trait]
    impl RuntimeDriver for ClosingRuntime {
        async fn probe(&self) -> RuntimeProfile {
            self.profile.clone()
        }
        async fn create(&self, _: &Sandbox, _: &CreateSandbox) -> Result<RuntimeHandle, ApiError> {
            panic!("an observed sandbox must not be recreated")
        }
        async fn inspect(&self, handle: &RuntimeHandle) -> Result<RuntimeObservation, ApiError> {
            assert_eq!(handle.sandbox_id, self.original);
            assert!(!self.inspected.swap(true, Ordering::SeqCst));
            if let Some(deadline) = self.inspect_deadline {
                let remaining = (deadline - Utc::now()).to_std().unwrap();
                tokio::time::sleep(remaining + std::time::Duration::from_millis(10)).await;
            }
            Ok(RuntimeObservation {
                state: if self.shutdown.is_some() {
                    ObservedState::Exited
                } else {
                    ObservedState::Missing
                },
                exit_code: None,
                oom_killed: None,
                observed_at: Utc::now(),
            })
        }
        async fn remove(&self, handle: &RuntimeHandle) -> Result<(), ApiError> {
            assert_eq!(handle.sandbox_id, self.original);
            if self.collections.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(ApiError::new(
                    ErrorCode::BackendUnavailable,
                    "original runtime collection is not yet confirmed",
                ));
            }
            Ok(())
        }
        async fn discover(&self) -> Result<Vec<RuntimeHandle>, ApiError> {
            Ok(Vec::new())
        }
    }

    #[async_trait]
    impl goldenhoop_runtime::AgentTransport for ClosingRuntime {
        async fn rpc(
            &self,
            _: &RuntimeHandle,
            _: &AgentRequest,
        ) -> Result<AgentResponse, ApiError> {
            panic!("a missing sandbox must not receive agent requests")
        }
    }

    #[async_trait]
    impl WorkerDriver for ClosingRuntime {
        async fn guest_powered_off(&self, h: &RuntimeHandle) -> Result<bool, ApiError> {
            assert_eq!(h.sandbox_id, self.original);
            Ok(self.shutdown.unwrap())
        }
        async fn profile_snapshot(&self) -> RuntimeProfile {
            self.profile.clone()
        }
        async fn reap_expired(&self) -> Result<Vec<Uuid>, ApiError> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn a_runtime_that_disappears_during_inspection_at_its_deadline_is_collected_as_expired() {
        for (crosses_deadline, shutdown) in [
            (false, None),
            (true, None),
            (false, Some(true)),
            (false, Some(false)),
        ] {
            let fixture = tempfile::tempdir().unwrap();
            let store = Store::memory().await.unwrap();
            let profile = RuntimeProfile {
                id: "closing-fixture".into(),
                placement: Placement::Local,
                isolation: Isolation::Firecracker,
                availability: Availability::Available,
                capabilities: [Capability::Commands, Capability::NetworkIsolation].into(),
                code_languages: Default::default(),
                max_resources: ResourceLimits::default(),
                max_ttl_seconds: 3600,
                reason: None,
            };
            let mut request = CreateSandbox::new(&profile.id, "fixture");
            request.ttl_seconds = if crosses_deadline { 3 } else { 3600 };
            let created = store
                .create_sandbox(&profile, &request, "create")
                .await
                .unwrap();
            let id = created.sandbox.id;
            let mut original = store.sandbox(id).await.unwrap();
            original.sandbox.state = SandboxState::Starting;
            original.handle = Some(RuntimeHandle {
                sandbox_id: id,
                profile: profile.id.clone(),
                backend_ref: "original".into(),
            });
            store.observe(original.clone()).await.unwrap();
            original.sandbox.state = SandboxState::Running;
            store.observe(original).await.unwrap();
            store
                .finish_operations(id, "create", OperationState::Succeeded, None)
                .await
                .unwrap();

            let driver = Arc::new(ClosingRuntime {
                profile: profile.clone(),
                original: id,
                inspect_deadline: crosses_deadline.then_some(created.sandbox.expires_at),
                shutdown,
                inspected: AtomicBool::new(false),
                collections: AtomicUsize::new(0),
            });
            let artifacts = goldenhoop_artifacts::BlobStore::local(
                &fixture.path().join("blobs"),
                store.installation_id(),
            )
            .unwrap();
            let worker = Worker {
                store: store.clone(),
                drivers: HashMap::from([(
                    profile.id.clone(),
                    driver.clone() as Arc<dyn WorkerDriver>,
                )]),
                registration: WorkerRegistration {
                    id: Uuid::new_v4(),
                    endpoint: "http://127.0.0.1:1".into(),
                    token: "closing-fixture-token".into(),
                    heartbeat: Utc::now(),
                    profiles: vec![profile],
                },
                locks: Mutex::new(HashMap::new()),
                wake: tokio::sync::Notify::new(),
                execution_offsets: Mutex::new(HashMap::new()),
                cancellations: Mutex::new(HashMap::new()),
                context_closures: Mutex::new(HashMap::new()),
                artifacts,
                artifact_concurrency: Arc::new(Semaphore::new(1)),
                metrics: Default::default(),
                snapshot_concurrency: Arc::new(Semaphore::new(1)),
                template_concurrency: Arc::new(Semaphore::new(1)),
                network_controller_image: None,
                network_options: None,
                credentials: None,
                network_tasks: Mutex::new(HashMap::new()),
                #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "kubernetes"))]
                desktop_placement: None,
                desktop_streams: Default::default(),
            };
            assert_eq!(
                worker.reconcile(id).await.unwrap_err().code,
                ErrorCode::BackendUnavailable
            );
            let pending = store.sandbox(id).await.unwrap();
            worker.reconcile(id).await.unwrap();
            let collected = store.sandbox(id).await.unwrap();
            store.close().await;
            drop(worker);
            fixture.close().unwrap();

            assert!(driver.inspected.load(Ordering::SeqCst));
            if crosses_deadline {
                assert!(expired(&collected.sandbox, Utc::now()));
            }
            assert_eq!(driver.collections.load(Ordering::SeqCst), 2);
            assert_eq!(pending.sandbox.cleanup, CleanupState::Pending);
            assert_eq!(collected.sandbox.cleanup, CleanupState::Complete);
            assert_eq!(
                (pending.sandbox.state, collected.sandbox.state),
                if crosses_deadline || shutdown == Some(true) {
                    assert_eq!(collected.sandbox.desired_state, DesiredState::Terminated);
                    (SandboxState::Stopping, SandboxState::Terminated)
                } else {
                    (SandboxState::Failed, SandboxState::Failed)
                }
            );
        }
    }

    #[test]
    fn host_credential_capability_is_checked_before_runtime_projection() {
        // Synthetic registration tests projection only, never native support.
        let mut profile = RuntimeProfile {
            id: "projection-fixture".into(),
            placement: Placement::Local,
            isolation: Isolation::Oci,
            availability: Availability::Available,
            capabilities: [
                Capability::Commands,
                Capability::NetworkIsolation,
                Capability::NetworkPolicy,
                Capability::SecretInjection,
                Capability::Artifacts,
                Capability::IsolatedSessions,
            ]
            .into(),
            code_languages: Default::default(),
            max_resources: ResourceLimits::default(),
            max_ttl_seconds: 86400,
            reason: None,
        };
        let mut request = CreateSandbox::new(&profile.id, "projection-fixture:test");
        request.required_capabilities = [
            Capability::Commands,
            Capability::NetworkPolicy,
            Capability::SecretInjection,
            Capability::Artifacts,
            Capability::IsolatedSessions,
        ]
        .into();
        request.network.rules.push(NetworkRule {
            destination: "192.0.2.10".into(),
            ports: vec![443],
            action: NetworkAction::Allow,
        });
        let original = serde_json::to_value(&request).unwrap();
        let native = project_runtime_request(&profile, &request).unwrap();
        assert_eq!(
            native.required_capabilities,
            [Capability::Commands, Capability::NetworkPolicy].into()
        );
        assert_eq!(native.network, request.network);
        assert_eq!(native.resources, request.resources);
        assert_eq!(serde_json::to_value(&request).unwrap(), original);

        profile.capabilities.remove(&Capability::SecretInjection);
        assert_eq!(
            project_runtime_request(&profile, &request)
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedCapability
        );
        profile.capabilities.insert(Capability::SecretInjection);
        request.feature_limit = Some(
            profile
                .capabilities
                .iter()
                .copied()
                .filter(|cap| *cap != Capability::SecretInjection)
                .collect(),
        );
        assert_eq!(
            project_runtime_request(&profile, &request)
                .unwrap_err()
                .code,
            ErrorCode::Forbidden
        );
        request.feature_limit = None;
        request
            .required_capabilities
            .insert(Capability::MemorySnapshot);
        assert_eq!(
            project_runtime_request(&profile, &request)
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedCapability
        );
        request
            .required_capabilities
            .remove(&Capability::MemorySnapshot);
        profile.availability = Availability::Unavailable;
        assert_eq!(
            project_runtime_request(&profile, &request)
                .unwrap_err()
                .code,
            ErrorCode::BackendUnavailable
        );
    }
}
