use std::{path::Path, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{TimeDelta, Utc};
use serde::Serialize;
use thiserror::Error;
use uuid::Uuid;

use crate::{
    ReconcileError, Reconciler,
    cri::{Cri, OUTPUT_LIMIT},
};

pub struct NodeCommand {
    pub allocation: String,
    pub pod_uid: Uuid,
    pub argv: Vec<String>,
    pub timeout_seconds: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeExit {
    pub pod_uid: Uuid,
    pub exit_code: i32,
    pub stdout_base64: String,
    pub stderr_base64: String,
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
    if command.pod_uid.is_nil()
        || !(1..=120).contains(&command.timeout_seconds)
        || command.argv.is_empty()
        || command.argv[0].is_empty()
        || command.argv.len() > 64
        || command.argv.iter().any(|arg| arg.contains('\0'))
        || command
            .argv
            .iter()
            .fold(0_usize, |n, arg| n.saturating_add(arg.len()))
            > 32768
    {
        return Err(NodeExecError::Intent);
    }
    let uid = command.pod_uid.to_string();
    let (mut cri, original) = tokio::time::timeout(Duration::from_secs(12), async {
        let first = reconciler
            .execution_target(&command.allocation, &uid, node)
            .await?;
        let mut cri = Cri::connect(socket).await?;
        cri.check_target(&first).await?;
        let last = reconciler
            .execution_target(&command.allocation, &uid, node)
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
    Ok(NodeExit {
        pod_uid: command.pod_uid,
        exit_code: reply.exit_code,
        stdout_base64: STANDARD.encode(reply.stdout),
        stderr_base64: STANDARD.encode(reply.stderr),
    })
}
