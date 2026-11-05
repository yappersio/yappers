use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_core::ids::ContentId;
use hub_net::{
    BlobStoreError, CiphertextBlobStatus, ContentPin, EndpointConfig, EndpointMode,
    FilesystemBlobStore, HubRouterBuilder, SpaceBlobFetchPreparation,
};
use iroh::{Endpoint, EndpointAddr, SecretKey, Watcher};
use iroh_blobs::provider::events::{
    EventMask, EventSender, ProviderMessage, RequestMode, ThrottleMode,
};
use tokio::io::AsyncReadExt;
use tokio::sync::oneshot;

const TEST_TIMEOUT: Duration = Duration::from_secs(30);

#[tokio::test]
async fn encrypted_blob_import_download_export_round_trip() {
    // Atomically reserve a separate root for each concurrently running fixture.
    // Keep it owned until the runner has closed its routers and stores.
    let root = tempfile::Builder::new()
        .prefix("hub-blobs-")
        .tempdir()
        .expect("create unique blob test root");
    let result = run_round_trip(root.path()).await;
    result.unwrap();
}

#[tokio::test]
async fn partial_download_survives_restart_and_resumes_from_another_provider() {
    let root = tempfile::Builder::new()
        .prefix("hub-blobs-")
        .tempdir()
        .expect("create unique blob test root");
    let result = run_restart_resume(root.path()).await;
    result.unwrap();
}

