//! Operation request bodies; authorization remains a transport/service decision.

use super::copy::Copy;
use super::copy::SizeClass;
use super::copy::Wake;
use super::grants::GrantUpdate;
use super::ids::AllocationId;
use super::ids::CopyId;
use super::ids::GrantId;
use super::ids::SlotId;
use super::mailbox_body;
use super::provisioning::RootSlotRoster;
use super::provisioning::SignupRequest;
use super::records::RecordHead;
use super::records::RecordKind;
use super::validation::child_error;
use super::validation::strictly_ordered;
use super::work::Admission;
use super::work::WorkPurpose;
use crate::codec::CanonicalBytes;
use crate::governance::GovernanceEnvelope;
use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalShapeError, decode_canonical_body},
    push::{SEALED_PUSH_REGISTRATION_BODY_BYTES, SealedPushRegistration},
    wire::Ed25519Signature,
};

crate::wire::open_u16_registry!(
    /// Open reader role; future roles grant no access.
    AuthRole { RECOVERY=0, SLOT=1 }
);
impl crate::codec::ValidateField for AuthRole {}

mailbox_body! {
    /// Fetches service discovery, optionally requesting certified admission.
    Describe, max=778, ext=32, {
        /// Recovery-key-signed signup or explicit plan increase request.
        signup: Option<CanonicalBytes<SignupRequest, 743>>,
    }
}
mailbox_body! {
    /// Connection-bound reader authentication with optional pending activation.
    Auth, max=2198, ext=32, {
        /// Open role: 0 recovery key, 1 device slot key.
        role: AuthRole,
        /// Allocation whose data the authenticated reader requests.
        allocation: AllocationId,
        /// Device slot identity, or zero for recovery authentication.
        slot: SlotId,
        /// Pending-device activation proof capped at 2,048 canonical bytes.
        activation: Option<CanonicalBytes<GovernanceEnvelope, 2048>>,
        /// Exporter/request/body-bound possession proof.
        signature: Ed25519Signature,
    }; signature = signature; validate = validate_auth
}
mailbox_body! {
    /// Portable roster installation, shared by Allocate and SlotSet.
    ControlMutation, max=13533, ext=32, {
        /// Complete root-signed roster and service allocation certificate.
        roster: CanonicalBytes<RootSlotRoster, 11368>,
        /// Included slot whose key proves this request's possession.
        actor_slot: SlotId,
        /// Required proof when the actor is a pending slot.
        activation: Option<CanonicalBytes<GovernanceEnvelope, 2048>>,
        /// Actor slot's exporter/request/body-bound proof.
        signature: Ed25519Signature,
    }; signature = signature; validate = validate_control
}
/// Operation 03 installs a certified allocation using its included slot proof.
pub type Allocate = ControlMutation;
/// Operation 04 publishes a higher root-signed roster using its included slot proof.
pub type SlotSet = ControlMutation;

