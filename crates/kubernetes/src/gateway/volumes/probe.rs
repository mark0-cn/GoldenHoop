//! Prove the configured CSI provider can provision, mount and collect.
use super::*;

// Reserved non-v4 creation identity. It lets a replacement Worker recover
// its predecessors' volume probes even if they never registered a profile.
pub(super) const CREATION: Uuid = Uuid::from_u128(0xd1769a5f1dae82efa3e1b42b13da0b58);
const BUDGET: Duration = Duration::from_secs(50);
const PATH: &str = "volumes/probe/original.txt";
const ORIGINAL: &str = "Z29sZGVuaG9vcC1jc2ktcHJvYmU=";
const REPLACEMENT: &str = "bm90LXRoZS1vcmlnaW5hbA==";

impl KubernetesDriver {
    pub(in crate::gateway) async fn run_volume_probe(&self) -> Result<(), ApiError> {
        let access = self.volume_access()?;
        let provider = &access.provider;
        // run_probe has already collected the original probe allocations.
        for intent in provider
            .pending_probes(CREATION)
            .await
            .map_err(volume_error)?
        {
            Box::pin(collect_volume(provider, &intent)).await?;
        }
        let intent = KubernetesVolumeIntent {
            installation_id: provider.scope().installation_id,
            volume_id: Uuid::new_v4(),
            generation: Uuid::new_v4(),
            creation: CREATION,
            capacity_bytes: MIN_MANAGED_VOLUME_BYTES,
        };
        let exercise = async {
            provider.prepare(&intent).await.map_err(volume_error)?;
            timeout(BUDGET, async {
                loop {
                    let state = provider.reconcile(&intent).await.map_err(volume_error)?;
                    if state.phase == KubernetesVolumePhase::Ready {
                        break Ok(());
                    }
                    if state.stop_requested {
                        break Err(volume_unavailable());
                    }
                    sleep(POLL).await;
                }
            })
            .await
            .map_err(|_| volume_unavailable())??;
            for read_only in [false, true] {
                Box::pin(self.exercise_mount(&intent, read_only)).await?;
            }
            Ok(())
        }
        .await;
        let closed = Box::pin(collect_volume(provider, &intent)).await;
        exercise.and(closed)
    }

    async fn exercise_mount(
        &self,
        intent: &KubernetesVolumeIntent,
        read_only: bool,
    ) -> Result<(), ApiError> {
        let provider = &self.volume_access()?.provider;
        let key = ReservationKey {
            sandbox_id: Uuid::new_v4(),
            generation: PROBE_GENERATION,
        };
        let checked = timeout(BUDGET, async {
            let mount = provider
                .prepare_mount(intent, Uuid::new_v4(), "probe".into(), read_only)
                .await
                .map_err(volume_error)?;
            let mut row = Box::pin(self.prepare(ReservationRequest {
                sandbox_id: key.sandbox_id,
                generation: key.generation,
                expires_at: Utc::now() + TimeDelta::minutes(3),
                image: self.image.clone(),
                cpu_millis: 250,
                memory_mib: 384,
                confirm_native_exit: true,
                supervised_agent: true,
                host_task_limit: Some(self.pid_limit),
                volume_mounts: vec![mount],
                gpu_count: None,
            }))
            .await?;
            loop {
                if row.phase != DurablePhase::Bound {
                    row = Box::pin(self.advance_start(row)).await?;
                } else {
                    let observed = self.journal.observe(key).await.map_err(journal_error)?;
                    if let Some((uid, native)) = active(&observed)
                        && self.ping(&observed.receipt, uid).await
                    {
                        self.router
                            .confirm_running_volume_mounts(&observed.receipt, native)
                            .await
                            .map_err(|_| volume_unavailable())?;
                        return self
                            .check_probe_file(&observed.receipt, uid, read_only)
                            .await;
                    }
                }
                sleep(POLL).await;
            }
        })
        .await
        .map_err(|_| volume_unavailable())
        .and_then(|result| result);
        let closed = Box::pin(self.collect_probe(key)).await;
        checked.and(closed)
    }

    async fn check_probe_file(
        &self,
        receipt: &AllocationReceipt,
        uid: Uuid,
        read_only: bool,
    ) -> Result<(), ApiError> {
        let content = if read_only { REPLACEMENT } else { ORIGINAL };
        let result = self
            .router
            .agent_rpc_bound(
                receipt,
                uid,
                &AgentRequest::WriteFile {
                    path: PATH.into(),
                    data_base64: content.into(),
                },
            )
            .await
            .map_err(|_| volume_unavailable())?;
        match (read_only, result) {
            (true, AgentReply::Error(error)) if error.code == ErrorCode::Forbidden => (),
            (false, AgentReply::Success(AgentResponse::Ok)) => (),
            _ => return Err(volume_unavailable()),
        }
        let observed = self
            .router
            .agent_rpc_bound(
                receipt,
                uid,
                &AgentRequest::ReadFile {
                    path: PATH.into(),
                    max_bytes: 1024,
                },
            )
            .await
            .map_err(|_| volume_unavailable())?;
        match observed {
            AgentReply::Success(AgentResponse::File { data_base64 }) if data_base64 == ORIGINAL => {
                Ok(())
            }
            _ => Err(volume_unavailable()),
        }
    }
}

async fn collect_volume(
    provider: &DurableKubeVolumes,
    intent: &KubernetesVolumeIntent,
) -> Result<(), ApiError> {
    provider
        .request_collection(intent)
        .await
        .map_err(volume_error)?;
    timeout(BUDGET, async {
        loop {
            let state = provider.reconcile(intent).await.map_err(volume_error)?;
            if matches!(
                state.phase,
                KubernetesVolumePhase::Collected | KubernetesVolumePhase::Withdrawn
            ) {
                return Ok(());
            }
            sleep(POLL).await;
        }
    })
    .await
    .map_err(|_| volume_unavailable())?
}
