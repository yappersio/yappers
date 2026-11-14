//! P7 5.2/4.6: several ranged GETs run at once on one pooled blob
//! connection, with the fetch transport config; one failed GET stops only its
//! own stream and the connection carries the next one.

use std::{path::Path, time::Duration};

use hub_core::ids::{CiphertextBlobHash, ContentId};
use hub_net::{
    BlobConnectionPool, EndpointConfig, EndpointMode, FilesystemBlobStore, HubRouterBuilder,
    SpaceBlobFetchPreparation, blob_fetch_transport_config,
};
use iroh::{Endpoint, EndpointAddr, SecretKey, Watcher};
use tokio::task::JoinSet;

const TEST_TIMEOUT: Duration = Duration::from_secs(60);
const MIB: u64 = 1024 * 1024;

async fn provider(
    root: &Path,
    bytes: &[u8],
) -> Result<
    (
        tempfile::TempDir,
        FilesystemBlobStore,
        iroh::protocol::Router,
        CiphertextBlobHash,
    ),
    Box<dyn std::error::Error>,
> {
    let directory = tempfile::tempdir()?;
    let source = directory.path().join("ciphertext");
    std::fs::write(&source, bytes)?;
    let store = FilesystemBlobStore::load(root.join("provider")).await?;
    let stored = store
        .import_pinned_ciphertext(&source, ContentId::from_bytes([0x71; 32]))
        .await?;
    let endpoint = EndpointConfig::new(SecretKey::from_bytes(&[0x72; 32]), EndpointMode::LocalOnly)
        .bind()
        .await?;
    let router = HubRouterBuilder::new(endpoint)
        .accept_blob_protocol(store.protocol())?
        .spawn()?;
    Ok((directory, store, router, stored.hash))
}

async fn dialable_addr(endpoint: &Endpoint) -> Result<EndpointAddr, std::io::Error> {
    tokio::time::timeout(TEST_TIMEOUT, async {
        let mut watcher = endpoint.watch_addr();
        loop {
            let address = watcher.get();
            if !address.is_empty() {
                return Ok(address);
            }
            watcher.updated().await.map_err(std::io::Error::other)?;
        }
    })
    .await
    .map_err(|_| std::io::Error::other("provider address did not become dialable"))?
}

async fn four_spans(
    store: &FilesystemBlobStore,
    hash: CiphertextBlobHash,
    bytes: u64,
) -> Vec<hub_net::PlannedSpaceBlobSpan> {
    let mut in_flight = Vec::new();
    let mut spans = Vec::new();
    for _ in 0..4 {
        let hub_net::SpaceBlobSpanPreparation::Remote(span) = store
            .prepare_space_blob_span(hash, bytes, MIB, &in_flight)
            .await
            .unwrap()
        else {
            panic!("the file is not missing");
        };
        in_flight.extend(span.ranges.iter().cloned());
        spans.push(span);
    }
    spans
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn four_ranged_gets_run_at_once_on_one_pooled_connection() {
    let root = tempfile::tempdir().unwrap();
    let ciphertext = vec![0x73_u8; 4 * 1024 * 1024];
    let (_source, provider_store, router, hash) = provider(root.path(), &ciphertext).await.unwrap();
    let fetcher = EndpointConfig::new(SecretKey::from_bytes(&[0x74; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let receiver = FilesystemBlobStore::load(root.path().join("receiver"))
        .await
        .unwrap();
    let pool = BlobConnectionPool::default();
    let connection = pool
        .connection(
            &fetcher,
            dialable_addr(router.endpoint()).await.unwrap(),
            Some(blob_fetch_transport_config()),
        )
        .await
        .unwrap();
    let spans = four_spans(&receiver, hash, ciphertext.len() as u64).await;

    let mut gets = JoinSet::new();
    for span in spans {
        let receiver = receiver.clone();
        let connection = connection.connection();
        gets.spawn(async move {
            receiver
                .execute_space_blob_range(connection, span.range)
                .await
        });
    }
    while let Some(joined) = gets.join_next().await {
        joined.unwrap().unwrap();
    }
    assert_eq!(pool.dial_count(), 1);
    let held = receiver.space_blob_local_bytes(hash).await.unwrap();
    eprintln!("held {held} of {}", ciphertext.len());
    assert_eq!(held, ciphertext.len() as u64);
    assert!(matches!(
        receiver
            .prepare_space_blob_fetch(hash, ciphertext.len() as u64)
            .await
            .unwrap(),
        SpaceBlobFetchPreparation::Local(_)
    ));

    drop(connection);
    router.shutdown().await.unwrap();
    fetcher.close().await;
    let _ = provider_store.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_get_leaves_the_pooled_connection_for_the_next_one() {
    let root = tempfile::tempdir().unwrap();
    let ciphertext = vec![0x75_u8; 8 * 1024 * 1024];
    let (_source, provider_store, router, hash) = provider(root.path(), &ciphertext).await.unwrap();
    let fetcher = EndpointConfig::new(SecretKey::from_bytes(&[0x76; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let receiver = FilesystemBlobStore::load(root.path().join("receiver"))
        .await
        .unwrap();
    let pool = BlobConnectionPool::default();
    let connection = pool
        .connection(
            &fetcher,
            dialable_addr(router.endpoint()).await.unwrap(),
            Some(blob_fetch_transport_config()),
        )
        .await
        .unwrap();
    let good = four_spans(&receiver, hash, ciphertext.len() as u64).await;
    let hub_net::SpaceBlobSpanPreparation::Remote(bad) = receiver
        .prepare_space_blob_span(CiphertextBlobHash::from_bytes([0x77; 32]), MIB, MIB, &[])
        .await
        .unwrap()
    else {
        panic!("a missing hash plans a span");
    };

    let mut gets = JoinSet::new();
    for span in good.into_iter().take(3) {
        let receiver = receiver.clone();
        let connection = connection.connection();
        gets.spawn(async move {
            receiver
                .execute_space_blob_range(connection, span.range)
                .await
        });
    }
    let receiver_bad = receiver.clone();
    let connection_bad = connection.connection();
    gets.spawn(async move {
        receiver_bad
            .execute_space_blob_range(connection_bad, bad.range)
            .await
    });

    let mut ok = 0;
    let mut failed = 0;
    while let Some(joined) = gets.join_next().await {
        match joined.unwrap() {
            Ok(()) => ok += 1,
            Err(error) => {
                eprintln!("get failed: {error:?}");
                failed += 1;
            }
        }
    }
    assert_eq!((ok, failed), (3, 1));

    // The same pooled connection carries another GET after the failure.
    assert!(connection.close_reason().is_none());
    let hub_net::SpaceBlobSpanPreparation::Remote(next) = receiver
        .prepare_space_blob_span(hash, ciphertext.len() as u64, MIB, &[])
        .await
        .unwrap()
    else {
        panic!("the fourth MiB is still missing");
    };
    receiver
        .execute_space_blob_range(connection.connection(), next.range)
        .await
        .unwrap();
    assert_eq!(pool.dial_count(), 1);

    drop(connection);
    router.shutdown().await.unwrap();
    fetcher.close().await;
    let _ = provider_store.shutdown().await;
}
