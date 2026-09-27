//! Inbound scoped-operation admission (ADR 0055, plan slice S10): the batch
//! pipeline behind [`ScopedRoomUseCases::import_operations`].
//!
//! [`ScopedRoomUseCases::admit_batch`] replaces `import_operations`'s former
//! per-operation, commit-per-round body (S6's temporary shortcut, recorded
//! in that slice's own commit) with one pass that, for every candidate
//! operation:
//!
//! 1. **Integrity** -- [`SignedRoomScopedOperation::validate_integrity`]
//!    recomputes the operation ID from its own body and checks the body's
//!    shape; the operation's own scope must also name this batch's room.
//!    Either failure is a permanent [`ScopedAdmissionRejectReason::Integrity`]
//!    / [`ScopedAdmissionRejectReason::WrongRoom`] rejection.
//! 2. **Historical signature** -- [`hub_room::verify_scoped_support_signature`]
//!    checks the device signature against the author account's accepted
//!    historical authority (see [`ScopedRoomUseCases::register_account_authority`]).
//!    An author whose authority is not registered anywhere yet is
//!    [`ScopedAdmissionPendingReason::UnknownAuthorAuthority`], never a
//!    rejection (owner decision 17 extended to authority, not only direct
//!    dependencies); so is an operation signed under a manifest the
//!    registered authority does not hold yet, which is
//!    [`ScopedAdmissionPendingReason::StaleAuthorAuthority`] (ADR 0055 plan
//!    slice S37b, owner decision 64: the author's account moved on, a device
//!    added say, since this device last learned its authority). A registered
//!    authority that itself rejects the exact signature/device/manifest
//!    binding is [`ScopedAdmissionRejectReason::Signature`], and so is one
//!    that rejects a device loss's manifest provenance
//!    ([`hub_room::verify_device_loss_provenance`], ADR 0055 plan slice
//!    S37g). An operation whose signing device the author's current
//!    manifest no longer holds active waits, as
//!    [`ScopedAdmissionPendingReason::RevokedDeviceUncut`], while neither the
//!    room nor the batch holds a loss of that device (owner decision 88):
//!    it was signed under an older manifest, and nothing would cut it yet.
//!    None of these wait: the local account's own devices' operations, which
//!    its devices state the losses from; one a verified candidate by an
//!    active device of a member rests on, through any candidate of the call
//!    or the pending buffer -- an acceptance of its invite, say -- so a cold
//!    pull never strands what others built on behind a loss that arrives
//!    last; and the Space's genesis
//!    while the room holds none, or the account's acceptance of an invite
//!    while the Space holds no membership of it, since the loss is stated in
//!    the name of the membership they found. What the loss then arrives to
//!    cut, governance and the content index cut. An operation whose
//!    signature verified keeps the proof ([`hub_room::VerifiedRoomScopedOperation`],
//!    ADR 0055 plan slice S46d) while it waits, in the pending buffer or,
//!    staged, beside the mailbox intake, so a later admission of it checks
//!    its signature no more, and the store commits proofs alone.
//! 3. **Governance** -- the governance operations that passed steps 1-2 are
//!    grouped by the channel their scope names, the Space's own operations
//!    forming one group of their own, and each group is folded, together
//!    with every durably admitted operation of the scopes it names, into
//!    exactly one reduction (`reduced_state_cache::fold_candidates`, ADR 0055
//!    plan slices S28b and P2: the scopes' cached reduction extended by what
//!    they gained since and the candidates whenever
//!    [`hub_room::extend_scoped_space`] can do so exactly, else one
//!    [`hub_room::reduce_scoped_space`] call over everything; handed back to
//!    the cache once step 5 committed, without the candidates it did not
//!    admit). The reducer's own fixed point admits a group delivered in any
//!    order in this one fold. A channel's group one of whose candidates
//!    still waits is folded again with the operations the Space's group
//!    admitted, since a channel's governance may name them. Until the
//!    subject model (ADR 0055 plan slice S46m), governance goes through these
//!    per-scope folds alone; no fold holds a writer lane any more (plan
//!    slice S46d). A same-scope previous operation or causal parent, or a
//!    cross-scope reference (a target-invite acceptance, a channel-access
//!    grant's membership reference) that resolves to nothing admitted
//!    anywhere in its fold is [`ScopedAdmissionPendingReason::MissingReference`]
//!    (owner decision 17); anything the reducer rejects outright is
//!    [`ScopedAdmissionRejectReason::Authorization`].
//!
//!    A group whose fold would pass the reducer's operation ceiling,
//!    `hub_room::MAX_SCOPED_SPACE_OPERATIONS`, stops no other group. When
//!    what its scopes hold already fits, as many of its candidates as still
//!    fit are admitted, in each author's chain order; the rest, or the whole
//!    group when nothing fits, is set aside: a staged one stays in the
//!    mailbox intake ([`ScopedAdmissionPendingReason::FoldCeiling`]), any
//!    other is dropped with [`ScopedAdmissionRejectReason::FoldFailed`] and
//!    never buffered or retried, and so is every candidate waiting on a
//!    dropped one, so nothing is chased that would only be dropped again. A
//!    session carrying them goes on.
//! 4. **Content** (ADR 0055 plan slice S46d, `super::index`) -- every
//!    writer-lane operation that passed steps 1-2 is judged by its own lane
//!    position against the governance step 3 leaves, never by a fold of its
//!    channel's content: its content decodes, its lane's incarnation is
//!    admitted and founds its author's membership, its previous operation
//!    and same-lane causal parents are stored, its chain stays within its
//!    store bound, and its author holds a source of access to the channel.
//!    What passes is stored with its standing -- with effect, without it,
//!    or held on an epoch not announced yet -- an edit, reaction or tombstone
//!    whose message has not arrived included, which joins that message once
//!    it does, and a position a missing channel statement holds, which the
//!    chain's profile holds until the statement arrives. A missing
//!    incarnation, predecessor or source of access is
//!    [`ScopedAdmissionPendingReason::MissingReference`]; content that does
//!    not decode, a lane that is not its author's or a broken chain is
//!    [`ScopedAdmissionRejectReason::Authorization`]; a position above its
//!    chain's store bound is [`ScopedAdmissionRejectReason::RefusedAboveCut`],
//!    and so is every later one of that chain, refused before its signature
//!    is checked, until the chain's store floor moves. Candidates are judged
//!    again while any is stored, so the order of a batch loses nothing.
//! 5. **One atomic commit** -- every genuinely new admission of every group
//!    and the channel objects whose publication was admitted are committed
//!    together in exactly one [`hub_store::Store::commit_room_scoped_admission`]
//!    call -- or, for operations that arrived from peers (pulled, pushed,
//!    imported or staged by a Space mailbox), one
//!    [`hub_store::Store::commit_room_scoped_relayed_admission`] call (ADR
//!    0055 plan slice P1), which does not wait for the disk -- with the
//!    content index's rows in the same transaction: the stored content's,
//!    the chain states and fallout the governance of the batch changed, its
//!    losses' snapshots and the first chunk of that fallout
//!    ([`index::IndexBatch::finish`]); the rest of the fallout is applied
//!    right after, in transactions of its own ([`index::drain`]). A crash
//!    before the store's next immediately durable commit loses a relayed
//!    batch, which is safe: a peer sent every one of its operations, and
//!    anti-entropy fetches them again, at the latest in the next session's
//!    opening heads round; a staged one stays in the mailbox intake until
//!    the intake removal after the commit, itself immediately durable, makes
//!    the commit durable too. This device's own authored operations never
//!    pass through here, and stay immediately durable.
//!    Nothing this module rejects, and no object this module cannot verify,
//!    is ever stored. A sealed channel epoch key travels as an ordinary
//!    `CHANNEL_KEY_EPOCH_SEALED` operation (ADR 0055 plan slice S27b2, owner
//!    decision 26), authorized by step 3 like any other governance.
//!
//! A candidate's companion objects -- whether supplied on this exact call or
//! carried forward from an earlier call's [`registry::PendingScopedOperation`]
//! entry -- are pooled together before step 5 decides what to commit, and an
//! operation that is still pending after this call keeps its own pool entry
//! in the new pending buffer. This matters because a later call that finally
//! resolves a missing reference is typically a targeted "chase"
//! `WantOps`/`OpsPush` naming only that reference (see `super::sync`): it
//! never re-supplies the object a still-pending `MESSAGE` operation needed
//! on the call that first saw it, so without carrying it forward here,
//! admitting that operation later would leave its ciphertext permanently
//! unrecoverable even though the operation itself is durably admitted.
//!
//! Operations a Space mailbox delivered (ADR 0055 plan slice M07f, see
//! `super::mailbox_ingress`) join the same pool from their durable intake
//! table ([`hub_store::Store::room_scoped_mailbox_intake`]), with their
//! objects, on every call for their room, whatever that call was handed.
//! They count against the intake's own per-room bound, not the in-memory
//! buffer's, and one still pending stays in the intake rather than moving to
//! the buffer; one admitted, durable already or rejected leaves the intake
//! after the commit.
//!
//! No Automerge/CRDT document is built anywhere on this path (the
//! "quadratic staging" risk this slice's plan calls out): every dependency
//! and authorization decision above is a direct point lookup, a call into
//! the pure S3 reducer, or a read of the content index.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, PoisonError},
};

use hub_core::{
    bounded::BoundedVec,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{
        AccountId, ChannelObjectCommitmentDigest, DeviceId, RoomChannelId, RoomId, RoomOperationId,
        RoomScopeId,
    },
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomChannelAccessGrantee, decode_room_scoped_control_action,
    },
    room_scoped_operation::{RoomScopedOperationShapeError, SignedRoomScopedOperation},
    room_scoped_support::RoomScopedSupportOperation,
    wire::WireVersion,
};
use hub_room::{
    AcceptedRoomAccountAuthority, ScopedAuthorization, ScopedRejectReason, ScopedSpaceError,
    ScopedSpaceState, ScopedSupportSignatureError, VerifiedRoomScopedOperation,
};
use hub_store::{RoomScopedAdmissionBatch, RoomScopedAdmissionObject, RoomScopedIndexDelta};

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, derived,
    index::{self, ContentJudgment},
    objects, reduced_state_cache, registry,
};
use crate::{MAX_STATE_INVALIDATION_SCOPES, StateInvalidationScope};

