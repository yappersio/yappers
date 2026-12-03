//! Bounded recipient inbox batches and their individually extensible entries.

use super::copy::CopyHeader;
use super::ids::CopyId;
use super::ids::GrantId;
use super::mailbox_body;
use super::validation::child_error;
use super::validation::strictly_ordered;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, CanonicalWireError, UnknownPart},
};

/// Common pending/get/ACK/status cardinality ceiling for one inbox operation.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_BATCH_ITEMS: usize = 64;

crate::wire::open_u16_registry!(
    /// Open acknowledgement disposition; only STORED is holder evidence.
    AckDisposition { STORED=0, NOT_ADDRESSED=1, REJECTED=2 }
);
impl crate::codec::ValidateField for AckDisposition {}
crate::wire::open_u16_registry!(
    /// Open per-grant reconciliation outcome. RETIRED: the store holds no row for the grant
    /// and its revision is at or below the allocation's revision floor, which the result's
    /// revision carries; the decision never applies and the owner drops its own row.
    GrantResultState { APPLIED=0, STALE=1, CONFLICT=2, RETIRED=3 }
);
impl crate::codec::ValidateField for GrantResultState {}

mailbox_body! {
    /// Result for one exact grant update; it conveys no message delivery evidence.
    GrantResult, max=88, ext=64, {
        /// Grant identity from the corresponding request entry.
        id: GrantId,
        /// Current accepted revision at this store.
        revision: u32,
        /// Open result: 0 applied, 1 stale, 2 conflict, 3 retired.
        state: GrantResultState,
    }; validate = |value: &GrantResult| check_result(value.state.code(), value.state.is_known())
}
mailbox_body! {
    /// One pending header; listing it never consumes its pending bit. An entry this
    /// build does not know keeps its page known, so the client parks only that entry.
    PendingEntry, max=209, ext=64, {
        /// Monotonic allocation inbox sequence.
        seq: u64,
        /// Exact authenticated copy header without downloading its body.
        header: CanonicalBytes<CopyHeader, 133>,
    }; retain_unknown = true
}
impl PendingEntry {
    /// Largest complete canonical-byte child, including its own length prefix.
    ///
    /// bound: object -- the size of one item; nothing accumulates.
    pub const MAX_CANONICAL_BYTES: usize =
        Self::MAX_BODY_BYTES + super::limits::prefix(Self::MAX_BODY_BYTES);

    /// Reads a listed entry's sequence and copy identity, and whether the entry or
    /// its header holds semantics this build does not know. An unknown entry's
    /// identity grants nothing; it only keys that entry's parked evidence.
    pub fn inspect(
        bytes: &CanonicalBytes<Self, 209>,
    ) -> Result<(u64, CopyId, Option<UnknownPart>), CanonicalWireError> {
        let (entry, unknown) = bytes.decode_preserving_unknown()?;
        let (header, _) = entry.header.decode_preserving_unknown()?;
        Ok((entry.seq, header.copy_id, unknown))
    }
}
mailbox_body! {
    /// Recipient disposition affecting only the authenticated slot's bit.
    AckEntry, max=99, ext=64, {
        /// Copy identity computed from authenticated logical metadata.
        copy_id: CopyId,
        /// 0 durably stored, 1 not addressed, 2 rejected; only 0 supplies evidence.
        disposition: AckDisposition,
    }; validate = |value: &AckEntry| check_result(value.disposition.code(), value.disposition.is_known())
}
mailbox_body! {
    /// Stateless bounded scan request; a sequence hint never consumes an item.
    Pending, max=43, ext=32, {
        /// Fair scan continuation hint, not a cumulative acknowledgment.
        after_seq: u64,
        /// Requested header count, from one through 64.
        limit: u8,
    }; validate = |value: &Pending| {
        if (1..=MAX_BATCH_ITEMS).contains(&usize::from(value.limit)) { Ok(()) }
        else { Err(CanonicalShapeError::new("pending limit must be 1 through 64")) }
    }
}
mailbox_body! {
    /// Nonconsuming body reads with an explicit aggregate response byte budget.
    Get, max=2086, ext=32, {
        /// Nonempty ascending distinct copy identities.
        ids: BoundedVec<CopyId, MAX_BATCH_ITEMS>,
        /// Maximum response copy bytes accepted by this receive turn.
        byte_budget: u32,
    }; validate = |value: &Get| validate_ids(value.ids.as_slice())
}
mailbox_body! {
    /// Independently extensible acknowledgment batch for one authenticated slot.
    Ack, max=6433, ext=32, {
        /// Nonempty entries ordered by distinct copy identity.
        entries: BoundedVec<CanonicalBytes<AckEntry, 99>, MAX_BATCH_ITEMS>,
    }; validate = validate_ack
}

pub(crate) fn check_result(code: u16, known: bool) -> Result<(), CanonicalShapeError> {
    if !known {
        Err(CanonicalShapeError::unknown(code))
    } else {
        Ok(())
    }
}
pub(crate) fn validate_ids(ids: &[CopyId]) -> Result<(), CanonicalShapeError> {
    if ids.is_empty() || !strictly_ordered(ids) {
        return Err(CanonicalShapeError::new(
            "copy batch must be nonempty, sorted and distinct",
        ));
    }
    Ok(())
}
fn validate_ack(value: &Ack) -> Result<(), CanonicalShapeError> {
    let ids = value
        .entries
        .as_slice()
        .iter()
        .map(|bytes| {
            bytes
                .decode()
                .map(|entry| entry.copy_id)
                .map_err(child_error)
        })
        .collect::<Result<Vec<_>, _>>()?;
    validate_ids(&ids)
}
