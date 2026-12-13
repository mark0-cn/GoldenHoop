//! Hint channel for the co-located API. The store remains the replay source.
use super::{Arc, State, Worker};
use axum::body::{Body, Bytes};
use std::convert::Infallible;
use uuid::Uuid;

pub(super) async fn stream(State(worker): State<Arc<Worker>>) -> Body {
    let mut commits = worker.store.execution_commits();
    Body::from_stream(async_stream::stream! {
        // Recheck all cursors on connect. A commit may have raced with subscription.
        yield Ok::<_, Infallible>(Bytes::copy_from_slice(Uuid::nil().as_bytes()));
        loop {
            let id = commits.recv().await;
            yield Ok(Bytes::copy_from_slice(id.as_bytes()));
        }
    })
}
