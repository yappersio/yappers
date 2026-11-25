//! Small mutable custody metadata, separate from immutable large ciphertext bytes.
//! No database access. I01/I34: updates preserve ext and exact header bytes while
//! body storage remains immutable; admission pool provenance survives terminalization.

use super::super::{
    copy::{CopyHeader, Wake},
    ids::{AllocationId, SlotId},
    mailbox_body,
    validation::child_error,
};
use crate::codec::{CanonicalBytes, CanonicalShapeError};

crate::wire::open_u16_registry!(
    /// Separate resident accounting pools; future pools grant no admission.
    PoolKind { ORDINARY = 0, PUBLIC = 1, INVITATION = 2 }
);
impl crate::codec::ValidateField for PoolKind {}
impl super::super::limits::WireMaximum for PoolKind {
    const MAX: usize = 3;
}

crate::codec::extensions! {
    /// Optional resident-metadata fields; every one is ignorable.
    pub struct CopyMetaExtensions {
        /// A public request's sender age in days when it was admitted; when
        /// the target's pool is full the youngest sender's request goes first.
        2 => sender_age: u16,
    }
}

mailbox_body! {
    /// Mutable physical half of a resident copy; its immutable Copy is stored separately.
    CopyMetaRow, max=283, ext=64, ext_type=CopyMetaExtensions, {
        /// Allocation owning the resident charge and pending positions.
        allocation: AllocationId,
        /// Exact immutable header for bounded Pending scans without loading ciphertext.
        header: CanonicalBytes<CopyHeader, 133>,
        /// Allocation-local monotonic sequence, starting at one.
        sequence: u64,
        /// Eligible pending slot positions; zero needs `retained_for_backfill`.
        pending_bitmap: u32,
        /// Set only by an eligible slot's durable-stored ACK.
        holder_evidence: bool,
        /// Admission UTC day, used for stable oldest-eligible ordering.
        received_day: u32,
        /// Ciphertext plus resident-metadata reservation, in bytes.
        charged_bytes: u64,
        /// Authenticated author for grant-zero own history, excluded from all backfill.
        author_slot: Option<SlotId>,
        /// Admission pool: 0 ordinary/own-history, 1 public request, 2 invitation.
        pool: PoolKind,
        /// No slot has a pending position now, but no STORED ACK exists: the body waits
        /// for a dormant slot's backfill instead of being terminalized.
        retained_for_backfill: bool,
    }; validate = validate_meta
}

mailbox_body! {
    /// Current resident charge for an allocation or one narrower quota scope.
    UsageRow, max=79, ext=64, {
        /// Current resident item count, excluding tombstones.
        items: u32,
        /// Current resident bytes, excluding terminal reservation metadata.
        bytes: u64,
    }
}

mailbox_body! {
    /// Aligned UTC-window admission or wake usage for one bounded scope.
    RateRow, max=89, ext=64, {
        /// UTC window number; the key fixes minute versus hour units.
        window: u64,
        /// Newly admitted items or wake decisions in this window.
        items: u32,
        /// Newly admitted ciphertext bytes in this window, if bounded by the scope.
        bytes: u64,
    }
}

mailbox_body! {
    /// One coalesced pending wake per allocation, slot and class.
    WakeRow, max=156, ext=64, {
        /// Allocation whose authorized slot receives the wake.
        allocation: AllocationId,
        /// Destination slot; registration remains slot-owned.
        slot: SlotId,
        /// MESSAGE 1 or CALL 2; NONE never creates a wake row.
        wake: Wake,
        /// Original dirty transition in Unix milliseconds; merges do not renew it.
        dirty_since: u64,
        /// Earliest next attempt in Unix milliseconds.
        next_attempt: u64,
        /// Hard retry deadline in Unix milliseconds, at most two minutes after dirty.
        deadline: u64,
        /// Fresh eligible-arrival generation; in-flight completion only settles its claim.
        dirty_generation: u64,
        /// Bounded provider attempt counter, never a delivery receipt.
        attempts: u8,
    }; validate = validate_wake
}

mailbox_body! {
    /// Restartable scan for clearing a dormant or removed slot's predecessor bits.
    ClearProgress, max=132, ext=64, {
        /// Allocation whose ordered resident metadata is scanned.
        allocation: AllocationId,
        /// Exact old slot identity whose position is not reusable until completion.
        slot: SlotId,
        /// Next sequence to inspect, never a delivery acknowledgment.
        next_sequence: u64,
        /// Highest allocation sequence captured when clearing began.
        captured_tail: u64,
    }
}

