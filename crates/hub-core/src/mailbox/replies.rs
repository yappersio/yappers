//! Explicit operation replies; only the documented success codes prove success.

use super::copy::Copy;
use super::ids::CopyId;
use super::inbox::GrantResult;
use super::inbox::MAX_BATCH_ITEMS;
use super::inbox::PendingEntry;
use super::inbox::check_result;
use super::mailbox_body;
use super::provisioning::AllocationCertificate;
use super::provisioning::Plan;
use super::records::RecordHead;
use super::service::Descriptor;
use super::service::StoreIntroduction;
use super::validation::child_error;
use super::validation::strictly_ordered;
use super::work::WorkOffer;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, CanonicalShapeError},
};

crate::wire::open_u16_registry!(
    /// Open AuthState results; unknown values imply no success.
    AuthState { READY=0, REBUILDING=1 }
);
impl crate::codec::ValidateField for AuthState {}
crate::wire::open_u16_registry!(
    /// Open ControlState results; unknown values imply no success.
    ControlState { APPLIED=0, REPLAY=1, FENCED=2 }
);
impl crate::codec::ValidateField for ControlState {}
crate::wire::open_u16_registry!(
    /// Open PutState results; unknown values imply no success.
    PutState { COMMITTED=0 }
);
impl crate::codec::ValidateField for PutState {}
crate::wire::open_u16_registry!(
    /// Open StatusState results; unknown values imply no success.
    StatusState { COMMITTED=0, GONE=1 }
);
impl crate::codec::ValidateField for StatusState {}
crate::wire::open_u16_registry!(
    /// Open GetState results; unknown values imply no success.
    GetState { BODY=0, GONE=1, BUDGET_EXHAUSTED=2 }
);
impl crate::codec::ValidateField for GetState {}
crate::wire::open_u16_registry!(
    /// Open PushState results; unknown values imply no success.
    PushState { ACCEPTED=0, UNSUPPORTED=1, RATE_LIMITED=2 }
);
impl crate::codec::ValidateField for PushState {}

mailbox_body! {
    /// Signed discovery and optional certified admission result.
    DescribeReply, max=3303, ext=32, {
        /// Complete service descriptor checked against the pinned service key.
        descriptor: CanonicalBytes<Descriptor, 2422>,
        /// Mandatory service-signed introduction for carried authority routes.
        introduction: CanonicalBytes<StoreIntroduction, 476>,
        /// Corrected clock sample, absent while the server clock is unhealthy.
        server_time_ms: Option<u64>,
        /// Present only for requested and admitted signup or plan approval.
        certificate: Option<CanonicalBytes<AllocationCertificate, 355>>,
    }
}
mailbox_body! {
    /// Reader authentication result and current control reconciliation markers.
    AuthReply, max=235, ext=32, {
        /// Durable store incarnation; changes fence admission after state loss.
        incarnation: [u8; 16],
        /// Digest of exact current grant decisions.
        grant_digest: [u8; 32],
        /// Digest of the accepted complete root-signed roster.
        roster_hash: [u8; 32],
        /// Current accepted roster/control revision.
        control_revision: u64,
        /// Exact current operating plan.
        plan: CanonicalBytes<Plan, 98>,
        /// Open state: 0 ready, 1 rebuilding.
        state: AuthState,
        /// Optional healthy clock sample, never client-history expiry authority.
        server_time_ms: Option<u64>,
    }; validate = |value: &AuthReply| check_result(value.state.code(), value.state.is_known())
}
mailbox_body! {
    /// Shared Allocate, SlotSet, Reset and PlanSet result.
    ControlReply, max=61, ext=32, {
        /// Accepted control revision after this request.
        control_revision: u64,
        /// Durable store incarnation observed by the mutation.
        incarnation: [u8; 16],
        /// Open state: 0 applied, 1 identical replay, 2 fenced.
        state: ControlState,
    }; validate = |value: &ControlReply| check_result(value.state.code(), value.state.is_known())
}
mailbox_body! {
    /// Exact grant reconciliation results corresponding to the request order.
    GrantBatchReply, max=5761, ext=32, {
        /// Digest of the resulting complete current grant ledger.
        digest: [u8; 32],
        /// Nonempty per-request outcomes; no default policy reconstruction.
        results: BoundedVec<CanonicalBytes<GrantResult, 88>, 64>,
    }; validate = |value: &GrantBatchReply| {
        if value.results.is_empty() { Err(CanonicalShapeError::new("empty grant results")) }
        else { Ok(()) }
    }
}
mailbox_body! {
    /// Publication progress echoes the publisher-chosen identity.
    RecordPutReply, max=65, ext=32, {
        /// Exact record identity supplied by the publishing device.
        record_id: [u8; 32],
        /// True only after all pages verify and current-pointer activation commits.
        complete: bool,
    }
}
mailbox_body! {
    /// Authenticated record head and one bounded encrypted page.
    RecordGetReply, max=262338, ext=32, {
        /// Signed head containing ciphertext digest and plaintext AAD hash.
        head: CanonicalBytes<RecordHead, 296>,
        /// Zero-based index of this returned page.
        page_index: u32,
        /// Exact immutable page bytes; no retirement metadata is disclosed.
        page: BoundedBytes<{ super::records::MAX_RECORD_PAGE_BYTES }>,
    }; validate = validate_record_page
}
mailbox_body! {
    /// Put and RequestPut success has exactly one meaning: durable admission.
    PutReply, max=35, ext=32, {
        /// Only 0 committed is supported, whether a body or tombstone remains.
        state: PutState,
    }; validate = |value: &PutReply| check_result(value.state.code(), value.state.is_known())
}
mailbox_body! {
    /// Writer-safe states in the same order as the requested copy identities.
    StatusReply, max=225, ext=32, {
        /// 0 committed for body/tombstone; 1 gone only when neither exists.
        states: BoundedVec<StatusState, MAX_BATCH_ITEMS>,
    }; validate = validate_status
}
mailbox_body! {
    /// A fair bounded scan result; empty inbox scans are valid and perform no write.
    PendingReply, max=13548, ext=32, {
        /// Distinct copy headers in ascending inbox sequence order.
        items: BoundedVec<CanonicalBytes<PendingEntry, 209>, MAX_BATCH_ITEMS>,
        /// Continuation hint; it never acknowledges or hides a permanent hole.
        next_after: u64,
        /// Whether the bounded scan has more work after its hint.
        more: bool,
    }; validate = validate_pending
}
mailbox_body! {
    /// One Get result per requested identity; a partial stream is incomplete.
    GetReply, max=278835, ext=32, {
        /// Original request position from zero through 63.
        index: u8,
        /// True only on the reply corresponding to the final requested ID.
        last: bool,
        /// 0 body, 1 gone, 2 byte budget exhausted.
        state: GetState,
        /// Requested copy identity for this reply position.
        id: CopyId,
        /// Present exactly for state 0 and bound to the same copy identity.
        copy: Option<CanonicalBytes<Copy, 278762>>,
    }; validate = validate_get
}
mailbox_body! {
    /// Count of acknowledgment entries processed for the authenticated slot.
    AckReply, max=33, ext=32, {
        /// Number of processed request entries, from one through 64.
        processed: u8,
    }; validate = |value: &AckReply| {
        if (1..=MAX_BATCH_ITEMS).contains(&usize::from(value.processed)) { Ok(()) }
        else { Err(CanonicalShapeError::new("invalid acknowledgment count")) }
    }
}
mailbox_body! {
    /// Destination-local PushSet or SiblingWake feature result.
    PushWakeReply, max=35, ext=32, {
        /// 0 accepted, 1 unsupported, 2 rate-limited; no message delivery claim.
        state: PushState,
    }; validate = |value: &PushWakeReply| check_result(value.state.code(), value.state.is_known())
}
mailbox_body! {
    /// Short-lived challenge honored without raising difficulty during solving.
    WorkChallengeReply, max=304, ext=32, {
        /// Exact endpoint-signed purpose-bound work offer.
        offer: CanonicalBytes<WorkOffer, 270>,
    }
}

