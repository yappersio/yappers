//! SW-22 (the AS-2 fault schedule's kill during an upload): content storage
//! that does not open, or opens on what a crash left, never keeps the
//! network from running.

use std::time::Duration;

use hub_core::ids::ContentId;

use hub_net::ContentPin;
use hub_store::{ContentPinOwnerId, ContentPinReason, ContentPinReference};

use super::{CONTENT_BLOB_DIRECTORY, DesktopNetworkConfig, DesktopState, NetworkStatus};

const START_WAIT: Duration = Duration::from_secs(60);

async fn assert_network_runs(state: &DesktopState) {
    tokio::time::timeout(START_WAIT, state.start_network())
        .await
        .expect("the network start must end");
    assert_eq!(
        state.network_condition().status,
        NetworkStatus::Ready,
        "failure: {:?}",
        state.network_failure_code()
    );
    assert!(state.network.lock().await.is_running());
}

#[tokio::test]
async fn a_content_storage_failure_leaves_the_network_running() {
    let directory = tempfile::tempdir().unwrap();
    {
        let state = DesktopState::open_with_network(
            Some(directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap();
        state.create_account().await.unwrap();
    }
    let root = directory.path().join(CONTENT_BLOB_DIRECTORY);
    if root.is_dir() {
        std::fs::remove_dir_all(&root).unwrap();
    }
    std::fs::write(&root, b"not a directory").unwrap();

    let state = DesktopState::open_with_network(
        Some(directory.path()),
        Some(DesktopNetworkConfig::local()),
    )
    .unwrap();
    assert_network_runs(&state).await;
    assert!(state.snapshot().unwrap().backend.content_storage_degraded);
    assert!(state.content_blobs.lock().await.is_none());
}

/// Once the content storage that failed opens (its directory is usable
/// again), the background retry opens it and the network, started without
/// it, restarts to serve content.
#[tokio::test]
async fn content_storage_that_opens_later_joins_the_running_network() {
    let directory = tempfile::tempdir().unwrap();
    {
        let state = DesktopState::open_with_network(
            Some(directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap();
        state.create_account().await.unwrap();
    }
    let root = directory.path().join(CONTENT_BLOB_DIRECTORY);
    if root.is_dir() {
        std::fs::remove_dir_all(&root).unwrap();
    }
    std::fs::write(&root, b"not a directory").unwrap();
    let state = DesktopState::open_with_network(
        Some(directory.path()),
        Some(DesktopNetworkConfig::local()),
    )
    .unwrap();
    assert_network_runs(&state).await;
    assert!(state.network.lock().await.runs_without_content());

    std::fs::remove_file(&root).unwrap();
    let mut revisions = Vec::new();
    tokio::time::timeout(
        START_WAIT,
        state.keep_opening_content_storage(|revision| revisions.push(revision)),
    )
    .await
    .expect("content storage must open once its directory is usable");
    assert!(state.content_blobs.lock().await.is_some());
    assert!(!state.snapshot().unwrap().backend.content_storage_degraded);
    assert!(state.network.lock().await.is_running());
    assert!(!state.network.lock().await.runs_without_content());
    assert!(!revisions.is_empty());
}

/// D4: one app run's corruption-class failures keep the store; a failure in a second app run
/// moves its folder aside and opens an empty one, and reconciliation then drops pins with no
/// blob behind them.
#[tokio::test]
async fn a_corrupt_content_store_moves_aside_on_a_later_run_and_starts_empty() {
    let directory = tempfile::tempdir().unwrap();
    {
        let state = DesktopState::open_with_network(
            Some(directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap();
        state.create_account().await.unwrap();
    }
    let root = directory.path().join(CONTENT_BLOB_DIRECTORY);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("pin-journal-v1.redb"), b"not a redb journal").unwrap();

    let state = DesktopState::open_with_network(
        Some(directory.path()),
        Some(DesktopNetworkConfig::local()),
    )
    .unwrap();
    // Two failures in this app run never move the folder: the same damage on every retry is not
    // yet a reason to throw the content away.
    for _ in 0..2 {
        assert!(state.initialize_content_storage().await.is_err());
        assert!(state.content_blobs.lock().await.is_none());
    }
    let mut retry = super::read_content_store_retry(directory.path()).expect("the retry record");
    retry.runs.insert(7); // a second app run
    super::write_content_store_retry(directory.path(), &retry).unwrap();
    state
        .initialize_content_storage()
        .await
        .expect("a second app run's failure moves the folder aside and opens an empty one");
    assert!(state.content_blobs.lock().await.is_some());
    assert!(
        std::fs::read_dir(directory.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with("content-blobs.moved-")),
        "the damaged content store was moved aside"
    );
    assert!(
        super::read_content_store_retry(directory.path()).is_none(),
        "the fresh store clears the corruption record"
    );
}

/// A pin record whose blob-store pin a crash lost (the blob is complete)
/// is pinned again at the next start, and the network starts.
#[tokio::test]
async fn a_pin_record_without_its_blob_store_pin_is_repaired_and_the_network_starts() {
    let directory = tempfile::tempdir().unwrap();
    let content_id = ContentId::from_bytes([61; 32]);
    let stored = {
        let state = DesktopState::open_with_network(
            Some(directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap();
        state.create_account().await.unwrap();
        state.initialize_content_storage().await.unwrap();
        // Assemble the interrupted write without the live repair worker racing the fault.
        if let Some(runtime) = state.content_reconciliation.lock().await.take() {
            runtime.shutdown().await.unwrap();
        }

        let source = directory.path().join("upload.bin");
        std::fs::write(&source, [62_u8; 4096]).unwrap();
        let blobs = state.content_blobs.lock().await.clone().unwrap();
        let stored = blobs
            .import_pinned_ciphertext(&source, content_id)
            .await
            .unwrap();
        state
            .app
            .store()
            .content_pins()
            .add_reference(
                content_id,
                stored.hash,
                stored.ciphertext_size,
                ContentPinReference {
                    owner_id: ContentPinOwnerId::from_bytes([63; 16]),
                    reason: ContentPinReason::User,
                    created_at_ms: 1,
                    expires_at_ms: None,
                    retain_until_ms: 1,
                },
                1,
            )
            .unwrap();
        // The crash: the blob store lost its pin, the record stayed.
        assert!(blobs.unpin(content_id).await.unwrap());
        state.shutdown_content_storage().await.unwrap();
        stored
    };

    let state = DesktopState::open_with_network(
        Some(directory.path()),
        Some(DesktopNetworkConfig::local()),
    )
    .unwrap();
    assert_network_runs(&state).await;
    assert!(!state.snapshot().unwrap().backend.content_storage_degraded);
    let blobs = state.content_blobs.lock().await.clone().unwrap();
    // Messaging is ready independently of the background check for this particular file.
    tokio::time::timeout(START_WAIT, async {
        loop {
            let record = state
                .app
                .store()
                .content_pins()
                .get(content_id)
                .unwrap()
                .unwrap();
            if state
                .app
                .store()
                .content_pins()
                .content_pin_verified(&record)
                .unwrap()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        blobs.list_content_pins().await.unwrap(),
        vec![ContentPin {
            content_id,
            hash: stored.hash
        }]
    );
    assert!(
        state
            .app
            .store()
            .content_pins()
            .get(content_id)
            .unwrap()
            .unwrap()
            .has_live_reference(2)
    );
}

#[tokio::test]
async fn network_initialization_does_not_wait_for_a_slow_pin_audit() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(
        Some(directory.path()),
        Some(DesktopNetworkConfig::local()),
    )
    .unwrap();
    state.create_account().await.unwrap();
    if let Some(runtime) = state.content_reconciliation.lock().await.take() {
        runtime.shutdown().await.unwrap();
    }
    let existing = state.content_blobs.lock().await.as_ref().cloned();
    let blobs = match existing {
        Some(blobs) => blobs,
        None => hub_net::FilesystemBlobStore::load_with_key(
            directory.path().join(CONTENT_BLOB_DIRECTORY),
            state.app.store().data_key(),
        )
        .await
        .unwrap(),
    };
    let source = directory.path().join("pin-audit-ciphertext");
    std::fs::write(&source, [41; 128]).unwrap();
    let content = ContentId::from_bytes([42; 32]);
    let stored = blobs
        .import_pinned_ciphertext(&source, content)
        .await
        .unwrap();
    blobs.unpin(content).await.unwrap();
    let now = super::now_ms();
    let record = state
        .app
        .store()
        .content_pins()
        .add_reference(
            content,
            stored.hash,
            stored.ciphertext_size,
            ContentPinReference {
                owner_id: ContentPinOwnerId::from_bytes([43; 16]),
                reason: ContentPinReason::User,
                created_at_ms: now,
                expires_at_ms: None,
                retain_until_ms: now,
            },
            now,
        )
        .unwrap();
    blobs.set_reconciliation_status_delay_for_test(4_000);
    blobs.take_reconciliation_metrics();
    state
        .network
        .lock()
        .await
        .install_content_runtime(hub_app::AccountContentRuntimeConfig::new(
            blobs.clone(),
            state.content_resource_signals.subscribe(),
        ));
    state
        .network_content_installed
        .store(true, std::sync::atomic::Ordering::Release);
    *state.content_blobs.lock().await = Some(blobs.clone());
    let report = tokio::time::timeout(Duration::from_secs(2), state.initialize_content_storage())
        .await
        .expect("startup waited for a file status audit")
        .unwrap();
    assert_eq!(
        report.content_pins.repinned, 0,
        "startup must hand the work to the background worker"
    );
    assert!(
        !state
            .app
            .store()
            .content_pins()
            .content_pin_verified(&record)
            .unwrap()
    );
    assert_network_runs(&state).await;
    blobs.set_reconciliation_status_delay_for_test(0);
    tokio::time::timeout(START_WAIT, async {
        loop {
            if state
                .app
                .store()
                .content_pins()
                .content_pin_verified(&record)
                .unwrap()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        blobs.content_pin(content).await.unwrap(),
        Some(ContentPin {
            content_id: content,
            hash: stored.hash
        })
    );
    let _ = state.shutdown_network().await;
    state.shutdown_content_storage().await.unwrap();
}

/// SD-1: files held before a move-aside do not stay marked held without bytes.
#[tokio::test]
async fn files_held_before_a_move_aside_do_not_stay_marked_held_without_bytes() {
    use hub_store::{PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind};
    let directory = tempfile::tempdir().unwrap();
    let dm_content = ContentId::from_bytes([71; 32]);
    let space_content = ContentId::from_bytes([72; 32]);
    let (dm, space) = {
        let state = DesktopState::open_with_network(
            Some(directory.path()),
            Some(DesktopNetworkConfig::local()),
        )
        .unwrap();
        state.create_account().await.unwrap();
        state.initialize_content_storage().await.unwrap();
        let blobs = state.content_blobs.lock().await.clone().unwrap();

        let source = directory.path().join("dm.bin");
        std::fs::write(&source, [73_u8; 40_000]).unwrap();
        let dm = blobs
            .import_pinned_ciphertext(&source, dm_content)
            .await
            .unwrap();
        state
            .app
            .store()
            .content_pins()
            .add_reference(
                dm_content,
                dm.hash,
                dm.ciphertext_size,
                ContentPinReference {
                    owner_id: ContentPinOwnerId::from_bytes([74; 16]),
                    reason: ContentPinReason::User,
                    created_at_ms: 1,
                    expires_at_ms: None,
                    retain_until_ms: 1,
                },
                1,
            )
            .unwrap();

        let bytes = [75_u8; 40_000];
        let source = directory.path().join("space.bin");
        std::fs::write(&source, bytes).unwrap();
        let hash = hub_core::ids::CiphertextBlobHash::from_bytes(*blake3::hash(&bytes).as_bytes());
        let space = blobs
            .import_pinned_scoped_attachment_ciphertext(
                &source,
                space_content,
                hash,
                bytes.len() as u64,
            )
            .await
            .unwrap();
        state
            .app
            .store()
            .physical_blobs()
            .add_owner(
                PhysicalBlobKey::from_bytes(*space.hash.as_bytes()),
                space.ciphertext_size,
                PhysicalBlobOwner {
                    kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(space_content),
                },
                1,
            )
            .unwrap();

        state.app.wake_content_reconciliation();
        tokio::time::timeout(START_WAIT, async {
            loop {
                let record = state
                    .app
                    .store()
                    .content_pins()
                    .get(dm_content)
                    .unwrap()
                    .unwrap();
                if state
                    .app
                    .store()
                    .content_pins()
                    .content_pin_verified(&record)
                    .unwrap()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        state.shutdown_content_storage().await.unwrap();
        (dm, space)
    };

    let root = directory.path().join(CONTENT_BLOB_DIRECTORY);
    std::fs::write(root.join("pin-journal-v1.redb"), b"not a redb journal").unwrap();
    let state = DesktopState::open_with_network(
        Some(directory.path()),
        Some(DesktopNetworkConfig::local()),
    )
    .unwrap();
    assert!(state.initialize_content_storage().await.is_err());
    let mut retry = super::read_content_store_retry(directory.path()).unwrap();
    retry.runs.insert(7);
    super::write_content_store_retry(directory.path(), &retry).unwrap();
    state.initialize_content_storage().await.unwrap();
    let blobs = state.content_blobs.lock().await.clone().unwrap();
    let drained = tokio::time::timeout(START_WAIT, async {
        while state
            .app
            .store()
            .content_pins()
            .reconciliation_pending()
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        drained.is_ok(),
        "reconciliation never drained: audit {:?}, space held {:?}, dm pin {:?}",
        state.app.store().content_pins().content_pin_audit_cursor(),
        state
            .app
            .store()
            .physical_blobs()
            .is_held(PhysicalBlobKey::from_bytes(*space.hash.as_bytes())),
        state.app.store().content_pins().get(dm_content),
    );
    tokio::time::sleep(Duration::from_millis(500)).await;

    for hash in [dm.hash, space.hash] {
        assert_eq!(
            blobs.ciphertext_status(hash).await.unwrap(),
            hub_net::CiphertextBlobStatus::Missing
        );
    }
    assert!(
        !state
            .app
            .store()
            .physical_blobs()
            .is_held(PhysicalBlobKey::from_bytes(*space.hash.as_bytes()))
            .unwrap(),
        "a Space file with no bytes behind still reads Available and refuses a fetch"
    );
    let record = state
        .app
        .store()
        .content_pins()
        .get(dm_content)
        .unwrap()
        .unwrap();
    assert!(
        !(record.has_live_reference(2)
            && state
                .app
                .store()
                .content_pins()
                .content_pin_verified(&record)
                .unwrap()),
        "a DM file with no bytes behind still reads as held and refuses a fetch"
    );
}
