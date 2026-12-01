//! Manual NVIDIA acceptance inside one administrator-pinned gVisor pool.

use std::collections::BTreeSet;

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::DateTime;
use goldenhoop_protocol::{
    CleanupState, CommandSpec, EventKind, Execution, ExecutionEvent, ExecutionState,
    NVIDIA_PROBE_BINARY, NVIDIA_PROBE_OUTPUT_BYTES, NvidiaProbeReceipt,
};
use serde::Serialize;

use super::{
    AgentReply, AgentRequest, AgentResponse, AllocationIsolation, AllocationObservation,
    AllocationPhase, AllocationReceipt, ApiError, DurablePhase, DurableReservation, Duration,
    ErrorCode, KubernetesDriver, NativePodBinding, POLL, ReservationKey, ReservationRequest,
    TimeDelta, Utc, Uuid, active, invalid, journal_error, sleep, timeout, unavailable,
};
use crate::{
    PodTerminationReceipt,
    durable::nvidia::{NVIDIA_PROBE_GENERATION, NvidiaProbeSession},
};

#[cfg(test)]
mod tests;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NvidiaCheckReport {
    protocol: u8,
    installation_id: Uuid,
    namespace: String,
    namespace_uid: String,
    runtime_class: String,
    runtime_class_uid: String,
    image: String,
    node: String,
    finished_at: DateTime<Utc>,
    zero: NvidiaTrial,
    allocated: NvidiaTrial,
    reallocated: NvidiaTrial,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct NvidiaTrial {
    sandbox_id: Uuid,
    allocation: AllocationReceipt,
    native: NativePodBinding,
    execution: Execution,
    cuda: NvidiaProbeReceipt,
    pod_termination: PodTerminationReceipt,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NvidiaPublicSandbox {
    sandbox_id: Uuid,
    gpu_count: Option<u32>,
    allocation: AllocationReceipt,
    native: NativePodBinding,
    pod_termination: Option<PodTerminationReceipt>,
}

impl KubernetesDriver {
    /// Read the original binding or durable collection for one public
    /// sandbox during dedicated NVIDIA acceptance. This makes no allocation.
    pub async fn observe_nvidia_public_sandbox(
        &self,
        expected_node: &str,
        sandbox_id: Uuid,
    ) -> Result<NvidiaPublicSandbox, ApiError> {
        if self.isolation != AllocationIsolation::Gvisor
            || self.nvidia_acceptance_node.as_deref() != Some(expected_node)
            || sandbox_id.is_nil()
        {
            return Err(invalid(
                "public NVIDIA observation requires the configured acceptance node",
            ));
        }
        let key = super::public_key(sandbox_id);
        let row = self
            .journal
            .get(key)
            .await
            .map_err(journal_error)?
            .filter(|row| row.supervised(self.isolation))
            .ok_or_else(unavailable)?;
        let allocation = row.receipt.as_ref().ok_or_else(unavailable)?;
        let (native, pod_termination) = match row.phase {
            DurablePhase::Bound if !row.stop_requested && row.expires_at() > Utc::now() => {
                let live = self.journal.observe(key).await.map_err(journal_error)?;
                if live.receipt != *allocation {
                    return Err(unavailable());
                }
                let (_, native) = active(&live).ok_or_else(unavailable)?;
                (native.clone(), None)
            }
            DurablePhase::Acknowledged => {
                let native = row
                    .collection
                    .as_ref()
                    .and_then(|live| live.status.as_ref())
                    .and_then(|status| status.native_binding.as_ref())
                    .ok_or_else(unavailable)?;
                (
                    native.clone(),
                    Some(verify_collection(&row, allocation, native)?),
                )
            }
            _ => return Err(unavailable()),
        };
        if native.node_name != expected_node {
            return Err(probe_unconfirmed(
                "public NVIDIA sandbox belongs to a different node",
            ));
        }
        Ok(NvidiaPublicSandbox {
            sandbox_id,
            gpu_count: row.gpu_count(),
            allocation: allocation.clone(),
            native,
            pod_termination,
        })
    }

    /// Run an isolated, zero/count/reallocation sequence. Success is evidence
    /// for this exact pool and image. A manual call does not change the
    /// advertised profile; the configured startup probe decides it.
    pub async fn check_nvidia_hardware(
        &self,
        expected_node: &str,
    ) -> Result<NvidiaCheckReport, ApiError> {
        let scope = self.journal.scope();
        if self.isolation != AllocationIsolation::Gvisor
            || !crate::reservation::dns_name(expected_node)
            || self
                .nvidia_acceptance_node
                .as_deref()
                .is_some_and(|node| node != expected_node)
        {
            return Err(invalid(
                "NVIDIA acceptance requires a guarded gVisor configuration and an exact node name",
            ));
        }
        let (gpu, gvisor) = scope
            .gvisor_nvidia
            .as_ref()
            .zip(scope.gvisor_loopback.as_ref())
            .ok_or_else(|| {
                invalid("administrator has not configured a guarded gVisor NVIDIA pool")
            })?;
        let class_uid = scope
            .runtime_classes
            .get(&gvisor.runtime_class)
            .ok_or_else(unavailable)?;
        let mut session = self
            .journal
            .nvidia_probe_session()
            .await
            .map_err(journal_error)?
            .ok_or_else(|| {
                ApiError::new(
                    ErrorCode::Conflict,
                    "another NVIDIA acceptance session owns this installation",
                )
            })?;
        if self
            .journal
            .has_unsettled_gpu_reservations(super::PUBLIC_GENERATION)
            .await
            .map_err(journal_error)?
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "NVIDIA acceptance needs collection of the original public GPU reservations",
            ));
        }
        let pending = self
            .journal
            .pending_supervised(NVIDIA_PROBE_GENERATION, false, self.isolation)
            .await
            .map_err(journal_error)?;
        for key in pending {
            let original = self
                .journal
                .get(key)
                .await
                .map_err(journal_error)?
                .ok_or_else(unavailable)?;
            if original.expires_at() > Utc::now() {
                return Err(ApiError::new(
                    ErrorCode::Conflict,
                    format!(
                        "original NVIDIA acceptance sandbox {} is still pending; wait for its collection",
                        key.sandbox_id
                    ),
                ));
            }
            self.collect_nvidia_trial(key).await?;
        }

