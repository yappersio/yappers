//! Canonical E64 metadata replaces the retired single-copy outbox layout.
//! Writes preserve all even extension bytes; unknown critical semantics stay typed.
#![deny(missing_docs)]
#![deny(warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use hub_core::mailbox_next::storage_types::client_outbox::{
    HouseOutboxMetadata, OUTBOX_METADATA_VERSION,
};

/// Encodes the current metadata layout, retaining its original extension region.
#[expect(
    clippy::result_large_err,
    reason = "Preserves the existing shared house outbox error ABI."
)]
pub(super) fn encode_meta(meta: &DeliveryMeta) -> Result<Vec<u8>, OutboxStoreError> {
    Ok(encode_canonical_body(&HouseOutboxMetadata {
        version: OUTBOX_METADATA_VERSION,
        state: match meta.state {
            OutboxState::Pending => 1,
            OutboxState::Delivered => 2,
            OutboxState::Cancelled => 3,
            OutboxState::Expired => 4,
            OutboxState::DeadLetter => 5,
        },
        account: meta.sender.account_id,
        device: meta.sender.device_id,
        device_generation: meta.sender.device_generation,
        peer: meta.to_account,
        active_revision: meta.active_revision,
        created_at_ms: meta.created_at_ms,
        attempt_count: meta.attempt_count,
        next_retry_at_ms: meta.next_retry_at_ms,
        envelope_bytes: meta.envelope_bytes,
        last_attempt_at_ms: meta.last_attempt_at_ms,
        terminal_at_ms: meta.terminal_at_ms,
        ext: meta.ext.clone(),
    })?)
}
/// Reads only the canonical current layout; unknown semantics have no effects.
#[expect(
    clippy::result_large_err,
    reason = "Preserves the existing shared house outbox error ABI."
)]
pub(super) fn decode_meta(bytes: &[u8]) -> Result<DeliveryMeta, OutboxStoreError> {
    note_history_row_read();
    let body: HouseOutboxMetadata = decode_canonical_body(bytes)?;
    let state = match body.state {
        1 => OutboxState::Pending,
        2 => OutboxState::Delivered,
        3 => OutboxState::Cancelled,
        4 => OutboxState::Expired,
        5 => OutboxState::DeadLetter,
        kind => {
            return Err(
                CanonicalWireError::Unknown(hub_core::codec::UnknownPart::Kind(kind)).into(),
            );
        }
    };
    if body.device_generation == 0 || body.active_revision >= MAX_REVISIONS_PER_DELIVERY {
        return Err(OutboxStoreError::Corrupt(
            "outbox sender generation or active revision",
        ));
    }
    if body.envelope_bytes > MAX_PENDING_BYTES
        || (state == OutboxState::Pending && body.envelope_bytes == 0)
        || (state != OutboxState::Pending && body.envelope_bytes != 0)
    {
        return Err(OutboxStoreError::Corrupt(
            "outbox metadata envelope size is invalid",
        ));
    }
    if (body.attempt_count == 0) != body.last_attempt_at_ms.is_none()
        || (state == OutboxState::Pending) != body.terminal_at_ms.is_none()
    {
        return Err(OutboxStoreError::Corrupt(
            "outbox metadata timestamps are inconsistent",
        ));
    }
    Ok(DeliveryMeta {
        state,
        sender: SenderSelector {
            account_id: body.account,
            device_id: body.device,
            device_generation: body.device_generation,
        },
        to_account: body.peer,
        active_revision: body.active_revision,
        created_at_ms: body.created_at_ms,
        attempt_count: body.attempt_count,
        next_retry_at_ms: body.next_retry_at_ms,
        envelope_bytes: body.envelope_bytes,
        last_attempt_at_ms: body.last_attempt_at_ms,
        terminal_at_ms: body.terminal_at_ms,
        ext: body.ext,
    })
}

#[cfg(test)]
mod tests;
