use std::collections::BTreeMap;

use hub_core::ids::ContentId;
use hub_net::{CiphertextBlobStatus, FilesystemBlobStore, MAX_CONTENT_PINS};

use crate::HubApp;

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
    let _operation = app.content_blob_operations.lock().await;
    app.store().content_gc().refresh_eligibility(now_ms)?;
    let pins = blobs.list_content_pins().await?;
    let pinned_records = app
        .store()
        .content_pins()
        .list()?
        .into_iter()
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

    let mut removed_orphans = 0_usize;
    for pin in pins_by_content.into_values() {
        if blobs.remove_content_pin_if_hash(pin).await? {
            removed_orphans = removed_orphans
                .checked_add(1)
                .ok_or(ContentPinReconciliationError::PinQuotaExceeded)?;
        }
    }
    Ok(ContentPinReconciliationReport {
        scanned_pins: pins.len(),
        retained_pins: pinned_records.len(),
        removed_orphans,
    })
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