mailbox_body! {
    /// Opaque backfill range parked until a newer house format attempts it once.
    BackfillRetryRow, max=127, ext=64, {
        /// Allocation whose resident bytes remain retained for this slot.
        allocation: AllocationId,
        /// Current slot awaiting interpretation of an opaque resident row.
        slot: SlotId,
        /// Earliest skipped sequence; later understood rows still progress.
        first_sequence: u64,
        /// Highest house format level which already attempted this parked range.
        format_level: u32,
    }
}

mailbox_body! {
    /// Restartable exact pending-bit recount with concurrent mutation adjustments.
    SlotAuditRow, max=138, ext=64, {
        /// Allocation whose immutable sequence namespace is scanned.
        allocation: AllocationId,
        /// Exact current or removed slot whose derived count is audited.
        slot: SlotId,
        /// First sequence not yet included in the partial count.
        next_sequence: u64,
        /// Last sequence captured when this recount began.
        captured_tail: u64,
        /// Scanned bits plus exact net deltas above the captured tail.
        counted: u32,
        /// An opaque row prevents replacing a count with an incomplete total.
        blocked: bool,
    }
}

fn validate_meta(row: &CopyMetaRow) -> Result<(), CanonicalShapeError> {
    if !row.pool.is_known() {
        return Err(CanonicalShapeError::unknown(row.pool.code()));
    }
    let header = row.header.decode().map_err(child_error)?;
    if row.sequence == 0
        || (row.pending_bitmap == 0) != row.retained_for_backfill
        || header.grant_id.is_zero() != row.author_slot.is_some()
        || (row.pool != PoolKind::ORDINARY && row.author_slot.is_some())
    {
        return Err(CanonicalShapeError::new(
            "invalid resident metadata binding",
        ));
    }
    Ok(())
}

fn validate_wake(row: &WakeRow) -> Result<(), CanonicalShapeError> {
    if !matches!(row.wake, Wake::MESSAGE | Wake::CALL) {
        return Err(CanonicalShapeError::unknown(row.wake.code()));
    }
    if row
        .dirty_since
        .checked_add(120_000)
        .is_none_or(|end| row.deadline > end)
        || row.deadline < row.dirty_since
        || row.next_attempt > row.deadline
    {
        return Err(CanonicalShapeError::new("invalid bounded wake schedule"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Physical metadata reserves ext independently of immutable ciphertext storage.
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::codec::{CanonicalBody, decode_canonical_body, encode_canonical_body};

    #[test]
    fn metadata_structural_bounds_are_exact() {
        macro_rules! check { ($($row:ty),* $(,)?) => { $(
            assert_eq!(<$row>::STRUCTURAL_MAX_BYTES, <$row>::MAX_BODY_BYTES);
            assert_eq!(<$row>::MAX_EXTENSION_BYTES, 64);
        )* }; }
        check!(
            CopyMetaRow,
            UsageRow,
            RateRow,
            WakeRow,
            ClearProgress,
            SlotAuditRow,
            BackfillRetryRow
        );
    }

    #[test]
    fn usage_and_rate_changes_keep_future_ignorable_fields() {
        let mut usage = UsageRow {
            items: 1,
            bytes: 4608,
            ext: Default::default(),
        };
        usage.ext.unknown.push(2, vec![9]);
        let encoded = encode_canonical_body(&usage).unwrap();
        let mut decoded: UsageRow = decode_canonical_body(&encoded).unwrap();
        decoded.items = 2;
        decoded.bytes = 9216;
        let restored: UsageRow =
            decode_canonical_body(&encode_canonical_body(&decoded).unwrap()).unwrap();
        assert_eq!(restored.ext, usage.ext);
        let mut rate = RateRow {
            window: 300,
            items: 1,
            bytes: 4096,
            ext: usage.ext,
        };
        let encoded = encode_canonical_body(&rate).unwrap();
        rate = decode_canonical_body(&encoded).unwrap();
        rate.window += 1;
        rate.items = 0;
        rate.bytes = 0;
        assert_eq!(rate.ext, restored.ext);
    }
}
