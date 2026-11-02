//! One allocation-owned resident body and its bounded mutable bookkeeping.

use super::super::copy::Copy;
use super::super::ids::AllocationId;
use super::super::ids::SlotId;
use super::super::mailbox_body;
use super::super::validation::child_error;
use crate::codec::CanonicalBytes;
use crate::codec::CanonicalShapeError;

mailbox_body! {
    /// Resident sealed copy; all fields commit atomically with its indexes/quota.
    ResidentCopyRow, max=278909, ext=64, {
        /// Allocation owning the bytes; CopyId collisions cannot replace ownership.
        allocation: AllocationId,
        /// Exact immutable copy, including original deadline and all extensions.
        copy: CanonicalBytes<Copy, 278762>,
        /// Monotonic position in this allocation's single inbox ordering.
        sequence: u64,
        /// Pending positions for at most 32 current slots; bit removal is per-slot.
        pending_bitmap: u32,
        /// False on admission; only an authenticated durably-stored ACK sets it.
        holder_evidence: bool,
        /// Whole UTC day of admission for oldest-eligible eviction ordering.
        received_day: u32,
        /// Charged ciphertext and bounded resident-metadata bytes.
        charged_bytes: u64,
        /// Authenticated own-history author excluded from admission and backfill.
        author_slot: Option<SlotId>,
    }; validate = validate_resident
}

fn validate_resident(value: &ResidentCopyRow) -> Result<(), CanonicalShapeError> {
    let copy = value.copy.decode().map_err(child_error)?;
    let header = copy.header.decode().map_err(child_error)?;
    if header.grant_id.is_zero() != value.author_slot.is_some() {
        return Err(CanonicalShapeError::new(
            "own-history copy requires its authenticated author slot",
        ));
    }
    if value.pending_bitmap == 0 {
        return Err(CanonicalShapeError::new(
            "terminal copy belongs in a tombstone, not a resident row",
        ));
    }
    Ok(())
}
