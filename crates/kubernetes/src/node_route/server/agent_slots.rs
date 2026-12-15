//! Keep a bounded control path for health probes and interactive frames.
//! A third request should not evict an otherwise healthy sandbox while its
//! terminal and desktop are both waiting for I/O.
use goldenhoop_protocol::AgentRequest;
use tokio::{
    sync::{Semaphore, SemaphorePermit},
    time::{Duration, timeout},
};
use tonic::Status;

pub(super) struct Slots {
    probes: Semaphore,
    streams: Semaphore,
    normal: Semaphore,
    waiting: Semaphore,
}
#[derive(Clone, Copy)]
pub(super) enum Lane {
    Probe,
    Stream,
    Normal,
    Large,
}
impl Lane {
    pub(super) fn for_request(request: &AgentRequest, bytes: usize) -> Self {
        // Large uploads retain their original two-request cap. Do not queue
        // additional 24 MiB frames in this process.
        if bytes > 128 * 1024 {
            return Self::Large;
        }
        match request {
            AgentRequest::Ping => Self::Probe,
            AgentRequest::Preview { .. } => Self::Stream,
            _ => Self::Normal,
        }
    }
}

impl Slots {
    pub(super) fn new() -> Self {
        Self {
            probes: Semaphore::new(2),
            streams: Semaphore::new(4),
            normal: Semaphore::new(2),
            waiting: Semaphore::new(16),
        }
    }
    pub(super) async fn admit(&self, lane: Lane) -> Result<SemaphorePermit<'_>, Status> {
        let busy = || Status::resource_exhausted("agent request limit in use");
        let pool = match lane {
            Lane::Probe => &self.probes,
            Lane::Stream => &self.streams,
            Lane::Large => return self.normal.try_acquire().map_err(|_| busy()),
            Lane::Normal => &self.normal,
        };
        if let Ok(slot) = pool.try_acquire() {
            return Ok(slot);
        }
        let _bounded = self.waiting.try_acquire().map_err(|_| busy())?;
        timeout(Duration::from_millis(1500), pool.acquire())
            .await
            .map_err(|_| busy())?
            .map_err(|_| busy())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goldenhoop_protocol::PreviewRequest;
    #[tokio::test]
    async fn health_and_viewer_remain_available_without_unbounded_buffering() {
        let s = Slots::new();
        let a = s.admit(Lane::Large).await.unwrap();
        let _b = s.admit(Lane::Normal).await.unwrap();
        assert!(s.admit(Lane::Large).await.is_err());
        let _viewer = s
            .admit(Lane::for_request(
                &AgentRequest::Preview {
                    request: PreviewRequest::Ports,
                },
                100,
            ))
            .await
            .unwrap();
        let _probe = s
            .admit(Lane::for_request(&AgentRequest::Ping, 30))
            .await
            .unwrap();
        assert!(
            s.admit(Lane::for_request(&AgentRequest::Ping, 129 * 1024))
                .await
                .is_err()
        );
        let mut pending = std::pin::pin!(s.admit(Lane::Normal));
        assert!(
            timeout(Duration::from_millis(5), &mut pending)
                .await
                .is_err()
        );
        drop(a);
        let _granted = pending.await.unwrap();
        assert_eq!(s.waiting.available_permits(), 16);
    }
}