mailbox_body! {
    /// Explicit loss/compromise reset requiring direct seed recovery authority.
    Reset, max=11476, ext=32, {
        /// Replacement root-signed roster with fresh recovery state.
        roster: CanonicalBytes<RootSlotRoster, 11368>,
        /// Current control revision expected before this reset.
        expected_revision: u64,
        /// Recovery-key request proof, not an ordinary slot signature.
        signature: Ed25519Signature,
    }; signature = signature
}
mailbox_body! {
    /// Publishes a higher signed operating plan within the certified ceilings.
    PlanSet, max=11482, ext=32, {
        /// Signed roster carrying the approved operating plan.
        roster: CanonicalBytes<RootSlotRoster, 11368>,
        /// Included active slot transporting the root's existing signature.
        actor_slot: SlotId,
        /// Actor slot's exporter/request/body-bound proof.
        signature: Ed25519Signature,
    }; signature = signature; validate = validate_plan_set
}
mailbox_body! {
    /// Exact grant decisions installed by a current authenticated slot.
    GrantBatch, max=14177, ext=32, {
        /// Nonempty distinct updates sorted by kind and grant identity.
        grants: BoundedVec<CanonicalBytes<GrantUpdate, 219>, 64>,
    }; validate = validate_grants
}
mailbox_body! {
    /// One page of a declared bounded publication candidate.
    RecordPut, max=262343, ext=32, {
        /// Signed commitment shared by every page of this candidate.
        head: CanonicalBytes<RecordHead, 296>,
        /// Zero-based page position within the signed head's count.
        page_index: u32,
        /// Exact stored page bytes covered by the final ordered digest.
        page: BoundedBytes<{ super::records::MAX_RECORD_PAGE_BYTES }>,
        /// Owner-only superseded authority retirement day; zero requests the floor.
        retire_previous_day: u32,
    }; validate = validate_record_put
}
mailbox_body! {
    /// Read-grant proof over the full RecordGet, with only this signature omitted.
    RecordReadProof, max=144, ext=64, {
        /// Authority-read grant; it never authorizes recovery or inbox reads.
        grant_id: GrantId,
        /// Read-key signature bound to exporter, request ID and operation 09.
        signature: Ed25519Signature,
    }; signature = signature
}
mailbox_body! {
    /// Reads an exact or latest record using owner or authority-read credentials.
    RecordGet, max=220, ext=32, {
        /// Open record kind: 0 recovery, 1 policy, 2 authority.
        kind: RecordKind,
        /// Exact publisher record identity, or absent for latest.
        record_id: Option<[u8; 32]>,
        /// Requested zero-based page number.
        page_index: u32,
        /// Optional read grant, restricted to kind 2.
        read_proof: Option<CanonicalBytes<RecordReadProof, 144>>,
    }; validate = validate_record_get
}
mailbox_body! {
    /// Ordinary immutable copy submission with grant or authenticated-slot proof.
    Put, max=278861, ext=32, {
        /// Exact frozen header and ciphertext for this copy identity.
        copy: CanonicalBytes<Copy, 278762>,
        /// Grant proof, or the authenticated slot proof for grant zero.
        signature: Ed25519Signature,
    }; signature = signature
}
mailbox_body! {
    /// Writer-safe commitment lookup that does not expose body versus tombstone.
    Status, max=2161, ext=32, {
        /// Write grant, or zero with prior device-slot authentication.
        grant_id: GrantId,
        /// Nonempty ascending distinct copy identities.
        ids: BoundedVec<CopyId, {super::inbox::MAX_BATCH_ITEMS}>,
        /// Same write/slot possession proof as Put.
        signature: Ed25519Signature,
    }; signature = signature; validate = |value: &Status| super::inbox::validate_ids(value.ids.as_slice())
}
/// Maximum canonical `PushSet` body: full scalar widths, a maximal sealed
/// registration from [`SEALED_PUSH_REGISTRATION_BODY_BYTES`] and the region.
///
/// bound: object -- the size of one item; nothing accumulates.
const PUSH_SET_MAX_BYTES: usize = 10
    + 1
    + super::limits::prefix(SEALED_PUSH_REGISTRATION_BODY_BYTES)
    + SEALED_PUSH_REGISTRATION_BODY_BYTES
    + 32;

mailbox_body! {
    /// Updates only the authenticated slot's existing R5 registration.
    PushSet, max=PUSH_SET_MAX_BYTES, ext=32, {
        /// Nonzero monotonic owner decision, shared by enable and disable.
        decision_version: u64,
        /// Exact current canonical R5 blob, or absent to clear it.
        registration: Option<BoundedBytes<{ SEALED_PUSH_REGISTRATION_BODY_BYTES }>>,
    }; validate = validate_push
}
mailbox_body! {
    /// Content-free wake addressed to bounded sibling slots.
    SiblingWake, max=532, ext=32, {
        /// Nonempty ascending distinct siblings, excluding the authenticated caller.
        slots: BoundedVec<SlotId, 31>,
        /// Existing R5 wake code: message 1, call 2, none 3.
        wake: Wake,
    }; validate = validate_wake
}
/// Maximum grant/slot targets one SPACE_WAKE frame may name.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_SPACE_WAKE_TARGETS: usize = 256;
/// Fixed frame maximum: its length prefix, every target at full width, and the region.
///
/// bound: object -- the size of one item; nothing accumulates.
const SPACE_WAKE_MAX_BYTES: usize = 2 + MAX_SPACE_WAKE_TARGETS * (16 + 16) + 32;

mailbox_body! {
    /// Authorized content-free Space wake addressed to registered slots.
    SpaceWake, max=SPACE_WAKE_MAX_BYTES, ext=32, {
        /// Nonempty ascending distinct (wake grant, slot) targets.
        entries: BoundedVec<(GrantId, SlotId), MAX_SPACE_WAKE_TARGETS>,
    }; validate = validate_space_wake
}
mailbox_body! {
    /// Requests purpose-bound admission work; ordinary contact Put never needs it.
    WorkChallenge, max=115, ext=32, {
        /// Open purpose: 0 public request, 1 signup.
        purpose: WorkPurpose,
        /// Public request entry, or zero for signup.
        entry_id: [u8; 16],
        /// Admission subject or seed-derived allocation identity.
        subject: [u8; 32],
        /// Exact admission body hash excluding work and signature.
        body_hash: [u8; 32],
    }; validate = validate_work
}
mailbox_body! {
    /// First-contact submission restricted to the separate 4 KiB request pool.
    RequestPut, max=4786, ext=32, {
        /// Request ciphertext with size class exactly 1.
        copy: CanonicalBytes<Copy, 4329>,
        /// Invitation token or purpose-bound public-request work proof.
        admission: CanonicalBytes<Admission, 421>,
    }; validate = validate_request_put
}