async fn run_restart_resume(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(root)?;
    let source_path = root.join("resume.source");
    let ciphertext = vec![0x5a; 8 * 1024 * 1024];
    std::fs::write(&source_path, &ciphertext)?;
    let content_id = ContentId::from_bytes([0x61; 32]);

    let first_provider_store = FilesystemBlobStore::load(root.join("provider-one")).await?;
    let first_stored = first_provider_store
        .import_pinned_ciphertext(&source_path, content_id)
        .await?;
    let second_provider_store = FilesystemBlobStore::load(root.join("provider-two")).await?;
    let second_stored = second_provider_store
        .import_pinned_ciphertext(&source_path, content_id)
        .await?;
    assert_eq!(first_stored, second_stored);

    let first_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[0x62; 32]), EndpointMode::LocalOnly)
            .bind()
            .await?;
    let (first_events, first_chunks, release_first, first_progress) = throttled_chunk_events();
    let first_router = HubRouterBuilder::new(first_endpoint)
        .accept_blob_protocol(first_provider_store.protocol_with_events(first_events))?
        .spawn()?;

    let receiver_root = root.join("receiver-resume");
    let receiver_store = FilesystemBlobStore::load(&receiver_root).await?;
    let receiver_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[0x63; 32]), EndpointMode::LocalOnly)
            .bind()
            .await?;
    let interrupted_store = receiver_store.clone();
    let interrupted_endpoint = receiver_endpoint.clone();
    let first_provider = dialable_addr(first_router.endpoint()).await?;
    let mut interrupted = tokio::spawn(async move {
        interrupted_store
            .download_ciphertext(
                &interrupted_endpoint,
                first_provider,
                content_id,
                first_stored.hash,
            )
            .await
    });
    tokio::time::timeout(TEST_TIMEOUT, async {
        tokio::select! {
            result = first_chunks => result.map_err(|_| {
                std::io::Error::other("first provider chunk gate closed")
            }),
            result = &mut interrupted => Err(std::io::Error::other(format!(
                "first download ended before chunk gate: {result:?}; root={}; provider_authorized={}; provider_allowed_chunks={}",
                root.display(),
                first_progress.authorized.load(Ordering::Acquire),
                first_progress.allowed_chunks.load(Ordering::Acquire),
            ))),
        }
    })
    .await
    .map_err(|_| std::io::Error::other("first provider chunk gate timed out"))??;
    // Keep the provider blocked after a bounded prefix until verified chunks have reached
    // the receiver. Provider progress alone does not prove durable receive-side custody.
    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            if let SpaceBlobFetchPreparation::Remote(prepared) = receiver_store
                .prepare_space_blob_fetch(first_stored.hash, first_stored.ciphertext_size)
                .await?
                && prepared
                    .intent()
                    .chunk_ranges
                    .as_slice()
                    .first()
                    .is_some_and(|range| range.start_chunk > 0)
            {
                return Ok::<_, BlobStoreError>(());
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .map_err(|_| std::io::Error::other("verified partial prefix did not reach the receiver"))??;
    interrupted.abort();
    match interrupted.await {
        Err(error) => assert!(error.is_cancelled()),
        Ok(Err(_)) => {}
        Ok(Ok(downloaded)) => panic!("interrupted download completed: {downloaded:?}"),
    }
    release_first.send(()).ok();
    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            if matches!(
                receiver_store
                    .ciphertext_status(first_stored.hash)
                    .await
                    .expect("read partial status"),
                CiphertextBlobStatus::Partial { .. }
            ) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|_| std::io::Error::other("partial blob did not become durable"))?;
    receiver_store.shutdown().await?;
    first_router.shutdown().await?;
    first_provider_store.shutdown().await?;

    let reopened = FilesystemBlobStore::load(&receiver_root).await?;
    let (reserved, until) = reopened
        .download_lease(first_stored.hash)
        .await?
        .expect("durable download intent survives restart");
    assert!(reserved >= first_stored.ciphertext_size);
    assert!(
        reopened
            .dirty_blob_page(None)
            .await?
            .0
            .contains(&first_stored.hash)
    );
    let checked = reopened.checked_ciphertext(first_stored.hash).await?;
    assert_eq!(checked.expired_partial_bytes(until - 1), None);
    let expected = match checked.status() {
        CiphertextBlobStatus::Partial { size } => size.unwrap_or(reserved),
        _ => panic!("partial download expected"),
    };
    assert_eq!(checked.expired_partial_bytes(until), Some(expected));
    drop(checked);
    assert!(matches!(
        reopened.ciphertext_status(first_stored.hash).await?,
        CiphertextBlobStatus::Partial { .. }
    ));

    let second_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[0x64; 32]), EndpointMode::LocalOnly)
            .bind()
            .await?;
    let (second_events, second_payload_bytes) = payload_meter_events();
    let second_router = HubRouterBuilder::new(second_endpoint)
        .accept_blob_protocol(second_provider_store.protocol_with_events(second_events))?
        .spawn()?;
    let downloaded = reopened
        .download_ciphertext(
            &receiver_endpoint,
            dialable_addr(second_router.endpoint()).await?,
            content_id,
            first_stored.hash,
        )
        .await?;
    let resumed_payload_bytes = second_payload_bytes.load(Ordering::Acquire);
    assert_eq!(downloaded, first_stored);
    assert!(resumed_payload_bytes > 0);
    assert!(resumed_payload_bytes < first_stored.ciphertext_size);

    let (_, mut reader) = reopened.open_verified_ciphertext(first_stored.hash).await?;
    let mut opened = Vec::new();
    reader.read_to_end(&mut opened).await?;
    assert_eq!(opened, ciphertext);

    reopened.shutdown().await?;
    receiver_endpoint.close().await;
    second_router.shutdown().await?;
    second_provider_store.shutdown().await?;
    Ok(())
}

#[derive(Default)]
struct FirstProviderProgress {
    authorized: AtomicBool,
    allowed_chunks: AtomicU64,
}

