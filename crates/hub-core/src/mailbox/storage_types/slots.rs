//! Durable slot maintenance cursors and separately retained signed allocation control.

use super::super::ids::{AllocationId, SlotId};
use super::super::mailbox_body;
use super::super::provisioning::RootSlotRoster;
use super::super::provisioning::RosterSlot;
use super::super::validation::child_error;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::BoundedBytes,
    codec::{CanonicalShapeError, decode_canonical_body_preserving_unknown},
    push::{SEALED_PUSH_REGISTRATION_BODY_BYTES, SealedPushRegistration},
};

crate::wire::open_u16_registry!(
    /// Persisted slot maintenance lifecycle; state never grants authority.
    SlotState { ACTIVE = 0, DORMANT = 1, REACTIVATING = 2 }
);
impl crate::codec::ValidateField for SlotState {}
crate::wire::open_u16_registry!(
    /// Persisted allocation readiness, independent of the retained ledger floor.
    AllocationState { READY = 0, REBUILDING = 1 }
);
impl crate::codec::ValidateField for AllocationState {}

mailbox_body! {
    /// Restartable bounded backfill over the captured resident inbox tail.
    BackfillProgress, max=84, ext=64, {
        /// Next sequence to inspect; already-set bits must not be counted twice.
        next_sequence: u64,
        /// Tail captured when this reactivation sweep began.
        captured_tail: u64,
    }; validate = validate_backfill
}
/// Maximum canonical `SlotRecord` body with a maximal sealed registration.
///
/// bound: object -- the size of one item; nothing accumulates.
const SLOT_RECORD_MAX_BYTES: usize = 32
    + (2 + 313)
    + 1
    + 5
    + 3
    + 10
    + (1 + (1 + 84))
    + (1 + super::super::limits::prefix(SEALED_PUSH_REGISTRATION_BODY_BYTES)
        + SEALED_PUSH_REGISTRATION_BODY_BYTES)
    + 10
    + 64;

mailbox_body! {
    /// Slot-local metadata; lifecycle state alone grants no read/write authority.
    SlotRecord, max=SLOT_RECORD_MAX_BYTES, ext=64, {
        /// Allocation whose slot position and pending counts this row owns.
        allocation: AllocationId,
        /// Exact signed-roster slot binding, including any activation predicate.
        roster_slot: CanonicalBytes<RosterSlot, 313>,
        /// Position in the allocation's u32 pending bitmap, from zero through 31.
        bitmap_position: u8,
        /// Last complete UTC activity day retained for deterministic dormancy.
        last_seen_day: u32,
        /// Open maintenance state: 0 active, 1 dormant, 2 reactivating.
        state: SlotState,
        /// Earliest resident sequence to backfill after the persisted dormancy gap.
        replay_from_seq: u64,
        /// Present exactly while the bounded reactivation sweep is running.
        backfill: Option<CanonicalBytes<BackfillProgress, 84>>,
        /// Exact current R5 registration for this slot, absent when cleared.
        push_registration: Option<BoundedBytes<{ SEALED_PUSH_REGISTRATION_BODY_BYTES }>>,
        /// Latest accepted push decision, retained even when disabled (zero before any decision).
        push_decision_version: u64,
    }; validate = validate_slot
}
mailbox_body! {
    /// Small derived counter keyed by allocation and reserved bitmap position.
    SlotCounterRow, max=85, ext=64, {
        /// Slot owning this position until predecessor clearing is complete.
        slot: SlotId,
        /// Resident pending bits, repaired from authoritative copy bitmaps.
        pending_count: u32,
    }
}
mailbox_body! {
    /// Exact accepted root control bytes kept once per allocation, outside slot rows.
    AllocationControlRow, max=11437, ext=64, {
        /// Complete signed roster and certificate; never reconstructed from defaults.
        roster: CanonicalBytes<RootSlotRoster, 11368>,
        /// Open readiness state: 0 ready, 1 rebuilding; the ledger floor still applies.
        state: AllocationState,
    }; validate = |value: &AllocationControlRow| {
        if !value.state.is_known() { Err(CanonicalShapeError::unknown(value.state.code())) } else { Ok(()) }
    }
}

fn validate_backfill(value: &BackfillProgress) -> Result<(), CanonicalShapeError> {
    if value.next_sequence > value.captured_tail
        && value.captured_tail.checked_add(1) != Some(value.next_sequence)
    {
        return Err(CanonicalShapeError::new(
            "backfill cursor exceeds the captured tail",
        ));
    }
    Ok(())
}
fn validate_slot(value: &SlotRecord) -> Result<(), CanonicalShapeError> {
    if !value.state.is_known() {
        return Err(CanonicalShapeError::unknown(value.state.code()));
    }
    if value.bitmap_position >= 32
        || (value.state == SlotState::REACTIVATING) != value.backfill.is_some()
    {
        return Err(CanonicalShapeError::new(
            "invalid slot position or backfill state",
        ));
    }
    if let Some(bytes) = &value.push_registration {
        // R5 is optional: retain canonical future registration bytes without making
        // understood roster authority or inbox reads depend on wake support.
        decode_canonical_body_preserving_unknown::<SealedPushRegistration>(bytes.as_slice())
            .map_err(child_error)?;
    }
    Ok(())
}
