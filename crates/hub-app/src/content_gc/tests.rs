use hub_core::ids::{CiphertextBlobHash, ContentId};
use hub_net::{CiphertextBlobStatus, ContentPin, FilesystemBlobStore, PhysicalBlobHash};
use hub_store::{
    CONTENT_GC_GRACE_MS, ContentPinOwnerId, ContentPinReason, ContentPinReference,
    PhysicalBlobGcClaim, PhysicalBlobGcClaimToken, PhysicalBlobKey, PhysicalBlobTag,
};

use super::*;

const NOW_MS: u64 = 1_784_067_201_000;

#[test]
fn recovery_claim_batches_are_bounded_and_rotate_after_cursor() {
    let claims = (1_u8..=10)
        .map(|marker| PhysicalBlobGcClaim {
            key: PhysicalBlobKey::from_bytes([marker; 32]),
            token: PhysicalBlobGcClaimToken::from_bytes([marker; 16]),
            record_revision: 1,
            exact_bytes: 1,
            claimed_at_ms: NOW_MS,
            expected_tags: Vec::new(),
        })
        .collect::<Vec<_>>();

    let first = recovery_claim_batch(claims.clone(), None);
    assert_eq!(first.len(), MAX_CONTENT_GC_RECOVERY_BATCH);
    assert_eq!(first[0].key, PhysicalBlobKey::from_bytes([1; 32]));
    assert_eq!(first[7].key, PhysicalBlobKey::from_bytes([8; 32]));

    let next = recovery_claim_batch(claims, Some(PhysicalBlobKey::from_bytes([8; 32])));
    assert_eq!(next[0].key, PhysicalBlobKey::from_bytes([9; 32]));
    assert_eq!(next[1].key, PhysicalBlobKey::from_bytes([10; 32]));
    assert_eq!(next[2].key, PhysicalBlobKey::from_bytes([1; 32]));

    let claims = (1_u16..=300)
        .map(|marker| {
            let mut key = [0_u8; 32];
            key[..2].copy_from_slice(&marker.to_be_bytes());
            PhysicalBlobGcClaim {
                key: PhysicalBlobKey::from_bytes(key),
                token: PhysicalBlobGcClaimToken::from_bytes([1; 16]),
                record_revision: 1,
                exact_bytes: 1,
                claimed_at_ms: NOW_MS,
                expected_tags: Vec::new(),
            }
        })
        .collect::<Vec<_>>();
    let mut cursor = [0_u8; 32];
    cursor[..2].copy_from_slice(&260_u16.to_be_bytes());
    let next = recovery_claim_batch(claims, Some(PhysicalBlobKey::from_bytes(cursor)));
    let mut expected = [0_u8; 32];
    expected[..2].copy_from_slice(&261_u16.to_be_bytes());
    assert_eq!(next[0].key, PhysicalBlobKey::from_bytes(expected));
}

/// App-content #8: a pass skips a blob whose own pins conflict and goes on with the next one;
/// content in use or another collection running holds the whole store and stops it.
#[test]
fn only_a_blob_s_own_pin_conflicts_are_skipped_within_a_pass() {
    let error = |inner| ContentGcError::BlobStore(inner);
    assert!(
        error(hub_net::BlobStoreError::ContentPinChanged(
            ContentId::from_bytes([1; 32])
        ))
        .concerns_one_blob()
    );
    assert!(error(hub_net::BlobStoreError::PhysicalPinSetIncomplete).concerns_one_blob());
    assert!(error(hub_net::BlobStoreError::GcTargetStillPresent).concerns_one_blob());
    assert!(!error(hub_net::BlobStoreError::GcContentInUse).concerns_one_blob());
    assert!(!error(hub_net::BlobStoreError::GcBusy).concerns_one_blob());
    assert!(!ContentGcError::StateUnavailable.concerns_one_blob());
}

#[test]
fn only_proven_physical_preflight_or_retry_errors_are_nonterminal() {
    for error in [
        hub_net::BlobStoreError::ContentPinChanged(ContentId::from_bytes([24; 32])),
        hub_net::BlobStoreError::PhysicalPinSetIncomplete,
        hub_net::BlobStoreError::GcBusy,
        hub_net::BlobStoreError::GcContentInUse,
        hub_net::BlobStoreError::GcTargetStillPresent,
    ] {
        assert!(!ContentGcError::BlobStore(error).is_terminal());
    }
    assert!(
        ContentGcError::BlobStore(hub_net::BlobStoreError::GcContentInUse).is_deferred_by_use()
    );
    assert!(!ContentGcError::BlobStore(hub_net::BlobStoreError::GcBusy).is_deferred_by_use());
    assert!(ContentGcError::BlobStore(hub_net::BlobStoreError::GcPoisoned).is_terminal());
    assert!(
        ContentGcError::ContentPin(hub_store::ContentPinStoreError::GcClaimMismatch).is_terminal()
    );
}

