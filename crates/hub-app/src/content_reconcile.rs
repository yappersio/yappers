use std::collections::{BTreeMap, BTreeSet};

use hub_core::ids::ContentId;
use hub_net::{CiphertextBlobStatus, ContentPin, FilesystemBlobStore};
use hub_store::PhysicalBlobKey;

use crate::HubApp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentPinReconciliationReport {
    pub scanned_pins: usize,
    pub retained_pins: usize,
    pub removed_orphans: usize,
    pub admitted_unowned_blobs: usize,
    /// SW-22: durable pins whose blob-store pin was missing or named another
    /// blob while their own blob was complete: pinned again.
    pub repinned: usize,
    /// SW-22: durable pins whose blob was missing, partial or of another
    /// size: their references dropped, so the content shows as not held and
    /// a fetch can bring it back.
    pub dropped_unbacked: usize,
    /// Repairs that failed; the pass goes on and the next start tries again.
    pub unrepaired: usize,
}

pub async fn reconcile_content_pins(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now_ms: u64,
) -> Result<ContentPinReconciliationReport, ContentPinReconciliationError> {
    let _operation = app.acquire_physical_blob_operation().await;
    // R-DESK-1: both walk every durable pin record on the store.
    crate::run_store_work(|| app.store().content_gc().refresh_eligibility(now_ms))?;
    let pins = blobs.list_content_pins().await?;
    let records = crate::run_store_work(|| app.store().content_pins().list())?;
    let durable_keys = records
        .iter()
        .map(|record| PhysicalBlobKey::from_bytes(*record.hash.as_bytes()))
        .collect::<BTreeSet<_>>();
    let pinned_records = records
        .iter()
        .filter(|record| record.has_live_reference(now_ms))
        .collect::<Vec<_>>();
    let mut pins_by_content = pins
        .iter()
        .copied()
        .map(|pin| (pin.content_id, pin))
        .collect::<BTreeMap<_, _>>();
    if pins_by_content.len() != pins.len() {
        return Err(ContentPinReconciliationError::DuplicatePin);
    }

    // SW-22: a pin record and its blob-store pin are written one after the
    // other, so a crash can leave one without the other. A record is repaired
    // toward what the blob store holds, never a reason to stop: content
    // storage, and the network that needs it, start whatever a crash left.
    let mut repinned = 0_usize;
    let mut dropped_unbacked = 0_usize;
    let mut unrepaired = 0_usize;
    let mut retained = 0_usize;
    for record in &pinned_records {
        let content_id = record.content_id;
        let pin = pins_by_content.remove(&content_id);
        let status = blobs.ciphertext_status(record.hash).await?;
        let repair = match (
            pin,
            validate_pinned_blob_status(content_id, record.ciphertext_bytes, status),
        ) {
            (Some(pin), Ok(())) if pin.hash == record.hash => {
                retained += 1;
                continue;
            }
            (pin, Ok(())) => repin(blobs, record, pin).await.map(|()| {
                repinned += 1;
                retained += 1;
            }),
            (pin, Err(_)) => drop_unbacked(app, blobs, record, pin, now_ms)
                .await
                .map(|()| {
                    dropped_unbacked += 1;
                }),
        };
        if let Err(error) = repair {
            tracing::warn!(
                ?content_id,
                ?error,
                "content pins: a pin could not be repaired"
            );
            unrepaired += 1;
        }
    }
    if repinned + dropped_unbacked + unrepaired > 0 {
        tracing::warn!(
            repinned,
            dropped_unbacked,
            unrepaired,
            "content pins: repaired what a crash left between the pin records and the blob store"
        );
    }

    let mut admitted_keys = BTreeSet::new();
    let mut removed_orphans = 0_usize;
    for pin in pins_by_content.into_values() {
        admit_complete_unowned(
            app,
            blobs,
            pin.hash,
            &durable_keys,
            &mut admitted_keys,
            now_ms,
        )
        .await?;
        if blobs.remove_content_pin_if_hash(pin).await? {
            removed_orphans += 1;
        }
    }
    for hash in blobs.list_ciphertext_hashes().await? {
        admit_complete_unowned(app, blobs, hash, &durable_keys, &mut admitted_keys, now_ms).await?;
    }
    Ok(ContentPinReconciliationReport {
        scanned_pins: pins.len(),
        retained_pins: retained,
        removed_orphans,
        admitted_unowned_blobs: admitted_keys.len(),
        repinned,
        dropped_unbacked,
        unrepaired,
    })
}

