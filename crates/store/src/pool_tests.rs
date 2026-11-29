use super::*;
use std::{future::Future, task::Poll};

#[tokio::test]
async fn cancelling_an_idle_acquire_preserves_the_in_memory_database() {
    let store = Store::memory().await.unwrap();
    let expected = store.installation_id().to_string();
    for _ in 0..32 {
        tokio::time::timeout(Duration::from_secs(2), async {
            while store.pool.num_idle() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        // Poll once and immediately abandon the acquisition, as happens when
        // a revoked observer drops its pending read. A health-check await
        // must not destroy the sole connection and its actual database.
        let mut acquiring = Box::pin(store.pool.acquire());
        std::future::poll_fn(|cx| {
            if let Poll::Ready(connection) = acquiring.as_mut().poll(cx) {
                drop(connection.unwrap());
            }
            Poll::Ready(())
        })
        .await;
        drop(acquiring);
        let actual: String =
            sqlx::query_scalar("SELECT value FROM meta WHERE key='installation_id'")
                .fetch_one(&store.pool)
                .await
                .unwrap();
        assert_eq!(actual, expected);
    }
    store.close().await;
}

#[tokio::test]
async fn failed_initialization_closes_connections_before_returning_and_preserves_existing_data() {
    use futures_util::FutureExt;
    use sqlx::Connection;
    let directory = tempfile::Builder::new()
        .prefix("gh-failed-store-open-")
        .tempdir()
        .unwrap();
    let path = directory.path().join("state.db");
    let moved = directory.path().join("preserved.db");
    let outcome = std::panic::AssertUnwindSafe(async {
        let store = Store::open(&path).await.unwrap();
        let installation = store.installation_id().to_string();
        store.close().await;
        // A future schema and an actual DDL migration error both return only
        // after their private pool has relinquished the existing database.
        for (schema, expected) in [
            ("999", ErrorCode::UnsupportedCapability),
            ("21", ErrorCode::BackendUnavailable),
        ] {
            let mut connection =
                sqlx::SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
                    .await
                    .unwrap();
            sqlx::query("UPDATE meta SET value=? WHERE key='schema_version'")
                .bind(schema)
                .execute(&mut connection)
                .await
                .unwrap();
            connection.close().await.unwrap();
            match Store::open(&path).await {
                Err(error) => assert_eq!(error.code, expected),
                Ok(store) => {
                    store.close().await;
                    panic!("invalid schema unexpectedly opened");
                }
            }
            // Windows refuses this rename if a SQLite connection still owns
            // its file. Preserve the file and all metadata; never delete data.
            std::fs::rename(&path, &moved).unwrap();
            std::fs::rename(&moved, &path).unwrap();
            let mut connection =
                sqlx::SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
                    .await
                    .unwrap();
            let value: String =
                sqlx::query_scalar("SELECT value FROM meta WHERE key='installation_id'")
                    .fetch_one(&mut connection)
                    .await
                    .unwrap();
            assert_eq!(value, installation);
            let version: String =
                sqlx::query_scalar("SELECT value FROM meta WHERE key='schema_version'")
                    .fetch_one(&mut connection)
                    .await
                    .unwrap();
            assert_eq!(version, schema);
            connection.close().await.unwrap();
        }
    })
    .catch_unwind()
    .await;
    let root = directory.path().to_owned();
    directory.close().unwrap();
    assert!(!root.exists());
    if let Err(error) = outcome {
        std::panic::resume_unwind(error);
    }
}