#[tokio::test]
async fn collection_removes_every_content_alias_and_durable_metadata() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(&directory.path().join("app"))).unwrap();
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let source = directory.path().join("shared.bin");
    std::fs::write(&source, [2; 32]).unwrap();
    let first_id = ContentId::from_bytes([1; 32]);
    let second_id = ContentId::from_bytes([2; 32]);
    let (hash, first_eligible) =
        add_eligible_content_from_source(&app, &blobs, &source, first_id, 3).await;
    let (second_hash, second_eligible) =
        add_eligible_content_from_source(&app, &blobs, &source, second_id, 4).await;
    assert_eq!(hash, second_hash);
    let eligible_at_ms = first_eligible.max(second_eligible);

    let report = collect_next_content_gc_with_token(
        &app,
        &blobs,
        eligible_at_ms,
        PhysicalBlobGcClaimToken::from_bytes([5; 16]),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(report.key, PhysicalBlobKey::from_bytes(*hash.as_bytes()));
    assert_eq!(
        report.expected_tags,
        vec![
            PhysicalBlobTag::Content(first_id),
            PhysicalBlobTag::Content(second_id),
        ]
    );
    assert!(!report.recovered_claim);
    assert_eq!(
        blobs.ciphertext_status(hash).await.unwrap(),
        CiphertextBlobStatus::Missing
    );
    assert!(app.store().content_pins().get(first_id).unwrap().is_none());
    assert!(app.store().content_pins().get(second_id).unwrap().is_none());
    assert!(app.store().physical_blobs().claims(1).unwrap().is_empty());
    blobs.shutdown().await.unwrap();
}

#[tokio::test]
async fn restart_recovers_after_tags_and_blob_are_already_removed() {
    let directory = tempfile::tempdir().unwrap();
    let content_id = ContentId::from_bytes([6; 32]);
    let (app, blobs, hash, eligible_at_ms) = eligible_content(&directory, content_id, 7).await;
    let claim = claim_physical(
        &app,
        &blobs,
        hash,
        eligible_at_ms,
        PhysicalBlobGcClaimToken::from_bytes([8; 16]),
    )
    .await;
    let collection = blobs
        .collect_exact_physical_blob(
            PhysicalBlobHash::from_bytes(*claim.key.as_bytes()),
            claim.expected_tags.iter().copied().map(net_pin).collect(),
        )
        .await
        .unwrap();
    drop(collection);
    blobs.shutdown().await.unwrap();
    drop(blobs);
    drop(app);

    let reopened_app = HubApp::open(Some(&directory.path().join("app"))).unwrap();
    let reopened_blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let reports = recover_content_gc_claims(&reopened_app, &reopened_blobs, eligible_at_ms)
        .await
        .unwrap();

    assert!(reports.failures.is_empty());
    assert_eq!(reports.completed.len(), 1);
    assert!(reports.completed[0].recovered_claim);
    assert_eq!(reports.completed[0].key, claim.key);
    assert_eq!(
        reopened_blobs.ciphertext_status(hash).await.unwrap(),
        CiphertextBlobStatus::Missing
    );
    assert!(
        reopened_app
            .store()
            .physical_blobs()
            .claims(1)
            .unwrap()
            .is_empty()
    );
    reopened_blobs.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancellation_after_physical_claim_is_recoverable() {
    let directory = tempfile::tempdir().unwrap();
    let content_id = ContentId::from_bytes([9; 32]);
    let (app, blobs, hash, eligible_at_ms) = eligible_content(&directory, content_id, 10).await;
    let lease = blobs.acquire_ciphertext_lease(hash).await.unwrap();

    // The lease holds the collection back after its claim. It is cancelled there, once the
    // claim is durable and before the collection gives way to the lease.
    let mut collection = Box::pin(collect_next_content_gc_with_token(
        &app,
        &blobs,
        eligible_at_ms,
        PhysicalBlobGcClaimToken::from_bytes([11; 16]),
    ));
    let claimed = async {
        while app.store().physical_blobs().claims(1).unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        biased;
        () = claimed => {}
        result = &mut collection => panic!("the lease holds the collection back: {result:?}"),
    }
    drop(collection);
    assert_eq!(app.store().physical_blobs().claims(1).unwrap().len(), 1);
    drop(lease);

    let reports = recover_content_gc_claims(&app, &blobs, eligible_at_ms)
        .await
        .unwrap();
    assert!(reports.failures.is_empty());
    assert_eq!(reports.completed.len(), 1);
    assert!(reports.completed[0].recovered_claim);
    assert_eq!(
        blobs.ciphertext_status(hash).await.unwrap(),
        CiphertextBlobStatus::Missing
    );
    blobs.shutdown().await.unwrap();
}

/// A collection never queues for the store's exclusive access behind a serve (a queued writer
/// would hold every later read behind that serve); it gives way, releases its claim, and the
/// blob is collected on a later pass.
#[tokio::test]
async fn a_collection_gives_way_to_a_serve_and_runs_on_a_later_pass() {
    let directory = tempfile::tempdir().unwrap();
    let content_id = ContentId::from_bytes([30; 32]);
    let (app, blobs, hash, eligible_at_ms) = eligible_content(&directory, content_id, 31).await;
    let lease = blobs.acquire_ciphertext_lease(hash).await.unwrap();

    let error = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        collect_next_content_gc(&app, &blobs, eligible_at_ms),
    )
    .await
    .expect("a collection waits a bounded time for content in use")
    .expect_err("the blob is being served");
    assert!(error.is_deferred_by_use(), "{error:?}");
    assert!(!error.is_terminal());
    assert!(app.store().physical_blobs().claims(1).unwrap().is_empty());
    assert_eq!(
        blobs.ciphertext_status(hash).await.unwrap(),
        CiphertextBlobStatus::Complete { size: 32 }
    );

    drop(lease);
    collect_next_content_gc(&app, &blobs, eligible_at_ms)
        .await
        .unwrap()
        .expect("the next pass collects it");
    assert_eq!(
        blobs.ciphertext_status(hash).await.unwrap(),
        CiphertextBlobStatus::Missing
    );
    blobs.shutdown().await.unwrap();
}

