use hub_core::ids::{CiphertextBlobHash, ContentId};
use hub_net::{CiphertextBlobStatus, FilesystemBlobStore};
use hub_store::{
    CONTENT_GC_GRACE_MS, ContentGcClaim, ContentGcClaimToken, ContentPinOwnerId, ContentPinReason,
    ContentPinReference,
};

use super::*;

const NOW_MS: u64 = 1_784_067_201_000;

#[test]
fn recovery_claim_batches_are_bounded_and_rotate_after_cursor() {
    let claims = (1_u8..=10)
        .map(|marker| ContentGcClaim {
            content_id: ContentId::from_bytes([marker; 32]),
            token: ContentGcClaimToken::from_bytes([marker; 16]),
            record_revision: 1,
            hash: CiphertextBlobHash::from_bytes([marker; 32]),
            ciphertext_bytes: 1,
            claimed_at_ms: NOW_MS,
        })
        .collect::<Vec<_>>();

    let first = recovery_claim_batch(claims.clone(), None);
    assert_eq!(first.len(), MAX_CONTENT_GC_RECOVERY_BATCH);
    assert_eq!(first[0].content_id, ContentId::from_bytes([1; 32]));
    assert_eq!(first[7].content_id, ContentId::from_bytes([8; 32]));

    let next = recovery_claim_batch(claims, Some(ContentId::from_bytes([8; 32])));
    assert_eq!(next[0].content_id, ContentId::from_bytes([9; 32]));
    assert_eq!(next[1].content_id, ContentId::from_bytes([10; 32]));
    assert_eq!(next[2].content_id, ContentId::from_bytes([1; 32]));
}

#[test]
fn only_per_content_physical_conflicts_are_nonterminal() {
    assert!(
        !ContentGcError::BlobStore(hub_net::BlobStoreError::ContentPinChanged(
            ContentId::from_bytes([24; 32])
        ))
        .is_terminal()
    );
    assert!(
        !ContentGcError::BlobStore(hub_net::BlobStoreError::GcTargetStillPresent).is_terminal()
    );
    assert!(ContentGcError::BlobStore(hub_net::BlobStoreError::GcPoisoned).is_terminal());
    assert!(
        ContentGcError::ContentPin(hub_store::ContentPinStoreError::GcClaimMismatch).is_terminal()
    );
}

#[tokio::test]
async fn collection_removes_exact_ciphertext_and_durable_metadata() {
    let directory = tempfile::tempdir().unwrap();
    let content_id = ContentId::from_bytes([1; 32]);
    let (app, blobs, hash, eligible_at_ms) = eligible_content(&directory, content_id, 2).await;

    let report = collect_next_content_gc_with_token(
        &app,
        &blobs,
        eligible_at_ms,
        ContentGcClaimToken::from_bytes([3; 16]),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(report.content_id, content_id);
    assert!(!report.recovered_claim);
    assert_eq!(
        blobs.ciphertext_status(hash).await.unwrap(),
        CiphertextBlobStatus::Missing
    );
    assert!(
        app.store()
            .content_pins()
            .get(content_id)
            .unwrap()
            .is_none()
    );
    assert!(
        app.store()
            .content_gc()
            .get_claim(content_id)
            .unwrap()
            .is_none()
    );
    blobs.shutdown().await.unwrap();
}

#[tokio::test]
async fn restart_recovers_claim_and_finishes_physical_collection() {
    let directory = tempfile::tempdir().unwrap();
    let content_id = ContentId::from_bytes([4; 32]);
    let (app, blobs, hash, eligible_at_ms) = eligible_content(&directory, content_id, 5).await;
    let record = app.store().content_pins().get(content_id).unwrap().unwrap();
    app.store()
        .content_gc()
        .claim(
            content_id,
            record.revision,
            ContentGcClaimToken::from_bytes([6; 16]),
            eligible_at_ms,
        )
        .unwrap();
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
    assert_eq!(reports.completed[0].content_id, content_id);
    assert_eq!(
        reopened_blobs.ciphertext_status(hash).await.unwrap(),
        CiphertextBlobStatus::Missing
    );
    assert!(
        reopened_app
            .store()
            .content_gc()
            .list_claims()
            .unwrap()
            .is_empty()
    );
    reopened_blobs.shutdown().await.unwrap();
}

#[tokio::test]
async fn cancellation_after_claim_is_recovered_without_repin_gap() {
    let directory = tempfile::tempdir().unwrap();
    let content_id = ContentId::from_bytes([7; 32]);
    let (app, blobs, hash, eligible_at_ms) = eligible_content(&directory, content_id, 8).await;
    let lease = blobs.acquire_ciphertext_lease(hash).await.unwrap();

    let result = tokio::time::timeout(
        std::time::Duration::from_millis(50),
        collect_next_content_gc_with_token(
            &app,
            &blobs,
            eligible_at_ms,
            ContentGcClaimToken::from_bytes([9; 16]),
        ),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(app.store().content_gc().list_claims().unwrap().len(), 1);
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

#[tokio::test]
async fn recovery_continues_after_mismatch_and_handles_clock_rollback() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(&directory.path().join("app"))).unwrap();
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let first_id = ContentId::from_bytes([10; 32]);
    let second_id = ContentId::from_bytes([11; 32]);
    let (first_hash, first_eligible) =
        add_eligible_content(&app, &blobs, &directory, first_id, 12).await;
    let (_, second_eligible) = add_eligible_content(&app, &blobs, &directory, second_id, 13).await;
    let claimed_at_ms = first_eligible.max(second_eligible) + 100;
    for (content_id, token) in [
        (first_id, ContentGcClaimToken::from_bytes([14; 16])),
        (second_id, ContentGcClaimToken::from_bytes([15; 16])),
    ] {
        let record = app.store().content_pins().get(content_id).unwrap().unwrap();
        app.store()
            .content_gc()
            .claim(content_id, record.revision, token, claimed_at_ms)
            .unwrap();
    }
    assert!(
        blobs
            .remove_content_pin_if_hash(hub_net::ContentPin {
                content_id: first_id,
                hash: first_hash,
            })
            .await
            .unwrap()
    );
    let replacement = directory.path().join("replacement.bin");
    std::fs::write(&replacement, [16; 32]).unwrap();
    blobs
        .import_pinned_ciphertext(&replacement, first_id)
        .await
        .unwrap();

    let report = recover_content_gc_claims(&app, &blobs, first_eligible)
        .await
        .unwrap();

    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].content_id, first_id);
    assert_eq!(report.completed.len(), 1);
    assert_eq!(report.completed[0].content_id, second_id);
    assert_eq!(app.store().content_gc().list_claims().unwrap().len(), 1);
    assert_eq!(
        app.store().content_gc().list_claims().unwrap()[0].content_id,
        first_id
    );
    blobs.shutdown().await.unwrap();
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
    let stored = blobs
        .import_pinned_ciphertext(&source, content_id)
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