fn throttled_chunk_events() -> (
    EventSender,
    oneshot::Receiver<()>,
    oneshot::Sender<()>,
    Arc<FirstProviderProgress>,
) {
    let mask = EventMask {
        get: RequestMode::Intercept,
        throttle: ThrottleMode::Intercept,
        ..EventMask::DEFAULT
    };
    let (events, mut messages) = EventSender::channel(32, mask);
    let (chunks_tx, chunks_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let progress = Arc::new(FirstProviderProgress::default());
    let observed = Arc::clone(&progress);
    tokio::spawn(async move {
        let mut chunks_tx = Some(chunks_tx);
        let mut release_rx = Some(release_rx);
        let mut allowed_chunks = 0_u8;
        while let Some(message) = messages.recv().await {
            match message {
                ProviderMessage::GetRequestReceived(message) => {
                    if message.tx.send(Ok(())).await.is_ok() {
                        observed.authorized.store(true, Ordering::Release);
                    }
                }
                ProviderMessage::Throttle(message) => {
                    if message.tx.send(Ok(())).await.is_ok() {
                        allowed_chunks = allowed_chunks.saturating_add(1);
                        observed
                            .allowed_chunks
                            .store(u64::from(allowed_chunks), Ordering::Release);
                        if allowed_chunks == 8
                            && let Some(chunks_tx) = chunks_tx.take()
                        {
                            chunks_tx.send(()).ok();
                            if let Some(release) = release_rx.take() {
                                let _ = release.await;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    });
    (events, chunks_rx, release_tx, progress)
}

fn payload_meter_events() -> (EventSender, Arc<AtomicU64>) {
    let mask = EventMask {
        // InterceptLog's fixed 32-update try_send queue may reset a data stream when the
        // test observer is descheduled. Throttle RPCs backpressure and measure exact payload.
        get: RequestMode::Intercept,
        throttle: ThrottleMode::Intercept,
        ..EventMask::DEFAULT
    };
    let (events, mut messages) = EventSender::channel(32, mask);
    let bytes = Arc::new(AtomicU64::new(0));
    let observed = Arc::clone(&bytes);
    tokio::spawn(async move {
        while let Some(message) = messages.recv().await {
            match message {
                ProviderMessage::GetRequestReceived(message) => {
                    message.tx.send(Ok(())).await.ok();
                }
                ProviderMessage::Throttle(message) => {
                    // Deliberately slow the observer: the transfer must tolerate scheduling load.
                    tokio::time::sleep(Duration::from_millis(2)).await;
                    observed.fetch_add(message.size, Ordering::Release);
                    message.tx.send(Ok(())).await.ok();
                }
                _ => {}
            }
        }
    });
    (events, bytes)
}

async fn run_round_trip(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(root)?;
    let source_path = root.join("ciphertext.source");
    let ciphertext = b"opaque encrypted content bytes";
    std::fs::write(&source_path, ciphertext)?;

    let sender_store = FilesystemBlobStore::load(root.join("sender")).await?;
    let content_id = ContentId::from_bytes([0x41; 32]);
    let stored = sender_store
        .import_pinned_ciphertext(&source_path, content_id)
        .await?;
    assert_eq!(stored.ciphertext_size, ciphertext.len() as u64);
    let conflicting_path = root.join("ciphertext.conflict");
    std::fs::write(&conflicting_path, b"different ciphertext")?;
    assert!(matches!(
        sender_store
            .import_pinned_ciphertext(&conflicting_path, content_id)
            .await,
        Err(BlobStoreError::ContentPinConflict(id)) if id == content_id
    ));

    let sender_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[0x51; 32]), EndpointMode::LocalOnly)
            .bind()
            .await?;
    let router = HubRouterBuilder::new(sender_endpoint)
        .accept_blob_protocol(sender_store.protocol())?
        .spawn()?;

    let receiver_store = FilesystemBlobStore::load(root.join("receiver")).await?;
    let receiver_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[0x52; 32]), EndpointMode::LocalOnly)
            .bind()
            .await?;
    let downloaded = receiver_store
        .download_ciphertext(
            &receiver_endpoint,
            dialable_addr(router.endpoint()).await?,
            content_id,
            stored.hash,
        )
        .await?;
    assert_eq!(downloaded, stored);

    let (opened, mut reader) = receiver_store.open_verified_ciphertext(stored.hash).await?;
    let mut opened_ciphertext = Vec::new();
    reader.read_to_end(&mut opened_ciphertext).await?;
    assert_eq!(opened, stored);
    assert_eq!(opened_ciphertext, ciphertext);

    let orphan_id = ContentId::from_bytes([0x42; 32]);
    let orphan = receiver_store
        .import_pinned_ciphertext(&source_path, orphan_id)
        .await?;
    let pins = receiver_store.list_content_pins().await?;
    assert_eq!(pins.len(), 2);
    assert!(pins.contains(&ContentPin {
        content_id,
        hash: stored.hash,
    }));
    assert!(matches!(
        receiver_store
            .remove_content_pin_if_hash(ContentPin {
                content_id: orphan_id,
                hash: hub_core::ids::CiphertextBlobHash::from_bytes([0xff; 32]),
            })
            .await,
        Err(BlobStoreError::ContentPinChanged(id)) if id == orphan_id
    ));
    assert!(
        receiver_store
            .remove_content_pin_if_hash(ContentPin {
                content_id: orphan_id,
                hash: orphan.hash,
            })
            .await?
    );
    assert_eq!(receiver_store.list_content_pins().await?.len(), 1);

    let exported_path = root.join("ciphertext.exported");
    let exported_size = receiver_store
        .export_ciphertext(stored.hash, &exported_path)
        .await?;
    assert_eq!(exported_size, ciphertext.len() as u64);
    assert_eq!(std::fs::read(exported_path)?, ciphertext);
    assert!(receiver_store.unpin(content_id).await?);

    receiver_store.shutdown().await?;
    receiver_endpoint.close().await;
    router.shutdown().await?;
    sender_store.shutdown().await?;
    Ok(())
}

/// A provider that takes a fetch's connection and GET and never answers.
#[derive(Debug)]
struct NeverSends;

impl iroh::protocol::ProtocolHandler for NeverSends {
    async fn accept(
        &self,
        _connection: iroh::endpoint::Connection,
    ) -> Result<(), iroh::protocol::AcceptError> {
        std::future::pending().await
    }
}

/// A fetch whose provider never sends ends with the idle-deadline error the
/// app reports as a failed transfer, instead of holding the store's share of
/// its operations for good; and while it stalls, the same store still
/// installs another fetched file's pin, which a stalled transfer used to
/// hold up behind the exclusive store lock.
#[tokio::test]
async fn a_fetch_from_a_provider_that_never_sends_ends_with_the_idle_timeout() {
    let root = tempfile::Builder::new()
        .prefix("hub-blobs-")
        .tempdir()
        .expect("create unique blob test root");
    let store = FilesystemBlobStore::load(root.path().join("fetcher"))
        .await
        .unwrap();
    let staged = root.path().join("fetched.bin");
    std::fs::write(&staged, [0x72; 4 * 1024]).unwrap();
    let fetched = store
        .import_pinned_ciphertext(&staged, ContentId::from_bytes([0x73; 32]))
        .await
        .unwrap();
    let SpaceBlobFetchPreparation::Local(verified) = store
        .prepare_space_blob_fetch(fetched.hash, fetched.ciphertext_size)
        .await
        .unwrap()
    else {
        panic!("an imported blob is complete locally");
    };

    let silent = EndpointConfig::new(SecretKey::from_bytes(&[0x74; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let silent = iroh::protocol::Router::builder(silent)
        .accept(iroh_blobs::ALPN, NeverSends)
        .spawn();
    let silent_addr = dialable_addr(silent.endpoint()).await.unwrap();
    let fetcher = EndpointConfig::new(SecretKey::from_bytes(&[0x75; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let SpaceBlobFetchPreparation::Remote(prepared) = store
        .prepare_space_blob_fetch(
            hub_core::ids::CiphertextBlobHash::from_bytes([0x76; 32]),
            64 * 1024,
        )
        .await
        .unwrap()
    else {
        panic!("an unknown blob is fetched");
    };
    let connection =
        tokio::time::timeout(TEST_TIMEOUT, fetcher.connect(silent_addr, iroh_blobs::ALPN))
            .await
            .expect("connect deadline")
            .expect("connect to the silent provider");
    let started = tokio::time::Instant::now();
    let stalled_store = store.clone();
    let stalled = tokio::spawn(async move {
        stalled_store
            .execute_space_blob_fetch(connection, prepared)
            .await
    });
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(!stalled.is_finished(), "the provider never answers");

    let installed = tokio::time::timeout(
        Duration::from_secs(5),
        store.install_verified_content_pin(&verified, ContentId::from_bytes([0x77; 32])),
    )
    .await
    .expect("a pin install must not wait for a stalled fetch")
    .unwrap();
    assert!(installed);
    assert!(
        !stalled.is_finished(),
        "the install ran while the fetch stalled"
    );

    let error = tokio::time::timeout(hub_net::SPACE_BLOB_GET_IDLE_TIMEOUT + TEST_TIMEOUT, stalled)
        .await
        .expect("a stalled fetch must end at its idle deadline")
        .unwrap()
        .expect_err("nothing was sent");
    assert!(
        matches!(error, BlobStoreError::SpaceBlobFetchIdleTimeout),
        "got {error:?}"
    );
    assert!(started.elapsed() >= hub_net::SPACE_BLOB_GET_IDLE_TIMEOUT);

    fetcher.close().await;
    silent.shutdown().await.unwrap();
    store.shutdown().await.unwrap();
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