#[tokio::test]
async fn recovery_releases_preflight_mismatch_and_continues_with_clock_rollback() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(&directory.path().join("app"))).unwrap();
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let first_id = ContentId::from_bytes([12; 32]);
    let second_id = ContentId::from_bytes([13; 32]);
    let (first_hash, first_eligible) =
        add_eligible_content(&app, &blobs, &directory, first_id, 14).await;
    let (second_hash, second_eligible) =
        add_eligible_content(&app, &blobs, &directory, second_id, 15).await;
    let claimed_at_ms = first_eligible.max(second_eligible) + 100;
    let first_claim = claim_physical(
        &app,
        &blobs,
        first_hash,
        claimed_at_ms,
        PhysicalBlobGcClaimToken::from_bytes([16; 16]),
    )
    .await;
    let second_claim = claim_physical(
        &app,
        &blobs,
        second_hash,
        claimed_at_ms,
        PhysicalBlobGcClaimToken::from_bytes([17; 16]),
    )
    .await;

    assert!(
        blobs
            .remove_content_pin_if_hash(ContentPin {
                content_id: first_id,
                hash: first_hash,
            })
            .await
            .unwrap()
    );
    let replacement = directory.path().join("replacement.bin");
    std::fs::write(&replacement, [18; 32]).unwrap();
    blobs
        .import_pinned_ciphertext(&replacement, first_id)
        .await
        .unwrap();

    let report = recover_content_gc_claims(&app, &blobs, first_eligible)
        .await
        .unwrap();

    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].key, first_claim.key);
    assert_eq!(report.completed.len(), 1);
    assert_eq!(report.completed[0].key, second_claim.key);
    assert!(app.store().physical_blobs().claims(8).unwrap().is_empty());
    assert!(app.store().content_pins().get(first_id).unwrap().is_some());
    assert!(app.store().content_pins().get(second_id).unwrap().is_none());
    blobs.shutdown().await.unwrap();
}

/// BE-02: a collection's store work runs off the async runtime's worker (`run_store_work`). On a
/// one-worker runtime, while the collection waits for the store's writer, which another thread
/// holds, a task on that worker still runs: here the very task that lets the writer go.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_collection_waiting_on_the_store_leaves_the_worker_to_other_tasks() {
    let directory = tempfile::tempdir().unwrap();
    let content_id = ContentId::from_bytes([40; 32]);
    let (app, blobs, hash, eligible_at_ms) = eligible_content(&directory, content_id, 41).await;
    let app = std::sync::Arc::new(app);
    let (held_send, held) = std::sync::mpsc::channel();
    let (release, release_receive) = std::sync::mpsc::channel();
    let holder = {
        let app = std::sync::Arc::clone(&app);
        std::thread::spawn(move || {
            app.store()
                .hold_writer_until(&held_send, &release_receive)
                .unwrap();
        })
    };
    tokio::task::spawn_blocking(move || held.recv().expect("the writer is held"))
        .await
        .unwrap();
    let (started, collection_started) = tokio::sync::oneshot::channel();
    let collection = tokio::spawn({
        let app = std::sync::Arc::clone(&app);
        let blobs = blobs.clone();
        async move {
            started.send(()).unwrap();
            collect_next_content_gc(&app, &blobs, eligible_at_ms).await
        }
    });
    collection_started.await.unwrap();
    let released = tokio::spawn(async move {
        release
            .send(())
            .expect("another task releases the writer before its hold expires");
    });
    tokio::task::spawn_blocking(move || holder.join().unwrap())
        .await
        .unwrap();
    released.await.unwrap();
    let report = collection
        .await
        .unwrap()
        .unwrap()
        .expect("the collection goes on once the writer is free");
    assert_eq!(report.key, PhysicalBlobKey::from_bytes(*hash.as_bytes()));
    blobs.shutdown().await.unwrap();
}

