use std::{path::Path, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{TimeDelta, Utc};
use serde::Serialize;
use thiserror::Error;
use uuid::Uuid;

use crate::{
    ReconcileError, Reconciler,
    cri::{Cri, ExecSyncResponse, OUTPUT_LIMIT},
    reservation::dns_name,
};

pub struct NodeCommand {
    pub allocation: String,
    pub pod_uid: Uuid,
    pub argv: Vec<String>,
    pub timeout_seconds: u32,
}

impl NodeCommand {
    pub(crate) fn verify(&self) -> Result<(), NodeExecError> {
        if self.pod_uid.is_nil()
            || !(1..=120).contains(&self.timeout_seconds)
            || self.argv.is_empty()
            || self.argv[0].is_empty()
            || self.argv.len() > 64
            || self.argv.iter().any(|arg| arg.contains('\0'))
            || self
                .argv
                .iter()
                .fold(0_usize, |n, arg| n.saturating_add(arg.len()))
                > 32768
        {
            return Err(NodeExecError::Intent);
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeExit {
    pub pod_uid: Uuid,
    pub exit_code: i32,
    pub stdout_base64: String,
    pub stderr_base64: String,
}

impl NodeExit {
    pub(crate) fn from_runtime(
        pod_uid: Uuid,
        exit_code: i32,
        stdout: &[u8],
        stderr: &[u8],
    ) -> Result<Self, NodeExecError> {
        if !(0..=255).contains(&exit_code) {
            return Err(NodeExecError::Unconfirmed);
        }
        if stdout.len().saturating_add(stderr.len()) > OUTPUT_LIMIT {
            return Err(NodeExecError::OutputLimit);
        }
        Ok(Self {
            pod_uid,
            exit_code,
            stdout_base64: STANDARD.encode(stdout),
            stderr_base64: STANDARD.encode(stderr),
        })
    }
}

#[derive(Debug, Error)]
pub enum NodeExecError {
    #[error("invalid node command intent")]
    Intent,
    #[error("the original released workload is unavailable on this node")]
    OriginalUnavailable,
    #[error("the node runtime endpoint or its observations are unavailable")]
    RuntimeUnavailable,
    #[error("the node runtime does not match the original gVisor workload")]
    RuntimeIdentity,
    #[error("command execution ended without a confirmed result")]
    Unconfirmed,
    #[error("command output exceeds the supported result size")]
    OutputLimit,
    #[error(transparent)]
    Reconcile(#[from] ReconcileError),
}

/// Execute one bounded argv on a trusted Linux node. Never resolves a native
/// command by Pod name, and never replays a request with an unknown outcome.
pub async fn execute_on_node(
    reconciler: &Reconciler,
    node: &str,
    socket: &Path,
    command: NodeCommand,
) -> Result<NodeExit, NodeExecError> {
    let uid = command.pod_uid;
    let reply = execute_original(reconciler, node, socket, command, None).await?;
    NodeExit::from_runtime(uid, reply.exit_code, &reply.stdout, &reply.stderr)
}

pub(crate) async fn execute_original(
    reconciler: &Reconciler,
    node: &str,
    socket: &Path,
    command: NodeCommand,
    expected_container: Option<&str>,
) -> Result<ExecSyncResponse, NodeExecError> {
    command.verify()?;
    if !dns_name(node) {
        return Err(NodeExecError::Intent);
    }
    let uid = command.pod_uid.to_string();
    let (mut cri, original) = tokio::time::timeout(Duration::from_secs(12), async {
        let first = reconciler
            .execution_target(&command.allocation, &uid)
            .await?;
        if first.supervised_agent
            || first.node != node
            || expected_container.is_some_and(|id| id != first.container_id)
        {
            return Err(NodeExecError::OriginalUnavailable);
        }
        let mut cri = Cri::connect(socket).await?;
        cri.check_target(&first).await?;
        let last = reconciler
            .execution_target(&command.allocation, &uid)
            .await?;
        if last != first
            || Utc::now() + TimeDelta::seconds(i64::from(command.timeout_seconds) + 3)
                >= last.expires_at
        {
            return Err(NodeExecError::OriginalUnavailable);
        }
        Ok((cri, last))
    })
    .await
    .map_err(|_| NodeExecError::RuntimeUnavailable)??;

    let reply = cri
        .execute(original, command.argv, command.timeout_seconds)
        .await?;
    if !(0..=255).contains(&reply.exit_code) {
        return Err(NodeExecError::Unconfirmed);
    }
    if reply.stdout.len().saturating_add(reply.stderr.len()) > OUTPUT_LIMIT {
        return Err(NodeExecError::OutputLimit);
    }
    Ok(reply)
}
