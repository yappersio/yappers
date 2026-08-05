use std::{sync::Arc, time::Duration};

use iroh_blobs::provider::{
    StreamPair,
    events::{ClientConnected, ConnectionClosed, EventSender, HasErrorCode},
    handle_stream,
};

pub(crate) const MAX_CONCURRENT_BLOB_STREAMS: usize = 32;
pub(crate) const MAX_CONCURRENT_BLOB_CONNECTIONS: usize = 64;
const MAX_BLOB_STREAMS_PER_CONNECTION: usize = 8;
const BLOB_CONNECTION_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BLOB_STREAM_DURATION: Duration = Duration::from_secs(15 * 60);
const BLOB_EVENT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct BlobProtocol {
    store: iroh_blobs::api::Store,
    events: EventSender,
    operations: Option<Arc<tokio::sync::RwLock<()>>>,
    stream_capacity: Arc<tokio::sync::Semaphore>,
    connection_capacity: Arc<tokio::sync::Semaphore>,
}

impl BlobProtocol {
    pub(crate) fn new(
        store: iroh_blobs::api::Store,
        events: EventSender,
        operations: Option<Arc<tokio::sync::RwLock<()>>>,
        stream_capacity: Arc<tokio::sync::Semaphore>,
        connection_capacity: Arc<tokio::sync::Semaphore>,
    ) -> Self {
        Self {
            store,
            events,
            operations,
            stream_capacity,
            connection_capacity,
        }
    }
}

impl std::fmt::Debug for BlobProtocol {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("BlobProtocol")
    }
}

impl iroh::protocol::ProtocolHandler for BlobProtocol {
    async fn accept(
        &self,
        connection: iroh::endpoint::Connection,
    ) -> Result<(), iroh::protocol::AcceptError> {
        let Ok(_connection_capacity) = Arc::clone(&self.connection_capacity).try_acquire_owned()
        else {
            connection.close(1_u8.into(), b"blob connection capacity");
            return Ok(());
        };
        let connection_id = connection.stable_id() as u64;
        match tokio::time::timeout(
            BLOB_EVENT_TIMEOUT,
            self.events.client_connected(|| ClientConnected {
                connection_id,
                endpoint_id: Some(connection.remote_id()),
            }),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                connection.close(error.code(), error.reason());
                return Ok(());
            }
            Err(_) => {
                connection.close(1_u8.into(), b"blob event timeout");
                return Ok(());
            }
        }
        let mut streams = tokio::task::JoinSet::new();
        loop {
            if streams.len() >= MAX_BLOB_STREAMS_PER_CONNECTION {
                streams.join_next().await;
                continue;
            }
            let pair = if streams.is_empty() {
                match tokio::time::timeout(
                    BLOB_CONNECTION_IDLE_TIMEOUT,
                    StreamPair::accept(&connection, self.events.clone()),
                )
                .await
                {
                    Ok(Ok(pair)) => pair,
                    Ok(Err(_)) => break,
                    Err(_) => {
                        connection.close(1_u8.into(), b"blob connection idle");
                        break;
                    }
                }
            } else {
                tokio::select! {
                    result = StreamPair::accept(&connection, self.events.clone()) => {
                        match result {
                            Ok(pair) => pair,
                            Err(_) => break,
                        }
                    }
                    _ = streams.join_next() => continue,
                }
            };
            let Ok(capacity) = Arc::clone(&self.stream_capacity).try_acquire_owned() else {
                connection.close(1_u8.into(), b"blob stream capacity");
                break;
            };
            let operation = match &self.operations {
                Some(operations) => Some(Arc::clone(operations).read_owned().await),
                None => None,
            };
            let store = self.store.clone();
            streams.spawn(async move {
                let _capacity = capacity;
                let _operation = operation;
                let _ = tokio::time::timeout(MAX_BLOB_STREAM_DURATION, handle_stream(pair, store))
                    .await;
            });
        }
        while streams.join_next().await.is_some() {}
        let _ = tokio::time::timeout(
            BLOB_EVENT_TIMEOUT,
            self.events
                .connection_closed(|| ConnectionClosed { connection_id }),
        )
        .await;
        Ok(())
    }

    async fn shutdown(&self) {
        // FilesystemBlobStore owns shared store shutdown across router restarts.
    }
}