/// BE-02: one collection pass refreshes eligibility once and collects up to its limit, each blob
/// under its own hold of the blob barrier; the next pass collects the rest.
#[tokio::test]
async fn a_collection_pass_collects_up_to_its_limit_and_the_next_one_the_rest() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(&directory.path().join("app"))).unwrap();
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let mut eligible_at_ms = 0;
    let mut hashes = Vec::new();
    for marker in 50..53 {
        let (hash, eligible) = add_eligible_content(
            &app,
            &blobs,
            &directory,
            ContentId::from_bytes([marker; 32]),
            marker,
        )
        .await;
        eligible_at_ms = eligible_at_ms.max(eligible);
        hashes.push(hash);
    }

    let first = collect_content_gc_pass(&app, &blobs, eligible_at_ms, 2).await;
    assert!(first.stopped.is_none(), "{:?}", first.stopped);
    assert_eq!(first.completed.len(), 2);
    let second = collect_content_gc_pass(&app, &blobs, eligible_at_ms, 2).await;
    assert!(second.stopped.is_none(), "{:?}", second.stopped);
    assert_eq!(second.completed.len(), 1);
    for hash in hashes {
        assert_eq!(
            blobs.ciphertext_status(hash).await.unwrap(),
            CiphertextBlobStatus::Missing
        );
    }
    assert!(
        collect_content_gc_pass(&app, &blobs, eligible_at_ms, 2)
            .await
            .completed
            .is_empty()
    );
    blobs.shutdown().await.unwrap();
}

async fn claim_physical(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    hash: CiphertextBlobHash,
    now_ms: u64,
    token: PhysicalBlobGcClaimToken,
) -> PhysicalBlobGcClaim {
    let key = PhysicalBlobKey::from_bytes(*hash.as_bytes());
    let candidate = app
        .store()
        .physical_blobs()
        .candidates(now_ms, 8)
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.key == key)
        .unwrap();
    let expected_tags = blobs
        .physical_pins_for_hash(PhysicalBlobHash::from_bytes(*key.as_bytes()))
        .await
        .unwrap()
        .into_iter()
        .map(store_tag)
        .collect();
    app.store()
        .content_gc()
        .claim_physical_blob(
            key,
            candidate.exact_bytes,
            candidate.revision,
            token,
            expected_tags,
            now_ms,
        )
        .unwrap()
        .0
}

async fn eligible_content(
    directory: &tempfile::TempDir,
    content_id: ContentId,
    marker: u8,
) -> (HubApp, FilesystemBlobStore, CiphertextBlobHash, u64) {
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let app = HubApp::open(Some(&directory.path().join("app"))).unwrap();
    let (hash, eligible_at_ms) =
        add_eligible_content(&app, &blobs, directory, content_id, marker).await;
    (app, blobs, hash, eligible_at_ms)
}

async fn add_eligible_content(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    directory: &tempfile::TempDir,
    content_id: ContentId,
    marker: u8,
) -> (CiphertextBlobHash, u64) {
    let source = directory.path().join(format!("source-{marker}.bin"));
    std::fs::write(&source, [marker; 32]).unwrap();
    add_eligible_content_from_source(app, blobs, &source, content_id, marker).await
}

async fn add_eligible_content_from_source(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    source: &std::path::Path,
    content_id: ContentId,
    marker: u8,
) -> (CiphertextBlobHash, u64) {
    let stored = blobs
        .import_pinned_ciphertext(source, content_id)
        .await
        .unwrap();
    let reference = ContentPinReference {
        owner_id: ContentPinOwnerId::from_bytes([marker; 16]),
        reason: ContentPinReason::User,
        created_at_ms: NOW_MS,
        expires_at_ms: None,
        retain_until_ms: NOW_MS,
    };
    app.store()
        .content_pins()
        .add_reference(
            content_id,
            stored.hash,
            stored.ciphertext_size,
            reference.clone(),
            NOW_MS,
        )
        .unwrap();
    let removed = app
        .store()
        .content_pins()
        .remove_reference(content_id, &reference, NOW_MS + 1)
        .unwrap()
        .unwrap();
    let eligible_at_ms = removed.eligible_after_ms.unwrap();
    assert_eq!(eligible_at_ms, NOW_MS + 1 + CONTENT_GC_GRACE_MS);
    (stored.hash, eligible_at_ms)
}
