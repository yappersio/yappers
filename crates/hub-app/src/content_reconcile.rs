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
) -> Result<ContentPinReconciliationReport, ContentPinReconciliationError> {
    let _operation = app.content_blob_operations.lock().await;
    let pins = blobs.list_content_pins().await?;
    let pinned_records = app.store().content_transfers().list_pinned()?;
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
        let content_id = record.offer.descriptor.binding.content_id;
        let pin = pins_by_content
            .remove(&content_id)
            .ok_or(ContentPinReconciliationError::MissingPin(content_id))?;
        if pin.hash != record.offer.descriptor.binding.ciphertext_blob_hash {
            return Err(ContentPinReconciliationError::PinHashMismatch(content_id));
        }
        validate_pinned_blob_status(
            content_id,
            record.offer.descriptor.binding.ciphertext_bytes,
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
    ContentTransfer(#[from] hub_store::ContentTransferStoreError),
}

#[cfg(test)]
mod tests {
    use super::*;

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