/// Typed reason one batch operation is still pending after
/// [`ScopedRoomUseCases::admit_batch`]. Owner decision 17: evidence that is
/// simply unknown or not yet resolved is always pending, never rejected, so
/// delivery order can never turn a genuinely valid operation into a
/// permanent rejection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedAdmissionPendingReason {
    /// No accepted account authority is registered for this operation's
    /// author account yet (see
    /// [`ScopedRoomUseCases::register_account_authority`]), so its
    /// historical signature cannot be checked.
    UnknownAuthorAuthority { account_id: AccountId },
    /// ADR 0055 plan slice S37b, owner decision 64: the author's registered
    /// authority lacks the manifest this operation names, so a newer one of
    /// the author's account may hold it. Fetched through the same account
    /// authority relay as [`Self::UnknownAuthorAuthority`], never rejected:
    /// a manifest is content-addressed, so the named one either arrives with
    /// a newer authority or never verifies.
    StaleAuthorAuthority { account_id: AccountId },
    /// [`hub_room::authorize_scoped_operation`] reports evidence this
    /// operation needs that is not admitted anywhere in this batch or the
    /// durable store yet: each pair names the scope the missing reference
    /// belongs to and its exact operation ID.
    MissingReference {
        missing: Vec<(RoomScopeIdBody, RoomOperationId)>,
    },
    /// ADR 0055 plan slice S37g, owner decision 88: the author's current
    /// manifest no longer holds the device that signed this operation --
    /// signed under an older one -- and neither the room nor this batch
    /// holds a loss of that device yet, so nothing would cut what it wrote
    /// after its revocation. It waits for the loss, which any device of the
    /// account authors, bounded like [`Self::StaleAuthorAuthority`] but
    /// counted apart ([`registry::PendingScopedOperation::uncut`]).
    RevokedDeviceUncut {
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
    },
    /// A Space mailbox staged this governance operation, and its group's
    /// fold -- its channel's governance, or the Space's own scopes when
    /// `channel_id` is `None` -- has no room left for it under the reducer's
    /// operation ceiling (`hub_room::MAX_SCOPED_SPACE_OPERATIONS`): it stays
    /// in the mailbox intake, which bounds and expires it, and nothing is
    /// asked of any peer for it.
    FoldCeiling { channel_id: Option<RoomChannelId> },
}

/// One operation still pending admission; it remains in the room's bounded
/// pending buffer and is retried on the next [`ScopedRoomUseCases::admit_batch`]
/// call, including one supplying no new operations at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedAdmissionPending {
    pub operation_id: RoomOperationId,
    pub reason: ScopedAdmissionPendingReason,
}

/// A permanent, typed reason one batch operation was rejected. Rejected
/// operations are never stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedAdmissionRejectReason {
    /// The operation's own ID does not recompute from its body, or the
    /// body's shape is invalid.
    Integrity(RoomScopedOperationShapeError),
    /// The operation names a different room than the one being admitted
    /// into.
    WrongRoom,
    /// The device signature does not verify under the author's accepted
    /// historical authority -- a *registered* authority that itself
    /// rejects the exact signature/device/manifest binding, never simply
    /// "not yet known" (that is
    /// [`ScopedAdmissionPendingReason::UnknownAuthorAuthority`] or, for a
    /// manifest the authority lacks,
    /// [`ScopedAdmissionPendingReason::StaleAuthorAuthority`]).
    Signature(ScopedSupportSignatureError),
    /// The S3 authorization reducer ([`hub_room::authorize_scoped_operation`])
    /// rejects the operation outright.
    Authorization(ScopedRejectReason),
    /// The fold of the governance operation's group -- its channel's
    /// governance, or the Space's own scopes when `channel_id` is `None` --
    /// has no room for it
    /// under the operations the reducer folds at once (`error`,
    /// `hub_room::MAX_SCOPED_SPACE_OPERATIONS`), or it waits on an operation
    /// dropped so, so this device cannot judge it and drops it rather than
    /// retrying it with every later call. Not a verdict on the operation: a
    /// peer may offer it again, and it is judged then as ever.
    FoldFailed {
        channel_id: Option<RoomChannelId>,
        error: ScopedSpaceError,
    },
    /// ADR 0055 plan slice S37d: the operation names a manifest no authority
    /// of `account_id`, its author, this device held while it waited
    /// [`SCOPED_STALE_AUTHORITY_ATTEMPTS`] judgements and
    /// [`SCOPED_STALE_AUTHORITY_WAIT`] (see
    /// [`registry::PendingWait`]): the relay fetches only an
    /// account's newest authority, and every manifest that authority's
    /// history held verifies already, so this one would never arrive. Not a
    /// verdict on the operation: a peer may offer it again once this device
    /// holds the manifest.
    StaleAuthorityExpired { account_id: AccountId },
    /// ADR 0055 plan slice S37g: the operation's signing device is revoked
    /// and no loss of it reached this room while the operation waited
    /// [`SCOPED_STALE_AUTHORITY_ATTEMPTS`] judgements -- admissions of the
    /// room and its anti-entropy rounds -- and [`SCOPED_STALE_AUTHORITY_WAIT`]
    /// as [`ScopedAdmissionPendingReason::RevokedDeviceUncut`]. Not a verdict on
    /// the operation: a peer may offer it again once the loss is here, and it
    /// is judged against that loss then.
    RevokedDeviceUncutExpired {
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
    },
    /// ADR 0055 plan slice S37d: the room's pending buffer held more than
    /// [`registry::MAX_PENDING_IMPORT_OPERATIONS`] operations still waiting
    /// after this call, and this was among the oldest of them, dropped to
    /// make room. Not a verdict on the operation: a later round asks for it
    /// again once what it waits on has arrived.
    PendingBufferFull,
    /// ADR 0055 plan slice S37d: the operation waits on `missing`, which
    /// this call dropped for a reason of its own -- its author's manifest
    /// never arrived, or the pending buffer had no room for it -- so it could
    /// not be admitted before a peer offers `missing` again. Not a verdict on
    /// the operation.
    DependencyDropped { missing: RoomOperationId },
    /// ADR 0055 plan slice S46d (design section 3.2, decision 94): the
    /// writer-lane operation lies above its chain's store bound -- more than
    /// `index::STORE_BOUND` positions above the chain's store floor, which
    /// no statement's cutoff keeps -- or at or above a position of its chain
    /// refused so before. Never stored; a peer may offer it again once the
    /// chain's store floor moves, which clears the refusal.
    RefusedAboveCut,
}

/// ADR 0055 plan slice S37d: how many judgements -- admissions of the room,
/// and the anti-entropy rounds its author's authority was asked for in -- an
/// operation waiting on a newer authority of its author sees before it may
/// be dropped ([`ScopedAdmissionRejectReason::StaleAuthorityExpired`]).
pub(super) const SCOPED_STALE_AUTHORITY_ATTEMPTS: u32 = 8;

/// ADR 0055 plan slice S37d: how long an operation waits on a newer
/// authority of its author before it may be dropped: ten anti-entropy
/// intervals, every session of this device asking its peer each time.
pub(super) const SCOPED_STALE_AUTHORITY_WAIT: std::time::Duration =
    std::time::Duration::from_secs(300);

/// One rejected operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedAdmissionRejection {
    pub operation_id: RoomOperationId,
    pub reason: ScopedAdmissionRejectReason,
}

/// One operation an admission call's own commit newly admitted, with its
/// scope and author: what a session acknowledges to the peer that authored it
/// (plan slice M07e1, ADR 0055 owner decision 57; see `super::delivery`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedNewlyAdmitted {
    pub operation_id: RoomOperationId,
    pub scope: RoomScopeIdBody,
    pub author_account_id: AccountId,
}

/// Outcome of one [`ScopedRoomUseCases::admit_batch`] call.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct ScopedAdmissionReport {
    pub admitted: Vec<RoomOperationId>,
    pub pending: Vec<ScopedAdmissionPending>,
    pub rejected: Vec<ScopedAdmissionRejection>,
    /// Of `admitted`, what this call's own commit admitted, never an
    /// operation that was durable already (plan slice M07e1).
    pub newly_admitted: Vec<ScopedNewlyAdmitted>,
}

/// How a batch handed to [`ScopedRoomUseCases::admit_batch_with_arrival`]
/// reached this device (ADR 0055 plan slices S26 and M11c): the session it
/// arrived on, if any -- `registry::ScopedLiveAdmission::origin` -- and how
/// each operation it newly admits was admitted ([`registry::ScopedAdmissionPath`]), which decides
/// what the room's gossip driver does with it. An operation the batch did
/// not carry, released from the pending buffer by it, is always
/// [`registry::ScopedAdmissionPath::Released`].
#[derive(Debug)]
pub(super) enum ScopedArrival {
    /// Imported with no session, or pulled over the session with `origin`:
    /// an `OpsPush` answering `WantOps`, or the re-admission a relayed
    /// authority starts.
    Pulled { origin: Option<AccountId> },
    /// The joiner's acceptance the issuer of a join exchange admits, over
    /// the session with `origin`.
    JoinAcceptance { origin: AccountId },
    /// An eager push from `from`, each operation at its round.
    Pushed {
        from: AccountId,
        rounds: BTreeMap<RoomOperationId, u16>,
    },
}

impl ScopedArrival {
    /// The session this batch arrived on, if any.
    fn origin(&self) -> Option<AccountId> {
        match self {
            Self::Pulled { origin } => *origin,
            Self::JoinAcceptance { origin } => Some(*origin),
            Self::Pushed { from, .. } => Some(*from),
        }
    }

    /// How `operation_id`, newly admitted by this batch, was admitted:
    /// `supplied` names what the batch carried itself.
    fn path(
        &self,
        supplied: &BTreeSet<RoomOperationId>,
        operation_id: RoomOperationId,
    ) -> registry::ScopedAdmissionPath {
        if !supplied.contains(&operation_id) {
            return registry::ScopedAdmissionPath::Released;
        }
        match self {
            Self::Pulled { .. } => registry::ScopedAdmissionPath::Pulled,
            Self::JoinAcceptance { .. } => registry::ScopedAdmissionPath::Broadcast,
            Self::Pushed { from, rounds } => match rounds.get(&operation_id) {
                Some(round) => registry::ScopedAdmissionPath::Pushed {
                    from: *from,
                    round: *round,
                },
                None => registry::ScopedAdmissionPath::Pulled,
            },
        }
    }
}

