//! The host's private guest-agent transport. No request is sent before the VMM
//! process/instance and virtio-vsock acknowledgement are independently checked.
use std::{path::PathBuf, time::Duration};

use goldenhoop_protocol::{AgentReply, AgentRequest, ErrorCode};
use serde::{Serialize, de::DeserializeOwned};
use tokio::io::{AsyncWriteExt, BufReader};

use crate::{
    CallError, DispatchState,
    api::{ApiClient, authenticated_socket},
    control::{
        GUEST_CONTROL_VERSION, GuestAuthorityInfo, GuestAuthorityTransfer, GuestBarrierInfo,
        GuestBarrierPhase, GuestControlInfo, GuestControlRequest, GuestRootfsBarrierInfo,
        GuestRpcRequest, GuestVolumeBarrierInfo, GuestVolumeBarrierOperation,
        volume_boot::GuestVolumeMountReport,
    },
    models::InstanceState,
    vsock::{MAX_AGENT_FRAME, parse_connect_ack, read_frame},
};

#[derive(Clone)]
pub struct AgentClient {
    api: ApiClient,
    socket: PathBuf,
    port: u32,
    timeout: Duration,
}

impl AgentClient {
    pub fn new(
        api: ApiClient,
        socket: PathBuf,
        port: u32,
        timeout: Duration,
    ) -> Result<Self, CallError> {
        if !socket.is_absolute()
            || std::os::unix::net::SocketAddr::from_pathname(&socket).is_err()
            || port == 0
            || port >= 1024
            || timeout.is_zero()
            || timeout > Duration::from_secs(120)
        {
            return Err(CallError::new(
                DispatchState::NotSent,
                ErrorCode::InvalidRequest,
                "invalid private guest agent endpoint",
            ));
        }
        Ok(Self {
            api,
            socket,
            port,
            timeout,
        })
    }

    pub async fn rpc_reply(&self, request: &AgentRequest) -> Result<AgentReply, CallError> {
        self.exchange(&GuestRpcRequest::new(
            self.api.peer_identity().instance,
            request,
        ))
        .await
    }

    /// Guest-side transition only. The restore coordinator must separately
    /// establish durable single-use ownership, source absence and verified
    /// target content before resuming PID1 with workloads still frozen.
    pub async fn transfer_authority(
        &self,
        transfer: &GuestAuthorityTransfer,
    ) -> Result<GuestAuthorityInfo, CallError> {
        transfer.validate().map_err(|message| {
            CallError::new(DispatchState::NotSent, ErrorCode::InvalidRequest, message)
        })?;
        if transfer.target_generation != self.api.peer_identity().instance {
            return Err(CallError::new(
                DispatchState::NotSent,
                ErrorCode::InvalidRequest,
                "authority target differs from authenticated VMM",
            ));
        }
        let info: GuestAuthorityInfo = self
            .exchange(&GuestControlRequest::TransferAuthority {
                transfer: transfer.clone(),
            })
            .await?;
        info.validate_frozen(transfer).map_err(|message| {
            CallError::new(
                DispatchState::Uncertain,
                ErrorCode::BackendUnavailable,
                message,
            )
        })?;
        Ok(info)
    }

    pub async fn control_info(&self) -> Result<GuestControlInfo, CallError> {
        let info: GuestControlInfo = self.exchange(&GuestControlRequest::Info).await?;
        if info.protocol != GUEST_CONTROL_VERSION
            || info.generation != Some(self.api.peer_identity().instance)
            || info.host_cid != 2
            || !info.no_new_privileges
            || info.agent_pid <= 1
            || !(16..=65535).contains(&info.pids)
            || info.version != crate::control::GUEST_CONTROL_WIRE_ID
        {
            return Err(CallError::new(
                DispatchState::Uncertain,
                ErrorCode::BackendUnavailable,
                "guest init identity or constraints mismatch",
            ));
        }
        Ok(info)
    }

    /// Close/drain guest request admission, freeze the agent and all workloads,
    /// and sync the root filesystem. Snapshot orchestration remains separate.
    pub async fn quiesce(&self, barrier: uuid::Uuid) -> Result<GuestBarrierInfo, CallError> {
        self.barrier_exchange(
            GuestControlRequest::Quiesce {
                generation: self.api.peer_identity().instance,
                barrier,
            },
            barrier,
        )
        .await
    }