/// Names the blob-store pin of a record whose blob is complete: the pin was
/// lost (a crash before it reached the disk) or names another blob.
async fn repin(
    blobs: &FilesystemBlobStore,
    record: &hub_store::ContentPinRecord,
    pin: Option<ContentPin>,
) -> Result<(), ContentPinReconciliationError> {
    if let Some(pin) = pin {
        blobs.remove_content_pin_if_hash(pin).await?;
    }
    blobs
        .restore_content_pin(record.content_id, record.hash)
        .await?;
    Ok(())
}

/// A record whose blob is missing, partial or of another size cannot be
/// served or opened from this device: its references go (the content shows
/// as not held, and a fetch can bring it back), then the blob-store pin
/// that would keep the partial blob, so collection reclaims both.
async fn drop_unbacked(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    record: &hub_store::ContentPinRecord,
    pin: Option<ContentPin>,
    now_ms: u64,
) -> Result<(), ContentPinReconciliationError> {
    crate::run_store_work(|| {
        for reference in &record.references {
            app.store()
                .content_pins()
                .remove_reference(record.content_id, reference, now_ms)?;
        }
        Ok::<_, ContentPinReconciliationError>(())
    })?;
    if let Some(pin) = pin {
        blobs.remove_content_pin_if_hash(pin).await?;
    }
    Ok(())
}

/// Admits `hash`'s blob as unowned when no durable pin keeps it and it is complete. A blob
/// a pin keeps, or one already admitted, is not probed at all, so a pass under the blob
/// barrier probes only the blobs nothing names.
async fn admit_complete_unowned(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    hash: hub_core::ids::CiphertextBlobHash,
    durable_keys: &BTreeSet<PhysicalBlobKey>,
    admitted_keys: &mut BTreeSet<PhysicalBlobKey>,
    now_ms: u64,
) -> Result<(), ContentPinReconciliationError> {
    let key = PhysicalBlobKey::from_bytes(*hash.as_bytes());
    if durable_keys.contains(&key) || admitted_keys.contains(&key) {
        return Ok(());
    }
    if let CiphertextBlobStatus::Complete { size } = blobs.ciphertext_status(hash).await? {
        crate::run_store_work(|| {
            app.store()
                .physical_blobs()
                .admit_unowned(key, size, now_ms)
        })?;
        admitted_keys.insert(key);
    }
    Ok(())
}

