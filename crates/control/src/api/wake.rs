//! Post-commit hints for the worker. The database is the durable queue, so
//! losing the RPC or coalescing a burst cannot lose or duplicate a request.
use super::*;
use axum::{extract::Request, middleware::Next};
use std::sync::OnceLock;
use tokio::sync::mpsc;

pub(super) struct Wake {
    app: AppState,
    sender: OnceLock<mpsc::Sender<()>>,
}

impl Wake {
    pub(super) fn new(app: AppState) -> Arc<Self> {
        Arc::new(Self {
            app,
            sender: OnceLock::new(),
        })
    }

    fn signal(&self) {
        // Create at first use so constructing a router needs no running
        // executor. Keep at most one call in flight and one trailing wakeup.
        let sender = self.sender.get_or_init(|| {
            let (sender, mut receiver) = mpsc::channel(1);
            let app = self.app.clone();
            tokio::spawn(async move {
                while receiver.recv().await.is_some() {
                    if matches!(
                        tokio::time::timeout(Duration::from_millis(100), app.store.signal_worker())
                            .await,
                        Ok(Ok(true))
                    ) {
                        continue;
                    }
                    let call = worker_call::<()>(&app, "internal/wake", &());
                    let _ = tokio::time::timeout(Duration::from_millis(500), call).await;
                }
            });
            sender
        });
        let _ = sender.try_send(());
    }
}

pub(super) async fn after_write(
    State(wake): State<Arc<Wake>>,
    request: Request,
    next: Next,
) -> Response {
    let response = next.run(request).await;
    if response.status() == StatusCode::ACCEPTED {
        wake.signal();
    }
    response
}
