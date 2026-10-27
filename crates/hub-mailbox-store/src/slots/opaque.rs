//! Canonical unknown slots retain their position and bytes but grant no rights.
use super::*;
use hub_core::{
    codec::decode_canonical_body_preserving_unknown,
    mailbox_next::{ids::SlotId, provisioning::RosterSlot},
};

pub(super) fn envelope(
    key: &[u8],
    bytes: &[u8],
    allocation: AllocationId,
) -> Result<(SlotId, SlotRecord, bool)> {
    let (row, unknown) =
        decode_canonical_body_preserving_unknown::<SlotRecord>(bytes).map_err(|error| {
            if matches!(error, hub_core::codec::CanonicalWireError::Unknown(_)) {
                StoreError::Unsupported
            } else {
                StoreError::Integrity
            }
        })?;
    let (binding, _) =
        decode_canonical_body_preserving_unknown::<RosterSlot>(row.roster_slot.as_bytes())
            .map_err(|_| StoreError::Integrity)?;
    if row.allocation != allocation
        || row.bitmap_position >= 32
        || key != schema::slot_key(allocation, binding.slot)
    {
        return Err(StoreError::Integrity);
    }
    Ok((binding.slot, row, unknown.is_some()))
}