        let zero = Box::pin(self.nvidia_trial(&mut session, expected_node, 0)).await?;
        let allocated =
            Box::pin(self.nvidia_trial(&mut session, expected_node, gpu.max_devices)).await?;
        let reallocated =
            Box::pin(self.nvidia_trial(&mut session, expected_node, gpu.max_devices)).await?;
        session.confirm().await.map_err(journal_error)?;
        if !same_pool_reallocation(&zero, &allocated, &reallocated) {
            return Err(probe_unconfirmed(
                "fresh NVIDIA allocation did not reuse the verified original device set on the same node",
            ));
        }
        Ok(NvidiaCheckReport {
            protocol: 1,
            installation_id: scope.installation_id,
            namespace: scope.namespace.clone(),
            namespace_uid: scope.namespace_uid.clone(),
            runtime_class: gvisor.runtime_class.clone(),
            runtime_class_uid: class_uid.clone(),
            image: self.image.clone(),
            node: expected_node.to_owned(),
            finished_at: Utc::now(),
            zero,
            allocated,
            reallocated,
        })
    }

    async fn nvidia_trial(
        &self,
        session: &mut NvidiaProbeSession,
        node: &str,
        count: u32,
    ) -> Result<NvidiaTrial, ApiError> {
        let key = ReservationKey {
            sandbox_id: Uuid::new_v4(),
            generation: NVIDIA_PROBE_GENERATION,
        };
        let request = ReservationRequest {
            sandbox_id: key.sandbox_id,
            generation: key.generation,
            expires_at: Utc::now() + TimeDelta::minutes(5),
            image: self.image.clone(),
            cpu_millis: 1000,
            memory_mib: 1024,
            confirm_native_exit: true,
            supervised_agent: true,
            host_task_limit: self.host_task_limit(),
            volume_mounts: Vec::new(),
            gpu_count: (count != 0).then_some(count),
        };
        let attempted = timeout(
            Duration::from_secs(120),
            Box::pin(async {
                let mut row = self
                    .journal
                    .prepare_nvidia_probe(session, request.clone())
                    .await
                    .map_err(journal_error)?;
                let (allocation, uid, native) = loop {
                    if row.phase != DurablePhase::Bound {
                        session.confirm().await.map_err(journal_error)?;
                        row = Box::pin(self.advance_start(row)).await?;
                    }
                    if row.phase == DurablePhase::Bound {
                        let live = self.journal.observe(key).await.map_err(journal_error)?;
                        if let Some((uid, native)) = active(&live) {
                            if native.node_name != node {
                                return Err(probe_unconfirmed(
                                    "original NVIDIA acceptance Pod started on an unexpected node",
                                ));
                            }
                            if self.ping(&live.receipt, uid).await {
                                let native = native.clone();
                                break (live.receipt, uid, native);
                            }
                        }
                    }
                    sleep(POLL).await;
                };
                session.confirm().await.map_err(journal_error)?;
                let (execution, cuda) = self.run_nvidia_command(&allocation, uid, count).await?;
                let live = self.journal.observe(key).await.map_err(journal_error)?;
                if live.receipt != allocation || active(&live) != Some((uid, &native)) {
                    return Err(probe_unconfirmed(
                        "the NVIDIA workload identity changed while running the probe",
                    ));
                }
                Ok((allocation, native, execution, cuda))
            }),
        )
        .await
        .map_err(|_| {
            ApiError::new(
                ErrorCode::DeadlineExceeded,
                format!(
                    "NVIDIA trial with {count} requested devices timed out for sandbox {}",
                    key.sandbox_id
                ),
            )
        });

        // An uncertain Start is never dispatched again. Even on timeout, finish
        // the original collection or leave its durable row for the expiry path.
        self.collect_nvidia_trial(key).await?;
        let (allocation, native, execution, cuda) = attempted??;
        let closed = self
            .journal
            .prepare_nvidia_probe(session, request)
            .await
            .map_err(journal_error)?;
        let pod_termination = verify_collection(&closed, &allocation, &native)?;
        Ok(NvidiaTrial {
            sandbox_id: key.sandbox_id,
            allocation,
            native,
            execution,
            cuda,
            pod_termination,
        })
    }

    async fn collect_nvidia_trial(&self, key: ReservationKey) -> Result<(), ApiError> {
        Box::pin(self.collect_probe(key)).await.map_err(|_| {
            ApiError::new(
                ErrorCode::BackendUnavailable,
                format!(
                    "collection remains unconfirmed for original NVIDIA sandbox {}",
                    key.sandbox_id
                ),
            )
        })
    }

    async fn run_nvidia_command(
        &self,
        allocation: &AllocationReceipt,
        uid: Uuid,
        count: u32,
    ) -> Result<(Execution, NvidiaProbeReceipt), ApiError> {
        let id = Uuid::new_v4();
        let challenge = Uuid::new_v4();
        let mut command = CommandSpec::new([
            NVIDIA_PROBE_BINARY.to_owned(),
            "--devices".into(),
            count.to_string(),
            "--challenge".into(),
            challenge.simple().to_string(),
        ]);
        command.timeout_seconds = 35;
        command.max_output_bytes = NVIDIA_PROBE_OUTPUT_BYTES;
        command.env.insert("CUDA_CACHE_DISABLE".into(), "1".into());
        let rpc = |request| async move {
            match self.router.agent_rpc_bound(allocation, uid, &request).await {
                Ok(AgentReply::Success(reply)) => Ok(reply),
                _ => Err(probe_unconfirmed(
                    "NVIDIA probe did not get a response from the bound agent",
                )),
            }
        };
        let AgentResponse::Execution(start) = rpc(AgentRequest::Start { id, command }).await?
        else {
            return Err(unavailable());
        };
        if !same_execution(&start, id) || start.state != ExecutionState::Pending {
            return Err(unavailable());
        }
        let completed = loop {
            let AgentResponse::Execution(record) = rpc(AgentRequest::Inspect { id }).await? else {
                return Err(unavailable());
            };
            if !same_execution(&record, id) || record.created_at != start.created_at {
                return Err(unavailable());
            }
            if record.state.is_terminal() {
                break record;
            }
            if !matches!(
                record.state,
                ExecutionState::Pending | ExecutionState::Running
            ) {
                return Err(unavailable());
            }
            sleep(POLL).await;
        };
        if !successful_probe(&completed) {
            return Err(probe_unconfirmed(format!(
                "NVIDIA probe did not succeed for {count} requested devices (state {:?}, exit {:?})",
                completed.state, completed.exit_code
            )));
        }
        let AgentResponse::Events(events) = rpc(AgentRequest::Events { id, after: 0 }).await?
        else {
            return Err(unavailable());
        };
        let receipt = verify_events(&completed, &events, challenge, count).ok_or_else(|| {
            probe_unconfirmed("bound NVIDIA probe did not return the expected CUDA receipt")
        })?;
        Ok((completed, receipt))
    }
}

