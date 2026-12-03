//! Exact grant policies and bounded ledgers preserved during synchronization.

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalShapeError, CanonicalWireError, decode_canonical_body,
        decode_canonical_body_preserving_unknown,
    },
};

use super::ids::{GrantId, SlotId, StoreId};
use super::mailbox_body;
use crate::codec::CanonicalBytes;

/// Maximum active write and authority-read grants in one store allocation:
/// room for a large circle (owner decision 2026-11-22: no friend-count wall).
/// The store charges every grant's bytes to the allocation's control budget,
/// so bytes, not this count, are the working bound.
///
/// bound: live -- live grants; freed when a grant is revoked.
pub const MAX_ACTIVE_GRANTS: usize = 32_768;
/// Maximum revoked or opaque grant decisions one ledger holds at once. A revoked decision is
/// held only until its store applies it (the revision floor then stands for it), so this
/// bounds revocations in flight and opaque future decisions, never the contacts ever revoked.
///
/// bound: live -- active grants and revocations in flight; a revoked decision leaves the ledger
/// once its store applies it under the revision floor (L12).
pub const MAX_RETIRED_GRANTS: usize = 65_536;
/// Combined bounded grant ledger count, including opaque no-rights decisions.
///
/// bound: live -- active grants and revocations in flight; a revoked decision leaves the ledger
/// once its store applies it under the revision floor (L12).
pub const MAX_GRANT_DECISIONS: usize = MAX_ACTIVE_GRANTS + MAX_RETIRED_GRANTS;
/// Structural maximum of [`StoreGrantState`]: every decision at its 221-byte
/// framed maximum, plus the store identity, count prefix and extension region.
///
/// bound: live -- active grants and revocations in flight; a revoked decision leaves the ledger
/// once its store applies it under the revision floor (L12).
pub const STORE_GRANT_STATE_MAX_BYTES: usize = 21_725_267;

crate::wire::open_u16_registry!(
    /// Store grant families; future kinds grant no rights in this build.
    GrantKind { WRITE = 0, AUTHORITY_READ = 1, WAKE = 2 }
);
crate::wire::open_u16_registry!(
    /// Permission decision state; future states grant no rights in this build.
    GrantState { ACTIVE = 0, REVOKED = 1 }
);
impl crate::codec::ValidateField for GrantKind {}
impl crate::codec::ValidateField for GrantState {}

crate::codec::extensions! {
    /// The grant ledger's optional fields.
    pub struct GrantLedgerExtensions {
        /// The allocation's revision floor: the highest revision of a revoked contact WRITE or
        /// AUTHORITY_READ decision the store applied and dropped (lifetime caps audit
        /// 2026-11-29, L12). A decision with no row at or below it is stale and never applies,
        /// and a new grant starts above it, so the store keeps no row per revoked contact.
        2 => revision_floor: u32,
    }
}

crate::codec::extensions! {
    /// A temporary ordinary WRITE grant addressed only to the checking device's own slot.
    pub struct GrantExtensions {
        /// Store-scoped read slot; constrained to one item, 8 KiB and no wakes.
        3 => probe_slot: super::ids::SlotId,
    }
}

mailbox_body! {
    /// Contact write permission including its complete resource policy.
    Grant, max = 134, ext = 64, ext_type=GrantExtensions, {
        /// Nonzero grant identity; zero is implicit slot-authorized history.
        id: GrantId,
        /// Ed25519 verification key for the contact's write proof.
        write_key: [u8; 32],
        /// Monotonic revision used for exact-byte convergence.
        revision: u32,
        /// Maximum resident copies charged to this grant.
        max_items: u16,
        /// Maximum resident bytes charged to this grant.
        max_bytes: u32,
        /// Additional store-side hourly message wake allowance.
        message_wakes_per_hour: u16,
        /// Additional store-side hourly call wake allowance.
        call_wakes_per_hour: u16,
        /// Open state code: 0 active, 1 revoked.
        state: GrantState,
    }; validate = validate_grant
}

mailbox_body! {
    /// Read permission restricted to account-authority records.
    AuthorityReadGrant, max = 120, ext = 64, {
        /// Authority-read permission identity.
        id: GrantId,
        /// Ed25519 verification key for record read possession.
        read_key: [u8; 32],
        /// Monotonic revision preserved with the exact policy bytes.
        revision: u32,
        /// Open state code: 0 active, 1 revoked.
        state: GrantState,
    }; validate = validate_read_grant
}

mailbox_body! {
    /// Content-free Space wake permission held by one waker endpoint for one member slot.
    WakeGrant, max = 134, ext = 64, {
        /// Stable nonzero grant identity reused across re-registration.
        id: GrantId,
        /// The member device slot this grant may wake, and no other.
        slot: SlotId,
        /// The only iroh endpoint allowed to present this grant.
        waker_endpoint: [u8; 32],
        /// Monotonic revision used for exact-byte convergence.
        revision: u32,
        /// Maximum wakes this grant allows in one rolling hour.
        wakes_per_hour: u16,
        /// Absolute expiry in Unix milliseconds.
        not_after_ms: u64,
        /// Open state code: 0 active, 1 revoked.
        state: GrantState,
    }; validate = validate_wake_grant
}