/// Narrows one [`ScopedAdmissionRejectReason`] down to the S3 reducer's own
/// [`ScopedRejectReason`], for [`super::ScopedImportReport`]'s source-compatible
/// return type. `Integrity`, `Signature`, `FoldFailed`,
/// `StaleAuthorityExpired`, `RevokedDeviceUncutExpired` and
/// `RefusedAboveCut` are admission-pipeline stages `import_operations`
/// never distinguished before S10, so each folds into
/// [`ScopedRejectReason::InvalidPayload`]; a caller
/// that needs the precise reason should call
/// [`ScopedRoomUseCases::admit_batch`] directly.
pub(super) fn legacy_reject_reason(reason: &ScopedAdmissionRejectReason) -> ScopedRejectReason {
    match reason {
        ScopedAdmissionRejectReason::WrongRoom => ScopedRejectReason::WrongRoom,
        ScopedAdmissionRejectReason::Authorization(reason) => *reason,
        ScopedAdmissionRejectReason::Integrity(_)
        | ScopedAdmissionRejectReason::Signature(_)
        | ScopedAdmissionRejectReason::FoldFailed { .. }
        | ScopedAdmissionRejectReason::StaleAuthorityExpired { .. }
        | ScopedAdmissionRejectReason::RevokedDeviceUncutExpired { .. }
        | ScopedAdmissionRejectReason::PendingBufferFull
        | ScopedAdmissionRejectReason::DependencyDropped { .. }
        | ScopedAdmissionRejectReason::RefusedAboveCut => ScopedRejectReason::InvalidPayload,
    }
}

/// `operation`'s own companion object, if it is a `MESSAGE` naming one
/// present in `carried_objects` -- the pool lookup that lets a still-pending
/// operation keep exactly its own evidence in the new pending buffer, per
/// the module doc. Anything other than a `MESSAGE`, or one whose publication
/// does not decode, simply has none.
fn object_for_operation(
    operation: &SignedRoomScopedOperation,
    carried_objects: &BTreeMap<ChannelObjectCommitmentDigest, RoomScopedAdmissionObject>,
) -> Vec<RoomScopedAdmissionObject> {
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
        return Vec::new();
    }
    let Ok(publication) = decode_scoped_channel_publication(operation) else {
        return Vec::new();
    };
    let Ok(digest) = derive_channel_object_commitment_digest(&publication.commitment) else {
        return Vec::new();
    };
    carried_objects.get(&digest).cloned().into_iter().collect()
}

/// Whether `action` defines, updates or deletes a role, assigns or unassigns
/// one, or appoints or removes a system Admin (ADR 0055 plan slice S33a,
/// owner decision 30): what changes a member's permissions.
fn is_role_action(action: &DecodedRoomScopedControlAction) -> bool {
    matches!(
        action,
        DecodedRoomScopedControlAction::RoleDefined(_)
            | DecodedRoomScopedControlAction::RoleUpdated(_)
            | DecodedRoomScopedControlAction::RoleDeleted(_)
            | DecodedRoomScopedControlAction::RoleAssigned(_)
            | DecodedRoomScopedControlAction::RoleUnassigned(_)
            | DecodedRoomScopedControlAction::AdminAppointed(_)
            | DecodedRoomScopedControlAction::AdminRemoved(_)
    )
}

/// Whether `operation`, a channel's, changes the Space list's summary of
/// its Space for `local_account_id`, whose channel count counts the channels
/// that exist, are not deleted and that account reads: a channel created or
/// deleted (ADR 0055 plan slice S41c), a grant that may reach the account --
/// to it, to a role or to everyone -- or any revocation, which may end one.
/// Only a governance operation is decoded.
fn changes_space_summary(
    operation: &SignedRoomScopedOperation,
    local_account_id: AccountId,
) -> bool {
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::GOVERNANCE {
        return false;
    }
    match decode_room_scoped_control_action(operation) {
        Ok(
            DecodedRoomScopedControlAction::ChannelCreated(_)
            | DecodedRoomScopedControlAction::ChannelArchived(_)
            | DecodedRoomScopedControlAction::ChannelAccessRevoked(_),
        ) => true,
        Ok(DecodedRoomScopedControlAction::ChannelAccessGranted(action)) => match action.grantee {
            RoomChannelAccessGrantee::Member { account_id, .. } => account_id == local_account_id,
            RoomChannelAccessGrantee::Role { .. } | RoomChannelAccessGrantee::Everyone => true,
        },
        _ => false,
    }
}

/// Reports each of `candidates`, one group of step 3, by `state`, the
/// group's fold: admitted (into `admitted_ops` too), rejected, or pending
/// on what it still misses (into `pending_operations` too). Returns the
/// admitted ones, in `candidates`' order, for step 5 to commit.
fn judge_candidates(
    state: &ScopedSpaceState,
    candidates: Vec<SignedRoomScopedOperation>,
    report: &mut ScopedAdmissionReport,
    admitted_ops: &mut BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
    pending_operations: &mut Vec<SignedRoomScopedOperation>,
) -> Vec<SignedRoomScopedOperation> {
    let mut admitted = Vec::new();
    for operation in candidates {
        let operation_id = operation.unsigned.operation_id;
        if state.is_admitted(operation_id) {
            report.admitted.push(operation_id);
            admitted.push(operation.clone());
            admitted_ops.insert(operation_id, operation);
        } else if let Some(reason) = state.rejection_reason(operation_id) {
            report.rejected.push(ScopedAdmissionRejection {
                operation_id,
                reason: ScopedAdmissionRejectReason::Authorization(*reason),
            });
        } else {
            let missing = match hub_room::authorize_scoped_operation(state, &operation) {
                ScopedAuthorization::Pending { missing } => missing,
                // Unreachable given the reducer's own fixed-point invariant,
                // extended or not (a leftover operation's final verdict is
                // always `Pending` or `Reject`, never `Admit` or `NoEffect`);
                // kept total rather than panicking.
                ScopedAuthorization::Admit
                | ScopedAuthorization::NoEffect(_)
                | ScopedAuthorization::Reject(_) => Vec::new(),
            };
            report.pending.push(ScopedAdmissionPending {
                operation_id,
                reason: ScopedAdmissionPendingReason::MissingReference { missing },
            });
            pending_operations.push(operation);
        }
    }
    admitted
}

/// One group of step 3's candidates, folded as far as the reducer's
/// operation ceiling lets it (`ScopedRoomUseCases::fold_candidate_group`).
struct GroupFold {
    /// The fold `fitting` is judged by; `None` when nothing of the group
    /// fits.
    fold: Option<reduced_state_cache::CandidateFold>,
    /// The candidates the fold holds.
    fitting: Vec<SignedRoomScopedOperation>,
    /// The candidates past the ceiling, with the reducer's refusal that put
    /// them there.
    overflow: Option<(ScopedSpaceError, Vec<SignedRoomScopedOperation>)>,
}

impl GroupFold {
    /// Whether a candidate the fold holds is left unadmitted.
    fn leaves_waiting(&self) -> bool {
        self.fold.as_ref().is_some_and(|fold| {
            let state = fold.state();
            self.fitting
                .iter()
                .any(|operation| !state.is_admitted(operation.unsigned.operation_id))
        })
    }

    /// Every candidate of the group, folded or not, to fold again.
    fn into_candidates(self) -> Vec<SignedRoomScopedOperation> {
        let mut candidates = self.fitting;
        if let Some((_, overflow)) = self.overflow {
            candidates.extend(overflow);
        }
        candidates
    }
}

/// Where a candidate goes when its group's fold has room for only some: by
/// its author's chain position, so every device chain keeps a prefix, then
/// by id.
fn lane_position(operation: &SignedRoomScopedOperation) -> (u64, RoomOperationId) {
    (
        operation.unsigned.id_body.author_seq,
        operation.unsigned.operation_id,
    )
}

/// Folds `context` and `candidates` together over the committed reduction of
/// `scopes` (`reduced_state_cache::fold_candidates`); the inner `Err` is the
/// reducer's own refusal to fold that many operations.
fn fold_group(
    cache: &reduced_state_cache::ReducedStateCache,
    store: &hub_store::Store,
    room_id: RoomId,
    scopes: &[RoomScopeIdBody],
    context: &[SignedRoomScopedOperation],
    candidates: &[SignedRoomScopedOperation],
) -> Result<Result<reduced_state_cache::CandidateFold, ScopedSpaceError>, ScopedRoomError> {
    let mut folded = context.to_vec();
    folded.extend_from_slice(candidates);
    match reduced_state_cache::fold_candidates(cache, store, room_id, scopes, &folded) {
        Ok(fold) => Ok(Ok(fold)),
        Err(ScopedRoomError::ScopedSpace(error)) => Ok(Err(error)),
        Err(error) => Err(error),
    }
}

/// Sets aside `overflow`, the candidates of one group of step 3 -- the
/// Space's own when `channel_id` is `None` -- its fold had no room for under
/// the reducer's operation ceiling. One a Space mailbox staged stays in the
/// intake, pending with [`ScopedAdmissionPendingReason::FoldCeiling`], which
/// the intake bounds and expires; any other is reported rejected with
/// [`ScopedAdmissionRejectReason::FoldFailed`] and recorded in `dropped`, so
/// it is neither buffered nor retried with every later call -- a peer may
/// offer it again.
fn set_aside_candidates(
    room_id: RoomId,
    channel_id: Option<RoomChannelId>,
    overflow: Option<(ScopedSpaceError, Vec<SignedRoomScopedOperation>)>,
    staged: &BTreeSet<RoomOperationId>,
    report: &mut ScopedAdmissionReport,
    dropped: &mut BTreeMap<RoomOperationId, DropCause>,
) {
    let Some((error, operations)) = overflow else {
        return;
    };
    if operations.is_empty() {
        return;
    }
    tracing::warn!(
        room = ?room_id,
        channel = ?channel_id,
        %error,
        set_aside = operations.len(),
        "scoped admission: the fold has no room for these candidates under the operation \
         ceiling"
    );
    for operation in operations {
        let operation_id = operation.unsigned.operation_id;
        if staged.contains(&operation_id) {
            report.pending.push(ScopedAdmissionPending {
                operation_id,
                reason: ScopedAdmissionPendingReason::FoldCeiling { channel_id },
            });
        } else {
            report.rejected.push(ScopedAdmissionRejection {
                operation_id,
                reason: ScopedAdmissionRejectReason::FoldFailed { channel_id, error },
            });
            dropped.insert(operation_id, DropCause::Fold(error));
        }
    }
}

/// Why one admission call dropped an operation, which decides how
/// [`drop_dependents`] reports the pending operations waiting on it.
#[derive(Clone, Copy, Debug)]
enum DropCause {
    /// Its group's fold had no room for it ([`set_aside_candidates`]), or it
    /// waits on one dropped so.
    Fold(ScopedSpaceError),
    /// ADR 0055 plan slice S37d: its author's manifest never arrived, or the
    /// pending buffer had no room for it ([`trim_pending`]).
    Unresolved,
}

