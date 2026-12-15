//! Stream RFB through the existing sandbox-local agent. Never open a host
//! port or accept a destination supplied by the viewer. The desktop bridge
//! checks its grant and original session throughout the connection.
use super::*;
use crate::interactive::{Backend, relay_bytes};
use tokio::io::DuplexStream;

struct Display {
    owner: Arc<Worker>,
    handle: RuntimeHandle,
}

fn unavailable() -> ApiError {
    ApiError::new(
        ErrorCode::BackendUnavailable,
        "graphical session is not ready",
    )
}

#[async_trait::async_trait]
impl Backend for Display {
    async fn valid(&self) -> bool {
        owned(&self.owner).await
            && self
                .owner
                .store
                .require_display_session(self.handle.sandbox_id)
                .await
                .is_ok()
    }
    async fn rpc(&self, request: PreviewRequest) -> Result<PreviewResponse, ApiError> {
        let driver = self
            .owner
            .drivers
            .get(&self.handle.profile)
            .ok_or_else(unavailable)?;
        let response = self
            .owner
            .rpc(
                driver.as_ref(),
                &self.handle,
                &AgentRequest::Preview { request },
            )
            .await?;
        if let AgentResponse::Preview(reply) = response {
            Ok(reply)
        } else {
            Err(unavailable())
        }
    }
}

pub(super) async fn connect(
    owner: Arc<Worker>,
    handle: RuntimeHandle,
) -> Result<DuplexStream, ApiError> {
    let display = Display { owner, handle };
    if !display.valid().await {
        return Err(unavailable());
    }
    let PreviewResponse::Opened { stream } =
        display.rpc(PreviewRequest::Open { port: 5900 }).await?
    else {
        return Err(unavailable());
    };
    let (client, peer) = tokio::io::duplex(131072);
    tokio::spawn(async move {
        let _ = relay_bytes(&display, stream, peer).await;
        let _ =
            tokio::time::timeout(OPEN_TIMEOUT, display.rpc(PreviewRequest::Close { stream })).await;
    });
    Ok(client)
}