    pub async fn barrier_status(&self, barrier: uuid::Uuid) -> Result<GuestBarrierInfo, CallError> {
        self.barrier_exchange(
            GuestControlRequest::BarrierStatus {
                generation: self.api.peer_identity().instance,
                barrier,
            },
            barrier,
        )
        .await
    }

    pub async fn thaw(&self, barrier: uuid::Uuid) -> Result<GuestBarrierInfo, CallError> {
        self.barrier_exchange(
            GuestControlRequest::Thaw {
                generation: self.api.peer_identity().instance,
                barrier,
            },
            barrier,
        )
        .await
    }

    async fn barrier_exchange(
        &self,
        request: GuestControlRequest,
        barrier: uuid::Uuid,
    ) -> Result<GuestBarrierInfo, CallError> {
        if barrier.is_nil() {
            return Err(CallError::new(
                DispatchState::NotSent,
                ErrorCode::InvalidRequest,
                "nil guest barrier",
            ));
        }
        self.control_info().await?;
        let info: GuestBarrierInfo = self.exchange(&request).await?;
        info.validate(self.api.peer_identity().instance, barrier)
            .map_err(|message| {
                CallError::new(
                    DispatchState::Uncertain,
                    ErrorCode::BackendUnavailable,
                    message,
                )
            })?;
        Ok(info)
    }

    /// Explicit filesystem freeze for disk-only capture. This does not create
    /// snapshot objects or grant cold-boot authority.
    pub async fn rootfs_quiesce(
        &self,
        barrier: uuid::Uuid,
    ) -> Result<GuestRootfsBarrierInfo, CallError> {
        self.rootfs_exchange(
            GuestControlRequest::RootfsQuiesce {
                generation: self.api.peer_identity().instance,
                barrier,
            },
            barrier,
            Some(GuestBarrierPhase::Quiesced),
        )
        .await
    }
    pub async fn rootfs_status(
        &self,
        barrier: uuid::Uuid,
    ) -> Result<GuestRootfsBarrierInfo, CallError> {
        self.rootfs_exchange(
            GuestControlRequest::RootfsStatus {
                generation: self.api.peer_identity().instance,
                barrier,
            },
            barrier,
            None,
        )
        .await
    }
    pub async fn rootfs_thaw(
        &self,
        barrier: uuid::Uuid,
    ) -> Result<GuestRootfsBarrierInfo, CallError> {
        self.rootfs_exchange(
            GuestControlRequest::RootfsThaw {
                generation: self.api.peer_identity().instance,
                barrier,
            },
            barrier,
            Some(GuestBarrierPhase::Resumed),
        )
        .await
    }
    async fn rootfs_exchange(
        &self,
        request: GuestControlRequest,
        barrier: uuid::Uuid,
        expected: Option<GuestBarrierPhase>,
    ) -> Result<GuestRootfsBarrierInfo, CallError> {
        if barrier.is_nil() {
            return Err(CallError::new(
                DispatchState::NotSent,
                ErrorCode::InvalidRequest,
                "nil rootfs barrier",
            ));
        }
        self.control_info().await?;
        let info: GuestRootfsBarrierInfo = self.exchange(&request).await?;
        info.validate(self.api.peer_identity().instance, barrier)
            .map_err(|message| {
                CallError::new(
                    DispatchState::Uncertain,
                    ErrorCode::BackendUnavailable,
                    message,
                )
            })?;
        if expected.is_some_and(|phase| info.phase != phase) {
            return Err(CallError::new(
                DispatchState::Uncertain,
                ErrorCode::BackendUnavailable,
                "rootfs barrier has no confirmed requested phase",
            ));
        }
        Ok(info)
    }