fn validate_auth(value: &Auth) -> Result<(), CanonicalShapeError> {
    if !value.role.is_known() {
        return Err(CanonicalShapeError::unknown(value.role.code()));
    }
    if (value.role == AuthRole::RECOVERY) != value.slot.is_zero()
        || (value.role == AuthRole::RECOVERY && value.activation.is_some())
    {
        return Err(CanonicalShapeError::new(
            "authentication role and slot disagree",
        ));
    }
    Ok(())
}
fn validate_control(value: &ControlMutation) -> Result<(), CanonicalShapeError> {
    validate_actor(&value.roster, value.actor_slot, value.activation.is_some())
}
fn validate_plan_set(value: &PlanSet) -> Result<(), CanonicalShapeError> {
    validate_actor(&value.roster, value.actor_slot, false)
}
fn validate_actor(
    roster: &CanonicalBytes<RootSlotRoster, 11368>,
    actor: SlotId,
    has_activation: bool,
) -> Result<(), CanonicalShapeError> {
    let roster = roster.decode().map_err(child_error)?;
    for bytes in roster.slots.as_slice() {
        let slot = bytes.decode().map_err(child_error)?;
        if slot.slot == actor {
            if slot.pending != has_activation {
                return Err(CanonicalShapeError::new(
                    "actor activation presence must match its pending state",
                ));
            }
            return Ok(());
        }
    }
    Err(CanonicalShapeError::new(
        "actor is absent from the proposed roster",
    ))
}
fn validate_grants(value: &GrantBatch) -> Result<(), CanonicalShapeError> {
    let ids = value
        .grants
        .as_slice()
        .iter()
        .map(|bytes| {
            bytes
                .decode_preserving_unknown()
                .map(|(g, _)| (g.kind, g.id))
                .map_err(child_error)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if ids.is_empty() || !strictly_ordered(ids) {
        return Err(CanonicalShapeError::new(
            "grant batch must be nonempty, sorted and distinct",
        ));
    }
    Ok(())
}
fn validate_record_put(value: &RecordPut) -> Result<(), CanonicalShapeError> {
    let head = value.head.decode().map_err(child_error)?;
    if value.page_index >= head.page_count
        || value.page.is_empty()
        || value.page.len() > head.total_bytes as usize
        || (head.kind != RecordKind::ACCOUNT_AUTHORITY && value.retire_previous_day != 0)
    {
        return Err(CanonicalShapeError::new(
            "record page violates its declared head",
        ));
    }
    Ok(())
}
fn validate_record_get(value: &RecordGet) -> Result<(), CanonicalShapeError> {
    if !value.kind.is_known() {
        return Err(CanonicalShapeError::unknown(value.kind.code()));
    }
    if (value.read_proof.is_some() && value.kind != RecordKind::ACCOUNT_AUTHORITY)
        || (value.kind == RecordKind::REQUEST_POLICY && value.page_index != 0)
    {
        return Err(CanonicalShapeError::new(
            "invalid record read scope or policy page",
        ));
    }
    Ok(())
}
fn validate_push(value: &PushSet) -> Result<(), CanonicalShapeError> {
    if value.decision_version == 0 {
        return Err(CanonicalShapeError::new("zero push decision version"));
    }
    if let Some(bytes) = &value.registration {
        decode_canonical_body::<SealedPushRegistration>(bytes.as_slice()).map_err(child_error)?;
    }
    Ok(())
}
fn validate_space_wake(value: &SpaceWake) -> Result<(), CanonicalShapeError> {
    if value.entries.is_empty() || !strictly_ordered(value.entries.as_slice().iter().copied()) {
        return Err(CanonicalShapeError::new(
            "space wake targets must be nonempty, sorted and distinct",
        ));
    }
    Ok(())
}
fn validate_wake(value: &SiblingWake) -> Result<(), CanonicalShapeError> {
    if !value.wake.is_known() {
        return Err(CanonicalShapeError::unknown(value.wake.code()));
    }
    if value.slots.is_empty() || !strictly_ordered(value.slots.as_slice()) {
        return Err(CanonicalShapeError::new(
            "wake slots must be nonempty, sorted and distinct",
        ));
    }
    Ok(())
}
fn validate_work(value: &WorkChallenge) -> Result<(), CanonicalShapeError> {
    if !value.purpose.is_known() {
        return Err(CanonicalShapeError::unknown(value.purpose.code()));
    }
    if value.purpose == WorkPurpose::SIGNUP && value.entry_id != [0; 16] {
        return Err(CanonicalShapeError::new("signup work requires zero entry"));
    }
    Ok(())
}
fn validate_request_put(value: &RequestPut) -> Result<(), CanonicalShapeError> {
    let copy = value.copy.decode().map_err(child_error)?;
    let header = copy.header.decode().map_err(child_error)?;
    if header.wake != Wake::MESSAGE && header.wake != Wake::NONE {
        return Err(CanonicalShapeError::new(
            "request copy may only wake MESSAGE or NONE",
        ));
    }
    if header.size_class != SizeClass::KIB_4 {
        return Err(CanonicalShapeError::new(
            "request copy must use the 4 KiB class",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod actor_tests;