/// Drops, as [`set_aside_candidates`] drops what has no room, every pending
/// candidate that waits on an operation `dropped` names, directly or through
/// another it drops: none of them could be admitted before a peer offers the
/// dropped one again, and asking for it would bring back only what is
/// dropped once more. One a Space mailbox staged stays in the intake.
fn drop_dependents(
    report: &mut ScopedAdmissionReport,
    pending_operations: &mut Vec<SignedRoomScopedOperation>,
    staged: &BTreeSet<RoomOperationId>,
    dropped: &mut BTreeMap<RoomOperationId, DropCause>,
) {
    if dropped.is_empty() {
        return;
    }
    let channels: BTreeMap<RoomOperationId, Option<RoomChannelId>> = pending_operations
        .iter()
        .map(|operation| {
            let body = &operation.unsigned.id_body;
            (operation.unsigned.operation_id, body.scope.channel_id)
        })
        .collect();
    loop {
        let mut waiting = Vec::new();
        for pending in &report.pending {
            let ScopedAdmissionPendingReason::MissingReference { missing } = &pending.reason else {
                continue;
            };
            if staged.contains(&pending.operation_id) {
                continue;
            }
            let cause = missing.iter().find_map(|(_, operation_id)| {
                dropped
                    .get(operation_id)
                    .map(|cause| (*operation_id, *cause))
            });
            if let Some(cause) = cause {
                waiting.push((pending.operation_id, cause));
            }
        }
        if waiting.is_empty() {
            break;
        }
        for (operation_id, (missing, cause)) in waiting {
            let reason = match cause {
                DropCause::Fold(error) => ScopedAdmissionRejectReason::FoldFailed {
                    channel_id: channels.get(&operation_id).copied().flatten(),
                    error,
                },
                DropCause::Unresolved => ScopedAdmissionRejectReason::DependencyDropped { missing },
            };
            dropped.insert(operation_id, cause);
            report.rejected.push(ScopedAdmissionRejection {
                operation_id,
                reason,
            });
        }
        report
            .pending
            .retain(|pending| !dropped.contains_key(&pending.operation_id));
    }
    pending_operations.retain(|operation| !dropped.contains_key(&operation.unsigned.operation_id));
}

/// ADR 0055 plan slice S37d: past [`registry::MAX_PENDING_IMPORT_OPERATIONS`]
/// operations still waiting after this call -- a cold pull of a long chain
/// fetched newest first, or a peer offering what never resolves -- drops the
/// oldest of them, each with a typed rejection, rather than failing the
/// whole call and every later one for the room. `pending_operations` lists
/// the room's earlier buffer first. A staged one neither counts nor goes: it
/// waits in the mailbox intake, bounded on its own.
fn trim_pending(
    report: &mut ScopedAdmissionReport,
    pending_operations: &[SignedRoomScopedOperation],
    staged: &BTreeSet<RoomOperationId>,
    dropped: &mut BTreeMap<RoomOperationId, DropCause>,
) {
    let buffered: Vec<RoomOperationId> = pending_operations
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .filter(|operation_id| !staged.contains(operation_id))
        .collect();
    let excess = buffered
        .len()
        .saturating_sub(registry::MAX_PENDING_IMPORT_OPERATIONS);
    if excess == 0 {
        return;
    }
    for operation_id in buffered.into_iter().take(excess) {
        dropped.insert(operation_id, DropCause::Unresolved);
        report.rejected.push(ScopedAdmissionRejection {
            operation_id,
            reason: ScopedAdmissionRejectReason::PendingBufferFull,
        });
    }
    report
        .pending
        .retain(|pending| !dropped.contains_key(&pending.operation_id));
}

/// Whether an operation that has waited `wait` -- on a newer authority of
/// its author (ADR 0055 plan slice S37d), or on a loss of its revoked signing
/// device (plan slice S37g) -- may be dropped at `now`: only once it saw
/// [`SCOPED_STALE_AUTHORITY_ATTEMPTS`] judgements and
/// [`SCOPED_STALE_AUTHORITY_WAIT`] passed, so neither a burst of admissions
/// nor a long quiet spell alone drops it before its peers were asked again.
fn wait_expired(wait: registry::PendingWait, now: tokio::time::Instant) -> bool {
    wait.attempts >= SCOPED_STALE_AUTHORITY_ATTEMPTS
        && now.saturating_duration_since(wait.since) >= SCOPED_STALE_AUTHORITY_WAIT
}

/// An operation's wait one judgement on from `previous`, its wait so far, or
/// starting at `now` when it waits for the first time (ADR 0055 plan slices
/// S37d and S37g).
fn next_wait(
    previous: Option<&registry::PendingWait>,
    now: tokio::time::Instant,
) -> registry::PendingWait {
    match previous {
        Some(wait) => registry::PendingWait {
            since: wait.since,
            attempts: wait.attempts.saturating_add(1),
        },
        None => registry::PendingWait {
            since: now,
            attempts: 1,
        },
    }
}

/// Whether `authority`'s current manifest holds the device that signed
/// `operation` active (ADR 0055 plan slice S37g): one it does not was
/// revoked, and signed under an older manifest.
fn signed_by_active_device(
    authority: &AcceptedRoomAccountAuthority,
    operation: &SignedRoomScopedOperation,
) -> bool {
    let body = &operation.unsigned.id_body;
    authority
        .current_manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == body.author_device_id
                && entry.device_generation == body.author_device_generation
        })
}

/// Whether `operation` founds the first membership of its own author's
/// account in the Space `state` folds (ADR 0055 plan slice S37g): the Space's
/// genesis while it holds none, which every loss of its device follows and
/// so keeps, or the account's own acceptance of an invite while the Space
/// holds no membership of the account, the incarnation every other device of
/// the account writes under and in whose name a loss of the device is stated
/// -- neither of which may wait for that loss. An acceptance the device
/// signed after its revocation is cut once the loss arrives, like anything
/// else it signed then. `None`, a Space this device cannot fold, holds none.
fn founds_first_membership(
    state: Option<&ScopedSpaceState>,
    operation: &SignedRoomScopedOperation,
) -> bool {
    let author_account_id = operation.unsigned.id_body.author_account_id;
    match decode_room_scoped_control_action(operation) {
        Ok(DecodedRoomScopedControlAction::SpaceCreated(_)) => {
            state.is_none_or(|state| state.genesis_operation_id().is_none())
        }
        Ok(DecodedRoomScopedControlAction::TargetInviteAccepted(acceptance)) => {
            acceptance.target_account_id == author_account_id
                && state.is_none_or(|state| !state.ever_member(author_account_id))
        }
        _ => false,
    }
}

/// The device that signed `operation`, as (account, device, generation)
/// (ADR 0055 plan slice S37g).
fn signer_of(operation: &SignedRoomScopedOperation) -> (AccountId, DeviceId, u32) {
    let body = &operation.unsigned.id_body;
    (
        body.author_account_id,
        body.author_device_id,
        body.author_device_generation,
    )
}

/// What `operation` rests on (ADR 0055 plan slice S37g): its previous
/// operation, its causal parents and, for an acceptance, the invite it
/// accepts.
fn rests_on(operation: &SignedRoomScopedOperation) -> Vec<RoomOperationId> {
    let body = &operation.unsigned.id_body;
    let mut dependencies = body.causal_parents.as_slice().to_vec();
    dependencies.extend(body.previous_operation_id);
    if let Ok(DecodedRoomScopedControlAction::TargetInviteAccepted(acceptance)) =
        decode_room_scoped_control_action(operation)
    {
        dependencies.push(acceptance.invite_operation_id);
    }
    dependencies
}

/// Every device, as (account, device, generation), a device loss among
/// `operations` names (ADR 0055 plan slice S37g): candidates whose signature
/// passed, so each was authored by another device of that account.
fn batch_device_losses<'a>(
    operations: impl IntoIterator<Item = &'a SignedRoomScopedOperation>,
) -> BTreeSet<(AccountId, DeviceId, u32)> {
    operations
        .into_iter()
        .filter_map(
            |operation| match decode_room_scoped_control_action(operation) {
                Ok(DecodedRoomScopedControlAction::DeviceRevoked(loss)) => Some((
                    loss.subject_account_id,
                    loss.device_id,
                    loss.device_generation,
                )),
                _ => None,
            },
        )
        .collect()
}

