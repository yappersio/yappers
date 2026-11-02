//! Exact per-item device receipts; no cumulative watermark or receipt chaining.

use super::mailbox_body;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::BoundedVec,
    codec::CanonicalShapeError,
    ids::{AccountId, DeliveryId, DeviceId},
    wire::Ed25519Signature,
};

crate::wire::open_u16_registry!(
    /// Per-item receipt states; unknown values imply neither delivery nor reading.
    ReceiptState { DELIVERED = 0, READ = 1 }
);
impl crate::codec::ValidateField for ReceiptState {}

mailbox_body! {
    /// Latest state of one logical artifact revision.
    ReceiptEntry, max=88, ext=64, {
        /// Existing delivery identity of the acknowledged item.
        logical_id: DeliveryId,
        /// Immutable artifact revision.
        revision: u32,
        /// Delivered 0 or Read 1; unknown values imply neither.
        state: ReceiptState,
    }; validate = |value: &ReceiptEntry| {
        if !value.state.is_known() { Err(CanonicalShapeError::unknown(value.state.code())) } else { Ok(()) }
    }; retain_unknown = true
}
mailbox_body! {
    /// Recipient-device signed coalesced persistence/read evidence.
    DeviceReceipt, max=5926, ext=64, {
        /// Original artifact sender account.
        sender: AccountId,
        /// Issuing recipient account.
        recipient: AccountId,
        /// Certified issuing device.
        device: DeviceId,
        /// Certified issuing generation.
        device_generation: u32,
        /// Nonempty sorted distinct item/revision states.
        entries: BoundedVec<CanonicalBytes<ReceiptEntry, 88>, 64>,
        /// Recipient-device signature under hub.mailbox.device-receipt.v1.
        signature: Ed25519Signature,
    }; signature = signature; validate = validate_receipt
}
fn validate_receipt(value: &DeviceReceipt) -> Result<(), CanonicalShapeError> {
    if value.entries.is_empty() || value.device_generation == 0 {
        return Err(CanonicalShapeError::new("empty receipt batch"));
    }
    let entries = value
        .entries
        .as_slice()
        .iter()
        .map(|entry| {
            entry
                .decode_preserving_unknown()
                .map(|(v, _)| (v.logical_id, v.revision))
                .map_err(super::validation::child_error)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if !super::validation::strictly_ordered(entries) {
        return Err(CanonicalShapeError::new(
            "receipt entries must be sorted and distinct",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