fn probe_unconfirmed(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::BackendUnavailable, message)
}

fn same_execution(record: &Execution, id: Uuid) -> bool {
    record.id == id && record.sandbox_id.is_nil()
}

fn successful_probe(record: &Execution) -> bool {
    record.state == ExecutionState::Succeeded
        && record.exit_code == Some(0)
        && record.cleanup == CleanupState::Complete
        && record.started_at.is_some()
        && record.finished_at.is_some()
        && !record.output_truncated
}

fn verify_events(
    completed: &Execution,
    events: &[ExecutionEvent],
    challenge: Uuid,
    count: u32,
) -> Option<NvidiaProbeReceipt> {
    let [start, output @ .., finish] = events else {
        return None;
    };
    let limit = NVIDIA_PROBE_OUTPUT_BYTES as usize;
    if !successful_probe(completed)
        || output.is_empty()
        || output.len() > limit
        || start.kind != EventKind::Started
        || start.data != serde_json::json!({})
        || finish.kind != EventKind::Completed
        || finish.data != serde_json::to_value(completed).ok()?
        || !events.iter().enumerate().all(|(offset, event)| {
            event.sequence == offset as u64 + 1 && event.execution_id == completed.id
        })
    {
        return None;
    }
    let mut bytes = Vec::new();
    for event in output {
        let fields = event.data.as_object()?;
        let remaining = limit - bytes.len();
        let chunk = fields.get("data")?.as_str()?;
        if event.kind != EventKind::Stdout
            || fields.len() != 2
            || fields.get("encoding")?.as_str()? != "base64"
            || chunk.is_empty()
            || chunk.len() > remaining.div_ceil(3) * 4
        {
            return None;
        }
        let chunk = STANDARD.decode(chunk).ok()?;
        if chunk.len() > remaining {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    let receipt: NvidiaProbeReceipt = serde_json::from_slice(&bytes).ok()?;
    receipt.verifies(challenge, count).then_some(receipt)
}

fn verify_collection(
    closed: &DurableReservation,
    allocation: &AllocationReceipt,
    native: &NativePodBinding,
) -> Result<PodTerminationReceipt, ApiError> {
    if closed.phase != DurablePhase::Acknowledged
        || !closed.stop_requested
        || closed.receipt.as_ref() != Some(allocation)
    {
        return Err(unavailable());
    }
    let Some(AllocationObservation {
        receipt,
        status: Some(status),
        deletion_requested: true,
        pod_object_collected: true,
    }) = &closed.collection
    else {
        return Err(unavailable());
    };
    if receipt != allocation || status.phase != AllocationPhase::Collected {
        return Err(unavailable());
    }
    let termination = status
        .termination
        .as_ref()
        .filter(|termination| {
            termination.pod_uid == native.pod_uid
                && termination.exit.as_ref().is_some_and(|exit| {
                    exit.container_id == native.container_id && exit.node_name == native.node_name
                })
        })
        .ok_or_else(unavailable)?;
    Ok(termination.clone())
}

fn same_pool_reallocation(zero: &NvidiaTrial, first: &NvidiaTrial, fresh: &NvidiaTrial) -> bool {
    fn fresh_allocation(a: &NvidiaTrial, b: &NvidiaTrial) -> bool {
        a.native.node_name == b.native.node_name
            && a.native.certificate_sha256 == b.native.certificate_sha256
            && a.sandbox_id != b.sandbox_id
            && a.allocation.allocation_uid != b.allocation.allocation_uid
            && a.allocation.submission_id != b.allocation.submission_id
            && a.native.pod_uid != b.native.pod_uid
            && a.native.container_id != b.native.container_id
            && a.native.runtime_id != b.native.runtime_id
    }
    let devices = |trial: &NvidiaTrial| {
        trial
            .cuda
            .devices
            .iter()
            .map(|d| d.id)
            .collect::<BTreeSet<_>>()
    };
    fresh_allocation(zero, first)
        && fresh_allocation(zero, fresh)
        && fresh_allocation(first, fresh)
        && devices(first) == devices(fresh)
}