fn validate_pinned_blob_status(
    content_id: ContentId,
    expected_size: u64,
    status: CiphertextBlobStatus,
) -> Result<(), ContentPinReconciliationError> {
    match status {
        CiphertextBlobStatus::Complete { size } if size == expected_size => Ok(()),
        CiphertextBlobStatus::Complete { .. } => Err(
            ContentPinReconciliationError::PinnedBlobSizeMismatch(content_id),
        ),
        CiphertextBlobStatus::Missing | CiphertextBlobStatus::Partial { .. } => Err(
            ContentPinReconciliationError::PinnedBlobIncomplete(content_id),
        ),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ContentPinReconciliationError {
    #[error("system clock is unavailable for content reconciliation")]
    ClockUnavailable,
    #[error("content pin list contains a duplicate content id")]
    DuplicatePin,
    #[error("durable pinned content has no Iroh pin: {0:?}")]
    MissingPin(ContentId),
    #[error("durable content and Iroh pin hashes disagree: {0:?}")]
    PinHashMismatch(ContentId),
    #[error("durable pin references missing or partial Iroh ciphertext: {0:?}")]
    PinnedBlobIncomplete(ContentId),
    #[error("durable pin and complete Iroh ciphertext size disagree: {0:?}")]
    PinnedBlobSizeMismatch(ContentId),
    #[error(transparent)]
    BlobStore(#[from] hub_net::BlobStoreError),
    #[error(transparent)]
    ContentPin(#[from] hub_store::ContentPinStoreError),
    #[error(transparent)]
    PhysicalBlob(#[from] hub_store::PhysicalBlobStoreError),
    #[error(transparent)]
    ContentGc(#[from] crate::ContentGcError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::ids::CiphertextBlobHash;

    #[tokio::test]
    async fn expired_reference_does_not_authorize_persistent_tag() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("ciphertext.bin");
        std::fs::write(&source, [7_u8; 32]).unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
            .await
            .unwrap();
        let content_id = ContentId::from_bytes([8; 32]);
        let stored = blobs
            .import_pinned_ciphertext(&source, content_id)
            .await
            .unwrap();
        let app = HubApp::open(Some(&directory.path().join("app"))).unwrap();
        app.store()
            .content_pins()
            .add_reference(
                content_id,
                stored.hash,
                stored.ciphertext_size,
                hub_store::ContentPinReference {
                    owner_id: hub_store::ContentPinOwnerId::from_bytes([9; 16]),
                    reason: hub_store::ContentPinReason::User,
                    created_at_ms: 1,
                    expires_at_ms: Some(2),
                    retain_until_ms: 1,
                },
                1,
            )
            .unwrap();

        let report = reconcile_content_pins(&app, &blobs, 2).await.unwrap();

        assert_eq!(report.retained_pins, 0);
        assert_eq!(report.removed_orphans, 1);
        let pin = app.store().content_pins().get(content_id).unwrap().unwrap();
        assert!(pin.references.is_empty());
        assert!(pin.eligible_after_ms.is_some());
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn orphan_tag_becomes_durable_grace_bound_gc_candidate() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("orphan.bin");
        std::fs::write(&source, [10_u8; 32]).unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("orphan-blobs"))
            .await
            .unwrap();
        let original_id = ContentId::from_bytes([11; 32]);
        let stored = blobs
            .import_pinned_ciphertext(&source, original_id)
            .await
            .unwrap();
        let app = HubApp::open(Some(&directory.path().join("orphan-app"))).unwrap();

        let report = reconcile_content_pins(&app, &blobs, 100).await.unwrap();

        assert_eq!(report.removed_orphans, 1);
        assert!(app.store().content_pins().list().unwrap().is_empty());
        let physical = app
            .store()
            .physical_blobs()
            .get(PhysicalBlobKey::from_bytes(*stored.hash.as_bytes()))
            .unwrap()
            .unwrap();
        let eligible_at_ms = physical.eligible_after_ms.unwrap();
        crate::collect_next_content_gc(&app, &blobs, eligible_at_ms)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            blobs.ciphertext_status(stored.hash).await.unwrap(),
            CiphertextBlobStatus::Missing
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn untagged_blob_becomes_durable_grace_bound_gc_candidate() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("untagged.bin");
        std::fs::write(&source, [12_u8; 32]).unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("untagged-blobs"))
            .await
            .unwrap();
        let original_id = ContentId::from_bytes([13; 32]);
        let stored = blobs
            .import_pinned_ciphertext(&source, original_id)
            .await
            .unwrap();
        assert!(blobs.unpin(original_id).await.unwrap());
        let app = HubApp::open(Some(&directory.path().join("untagged-app"))).unwrap();

        let report = reconcile_content_pins(&app, &blobs, 200).await.unwrap();

        assert_eq!(report.scanned_pins, 0);
        assert!(app.store().content_pins().list().unwrap().is_empty());
        let physical = app
            .store()
            .physical_blobs()
            .get(PhysicalBlobKey::from_bytes(*stored.hash.as_bytes()))
            .unwrap()
            .unwrap();
        assert_eq!(
            physical.eligible_after_ms,
            Some(200 + hub_store::PHYSICAL_BLOB_GC_GRACE_MS)
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn alias_tag_does_not_duplicate_hash_ownership() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("alias.bin");
        std::fs::write(&source, [18_u8; 32]).unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("alias-blobs"))
            .await
            .unwrap();
        let owned_id = ContentId::from_bytes([19; 32]);
        let alias_id = ContentId::from_bytes([20; 32]);
        let owned = blobs
            .import_pinned_ciphertext(&source, owned_id)
            .await
            .unwrap();
        let alias = blobs
            .import_pinned_ciphertext(&source, alias_id)
            .await
            .unwrap();
        assert_eq!(alias.hash, owned.hash);
        let app = HubApp::open(Some(&directory.path().join("alias-app"))).unwrap();
        app.store()
            .content_pins()
            .add_reference(
                owned_id,
                owned.hash,
                owned.ciphertext_size,
                hub_store::ContentPinReference {
                    owner_id: hub_store::ContentPinOwnerId::from_bytes([21; 16]),
                    reason: hub_store::ContentPinReason::User,
                    created_at_ms: 1,
                    expires_at_ms: None,
                    retain_until_ms: 1,
                },
                1,
            )
            .unwrap();

        let report = reconcile_content_pins(&app, &blobs, 200).await.unwrap();

        assert_eq!(report.removed_orphans, 1);
        assert_eq!(app.store().content_pins().list().unwrap().len(), 1);
        assert_eq!(blobs.list_content_pins().await.unwrap().len(), 1);
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn saturated_quarantine_defers_untracked_blob_without_blocking_startup() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(&directory.path().join("saturated-app"))).unwrap();
        for index in 1..=hub_store::CONTENT_QUARANTINE_RECORD_RESERVE as u16 {
            let mut content_bytes = [0_u8; 32];
            content_bytes[..2].copy_from_slice(&index.to_le_bytes());
            let mut hash_bytes = [0_u8; 32];
            hash_bytes[..2].copy_from_slice(&index.to_be_bytes());
            app.store()
                .content_pins()
                .quarantine_orphan(
                    ContentId::from_bytes(content_bytes),
                    CiphertextBlobHash::from_bytes(hash_bytes),
                    1,
                    200,
                )
                .unwrap();
        }
        let blobs = FilesystemBlobStore::load(directory.path().join("saturated-blobs"))
            .await
            .unwrap();
        let source = directory.path().join("deferred.bin");
        std::fs::write(&source, [22_u8; 32]).unwrap();
        let deferred_id = ContentId::from_bytes([23; 32]);
        let deferred = blobs
            .import_pinned_ciphertext(&source, deferred_id)
            .await
            .unwrap();
        assert!(blobs.unpin(deferred_id).await.unwrap());

        reconcile_content_pins(&app, &blobs, 200).await.unwrap();

        assert_eq!(
            app.store().content_pins().list().unwrap().len(),
            hub_store::CONTENT_QUARANTINE_RECORD_RESERVE
        );
        assert_eq!(
            blobs.ciphertext_status(deferred.hash).await.unwrap(),
            CiphertextBlobStatus::Complete { size: 32 }
        );
        blobs.shutdown().await.unwrap();
    }

    fn reference(owner: u8) -> hub_store::ContentPinReference {
        hub_store::ContentPinReference {
            owner_id: hub_store::ContentPinOwnerId::from_bytes([owner; 16]),
            reason: hub_store::ContentPinReason::User,
            created_at_ms: 1,
            expires_at_ms: None,
            retain_until_ms: 1,
        }
    }

    /// SW-22: a crash between the durable pin record and the blob store's own
    /// pin left the record alone. The blob is complete, so the pass pins it
    /// again instead of failing (which kept content storage, and with it the
    /// network, from starting on every restart).
    #[tokio::test]
    async fn a_durable_pin_without_its_blob_store_pin_is_pinned_again() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("lost-pin.bin");
        std::fs::write(&source, [30_u8; 64]).unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("lost-pin-blobs"))
            .await
            .unwrap();
        let content_id = ContentId::from_bytes([31; 32]);
        let stored = blobs
            .import_pinned_ciphertext(&source, content_id)
            .await
            .unwrap();
        let app = HubApp::open(Some(&directory.path().join("lost-pin-app"))).unwrap();
        app.store()
            .content_pins()
            .add_reference(
                content_id,
                stored.hash,
                stored.ciphertext_size,
                reference(32),
                1,
            )
            .unwrap();
        // The crash: the blob-store pin is gone, the blob is still complete.
        assert!(blobs.unpin(content_id).await.unwrap());

        let report = reconcile_content_pins(&app, &blobs, 100)
            .await
            .unwrap_or_else(|error| panic!("reconciliation stopped: {error:?}"));

        assert_eq!((report.repinned, report.dropped_unbacked), (1, 0));
        assert_eq!(report.retained_pins, 1);
        assert_eq!(
            blobs.list_content_pins().await.unwrap(),
            vec![ContentPin {
                content_id,
                hash: stored.hash
            }]
        );
        let record = app.store().content_pins().get(content_id).unwrap().unwrap();
        assert!(record.has_live_reference(100));
        // And the next pass finds nothing to repair.
        let again = reconcile_content_pins(&app, &blobs, 101).await.unwrap();
        assert_eq!((again.repinned, again.dropped_unbacked), (0, 0));
        blobs.shutdown().await.unwrap();
    }

    /// SW-22: a durable pin whose blob is gone (never imported, or a pin on a
    /// blob that is missing) cannot be repaired from this device: its
    /// references go, so the content shows as not held, and the pass goes on
    /// to keep what is healthy.
    #[tokio::test]
    async fn a_durable_pin_without_its_blob_is_dropped_and_the_rest_kept() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("unbacked-blobs"))
            .await
            .unwrap();
        let app = HubApp::open(Some(&directory.path().join("unbacked-app"))).unwrap();
        // A record whose blob never reached the blob store.
        let lost_id = ContentId::from_bytes([33; 32]);
        let lost_hash = CiphertextBlobHash::from_bytes([34; 32]);
        app.store()
            .content_pins()
            .add_reference(lost_id, lost_hash, 64, reference(35), 1)
            .unwrap();
        // A record whose blob-store pin names a blob that is not there.
        let dangling_id = ContentId::from_bytes([36; 32]);
        let dangling_hash = CiphertextBlobHash::from_bytes([37; 32]);
        app.store()
            .content_pins()
            .add_reference(dangling_id, dangling_hash, 64, reference(38), 1)
            .unwrap();
        blobs
            .restore_content_pin(dangling_id, dangling_hash)
            .await
            .unwrap();
        // And a healthy one.
        let source = directory.path().join("healthy.bin");
        std::fs::write(&source, [39_u8; 64]).unwrap();
        let healthy_id = ContentId::from_bytes([40; 32]);
        let healthy = blobs
            .import_pinned_ciphertext(&source, healthy_id)
            .await
            .unwrap();
        app.store()
            .content_pins()
            .add_reference(
                healthy_id,
                healthy.hash,
                healthy.ciphertext_size,
                reference(41),
                1,
            )
            .unwrap();

        let report = reconcile_content_pins(&app, &blobs, 100)
            .await
            .unwrap_or_else(|error| panic!("reconciliation stopped: {error:?}"));

        assert_eq!((report.repinned, report.dropped_unbacked), (0, 2));
        assert_eq!(report.unrepaired, 0);
        for id in [lost_id, dangling_id] {
            let record = app.store().content_pins().get(id).unwrap().unwrap();
            assert!(!record.has_live_reference(100));
        }
        assert!(
            app.store()
                .content_pins()
                .get(healthy_id)
                .unwrap()
                .unwrap()
                .has_live_reference(100)
        );
        assert_eq!(
            blobs.list_content_pins().await.unwrap(),
            vec![ContentPin {
                content_id: healthy_id,
                hash: healthy.hash
            }]
        );
        let again = reconcile_content_pins(&app, &blobs, 101).await.unwrap();
        assert_eq!((again.repinned, again.dropped_unbacked), (0, 0));
        blobs.shutdown().await.unwrap();
    }

    #[test]
    fn durable_pin_requires_complete_exact_size_blob() {
        let content_id = ContentId::from_bytes([7; 32]);
        assert!(
            validate_pinned_blob_status(
                content_id,
                10,
                CiphertextBlobStatus::Complete { size: 10 }
            )
            .is_ok()
        );
        assert!(matches!(
            validate_pinned_blob_status(
                content_id,
                10,
                CiphertextBlobStatus::Complete { size: 9 }
            ),
            Err(ContentPinReconciliationError::PinnedBlobSizeMismatch(id)) if id == content_id
        ));
        for status in [
            CiphertextBlobStatus::Missing,
            CiphertextBlobStatus::Partial { size: Some(10) },
        ] {
            assert!(matches!(
                validate_pinned_blob_status(content_id, 10, status),
                Err(ContentPinReconciliationError::PinnedBlobIncomplete(id)) if id == content_id
            ));
        }
    }
}