    /// Observe a barrier on the exact data mounts previously acknowledged by
    /// this guest. The caller owns snapshot intent, host copies and recovery.
    pub async fn volume_barrier(
        &self,
        original: &GuestVolumeMountReport,
        barrier: uuid::Uuid,
        operation: GuestVolumeBarrierOperation,
    ) -> Result<GuestVolumeBarrierInfo, CallError> {
        let generation = self.api.peer_identity().instance;
        if barrier.is_nil()
            || original.plan.generation != generation
            || original.validate(&original.plan).is_err()
        {
            return Err(CallError::new(
                DispatchState::NotSent,
                ErrorCode::InvalidRequest,
                "volume barrier differs from the authenticated VM or original mounts",
            ));
        }
        if self.control_info().await?.volumes.as_ref() != Some(original) {
            return Err(CallError::new(
                DispatchState::NotSent,
                ErrorCode::Conflict,
                "original data mounts are absent or changed before volume barrier dispatch",
            ));
        }
        let info: GuestVolumeBarrierInfo = self
            .exchange(&GuestControlRequest::VolumeBarrier {
                generation,
                barrier,
                operation,
            })
            .await?;
        info.validate(original, barrier).map_err(|message| {
            CallError::new(
                DispatchState::Uncertain,
                ErrorCode::BackendUnavailable,
                message,
            )
        })?;
        let expected = match operation {
            GuestVolumeBarrierOperation::Quiesce => Some(GuestBarrierPhase::Quiesced),
            GuestVolumeBarrierOperation::Status => None,
            GuestVolumeBarrierOperation::Thaw => Some(GuestBarrierPhase::Resumed),
        };
        if expected.is_some_and(|phase| info.phase != phase) {
            return Err(CallError::new(
                DispatchState::Uncertain,
                ErrorCode::BackendUnavailable,
                "volume barrier has no confirmed requested phase",
            ));
        }
        Ok(info)
    }

    async fn exchange<T: Serialize, R: DeserializeOwned>(
        &self,
        request: &T,
    ) -> Result<R, CallError> {
        let mut bytes = serde_json::to_vec(request).map_err(|_| {
            CallError::new(
                DispatchState::NotSent,
                ErrorCode::InvalidRequest,
                "cannot encode guest request",
            )
        })?;
        bytes.push(b'\n');
        if bytes.len() > MAX_AGENT_FRAME {
            return Err(CallError::new(
                DispatchState::NotSent,
                ErrorCode::QuotaExceeded,
                "guest request exceeds limit",
            ));
        }
        let mut dispatched = false;
        let result = tokio::time::timeout(self.timeout, async {
            let info = self.api.instance_info().await.map_err(|error| {
                CallError::new(
                    DispatchState::NotSent,
                    error.error.code,
                    "cannot authenticate VMM for guest request",
                )
            })?;
            if info.state != InstanceState::Running {
                return Err(CallError::new(
                    DispatchState::NotSent,
                    ErrorCode::InvalidState,
                    "guest is not running",
                ));
            }
            let stream = authenticated_socket(&self.socket, self.api.peer_identity()).await?;
            let mut stream = BufReader::new(stream);
            stream
                .get_mut()
                .write_all(format!("CONNECT {}\n", self.port).as_bytes())
                .await
                .map_err(|_| {
                    CallError::new(
                        DispatchState::NotSent,
                        ErrorCode::BackendUnavailable,
                        "guest connect request failed",
                    )
                })?;
            let acknowledgement = read_frame(&mut stream, 32).await.map_err(|_| {
                CallError::new(
                    DispatchState::NotSent,
                    ErrorCode::BackendUnavailable,
                    "guest connect acknowledgement is incomplete",
                )
            })?;
            parse_connect_ack(&acknowledgement).map_err(|_| {
                CallError::new(
                    DispatchState::NotSent,
                    ErrorCode::BackendUnavailable,
                    "guest connect acknowledgement is invalid",
                )
            })?;
            dispatched = true;
            stream.get_mut().write_all(&bytes).await.map_err(|_| {
                CallError::new(
                    DispatchState::Uncertain,
                    ErrorCode::BackendUnavailable,
                    "guest request dispatch is uncertain",
                )
            })?;
            let reply = read_frame(&mut stream, MAX_AGENT_FRAME)
                .await
                .map_err(|_| {
                    CallError::new(
                        DispatchState::Uncertain,
                        ErrorCode::BackendUnavailable,
                        "guest response is incomplete or oversized",
                    )
                })?;
            serde_json::from_slice(&reply).map_err(|_| {
                CallError::new(
                    DispatchState::Uncertain,
                    ErrorCode::BackendUnavailable,
                    "invalid guest response",
                )
            })
        })
        .await;
        result.unwrap_or_else(|_| {
            Err(CallError::new(
                if dispatched {
                    DispatchState::Uncertain
                } else {
                    DispatchState::NotSent
                },
                ErrorCode::DeadlineExceeded,
                "guest transport deadline exceeded",
            ))
        })
    }
}