impl ScopedRoomUseCases {
    /// ADR 0055 plan slice S37d: one authority round of `room_id`'s
    /// operations waiting on a newer authority of their author, which
    /// `super::sync` runs on every anti-entropy tick of each session before
    /// asking its peer for those authors' authorities again: each such
    /// buffered operation counts one more attempt, and one past both bounds
    /// ([`wait_expired`]) leaves the pending buffer, with every buffered
    /// operation resting on it in its scope, so a quiet room asks for an
    /// authority that never shows only so long. One waiting for a loss of its
    /// revoked signing device (plan slice S37g) counts the round too, but
    /// stays for the next admission to judge. Returns every
    /// author still waited on, the local account's own left out: account
    /// sync, not a peer, brings its governance. Takes the room lock, like an
    /// admission, so no admission replaces the buffer in between.
    pub(super) fn stale_authority_round(
        &self,
        room_id: RoomId,
    ) -> Result<BTreeSet<AccountId>, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let local_account_id = self.local_account_id()?;
        let now = tokio::time::Instant::now();
        let runtime = &self.app.scoped_room_runtime;
        let mut waited_on = BTreeSet::new();
        let mut expired = Vec::new();
        runtime.update_pending(room_id, |entries| {
            if entries
                .iter()
                .all(|entry| entry.stale.is_none() && entry.uncut.is_none())
            {
                return;
            }
            entries.retain_mut(|entry| {
                // ADR 0055 plan slice S37g: a wait for a device loss counts
                // the round too, but no authority brings the loss, so none is
                // asked for, and the next admission drops it typed once it
                // expired.
                if let Some(wait) = entry.uncut.as_mut() {
                    wait.attempts = wait.attempts.saturating_add(1);
                }
                let Some(wait) = entry.stale.as_mut() else {
                    return true;
                };
                wait.attempts = wait.attempts.saturating_add(1);
                let author = entry.operation.unsigned.id_body.author_account_id;
                if wait_expired(*wait, now) {
                    tracing::debug!(
                        room = ?room_id,
                        operation = ?entry.operation.unsigned.operation_id,
                        author = ?author,
                        "scoped admission: dropping an operation whose author's manifest never \
                         arrived"
                    );
                    expired.push(entry.operation.unsigned.operation_id);
                    return false;
                }
                if author != local_account_id {
                    waited_on.insert(author);
                }
                true
            });
            // What rests on a dropped operation in its own scope goes with it:
            // it could be admitted only once that one is offered again.
            let mut gone: BTreeSet<RoomOperationId> = expired.iter().copied().collect();
            loop {
                let before = entries.len();
                entries.retain(|entry| {
                    let body = &entry.operation.unsigned.id_body;
                    let rests_on_gone = body
                        .previous_operation_id
                        .iter()
                        .chain(body.causal_parents.as_slice())
                        .any(|parent| gone.contains(parent));
                    if rests_on_gone {
                        gone.insert(entry.operation.unsigned.operation_id);
                    }
                    !rests_on_gone
                });
                if entries.len() == before {
                    break;
                }
            }
            runtime.note_pending_drops(room_id, gone.len());
        });
        runtime.note_stale_expired(room_id, expired);
        Ok(waited_on)
    }

    /// The full S10 inbound admission pipeline, with no known origin
    /// session (see [`Self::admit_batch_from_peer`]'s own doc for why that
    /// matters): every operation this call admits is published with no
    /// origin (ADR 0055 plan slice S26) and as pulled (ADR 0055 plan slice
    /// M11c), so the gossip driver never re-broadcasts it and nudges every
    /// connected session with its scope's heads instead (plan slice M11d).
    /// [`Self::import_operations`], the public, source-stable entry point
    /// every existing test already uses, delegates here -- none of those
    /// callers has a real peer session to attribute a batch to in the first
    /// place.
    pub(super) fn admit_batch(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
    ) -> Result<ScopedAdmissionReport, ScopedRoomError> {
        let arrival = ScopedArrival::Pulled { origin: None };
        self.admit_batch_with_arrival(room_id, operations, objects, arrival)
    }

    /// [`Self::admit_batch`], attributed to the peer account whose session
    /// this batch was pulled over (ADR 0055 plan slice S26): the
    /// re-admission a relayed authority starts in `super::sync`. See
    /// `registry::ScopedLiveAdmission::origin`'s own doc for what the
    /// distinction is for.
    pub(super) fn admit_batch_from_peer(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
        origin: AccountId,
    ) -> Result<ScopedAdmissionReport, ScopedRoomError> {
        let arrival = ScopedArrival::Pulled {
            origin: Some(origin),
        };
        self.admit_batch_with_arrival(room_id, operations, objects, arrival)
    }

    /// The full S10 inbound admission pipeline: see the module documentation
    /// for the exact per-operation order and the one atomic commit this
    /// performs. Shared body behind [`Self::admit_batch`] and
    /// [`Self::admit_batch_from_peer`], and the entry point of every caller
    /// that knows more of how a batch arrived ([`ScopedArrival`]):
    /// `super::sync`'s inbound `OpsPush` and `GossipPush` handling and
    /// `super::join`'s issuer-side acceptance admission.
    pub(super) fn admit_batch_with_arrival(
        &self,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
        arrival: ScopedArrival,
    ) -> Result<ScopedAdmissionReport, ScopedRoomError> {
        #[cfg(test)]
        let _admit_batch_timer = super::metrics::Timer::start(super::metrics::Phase::AdmitBatch);
        #[cfg(test)]
        self.app.scoped_room_runtime.count_admissions(&operations);
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let store = self.app.store();
        // ADR 0055 plan slice S46d: fallout a crash left queued is applied
        // first, so every candidate is judged against a current index.
        index::drain(&self.app, room_id)?;
        #[cfg(test)]
        let _gather_timer = super::metrics::Timer::start(super::metrics::Phase::GatherCandidates);

        // Pool every candidate operation together with every companion
        // object available for this call -- both what this call was
        // freshly handed and whatever an earlier call already buffered
        // alongside a still-pending operation (see the module doc and
        // `registry::PendingScopedOperation`). Later insertions win on a
        // key collision, but a byte-identical resend is expected to be the
        // only way that happens in practice.
        let existing_pending = self.app.scoped_room_runtime.peek_pending(room_id);
        // ADR 0055 plan slice S37d: how long each buffered operation has
        // waited on a newer authority of its author so far, and since plan
        // slice S37g on a loss of its revoked signing device.
        let previous_waits: BTreeMap<RoomOperationId, registry::PendingWait> = existing_pending
            .iter()
            .filter_map(|entry| Some((entry.operation.unsigned.operation_id, entry.stale?)))
            .collect();
        let previous_uncut: BTreeMap<RoomOperationId, registry::PendingWait> = existing_pending
            .iter()
            .filter_map(|entry| Some((entry.operation.unsigned.operation_id, entry.uncut?)))
            .collect();
        let mut stale_waits: BTreeMap<RoomOperationId, registry::PendingWait> = BTreeMap::new();
        let mut uncut_waits: BTreeMap<RoomOperationId, registry::PendingWait> = BTreeMap::new();
        let now = tokio::time::Instant::now();
        let mut carried_objects: BTreeMap<
            ChannelObjectCommitmentDigest,
            RoomScopedAdmissionObject,
        > = BTreeMap::new();
        // ADR 0055 plan slice S46d: the proof of every candidate whose
        // signature verified on an earlier call, buffered or staged.
        let mut tokens: BTreeMap<RoomOperationId, VerifiedRoomScopedOperation> =
            self.app.scoped_room_runtime.take_staged_tokens(room_id);

        let mut seen = BTreeSet::new();
        let mut candidates = Vec::new();
        for entry in existing_pending {
            for object in entry.objects {
                if let Ok(digest) = derive_channel_object_commitment_digest(&object.commitment) {
                    carried_objects.entry(digest).or_insert(object);
                }
            }
            if let Some(token) = entry.token {
                tokens.insert(entry.operation.unsigned.operation_id, token);
            }
            if seen.insert(entry.operation.unsigned.operation_id) {
                candidates.push(entry.operation);
            }
        }
        for object in objects {
            if let Ok(digest) = derive_channel_object_commitment_digest(&object.commitment) {
                carried_objects.insert(digest, object);
            }
        }
        // ADR 0055 plan slice M11c: what this call was handed itself, as
        // opposed to what it re-evaluates from the pending buffer.
        let supplied: BTreeSet<RoomOperationId> = operations
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect();
        for operation in operations {
            if seen.insert(operation.unsigned.operation_id) {
                candidates.push(operation);
            }
        }
        // ADR 0055 plan slice M07f: the room's staged mailbox intake, bounded
        // on its own (see the module doc), so it is counted apart from the
        // in-memory buffer above.
        let mut staged = BTreeSet::new();
        for intake in store.room_scoped_mailbox_intake(room_id)? {
            let operation_id = intake.operation.unsigned.operation_id;
            if let Some(object) = intake.object
                && let Ok(digest) = derive_channel_object_commitment_digest(&object.commitment)
            {
                carried_objects.entry(digest).or_insert(object);
            }
            staged.insert(operation_id);
            if seen.insert(operation_id) {
                candidates.push(intake.operation);
            }
        }
        #[cfg(test)]
        drop(_gather_timer);

        let mut report = ScopedAdmissionReport::default();
        let mut pending_operations = Vec::new();
        let mut admitted_ops: BTreeMap<RoomOperationId, SignedRoomScopedOperation> =
            BTreeMap::new();
        let mut resolved_authorities: BTreeMap<AccountId, Arc<AcceptedRoomAccountAuthority>> =
            BTreeMap::new();
        let mut signature_passed: BTreeMap<RoomOperationId, SignedRoomScopedOperation> =
            BTreeMap::new();
        let mut dropped: BTreeMap<RoomOperationId, DropCause> = BTreeMap::new();
        // ADR 0055 plan slice S37d: what this call drops because its
        // author's manifest never arrived, remembered for the room.
        let mut stale_expired = Vec::new();
        // ADR 0055 plan slice S37g: candidates signed by a device their
        // author's current manifest no longer holds, held back until it is
        // known whether a loss of that device cuts them -- never the local
        // account's own, whose devices state the losses from what they hold.
        let mut revoked_signers = Vec::new();
        let local_account_id = self.local_account_id().ok();

        // Steps 1-2: integrity and historical signature, independent of
        // every other candidate and of batch order.
        for operation in candidates {
            #[cfg(test)]
            let _checks_timer =
                super::metrics::Timer::start(super::metrics::Phase::CandidateChecks);
            let operation_id = operation.unsigned.operation_id;
            let scope = operation.unsigned.id_body.scope;
            let author_account_id = operation.unsigned.id_body.author_account_id;

            if scope.room_id != room_id {
                report.rejected.push(ScopedAdmissionRejection {
                    operation_id,
                    reason: ScopedAdmissionRejectReason::WrongRoom,
                });
                continue;
            }
            if let Err(shape_error) = operation.validate_integrity() {
                report.rejected.push(ScopedAdmissionRejection {
                    operation_id,
                    reason: ScopedAdmissionRejectReason::Integrity(shape_error),
                });
                continue;
            }

            let scope_id = derive_room_scope_id(&scope)?;
            if store
                .room_scoped_durable_operation(scope_id, operation_id)?
                .is_some()
            {
                // Already durably admitted (an earlier call, or a
                // redundant re-send): report it as admitted again rather
                // than re-running this pipeline against a fold that would
                // already contain it as its own duplicate.
                report.admitted.push(operation_id);
                admitted_ops.insert(operation_id, operation);
                continue;
            }
            // ADR 0055 plan slice S46d: a position its chain refused is
            // refused again before its signature is checked.
            if index::refused(store, &operation)? {
                report.rejected.push(ScopedAdmissionRejection {
                    operation_id,
                    reason: ScopedAdmissionRejectReason::RefusedAboveCut,
                });
                continue;
            }
            #[cfg(test)]
            drop(_checks_timer);

            if !resolved_authorities.contains_key(&author_account_id) {
                #[cfg(test)]
                let _authority_timer =
                    super::metrics::Timer::start(super::metrics::Phase::ResolveAuthority);
                match self.resolve_authority(room_id, author_account_id) {
                    Ok(authority) => {
                        resolved_authorities.insert(author_account_id, authority);
                    }
                    Err(ScopedRoomError::AuthorityUnavailable { .. }) => {
                        report.pending.push(ScopedAdmissionPending {
                            operation_id,
                            reason: ScopedAdmissionPendingReason::UnknownAuthorAuthority {
                                account_id: author_account_id,
                            },
                        });
                        pending_operations.push(operation);
                        continue;
                    }
                    Err(other) => return Err(other),
                }
            }
            let authority = resolved_authorities
                .get(&author_account_id)
                .expect("just resolved or already cached above");

            if !tokens.contains_key(&operation_id) {
                let record = RoomScopedSupportOperation {
                    version: WireVersion::new(),
                    scope,
                    operation_id,
                };
                #[cfg(test)]
                let _verify_signature_timer =
                    super::metrics::Timer::start(super::metrics::Phase::VerifySignature);
                let verified =
                    hub_room::verify_scoped_support_signature(&record, &operation, authority)
                        .and_then(|verified| {
                            hub_room::verify_device_loss_provenance(&operation, authority)?;
                            Ok(verified.into_owned_token())
                        });
                match verified {
                    Ok(token) => {
                        tokens.insert(operation_id, token);
                    }
                    // ADR 0055 plan slice S37b: the named manifest may belong
                    // to a newer authority of the author's account. Plan
                    // slice S37d: every manifest the author's history held
                    // verifies already (the authority carries them), so one
                    // missing now waits on a newer authority, and a buffered
                    // one is dropped once it waited long and often enough.
                    Err(ScopedSupportSignatureError::MissingManifest { .. }) => {
                        // Dropped so before, and still unresolved: dropped
                        // again at once rather than waiting the whole bound
                        // over.
                        let expired_before = self
                            .app
                            .scoped_room_runtime
                            .stale_expired(room_id, operation_id);
                        let wait = next_wait(previous_waits.get(&operation_id), now);
                        if !staged.contains(&operation_id)
                            && (expired_before || wait_expired(wait, now))
                        {
                            tracing::debug!(
                                room = ?room_id,
                                operation = ?operation_id,
                                author = ?author_account_id,
                                "scoped admission: dropping an operation whose author's \
                                 manifest never arrived"
                            );
                            report.rejected.push(ScopedAdmissionRejection {
                                operation_id,
                                reason: ScopedAdmissionRejectReason::StaleAuthorityExpired {
                                    account_id: author_account_id,
                                },
                            });
                            dropped.insert(operation_id, DropCause::Unresolved);
                            stale_expired.push(operation_id);
                            continue;
                        }
                        stale_waits.insert(operation_id, wait);
                        report.pending.push(ScopedAdmissionPending {
                            operation_id,
                            reason: ScopedAdmissionPendingReason::StaleAuthorAuthority {
                                account_id: author_account_id,
                            },
                        });
                        pending_operations.push(operation);
                        continue;
                    }
                    Err(signature_error) => {
                        report.rejected.push(ScopedAdmissionRejection {
                            operation_id,
                            reason: ScopedAdmissionRejectReason::Signature(signature_error),
                        });
                        continue;
                    }
                }
            }

            let own_account = local_account_id == Some(author_account_id);
            if !own_account && !signed_by_active_device(authority, &operation) {
                revoked_signers.push(operation);
                continue;
            }
            signature_passed.insert(operation_id, operation);
        }

        // ADR 0055 plan slice S37g, owner decision 88: an operation of a
        // revoked device goes on once a loss of that device is admitted here
        // or carried by this batch, which judges it against that loss; once
        // it founds its account's first membership in the Space; or once a
        // builder rests on it, through any candidate of the call, held or
        // not -- an acceptance of its invite, say, that a member's later
        // operation names. A builder is a candidate whose signature verified,
        // by a device still active of an account the Space holds as a member,
        // never one whose signature went unchecked, which anyone could
        // fabricate; what it rests on is named by content, so no fabricated
        // operation stands in the walk. Until then it waits, bounded like a
        // stale author's.
        if !revoked_signers.is_empty() {
            let lost = batch_device_losses(signature_passed.values());
            let space = [authoring::space_scope(room_id)];
            let space_state = match authoring::fetch_state(&self.app, room_id, &space) {
                Ok(state) => Some(state),
                Err(ScopedRoomError::ScopedSpace(_)) => None,
                Err(other) => return Err(other),
            };
            let mut held = BTreeMap::new();
            for operation in revoked_signers {
                let signer = signer_of(&operation);
                let lost_here = space_state
                    .as_ref()
                    .is_some_and(|state| state.device_lost(signer.0, signer.1, signer.2));
                let founds = founds_first_membership(space_state.as_deref(), &operation);
                if lost_here || lost.contains(&signer) || founds {
                    signature_passed.insert(operation.unsigned.operation_id, operation);
                } else {
                    held.insert(operation.unsigned.operation_id, operation);
                }
            }
            let builds = |operation: &&SignedRoomScopedOperation| {
                let author = operation.unsigned.id_body.author_account_id;
                let member = space_state
                    .as_ref()
                    .is_some_and(|state| state.is_member(author));
                member
                    && resolved_authorities
                        .get(&author)
                        .is_some_and(|authority| signed_by_active_device(authority, operation))
            };
            let mut reached = BTreeSet::new();
            let mut walk: Vec<RoomOperationId> = signature_passed
                .values()
                .filter(builds)
                .flat_map(rests_on)
                .collect();
            let candidates: BTreeMap<RoomOperationId, &SignedRoomScopedOperation> =
                signature_passed
                    .values()
                    .chain(held.values())
                    .chain(&pending_operations)
                    .map(|operation| (operation.unsigned.operation_id, operation))
                    .collect();
            while let Some(operation_id) = walk.pop() {
                if reached.insert(operation_id)
                    && let Some(operation) = candidates.get(&operation_id)
                {
                    walk.extend(rests_on(operation));
                }
            }
            let released: Vec<RoomOperationId> = held
                .keys()
                .filter(|operation_id| reached.contains(*operation_id))
                .copied()
                .collect();
            for operation_id in released {
                if let Some(operation) = held.remove(&operation_id) {
                    signature_passed.insert(operation_id, operation);
                }
            }
            for (operation_id, operation) in held {
                let signer = signer_of(&operation);
                let expired_before = self
                    .app
                    .scoped_room_runtime
                    .stale_expired(room_id, operation_id);
                let wait = next_wait(previous_uncut.get(&operation_id), now);
                if !staged.contains(&operation_id) && (expired_before || wait_expired(wait, now)) {
                    tracing::debug!(
                        room = ?room_id,
                        operation = ?operation_id,
                        author = ?signer.0,
                        device = ?signer.1,
                        "scoped admission: dropping an operation of a revoked device no loss of \
                         which arrived"
                    );
                    report.rejected.push(ScopedAdmissionRejection {
                        operation_id,
                        reason: ScopedAdmissionRejectReason::RevokedDeviceUncutExpired {
                            account_id: signer.0,
                            device_id: signer.1,
                            device_generation: signer.2,
                        },
                    });
                    dropped.insert(operation_id, DropCause::Unresolved);
                    stale_expired.push(operation_id);
                    continue;
                }
                uncut_waits.insert(operation_id, wait);
                report.pending.push(ScopedAdmissionPending {
                    operation_id,
                    reason: ScopedAdmissionPendingReason::RevokedDeviceUncut {
                        account_id: signer.0,
                        device_id: signer.1,
                        device_generation: signer.2,
                    },
                });
                pending_operations.push(operation);
            }
        }
        self.app
            .scoped_room_runtime
            .note_stale_expired(room_id, stale_expired);

        // Step 3: the surviving governance folded one group at a time -- the
        // Space's own, then each channel's (see the module doc) -- each group
        // with every durable operation of the scopes it names. What a
        // group's fold has no room for under the reducer's operation ceiling
        // is set aside, and so is whatever waits on an operation set aside;
        // the other groups go on. Writer-lane operations wait for step 4.
        let mut groups: BTreeMap<Option<RoomChannelId>, Vec<SignedRoomScopedOperation>> =
            BTreeMap::new();
        let mut content = Vec::new();
        for operation in signature_passed.into_values() {
            let body = &operation.unsigned.id_body;
            if body.scope.kind == RoomScopeKind::WRITER_LANE {
                content.push(operation);
            } else {
                groups
                    .entry(body.scope.channel_id)
                    .or_default()
                    .push(operation);
            }
        }
        let mut newly_admitted = Vec::new();
        let mut space_fold = None;
        if let Some(candidates) = groups.remove(&None) {
            let group = self.fold_candidate_group(room_id, candidates, &[])?;
            if let Some(fold) = group.fold {
                newly_admitted = judge_candidates(
                    fold.state(),
                    group.fitting,
                    &mut report,
                    &mut admitted_ops,
                    &mut pending_operations,
                );
                space_fold = Some(fold);
            }
            set_aside_candidates(
                room_id,
                None,
                group.overflow,
                &staged,
                &mut report,
                &mut dropped,
            );
        }
        // A channel's governance may name the Space's this batch admits,
        // which the store does not hold yet: a channel is folded again with
        // those only when one of its candidates waits after a fold without
        // them, since they are governance and a fold holding them starts
        // from scratch.
        let space_admitted = newly_admitted.clone();
        let mut channel_folds = Vec::with_capacity(groups.len());
        for (channel_id, candidates) in groups {
            let mut group = self.fold_candidate_group(room_id, candidates, &[])?;
            let waits = !space_admitted.is_empty() && group.leaves_waiting();
            if waits {
                group =
                    self.fold_candidate_group(room_id, group.into_candidates(), &space_admitted)?;
            }
            if let Some(fold) = group.fold {
                newly_admitted.extend(judge_candidates(
                    fold.state(),
                    group.fitting,
                    &mut report,
                    &mut admitted_ops,
                    &mut pending_operations,
                ));
                channel_folds.push((fold, waits));
            }
            set_aside_candidates(
                room_id,
                channel_id,
                group.overflow,
                &staged,
                &mut report,
                &mut dropped,
            );
        }

        // Step 4 (ADR 0055 plan slice S46d): the content index first plans
        // what the admitted governance changes of it, then judges every
        // writer-lane candidate against that governance, each chain in order
        // and again while any is stored, so a batch in any order stores what
        // it can.
        let mut index_batch = index::IndexBatch::new(&self.app, room_id);
        index_batch.plan_governance(&newly_admitted)?;
        let mut waiting = content;
        waiting.sort_by_cached_key(|operation| {
            let body = &operation.unsigned.id_body;
            (
                derive_room_scope_id(&body.scope).ok(),
                body.author_device_id,
                body.author_device_generation,
                body.author_seq,
                operation.unsigned.operation_id,
            )
        });
        let mut missing_of: BTreeMap<RoomOperationId, Vec<(RoomScopeIdBody, RoomOperationId)>> =
            BTreeMap::new();
        loop {
            let mut stored_any = false;
            let mut next = Vec::new();
            for operation in waiting {
                let operation_id = operation.unsigned.operation_id;
                match index_batch.judge(&operation)? {
                    ContentJudgment::Store(row) => {
                        index_batch.store(&operation, row)?;
                        stored_any = true;
                        report.admitted.push(operation_id);
                        admitted_ops.insert(operation_id, operation.clone());
                        newly_admitted.push(operation);
                    }
                    ContentJudgment::Pending(missing) => {
                        missing_of.insert(operation_id, missing);
                        next.push(operation);
                    }
                    ContentJudgment::Reject(reason) => {
                        report.rejected.push(ScopedAdmissionRejection {
                            operation_id,
                            reason: ScopedAdmissionRejectReason::Authorization(reason),
                        });
                    }
                    ContentJudgment::Refused { store_floor } => {
                        tracing::debug!(
                            room = ?room_id,
                            operation = ?operation_id,
                            store_floor,
                            "scoped admission: refusing a writer-lane operation above its \
                             chain's store bound"
                        );
                        index_batch.refuse(&operation)?;
                        report.rejected.push(ScopedAdmissionRejection {
                            operation_id,
                            reason: ScopedAdmissionRejectReason::RefusedAboveCut,
                        });
                    }
                }
            }
            waiting = next;
            if !stored_any || waiting.is_empty() {
                break;
            }
        }
        for operation in waiting {
            let operation_id = operation.unsigned.operation_id;
            report.pending.push(ScopedAdmissionPending {
                operation_id,
                reason: ScopedAdmissionPendingReason::MissingReference {
                    missing: missing_of.remove(&operation_id).unwrap_or_default(),
                },
            });
            pending_operations.push(operation);
        }
        drop_dependents(&mut report, &mut pending_operations, &staged, &mut dropped);
        trim_pending(&mut report, &pending_operations, &staged, &mut dropped);
        drop_dependents(&mut report, &mut pending_operations, &staged, &mut dropped);

        // Step 5a: which channel objects this batch may store -- exactly
        // those whose commitment is named by an admitted `MESSAGE`
        // operation's publication, whether newly admitted above or already
        // durable.
        #[cfg(test)]
        let _select_timer = super::metrics::Timer::start(super::metrics::Phase::SelectObjects);
        let mut admitted_object_digests: BTreeSet<ChannelObjectCommitmentDigest> = BTreeSet::new();
        for operation in admitted_ops.values() {
            if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
                continue;
            }
            let Ok(publication) = decode_scoped_channel_publication(operation) else {
                continue;
            };
            let Ok(digest) = derive_channel_object_commitment_digest(&publication.commitment)
            else {
                continue;
            };
            admitted_object_digests.insert(digest);
        }

        // Sourced from the full carried pool (this call's own objects plus
        // whatever an earlier call buffered alongside a now-admitted
        // pending operation), not only what this exact call was handed --
        // see the module doc. An object this store already holds is left
        // out (ADR 0055 plan slice S27d): an operation can reach a device
        // more than once -- under the flood this slice measured, about nine
        // times at fifty members -- and re-storing its object made each
        // duplicate a full write transaction. A batch of nothing but
        // duplicates now commits nothing at all.
        let mut objects_to_commit = Vec::new();
        for (digest, object) in &carried_objects {
            if admitted_object_digests.contains(digest)
                && !store.room_scoped_object_exists(*digest)?
            {
                objects_to_commit.push(object.clone());
            }
        }
        #[cfg(test)]
        drop(_select_timer);

        // Step 5b: exactly one atomic commit for everything this call
        // admits, with the content index's rows, then the rest of the
        // fallout its governance queued. ADR 0055 plan slice S46g (O3): the
        // same transaction lists the publications it stores without their
        // objects, and unlists those whose objects it stores.
        // ADR 0055 plan slice S46f: the channels whose content those objects
        // bring are invalidated once they commit, as a new message's would
        // be.
        let mut arriving_channels: BTreeSet<RoomChannelId> = BTreeSet::new();
        for operation_id in
            objects::objects_arriving(&admitted_ops, &newly_admitted, &objects_to_commit)
        {
            if let Some(channel_id) = admitted_ops
                .get(&operation_id)
                .and_then(|operation| operation.unsigned.id_body.scope.channel_id)
            {
                arriving_channels.insert(channel_id);
            }
            index_batch.derive_again(operation_id)?;
        }
        let mut index_rows = index_batch.finish()?;
        index_rows.extend(objects::objectless_rows(
            store,
            room_id,
            &admitted_ops,
            &newly_admitted,
            &objects_to_commit,
        )?);
        let committed =
            if newly_admitted.is_empty() && objects_to_commit.is_empty() && index_rows.is_empty() {
                None
            } else {
                let mut verified = Vec::with_capacity(newly_admitted.len());
                for operation in &newly_admitted {
                    let token = tokens.get(&operation.unsigned.operation_id).expect(
                        "every candidate past step 2 holds the proof its signature verified",
                    );
                    verified.push(token.clone());
                }
                Some(self.commit_admitted(
                    room_id,
                    &arrival,
                    verified,
                    objects_to_commit,
                    index_rows,
                )?)
            };
        index::drain(&self.app, room_id)?;

        // ADR 0055 plan slice P2: the governance folds go back to the cache
        // before anything below wakes a reader of their scopes. A channel's
        // fold is current for the commit only when it holds every operation
        // of the Space's the commit holds -- none, or all of them folded
        // with it and admitted -- and the commit held nothing else of its
        // scopes; otherwise it stays current for the revision it was folded
        // against, and the next fold of its scopes reads the rest from the
        // admission log, outside the room's lock.
        #[cfg(test)]
        let _settle_timer = super::metrics::Timer::start(super::metrics::Phase::SettleFold);
        let cache = self.app.scoped_room_runtime.reduced_states();
        if let Some(fold) = space_fold {
            fold.settle(cache, committed);
        }
        for (fold, with_space) in channel_folds {
            let whole = space_admitted.iter().all(|operation| {
                with_space && fold.state().is_admitted(operation.unsigned.operation_id)
            });
            fold.settle(cache, committed.filter(|_| whole));
        }
        #[cfg(test)]
        drop(_settle_timer);

        if committed.is_some() {
            report.newly_admitted = newly_admitted
                .iter()
                .map(|operation| ScopedNewlyAdmitted {
                    operation_id: operation.unsigned.operation_id,
                    scope: operation.unsigned.id_body.scope,
                    author_account_id: operation.unsigned.id_body.author_account_id,
                })
                .collect();
            #[cfg(test)]
            let _publish_timer =
                super::metrics::Timer::start(super::metrics::Phase::PublishAdmission);
            // ADR 0055 plan slice S11b1: publish exactly the operations this
            // call newly admitted (never an idempotent re-admission already
            // reported above, and never a rejection) for the room's gossip
            // driver to fan out -- each with how it was admitted (ADR 0055
            // plan slice M11c).
            let operations = newly_admitted
                .iter()
                .map(|operation| registry::ScopedLiveOperation {
                    operation: operation.clone(),
                    path: arrival.path(&supplied, operation.unsigned.operation_id),
                })
                .collect();
            self.app.scoped_room_runtime.publish_live(
                room_id,
                registry::ScopedLiveAdmission {
                    operations,
                    origin: arrival.origin(),
                },
            );
            // ADR 0055 plan slice S18: this is the *only* path that can
            // wake a reader for an operation admitted from a peer -- see
            // this module's own top doc and `scoped_room::mod`'s
            // `commit_one`, which does the same for a *local* write.
            // `newly_admitted` is exactly this call's own newly admitted
            // operations, never a re-reported duplicate or a rejection, so
            // a batch that turns out to be entirely duplicates or entirely
            // rejected publishes nothing (see the callee's own doc).
            self.publish_admission_invalidations(room_id, &newly_admitted);
            derived::publish_channels(&self.app, room_id, &arriving_channels);
            // ADR 0055 plan slice S37d: the local account's membership
            // admitted here for the first time records how this device came
            // to hold the Space.
            self.record_admitted_membership_origin(room_id, &newly_admitted);
        }

        // ADR 0055 plan slice M07f: a staged operation this call settled
        // leaves the intake. Best-effort, like the publishes above: the
        // commit has landed, and a row left behind is settled again, and
        // removed, by the next call for this room.
        #[cfg(test)]
        let _settle_pending_timer =
            super::metrics::Timer::start(super::metrics::Phase::SettlePending);
        let settled: Vec<RoomOperationId> = report
            .admitted
            .iter()
            .chain(
                report
                    .rejected
                    .iter()
                    .map(|rejection| &rejection.operation_id),
            )
            .filter(|operation_id| staged.contains(*operation_id))
            .copied()
            .collect();
        if !settled.is_empty()
            && let Err(error) = store.remove_room_scoped_mailbox_intake(room_id, &settled)
        {
            tracing::warn!(
                room = ?room_id,
                ?error,
                "scoped admission: settled mailbox intake was not removed; the next admission \
                 removes it"
            );
        }

        // Bundle each still-pending operation with its own companion
        // object (looked up from the full carried pool, never only this
        // call's own freshly supplied ones) and the proof its signature
        // verified, if it did, before buffering it, exactly the fix this
        // module doc describes. A staged one stays in the intake instead,
        // its proof kept beside it.
        let mut pending_entries = Vec::with_capacity(pending_operations.len());
        let mut staged_tokens = BTreeMap::new();
        for operation in pending_operations {
            let operation_id = operation.unsigned.operation_id;
            let token = tokens.remove(&operation_id);
            if staged.contains(&operation_id) {
                if let Some(token) = token {
                    staged_tokens.insert(operation_id, token);
                }
                continue;
            }
            let pending_objects = object_for_operation(&operation, &carried_objects);
            let stale = stale_waits.get(&operation_id).copied();
            let uncut = uncut_waits.get(&operation_id).copied();
            pending_entries.push(registry::PendingScopedOperation {
                operation,
                token,
                objects: pending_objects,
                stale,
                uncut,
            });
        }
        // ADR 0055 plan slice S46g: what this call dropped unadmitted keeps
        // a topic pull running meanwhile from counting as a catch-up.
        self.app
            .scoped_room_runtime
            .note_pending_drops(room_id, dropped.len());
        self.app
            .scoped_room_runtime
            .set_pending(room_id, pending_entries);
        self.app
            .scoped_room_runtime
            .set_staged_tokens(room_id, staged_tokens);

        Ok(report)
    }

    /// Folds one group of step 3's governance candidates -- the Space's own
    /// or one channel's -- together with `context`, operations this batch
    /// admitted in an earlier group and commits with it, over the committed
    /// reduction of every scope they name
    /// (`reduced_state_cache::fold_candidates`).
    ///
    /// A fold past the reducer's operation ceiling folds again, when what
    /// the scopes hold already fits, only as many candidates as still fit, in
    /// [`lane_position`] order; the rest, or the whole group when nothing
    /// fits, is the result's overflow. Anything but the ceiling fails the
    /// call.
    fn fold_candidate_group(
        &self,
        room_id: RoomId,
        candidates: Vec<SignedRoomScopedOperation>,
        context: &[SignedRoomScopedOperation],
    ) -> Result<GroupFold, ScopedRoomError> {
        #[cfg(test)]
        let _fold_timer = super::metrics::Timer::start(super::metrics::Phase::AdmissionFold);
        let store = self.app.store();
        let cache = self.app.scoped_room_runtime.reduced_states();
        let mut scopes_by_id: BTreeMap<RoomScopeId, RoomScopeIdBody> = BTreeMap::new();
        for operation in context.iter().chain(&candidates) {
            for scope in authoring::relevant_scopes_for_operation(operation)? {
                scopes_by_id.insert(derive_room_scope_id(&scope)?, scope);
            }
        }
        let scopes: Vec<RoomScopeIdBody> = scopes_by_id.into_values().collect();
        let error = match fold_group(cache, store, room_id, &scopes, context, &candidates)? {
            Ok(fold) => {
                return Ok(GroupFold {
                    fold: Some(fold),
                    fitting: candidates,
                    overflow: None,
                });
            }
            Err(error) => error,
        };

        let held = match reduced_state_cache::reduce_scopes(cache, store, room_id, &scopes) {
            Ok(held) => held.operation_count(),
            Err(ScopedRoomError::ScopedSpace(_)) => usize::MAX,
            Err(other) => return Err(other),
        };
        let room = cache
            .operation_ceiling()
            .saturating_sub(held.saturating_add(context.len()));
        let mut fitting = candidates;
        fitting.sort_by_key(lane_position);
        let overflow = fitting.split_off(room.min(fitting.len()));
        if fitting.is_empty() {
            return Ok(GroupFold {
                fold: None,
                fitting,
                overflow: Some((error, overflow)),
            });
        }
        Ok(
            match fold_group(cache, store, room_id, &scopes, context, &fitting)? {
                Ok(fold) => GroupFold {
                    fold: Some(fold),
                    fitting,
                    overflow: Some((error, overflow)),
                },
                Err(error) => {
                    fitting.extend(overflow);
                    GroupFold {
                        fold: None,
                        fitting: Vec::new(),
                        overflow: Some((error, fitting)),
                    }
                }
            },
        )
    }

    /// Step 5's commit of `operations`, the proofs of what this call newly
    /// admitted, `objects`, the channel objects they may store, and `index`,
    /// the content index's rows beside them, in one atomic admission commit
    /// -- relayed, not waiting for the disk, unless `arrival` is a join
    /// acceptance (see the module doc) -- returning the room revision it
    /// reached.
    fn commit_admitted(
        &self,
        room_id: RoomId,
        arrival: &ScopedArrival,
        operations: Vec<VerifiedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
        index: RoomScopedIndexDelta,
    ) -> Result<u64, ScopedRoomError> {
        let batch = RoomScopedAdmissionBatch {
            room_id,
            operations: BoundedVec::new(operations)?,
            objects: BoundedVec::new(objects)?,
            index,
        };
        // B1a: timed narrowly around the commit call alone, so the live-push
        // and invalidation calls after it (genuinely separate costs) never
        // count against `AdmissionCommit`.
        #[cfg(test)]
        let _admission_commit_timer =
            super::metrics::Timer::start(super::metrics::Phase::AdmissionCommit);
        let store = self.app.store();
        let limit = authoring::SCOPED_ROOM_WORK_LIMIT;
        // ADR 0055 plan slice P1: operations that arrived from peers are
        // committed without waiting for the disk; the joiner's acceptance
        // the issuer of a join exchange admits stays immediately durable,
        // since the issuer confirms it to the joiner.
        let outcome = match arrival {
            ScopedArrival::JoinAcceptance { .. } => {
                store.commit_room_scoped_admission(&batch, limit)?
            }
            ScopedArrival::Pulled { .. } | ScopedArrival::Pushed { .. } => {
                store.commit_room_scoped_relayed_admission(&batch, limit)?
            }
        };
        Ok(outcome.revision)
    }

    /// ADR 0055 plan slice S18: publishes the bounded, de-duplicated
    /// `StateInvalidationScope` set that [`Self::admit_batch`]'s own atomic
    /// commit -- just landed, immediately above this call -- actually
    /// changed. `newly_admitted` must be exactly that call's own genuinely
    /// new admissions (never a re-reported duplicate, never a rejection);
    /// an empty slice returns without publishing anything, so a batch that
    /// turns out to be entirely duplicates or entirely rejected stays
    /// silent.
    ///
    /// Every operation in one call shares a single `room_id` (step 1 above
    /// rejects anything naming another one), so `Space { room_id }` is
    /// included once, unconditionally. Each operation additionally names a
    /// channel through its own `scope.channel_id` exactly when it was
    /// written into a `CHANNEL_AUTHORITY` or `WRITER_LANE` scope
    /// (`authoring::channel_scope`/`writer_scope` both set it;
    /// `authoring::space_scope` never does), so reading it straight off the
    /// operation is enough -- no need for
    /// `authoring::relevant_scopes_for_operation`, whose wider,
    /// proof-derived scopes would also name a genesis scope a candidate
    /// only *depended on* for admission, not one this commit changed. The
    /// one exception (ADR 0055 plan slice S31b) is a Space-scope kick, ban,
    /// leave or unban, or since plan slice S37g a device loss: it carries no
    /// channel, yet it changes what every channel shows (a denial holds its
    /// subject's content there back until that channel's cutoff record
    /// arrives, then judges it against it; an unban releases content only a
    /// ban held back), so every locally known
    /// channel is named. `StateInvalidationScope::SpaceList`
    /// is added only when such a denial names the local account itself --
    /// the one way admitting an operation from elsewhere takes a room off
    /// *this* account's own Space list; otherwise the room must already be
    /// locally known for admission to reach this far, unlike this account's
    /// own `create_space`/`accept_join` in `mod.rs` -- or when a role or
    /// Admin operation lands (ADR 0055 plan slice S33b): the Space list's
    /// summary carries the local account's own permission mask and Admin
    /// flag, which any of them can change -- or when the Space is renamed or
    /// deleted, or a channel created or deleted or its access granted or
    /// revoked in a way that may reach the local account (ADR 0055 plan
    /// slice S41c, [`changes_space_summary`]), which that summary shows too,
    /// the latter in its channel count; the Space's deletion also names
    /// every locally known channel, as a denial does. It also never adds
    /// `StateInvalidationScope::SpaceAuthority`: that scope doubles as the
    /// *legacy* room path's own authority-revision counter
    /// (see `StateInvalidationPublisher::publish`'s own
    /// `room_authority_generations` bump), which this protocol has no
    /// business advancing.
    ///
    /// Bounded and de-duplicated the same way the legacy room path already
    /// bounds a many-channel recovery event
    /// (`HubApp::publish_room_recovery_invalidations` in `lib.rs`): channel
    /// ids collapse through a `BTreeSet` first, so a catch-up admitting a
    /// hundred messages into one busy channel still names that channel
    /// once, then the deduplicated set is chunked to
    /// `MAX_STATE_INVALIDATION_SCOPES - 1` entries per publish (the one
    /// remaining slot in every chunk is the room-wide scope above). A batch
    /// that legitimately touches more channels than one event can hold
    /// therefore still publishes only a handful of events -- never the
    /// one-event-per-operation a naive per-operation publish would
    /// produce, and never a `TooManyScopes` publisher error.
    fn publish_admission_invalidations(
        &self,
        room_id: RoomId,
        newly_admitted: &[SignedRoomScopedOperation],
    ) {
        if newly_admitted.is_empty() {
            return;
        }
        // Best-effort, matching `commit_one`'s own S18 publish and every
        // other `publish_state_invalidation` caller in this crate: the
        // commit this call reports on has already landed, so a local
        // identity this device cannot resolve here (unreachable in
        // practice -- admission already needed one to resolve authorities
        // against) must never turn a successful admission into a failed
        // one.
        let Ok(local_account_id) = self.local_account_id() else {
            return;
        };
        let mut channel_ids: BTreeSet<RoomChannelId> = BTreeSet::new();
        let mut every_channel = false;
        let mut local_account_denied = false;
        let mut local_membership_founded = false;
        let mut roles_changed = false;
        let mut space_summary_changed = false;
        for operation in newly_admitted {
            if let Some(channel_id) = operation.unsigned.id_body.scope.channel_id {
                channel_ids.insert(channel_id);
                // ADR 0055 plan slice S41c: the Space list counts the
                // channels that exist, are not deleted and the local account
                // reads.
                space_summary_changed |= changes_space_summary(operation, local_account_id);
                continue;
            }
            match decode_room_scoped_control_action(operation) {
                Ok(DecodedRoomScopedControlAction::Denial(action)) => {
                    every_channel = true;
                    local_account_denied |= action.subject_account_id == local_account_id;
                }
                // ADR 0055 plan slice S37g: a device loss holds back, or cuts,
                // what its device wrote in every channel, as a denial does.
                Ok(DecodedRoomScopedControlAction::DeviceRevoked(_)) => every_channel = true,
                Ok(DecodedRoomScopedControlAction::ObservedUnban(_)) => every_channel = true,
                // ADR 0055 plan slice S37c: the Space's genesis, or the local
                // account's own acceptance, arriving here puts the Space on
                // the local account's list, and its session runtime records
                // the membership in the account's Space directory.
                Ok(DecodedRoomScopedControlAction::SpaceCreated(_)) => {
                    local_membership_founded = true;
                }
                Ok(DecodedRoomScopedControlAction::TargetInviteAccepted(action)) => {
                    local_membership_founded |= action.target_account_id == local_account_id;
                }
                // ADR 0055 plan slice S41c: the Space list shows the Space's
                // name and whether it is deleted, and a deletion takes every
                // channel with it.
                Ok(DecodedRoomScopedControlAction::SpaceUpdated(_)) => space_summary_changed = true,
                Ok(DecodedRoomScopedControlAction::SpaceArchived(_)) => {
                    space_summary_changed = true;
                    every_channel = true;
                }
                Ok(action) => roles_changed |= is_role_action(&action),
                Err(_) => {}
            }
        }
        // Best-effort, like the rest of this publish: a registry read that
        // fails here only means fewer channels are woken.
        if every_channel
            && let Ok(known) = super::projection::known_channel_ids(self.app.store(), room_id)
        {
            channel_ids.extend(known);
        }
        // ADR 0055 plan slices S37c and S37d: the session runtimes keep the
        // account's Space directory from this.
        if local_account_denied || local_membership_founded {
            self.app.scoped_room_runtime.membership_changes().publish();
        }
        if local_account_denied
            || local_membership_founded
            || roles_changed
            || space_summary_changed
        {
            let _ = self
                .app
                .publish_state_invalidation(local_account_id, [StateInvalidationScope::SpaceList]);
        }
        if channel_ids.is_empty() {
            let scopes = [StateInvalidationScope::Space { room_id }];
            let _ = self
                .app
                .publish_state_invalidation(local_account_id, scopes);
            return;
        }
        const CHANNELS_PER_EVENT: usize = MAX_STATE_INVALIDATION_SCOPES - 1;
        let channel_ids: Vec<RoomChannelId> = channel_ids.into_iter().collect();
        for chunk in channel_ids.chunks(CHANNELS_PER_EVENT) {
            let mut scopes = vec![StateInvalidationScope::Space { room_id }];
            scopes.extend(chunk.iter().copied().map(|channel_id| {
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                }
            }));
            let _ = self
                .app
                .publish_state_invalidation(local_account_id, scopes);
        }
    }
}
