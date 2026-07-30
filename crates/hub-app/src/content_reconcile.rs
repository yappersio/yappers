use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    content::CONTENT_MAX_CIPHERTEXT_BYTES,
    ids::{CiphertextBlobHash, ContentId},
};
use hub_net::{CiphertextBlobStatus, FilesystemBlobStore, MAX_CONTENT_PINS};

use crate::HubApp;

const MAX_ORPHAN_CONTENT_ID_PROBES: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentPinReconciliationReport {
    pub scanned_pins: usize,
    pub retained_pins: usize,
    pub removed_orphans: usize,
}

pub async fn reconcile_content_pins(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now_ms: u64,
) -> Result<ContentPinReconciliationReport, ContentPinReconciliationError> {
    let _operation = app.physical_blob_operations.lock().await;
    app.store().content_gc().refresh_eligibility(now_ms)?;
    let pins = blobs.list_content_pins().await?;
    let records = app.store().content_pins().list()?;
    let durable_hashes = records
        .iter()
        .map(|record| record.hash)
        .collect::<BTreeSet<_>>();
    let pinned_records = records
        .iter()
        .filter(|record| record.has_live_reference(now_ms))
        .collect::<Vec<_>>();
    if pinned_records.len() > MAX_CONTENT_PINS {
        return Err(ContentPinReconciliationError::PinQuotaExceeded);
    }
    let mut pins_by_content = pins
        .iter()
        .copied()
        .map(|pin| (pin.content_id, pin))
        .collect::<BTreeMap<_, _>>();
    if pins_by_content.len() != pins.len() {
        return Err(ContentPinReconciliationError::DuplicatePin);
    }

    for record in &pinned_records {
        let content_id = record.content_id;
        let pin = pins_by_content
            .remove(&content_id)
            .ok_or(ContentPinReconciliationError::MissingPin(content_id))?;
        if pin.hash != record.hash {
            return Err(ContentPinReconciliationError::PinHashMismatch(content_id));
        }
        validate_pinned_blob_status(
            content_id,
            record.ciphertext_bytes,
            blobs.ciphertext_status(pin.hash).await?,
        )?;
    }

    let mut quarantined_hashes = BTreeSet::new();
    let mut quarantine_saturated = false;
    let mut removed_orphans = 0_usize;
    for pin in pins_by_content.into_values() {
        let status = blobs.ciphertext_status(pin.hash).await?;
        if !quarantine_saturated
            && !durable_hashes.contains(&pin.hash)
            && let Some(ciphertext_bytes) = orphan_ciphertext_bytes(status)
        {
            if quarantine_orphan_blob(app, pin.hash, ciphertext_bytes, now_ms)? {
                quarantined_hashes.insert(pin.hash);
            } else {
                quarantine_saturated = true;
            }
        }
        if blobs.remove_content_pin_if_hash(pin).await? {
            removed_orphans = removed_orphans
                .checked_add(1)
                .ok_or(ContentPinReconciliationError::PinQuotaExceeded)?;
        }
    }
    for hash in blobs.list_ciphertext_hashes().await? {
        if quarantine_saturated {
            break;
        }
        if durable_hashes.contains(&hash) || quarantined_hashes.contains(&hash) {
            continue;
        }
        if let Some(ciphertext_bytes) =
            orphan_ciphertext_bytes(blobs.ciphertext_status(hash).await?)
        {
            if quarantine_orphan_blob(app, hash, ciphertext_bytes, now_ms)? {
                quarantined_hashes.insert(hash);
            } else {
                quarantine_saturated = true;
            }
        }
    }
    Ok(ContentPinReconciliationReport {
        scanned_pins: pins.len(),
        retained_pins: pinned_records.len(),
        removed_orphans,
    })
}

fn quarantine_orphan_blob(
    app: &HubApp,
    hash: CiphertextBlobHash,
    ciphertext_bytes: u64,
    now_ms: u64,
) -> Result<bool, ContentPinReconciliationError> {
    for probe in 0..MAX_ORPHAN_CONTENT_ID_PROBES {
        let content_id = orphan_content_id(hash, probe);
        if app
            .store()
            .content_pins()
            .get(content_id)?
            .is_some_and(|record| record.hash != hash)
        {
            continue;
        }
        return match app.store().content_pins().quarantine_orphan(
            content_id,
            hash,
            ciphertext_bytes,
            now_ms,
        ) {
            Ok(_) => Ok(true),
            Err(
                hub_store::ContentPinStoreError::RecordQuota
                | hub_store::ContentPinStoreError::ByteQuota,
            ) => Ok(false),
            Err(error) => Err(error.into()),
        };
    }
    Err(ContentPinReconciliationError::OrphanIdentityExhausted)
}

