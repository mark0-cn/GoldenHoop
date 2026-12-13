use super::*;

#[derive(serde::Deserialize)]
struct Defaults {
    image: String,
}

impl Client {
    /// Start the desktop image pinned by this installation and wait for enrollment.
    /// Keep `key` to recover after a lost response or timeout. A retry with the
    /// same key returns the current workspace without starting a second display.
    /// Timeouts leave the sandbox in place. Use its ID to inspect or stop it.
    pub async fn create_workspace_desktop(&self, key: &str) -> Result<DesktopLifecycleState> {
        self.create_desktop_with_size(key, DesktopSize::default())
            .await
    }

    /// Enroll a desktop with a fixed resolution. Keep the same key and size on retry.
    pub async fn create_desktop_with_size(
        &self,
        key: &str,
        size: DesktopSize,
    ) -> Result<DesktopLifecycleState> {
        self.create_desktop_with_options(
            key,
            DesktopOptions {
                size,
                ..Default::default()
            },
        )
        .await
    }

    /// Set idle and checkpoint retention policies for this and subsequent generations.
    pub async fn create_desktop_with_options(
        &self,
        key: &str,
        options: DesktopOptions,
    ) -> Result<DesktopLifecycleState> {
        self.provision_desktop(key, options, None).await
    }

    /// Claim a freshly booted desktop VM and start its first display. The
    /// original expiration still applies. Reuse both pool and key after a
    /// timeout. An empty pool returns an error without starting a second VM.
    pub async fn claim_workspace_desktop(
        &self,
        pool: Uuid,
        key: &str,
    ) -> Result<DesktopLifecycleState> {
        self.provision_desktop(key, DesktopOptions::default(), Some(pool))
            .await
    }

    async fn provision_desktop(
        &self,
        key: &str,
        options: DesktopOptions,
        pool: Option<Uuid>,
    ) -> Result<DesktopLifecycleState> {
        let DesktopOptions {
            size,
            idle_seconds,
            retention_seconds,
        } = options;
        if idle_seconds
            .is_some_and(|v| !(DESKTOP_MIN_IDLE_SECONDS..=DESKTOP_MAX_IDLE_SECONDS).contains(&v))
            || retention_seconds.is_some_and(|v| v < DESKTOP_MIN_RETENTION_SECONDS)
        {
            return Err(Error::Protocol(
                "invalid desktop idle or retention interval",
            ));
        }
        let Defaults { image } = self.get("desktop/defaults.json").await?;
        if !image.strip_prefix("sha256:").is_some_and(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }) {
            return Err(Error::Protocol(
                "installation has no verified desktop image",
            ));
        }
        let mut spec = CreateSandbox::new("local-firecracker", image);
        spec.ttl_seconds = DESKTOP_TTL_SECONDS;
        if size != DesktopSize::default() {
            spec.metadata
                .insert("desktop.size".into(), size.arguments()[2].into());
        }
        for (name, value) in [
            ("desktop.idle_seconds", idle_seconds),
            ("desktop.retention_seconds", retention_seconds),
        ] {
            if let Some(seconds) = value {
                spec.metadata.insert("desktop.policy".into(), "v1".into());
                spec.metadata.insert(name.into(), seconds.to_string());
            }
        }
        spec.resources.memory_bytes = 512 * 1024 * 1024;
        spec.required_capabilities = [
            Capability::Commands,
            Capability::Files,
            Capability::MemorySnapshot,
            Capability::NetworkIsolation,
        ]
        .into_iter()
        .collect();
        let (created, service_seconds) = if let Some(pool) = pool {
            let template = self.pool(pool).await?.spec.template;
            if template.profile != spec.profile
                || template.image != spec.image
                || template.resources != spec.resources
                || !template
                    .required_capabilities
                    .contains(&Capability::MemorySnapshot)
            {
                return Err(Error::Protocol("pool is not for the installed desktop"));
            }
            let claim = self.claim_pool(pool, key).await?;
            let sandbox = &claim.allocation.sandbox;
            // Derive the same command fingerprint on every retry, even after
            // enrollment or a lost response. The server enforces absolute TTL.
            let remaining = sandbox.expires_at.timestamp() - claim.claimed_at.timestamp();
            if sandbox.profile != spec.profile
                || sandbox.image != spec.image
                || sandbox.resources != spec.resources
                || remaining < (2 * DESKTOP_SNAPSHOT_RESERVE_SECONDS) as i64
            {
                return Err(Error::Protocol(
                    "desktop standby claim differs from the expected template",
                ));
            }
            let seconds =
                (remaining as u64 - DESKTOP_SNAPSHOT_RESERVE_SECONDS).min(DESKTOP_SERVICE_SECONDS);
            (claim.allocation, seconds)
        } else {
            (self.create(&spec, key).await?, DESKTOP_SERVICE_SECONDS)
        };
        let sid = created.sandbox.id;
        let op = self
            .wait_operation(created.operation.id, Duration::from_secs(90))
            .await?;
        if op.resource_id != sid {
            return Err(Error::Protocol(
                "desktop create operation identity mismatch",
            ));
        }
        match self.workspace_desktop_state(sid).await {
            Err(Error::Api(e)) if e.code == ErrorCode::NotFound => (),
            other => return other,
        }
        let service = self
            .start_sized_desktop_service(
                sid,
                service_seconds,
                &format!("desktop-start-{sid}"),
                size,
            )
            .await?;
        let observe = async {
            loop {
                let proc = self.execution(service.id).await?;
                if proc.sandbox_id != sid
                    || !matches!(
                        proc.state,
                        ExecutionState::Pending | ExecutionState::Running
                    )
                {
                    return Err(Error::Observation(
                        service.id,
                        Box::new(Error::Protocol("desktop helper is not live")),
                    ));
                }
                if proc.state == ExecutionState::Running {
                    match self.enroll_workspace_desktop(sid).await {
                        Ok(_) => return self.workspace_desktop_state(sid).await,
                        Err(Error::Api(e))
                            if e.code == ErrorCode::BackendUnavailable && e.retryable =>
                        {
                            // The guest may still be opening its display.
                        }
                        Err(e) => return Err(e),
                    }
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(90), observe)
            .await
            .map_err(|_| Error::Timeout(sid))?
    }
}