fn validate_record_page(value: &RecordGetReply) -> Result<(), CanonicalShapeError> {
    let head = value.head.decode().map_err(child_error)?;
    if value.page_index >= head.page_count
        || value.page.is_empty()
        || value.page.len() > head.total_bytes as usize
    {
        return Err(CanonicalShapeError::new(
            "returned page violates its record head",
        ));
    }
    Ok(())
}
fn validate_status(value: &StatusReply) -> Result<(), CanonicalShapeError> {
    if value.states.is_empty() {
        return Err(CanonicalShapeError::new("empty status result"));
    }
    for state in value.states.as_slice() {
        check_result(state.code(), state.is_known())?;
    }
    Ok(())
}
fn validate_pending(value: &PendingReply) -> Result<(), CanonicalShapeError> {
    let mut sequences = Vec::with_capacity(value.items.len());
    let mut ids = std::collections::BTreeSet::new();
    // An entry this build does not know still binds its sequence and identity.
    for bytes in value.items.as_slice() {
        let (seq, id, _) = PendingEntry::inspect(bytes).map_err(child_error)?;
        if !ids.insert(id) || seq > value.next_after {
            return Err(CanonicalShapeError::new(
                "duplicate pending copy or invalid scan hint",
            ));
        }
        sequences.push(seq);
    }
    if !strictly_ordered(sequences) {
        return Err(CanonicalShapeError::new(
            "pending entries must be ordered by sequence",
        ));
    }
    Ok(())
}
fn validate_get(value: &GetReply) -> Result<(), CanonicalShapeError> {
    check_result(value.state.code(), value.state.is_known())?;
    if usize::from(value.index) >= MAX_BATCH_ITEMS
        || (value.state == GetState::BODY) != value.copy.is_some()
    {
        return Err(CanonicalShapeError::new(
            "invalid get result position or body presence",
        ));
    }
    if let Some(bytes) = &value.copy {
        let copy = bytes.decode().map_err(child_error)?;
        if copy.header.decode().map_err(child_error)?.copy_id != value.id {
            return Err(CanonicalShapeError::new(
                "get body identity differs from its result",
            ));
        }
    }
    Ok(())
}

impl PendingReply {
    /// Fixed maximum fields outside the canonical-byte entry collection.
    ///
    /// bound: object -- the size of one item; nothing accumulates.
    pub const MAX_FIXED_BODY_BYTES: usize =
        Self::MAX_BODY_BYTES - MAX_BATCH_ITEMS * PendingEntry::MAX_CANONICAL_BYTES;
    /// Complete conservative wire bound for a requested inbox page, including E64 framing.
    pub fn wire_bound_for(entries: usize) -> Option<usize> {
        if entries > MAX_BATCH_ITEMS {
            return None;
        }
        entries
            .checked_mul(PendingEntry::MAX_CANONICAL_BYTES)
            .and_then(|n| n.checked_add(Self::MAX_FIXED_BODY_BYTES))
            .and_then(|n| n.checked_add(super::ops::MailboxFrame::MAX_WIRE_OVERHEAD_BYTES))
    }
}
impl GetReply {
    /// Maximum complete result framing beyond the returned Copy bytes, including CB and E32/E64.
    pub const COPY_WIRE_OVERHEAD_BYTES: usize = Self::MAX_BODY_BYTES - Copy::MAX_BODY_BYTES
        + super::ops::MailboxFrame::MAX_WIRE_OVERHEAD_BYTES;
}