mailbox_body! {
    /// Open grant carrier; its canonical payload is never rebuilt from defaults.
    GrantUpdate, max = 219, ext = 64, ext_type=super::allocation_binding::AllocationBindingExtensions, {
        /// Open kind: 0 write Grant, 1 AuthorityReadGrant.
        kind: GrantKind,
        /// Identity that must equal the contained grant's identity.
        id: GrantId,
        /// Complete canonical grant, including its extension region.
        payload: BoundedBytes<134>,
    }; validate = validate_update; retain_unknown = true
}

mailbox_body! {
    /// Store-scoped current and retired exact grant decisions.
    StoreGrantState, max = STORE_GRANT_STATE_MAX_BYTES, ext = 64,
        ext_type = GrantLedgerExtensions, {
        /// Stable store identity for the enclosed grant namespace.
        store_id: StoreId,
        /// At most 32,768 active plus 65,536 pending-revoked or opaque grant decisions.
        updates: BoundedVec<CanonicalBytes<GrantUpdate, 219>, MAX_GRANT_DECISIONS>,
    }; validate = validate_store_state
}

fn validate_state(state: GrantState) -> Result<(), CanonicalShapeError> {
    if !state.is_known() {
        return Err(CanonicalShapeError::unknown(state.code()));
    }
    Ok(())
}

fn validate_store_state(state: &StoreGrantState) -> Result<(), CanonicalShapeError> {
    let mut identities = std::collections::BTreeSet::new();
    let (mut active, mut retired) = (0, 0);
    for bytes in state.updates.as_slice() {
        let (update, decision) = inspect_decision(bytes).map_err(super::validation::child_error)?;
        if !retained_pending_in_ledger(bytes).map_err(super::validation::child_error)? {
            return Err(CanonicalShapeError::new(
                "grant ledger holds a decision the GC rule drops",
            ));
        }
        if !identities.insert((update.kind, update.id)) {
            return Err(CanonicalShapeError::new(
                "grant ledger contains duplicate decisions",
            ));
        }
        if decision.is_some_and(|(_, state)| state == GrantState::ACTIVE) {
            active += 1;
        } else {
            retired += 1;
        }
    }
    if active > MAX_ACTIVE_GRANTS || retired > MAX_RETIRED_GRANTS {
        return Err(CanonicalShapeError::new(
            "grant ledger exceeds active or retired limit",
        ));
    }
    Ok(())
}

fn validate_grant(grant: &Grant) -> Result<(), CanonicalShapeError> {
    if let Some(slot) = grant.ext.probe_slot
        && (slot.is_zero()
            || grant.max_items != 1
            || grant.max_bytes > 8192
            || grant.message_wakes_per_hour != 0
            || grant.call_wakes_per_hour != 0)
    {
        return Err(CanonicalShapeError::new(
            "verification grants are slot-scoped, single-item and wake-free",
        ));
    }
    if grant.id.as_bytes() == &[0; 16] {
        return Err(CanonicalShapeError::new(
            "grant zero is implicit slot authority",
        ));
    }
    validate_state(grant.state)
}

fn validate_read_grant(grant: &AuthorityReadGrant) -> Result<(), CanonicalShapeError> {
    if grant.id.is_zero() {
        return Err(CanonicalShapeError::new(
            "grant zero is reserved for authenticated own-history",
        ));
    }
    validate_state(grant.state)
}

fn validate_wake_grant(grant: &WakeGrant) -> Result<(), CanonicalShapeError> {
    if grant.id.is_zero() {
        return Err(CanonicalShapeError::new(
            "grant zero is reserved for authenticated own-history",
        ));
    }
    if grant.slot.is_zero() || grant.waker_endpoint == [0; 32] || grant.not_after_ms == 0 {
        return Err(CanonicalShapeError::new(
            "wake grant needs a slot, an endpoint and an expiry",
        ));
    }
    validate_state(grant.state)
}

fn validate_update(update: &GrantUpdate) -> Result<(), CanonicalShapeError> {
    if update.id.is_zero() {
        return Err(CanonicalShapeError::new(
            "grant zero is implicit slot authority",
        ));
    }
    let (inner_id, unknown) = match update.kind {
        GrantKind::WRITE => {
            let (grant, unknown) =
                decode_canonical_body_preserving_unknown::<Grant>(update.payload.as_slice())
                    .map_err(super::validation::child_error)?;
            (grant.id, unknown)
        }
        GrantKind::AUTHORITY_READ => {
            let (grant, unknown) = decode_canonical_body_preserving_unknown::<AuthorityReadGrant>(
                update.payload.as_slice(),
            )
            .map_err(super::validation::child_error)?;
            (grant.id, unknown)
        }
        GrantKind::WAKE => {
            let (grant, unknown) =
                decode_canonical_body_preserving_unknown::<WakeGrant>(update.payload.as_slice())
                    .map_err(super::validation::child_error)?;
            (grant.id, unknown)
        }
        unknown => return Err(CanonicalShapeError::unknown(unknown.code())),
    };
    if update.id != inner_id {
        return Err(CanonicalShapeError::new(
            "grant carrier identity differs from payload",
        ));
    }
    match unknown {
        Some(part) => Err(CanonicalShapeError::from_unknown(part)),
        None => Ok(()),
    }
}