fn orphan_content_id(hash: CiphertextBlobHash, probe: u32) -> ContentId {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"hub.content-orphan.v1");
    hasher.update(hash.as_bytes());
    hasher.update(&probe.to_le_bytes());
    let mut bytes = *hasher.finalize().as_bytes();
    if bytes == [0; 32] {
        bytes[31] = 1;
    }
    ContentId::from_bytes(bytes)
}

fn orphan_ciphertext_bytes(status: CiphertextBlobStatus) -> Option<u64> {
    match status {
        CiphertextBlobStatus::Missing => None,
        CiphertextBlobStatus::Complete { size } => {
            Some(size.clamp(1, CONTENT_MAX_CIPHERTEXT_BYTES))
        }
        CiphertextBlobStatus::Partial { size } => Some(
            size.unwrap_or(CONTENT_MAX_CIPHERTEXT_BYTES)
                .clamp(1, CONTENT_MAX_CIPHERTEXT_BYTES),
        ),
    }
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
    #[error("content pin count exceeds local reconciliation quota")]
    PinQuotaExceeded,
    #[error("content pin list contains a duplicate content id")]
    DuplicatePin,
    #[error("orphan content identity probes exhausted")]
    OrphanIdentityExhausted,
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
    ContentGc(#[from] crate::ContentGcError),
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let quarantined = app.store().content_pins().list().unwrap();
        assert_eq!(quarantined.len(), 1);
        assert_ne!(quarantined[0].content_id, original_id);
        assert_eq!(quarantined[0].hash, stored.hash);
        let eligible_at_ms = quarantined[0].eligible_after_ms.unwrap();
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
        let quarantined = app.store().content_pins().list().unwrap();
        assert_eq!(quarantined.len(), 1);
        assert_eq!(quarantined[0].hash, stored.hash);
        assert_eq!(
            quarantined[0].eligible_after_ms,
            Some(200 + hub_store::CONTENT_GC_GRACE_MS)
        );
        blobs.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn orphan_quarantine_probes_past_existing_content_identity() {
        let directory = tempfile::tempdir().unwrap();
        let blobs = FilesystemBlobStore::load(directory.path().join("probe-blobs"))
            .await
            .unwrap();
        let orphan_source = directory.path().join("probe-orphan.bin");
        std::fs::write(&orphan_source, [14_u8; 32]).unwrap();
        let orphan = blobs
            .import_pinned_ciphertext(&orphan_source, ContentId::from_bytes([15; 32]))
            .await
            .unwrap();
        assert!(blobs.unpin(ContentId::from_bytes([15; 32])).await.unwrap());
        let occupied_id = orphan_content_id(orphan.hash, 0);
        let occupied_source = directory.path().join("probe-occupied.bin");
        std::fs::write(&occupied_source, [16_u8; 32]).unwrap();
        let occupied = blobs
            .import_pinned_ciphertext(&occupied_source, occupied_id)
            .await
            .unwrap();
        let app = HubApp::open(Some(&directory.path().join("probe-app"))).unwrap();
        app.store()
            .content_pins()
            .add_reference(
                occupied_id,
                occupied.hash,
                occupied.ciphertext_size,
                hub_store::ContentPinReference {
                    owner_id: hub_store::ContentPinOwnerId::from_bytes([17; 16]),
                    reason: hub_store::ContentPinReason::User,
                    created_at_ms: 1,
                    expires_at_ms: None,
                    retain_until_ms: 1,
                },
                1,
            )
            .unwrap();

        reconcile_content_pins(&app, &blobs, 200).await.unwrap();

        let quarantined = app
            .store()
            .content_pins()
            .list()
            .unwrap()
            .into_iter()
            .find(|record| record.hash == orphan.hash)
            .unwrap();
        assert_ne!(quarantined.content_id, occupied_id);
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

    #[test]
    fn malformed_orphan_sizes_receive_bounded_cleanup_charge() {
        assert_eq!(
            orphan_ciphertext_bytes(CiphertextBlobStatus::Complete { size: 0 }),
            Some(1)
        );
        assert_eq!(
            orphan_ciphertext_bytes(CiphertextBlobStatus::Complete {
                size: CONTENT_MAX_CIPHERTEXT_BYTES + 1,
            }),
            Some(CONTENT_MAX_CIPHERTEXT_BYTES)
        );
        assert_eq!(
            orphan_ciphertext_bytes(CiphertextBlobStatus::Partial { size: None }),
            Some(CONTENT_MAX_CIPHERTEXT_BYTES)
        );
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