/// The grant GC rule for a settled ledger, applied the same way by the client's
/// digest and by the store's grant table: whether `bytes` stays once delivery
/// is done.
///
/// No revoked decision this build understands stays. A revoked provider-check grant (one
/// carrying `probe_slot`) leaves: its id comes from a fresh random tag of one check and is
/// never activated again. A revoked WAKE grant leaves: a later activation continues above
/// the revoked revision from the member device's high-water. A revoked contact WRITE or
/// AUTHORITY_READ grant leaves and raises the ledger's revision floor to its revision
/// ([`floored`]): a decision with no row at or below the floor never applies again, and a
/// later activation starts above it, so a ticket of an older revision never verifies again.
/// The ledger therefore holds the live grants, not one row per contact ever revoked
/// (lifetime caps audit 2026-11-29, L12). Opaque decisions stay.
pub fn retained_in_ledger(
    bytes: &CanonicalBytes<GrantUpdate, 219>,
) -> Result<bool, CanonicalWireError> {
    retained(bytes, false)
}

/// The same rule while a revoked decision is still being delivered to its store: the
/// owner's ledger holds a revoked contact or WAKE decision until the replayed `GrantBatch`
/// answers APPLIED (or RETIRED), then retires it. This is delivery state, never the settled
/// rule. A revoked provider-check grant leaves at once.
pub fn retained_pending_in_ledger(
    bytes: &CanonicalBytes<GrantUpdate, 219>,
) -> Result<bool, CanonicalWireError> {
    retained(bytes, true)
}

fn retained(
    bytes: &CanonicalBytes<GrantUpdate, 219>,
    pending: bool,
) -> Result<bool, CanonicalWireError> {
    let (update, decision) = inspect_decision(bytes)?;
    if decision.is_none_or(|(_, state)| state != GrantState::REVOKED) {
        return Ok(true);
    }
    match update.kind {
        GrantKind::WRITE => {
            let grant = decode_canonical_body::<Grant>(update.payload.as_slice())?;
            Ok(pending && grant.ext.probe_slot.is_none())
        }
        GrantKind::AUTHORITY_READ | GrantKind::WAKE => Ok(pending),
        _ => Ok(true),
    }
}

/// The revision of a decision the revision floor governs: a known contact WRITE grant (not a
/// provider check) or AUTHORITY_READ grant. Provider checks use one-shot random ids and WAKE
/// grants their device high-water, so neither is floored. `None` for every other decision.
pub fn floored(
    bytes: &CanonicalBytes<GrantUpdate, 219>,
) -> Result<Option<u32>, CanonicalWireError> {
    let (update, decision) = inspect_decision(bytes)?;
    let Some((revision, _)) = decision else {
        return Ok(None);
    };
    Ok(match update.kind {
        GrantKind::WRITE => decode_canonical_body::<Grant>(update.payload.as_slice())?
            .ext
            .probe_slot
            .is_none()
            .then_some(revision),
        GrantKind::AUTHORITY_READ => Some(revision),
        _ => None,
    })
}

/// The ledger's revision floor; zero when none was raised.
pub fn revision_floor(state: &StoreGrantState) -> u32 {
    state.ext.revision_floor.unwrap_or(0)
}

/// Reads the visible identity and only a fully understood policy decision.
/// Unknown kinds, states and critical fields remain opaque and grant no rights.
pub fn inspect_decision(
    bytes: &CanonicalBytes<GrantUpdate, 219>,
) -> Result<(GrantUpdate, Option<(u32, GrantState)>), CanonicalWireError> {
    let (update, unknown) = bytes.decode_preserving_unknown()?;
    if unknown.is_some() {
        return Ok((update, None));
    }
    let decision = match update.kind {
        GrantKind::WRITE => {
            let grant = decode_canonical_body::<Grant>(update.payload.as_slice())?;
            Some((grant.revision, grant.state))
        }
        GrantKind::AUTHORITY_READ => {
            let grant = decode_canonical_body::<AuthorityReadGrant>(update.payload.as_slice())?;
            Some((grant.revision, grant.state))
        }
        GrantKind::WAKE => {
            let grant = decode_canonical_body::<WakeGrant>(update.payload.as_slice())?;
            Some((grant.revision, grant.state))
        }
        _ => None,
    };
    Ok((update, decision))
}
