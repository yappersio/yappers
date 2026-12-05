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
//!    rejection on arrival (owner decision 17 extended to authority, not
//!    only direct dependencies), but dropped like a stale one below once it
//!    waited past both bounds; so is an operation signed under a manifest the
//!    registered authority does not hold yet, which is
//!    [`ScopedAdmissionPendingReason::StaleAuthorAuthority`] (ADR 0055 plan
//!    slice S37b, owner decision 64: the author's account moved on, a device
//!    added say, since this device last learned its authority). A registered
//!    authority that itself rejects the exact signature/device/manifest
//!    binding is [`ScopedAdmissionRejectReason::Signature`]. ADR 0062: an
//!    operation signed by a device its author's account removed, dated at or
//!    after the removal ([`hub_room::verify_signed_before_device_removal`]),
//!    is [`ScopedAdmissionRejectReason::SignedAfterDeviceRemoval`] -- the
//!    local account's own included -- unless a verified candidate by an
//!    active device rests on it (GOV-03), through any candidate of the call
//!    or the pending buffer: what another member already built on stays, so
//!    nothing it admitted is stranded. One dated before the removal is the
//!    device's past and is judged like any other. An operation whose
//!    signature verified keeps the proof ([`hub_room::VerifiedRoomScopedOperation`],
//!    ADR 0055 plan slice S46d) while it waits in the pending buffer, so a
//!    later admission of it checks its signature no more, and the store
//!    commits proofs alone.
//! 3. **Governance** (ADR 0055 plan slice S46m, `super::governance`) --
//!    the governance operations that passed steps 1-2 go through the room's
//!    subject-model evaluator together, in one insert, so a batch delivered
//!    in any order is judged alike. A body carrying no governance header
//!    that decodes is [`ScopedAdmissionRejectReason::InvalidHeader`]. A
//!    candidate naming a record neither the evaluator nor the batch holds --
//!    a parent, a head its header supersedes or reads, its named authority,
//!    what its action names -- waits outside the evaluator as
//!    [`ScopedAdmissionPendingReason::MissingReference`] (owner decision
//!    17), and so does one the evaluator keeps waiting on a parent or on a
//!    date more than five minutes ahead. What the evaluator admits, with
//!    effect or without, or holds on a channel record still missing, is
//!    stored; a rule's refusal is [`ScopedAdmissionRejectReason::Authorization`],
//!    the evaluator's structural one [`ScopedAdmissionRejectReason::Governance`],
//!    and a record past the store bound of a removed author's chain
//!    [`ScopedAdmissionRejectReason::RefusedAboveCut`]. Nothing is folded,
//!    and no operation count bounds governance.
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
//!    it does. A missing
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
//!    call -- or, for operations that arrived from peers (pulled, pushed or
//!    imported), one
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
//!    opening heads round. This device's own authored operations never pass
//!    through here, and stay immediately durable.
//!    Nothing this module rejects, and no object this module cannot verify,
//!    is ever stored. A sealed channel epoch key travels as an ordinary
//!    writer-lane `KEYS_SEALED` operation (ADR 0055 plan slice S46a), judged
//!    by the content index like any other writer-lane content.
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
//! No Automerge/CRDT document is built anywhere on this path (the
//! "quadratic staging" risk this slice's plan calls out): every dependency
//! and authorization decision above is a direct point lookup, a call into
//! the pure S3 reducer, or a read of the content index.

use std::{
    collections::{BTreeMap, BTreeSet, btree_map},
    sync::{Arc, PoisonError, TryLockError},
};

use hub_core::{
    bounded::BoundedVec,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::{ChannelPublicationKind, decode_scoped_channel_publication},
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
    AcceptedRoomAccountAuthority, GovernanceRejectReason, GovernanceState, ScopedRejectReason,
    ScopedSupportSignatureError, VerifiedRoomScopedOperation,
};
use hub_store::{RoomScopedAdmissionBatch, RoomScopedAdmissionObject, RoomScopedIndexDelta};

use super::{
    ScopedRoomError, ScopedRoomUseCases, derived,
    governance::{self, GovernanceOutcome, GovernanceRejection},
    index::{self, ContentJudgment},
    objects, registry,
};
use crate::{HubApp, MAX_STATE_INVALIDATION_SCOPES, StateInvalidationScope};

#[cfg(test)]
mod pending_tests;
mod queue;
#[cfg(test)]
mod queue_tests;

pub(super) use queue::{
    AdmissionQueues, QueuedAdmissionError, admit_queued, arm_pending_sweep_now, arm_trailing_sweep,
};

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
    /// The room's governance (step 3) or the content index (step 4) reports
    /// evidence this operation needs that is not admitted anywhere in this
    /// batch or the durable store yet: each pair names the scope the missing
    /// reference belongs to and its exact operation ID.
    MissingReference {
        missing: Vec<(RoomScopeIdBody, RoomOperationId)>,
    },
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
    /// A rule of the room's governance (step 3) or the content index (step 4)
    /// rejects the operation outright.
    Authorization(ScopedRejectReason),
    /// ADR 0055 plan slice S46m: the GOVERNANCE operation's body carries no
    /// governance header that decodes, or one naming no authority where its
    /// kind needs one. Never stored.
    InvalidHeader,
    /// ADR 0055 plan slice S46m: the subject-model evaluator refuses the
    /// governance record for its own structure -- its subjects, clocks,
    /// chain continuity, what it supersedes or its named authority. Never
    /// stored.
    Governance(GovernanceRejectReason),
    /// ADR 0055 plan slice S37d: the operation names a manifest no authority
    /// of `account_id`, its author, this device held while it waited
    /// [`SCOPED_STALE_AUTHORITY_ATTEMPTS`] judgements and
    /// [`SCOPED_STALE_AUTHORITY_WAIT`] (see
    /// [`registry::PendingWait`]): the relay fetches only an
    /// account's newest authority, and every manifest that authority's
    /// history held verifies already, so this one would never arrive. Or it
    /// names an author whose authority no peer brought in that time
    /// ([`ScopedAdmissionPendingReason::UnknownAuthorAuthority`]): an
    /// operation whose signature nothing can check yet holds no place in
    /// the pending buffer for good. Not a verdict on the operation: a peer
    /// may offer it again once this device holds the authority.
    StaleAuthorityExpired { account_id: AccountId },
    /// ADR 0062: the operation is signed by a device its author's account
    /// removed, at or after the removal, and no verified candidate of an
    /// active device rests on it (GOV-03). Never stored.
    SignedAfterDeviceRemoval {
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
    },
    /// ADR 0055 plan slice S37d: the room's pending buffer held more than
    /// [`registry::MAX_PENDING_IMPORT_OPERATIONS`] operations still waiting
    /// after this call, and this was among the oldest of them, dropped to
    /// make room. Not a verdict on the operation: SR-A1, the room's repairs
    /// (`super::repair`) ask for it again, a writer-lane one as its chain's
    /// range from this device's tip.
    PendingBufferFull,
    /// A governance catch-up (`super::join_catch_up`) handed the operation and this call could
    /// not settle it at once: a catch-up never leaves anything in the pending buffer. Not a
    /// verdict on the operation.
    CatchUpUnsettled,
    /// ADR 0055 plan slice S37d: the operation waits on `missing`, which
    /// this call dropped for a reason of its own -- its author's manifest
    /// never arrived, or the pending buffer had no room for it -- so it could
    /// not be admitted before a peer offers `missing` again. Not a verdict on
    /// the operation.
    DependencyDropped { missing: RoomOperationId },
    /// ADR 0055 plan slice S46d (design section 3.2, decision 94): the
    /// writer-lane operation lies above its chain's store bound -- more than
    /// `index::STORE_BOUND` positions above the chain's store floor -- or at
    /// or above a position of its chain
    /// refused so before. Never stored; a peer may offer it again once the
    /// chain's store floor moves, which clears the refusal.
    RefusedAboveCut,
    /// The retained suffix of an equivocated device chain reached its256
    /// technical evidence rows. Existing evidence is preserved; retiring
    /// causal heads does not reset this capacity.
    HostileChainCapacity,
    /// ADR 0055 plan slice S46m: the GOVERNANCE operation came from a peer
    /// that sent the room more records its governance rejected than
    /// `governance::REJECTION_BUDGET` allows within
    /// `governance::REJECTION_WINDOW`, so it was dropped unjudged. Not a
    /// verdict on the operation: a peer may offer it again once the window
    /// ends.
    GovernanceThrottled,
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

/// L2: how long an operation whose signature verified may wait in the
/// pending buffer on references no peer brings before an authority round
/// drops it, with what rests on it. Not a verdict: a peer may offer it again.
pub(super) const SCOPED_PENDING_REFERENCE_WAIT: std::time::Duration =
    std::time::Duration::from_secs(1_800);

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

/// SR-A1: the position of a writer-lane chain one pending operation waits
/// for -- the one just below its own, which its `previous_operation_id`
/// names -- what `super::repair` repairs as a range of the chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedLaneGap {
    /// The chain's writer lane.
    pub scope: RoomScopeIdBody,
    pub device_id: DeviceId,
    pub device_generation: u32,
    /// The missing position, and the operation there.
    pub seq: u64,
    pub operation_id: RoomOperationId,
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
    /// Of `pending`, what this call newly left pending, never an operation
    /// the buffer held already.
    pub newly_pending: Vec<RoomOperationId>,
    /// SR-A1: of `pending`, the writer-lane operations waiting for their
    /// chain's previous position, as the positions they wait for.
    pub lane_gaps: Vec<ScopedLaneGap>,
}

/// How a batch handed to [`ScopedRoomUseCases::admit_batch_with_arrival`]
/// reached this device (ADR 0055 plan slices S26 and M11c): the session it
/// arrived on, if any -- `registry::ScopedLiveAdmission::origin` -- and how
/// each operation it newly admits was admitted ([`registry::ScopedAdmissionPath`]), which decides
/// what the room's gossip driver does with it. An operation the batch did
/// not carry, released from the pending buffer by it, is always
/// [`registry::ScopedAdmissionPath::Released`].
#[derive(Clone, Debug)]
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
    pub(super) fn origin(&self) -> Option<AccountId> {
        match self {
            Self::Pulled { origin } => *origin,
            Self::JoinAcceptance { origin } => Some(*origin),
            Self::Pushed { from, .. } => Some(*from),
        }
    }

    /// How `operation_id`, which this arrival carried and its admission
    /// newly admitted, was admitted.
    fn supplied_path(&self, operation_id: RoomOperationId) -> registry::ScopedAdmissionPath {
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

/// PB-A (Phase B item 1): one batch handed to
/// [`ScopedRoomUseCases::admit_group`] -- a session's push or pull answer,
/// or a direct caller's operations -- with how it arrived.
#[derive(Clone, Debug)]
pub(super) struct AdmissionSubmission {
    pub(super) operations: Vec<SignedRoomScopedOperation>,
    pub(super) objects: Vec<RoomScopedAdmissionObject>,
    pub(super) arrival: ScopedArrival,
}

/// PB-A (Phase B item 2): how much of the room's pending buffer one
/// admission judges again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AdmitMode {
    /// The whole buffer, as every direct caller always did.
    Full,
    /// The buffered entries of the operations the group is handed, what
    /// waits on those or on what the group stores
    /// (`registry::PendingScopedOperation::waits_on`), every buffered content
    /// operation once the group's governance moved, and the whole buffer
    /// once [`registry::PENDING_SWEEP_INTERVAL`] passed since an admission
    /// last judged it, once [`registry::PENDING_SWEEP_GROUPS`] admissions
    /// judged it only in part, or once an admission moved the room's
    /// governance since: the room's admission queue's mode (`queue`). What
    /// it leaves in the buffer arms the room's trailing sweep, which judges
    /// the whole buffer with no further traffic.
    Woken,
}

/// PB-A (Phase B item 1): what one admission group reports to each of its
/// submitters.
#[derive(Debug, Default)]
pub(super) struct GroupAdmission {
    /// What the group decided of every operation it judged: what it was
    /// handed, what it woke and what it dropped. In [`AdmitMode::Full`], the
    /// whole pending buffer.
    pub(super) report: ScopedAdmissionReport,
    /// Every operation the room's pending buffer holds once the group ran.
    pub(super) pending_ids: BTreeSet<RoomOperationId>,
    /// What each writer-lane operation the group newly admitted touches
    /// (`index::touch_target`), read off the operation.
    pub(super) touch_targets: BTreeMap<RoomOperationId, Option<RoomOperationId>>,
    /// PB-A (review m1, m2): the session each operation the group judged
    /// arrived over, where one did: the submission's that carried it, else
    /// the one its buffered entry names. A session chases, and counts
    /// progress from, only what came over it or over none.
    pub(super) origins: BTreeMap<RoomOperationId, AccountId>,
    /// PB-A: every author an operation the room's pending buffer holds once
    /// the group ran waits on the authority of -- one unknown here, or one
    /// newer than the one known, but a newer one of the local account's own,
    /// which account sync brings -- judged by the group or not: what every
    /// admission, judging the whole buffer, reported pending before. Each
    /// session that receives anything asks its own peer for them, so the
    /// session that brought such an operation, which may have ended since, is
    /// never the only one that asks.
    pub(super) awaited_authors: BTreeSet<AccountId>,
}

/// PB-A: the session `operation_id` arrived over, in a group admitted with
/// `arrivals` (`supplied_by` naming the one that carried each operation):
/// its own submission's; for one the pending buffer held, the one
/// submission's when the group is one with a session -- as every admission
/// attributed what it released before -- and otherwise, a sweep no session
/// handed it among them, the session its own entry names.
fn arrival_origin(
    arrivals: &[ScopedArrival],
    supplied_by: &BTreeMap<RoomOperationId, usize>,
    origins: &BTreeMap<RoomOperationId, AccountId>,
    operation_id: RoomOperationId,
) -> Option<AccountId> {
    match supplied_by.get(&operation_id) {
        Some(index) => arrivals.get(*index).and_then(ScopedArrival::origin),
        None => match arrivals {
            [only] => only.origin().or(origins.get(&operation_id).copied()),
            _ => origins.get(&operation_id).copied(),
        },
    }
}

/// PB-A: how `operation_id`, newly admitted by a group admitted with
/// `arrivals`, was admitted: as its submission carried it, or released
/// from the pending buffer.
fn arrival_path(
    arrivals: &[ScopedArrival],
    supplied_by: &BTreeMap<RoomOperationId, usize>,
    operation_id: RoomOperationId,
) -> registry::ScopedAdmissionPath {
    match supplied_by
        .get(&operation_id)
        .and_then(|index| arrivals.get(*index))
    {
        Some(arrival) => arrival.supplied_path(operation_id),
        None => registry::ScopedAdmissionPath::Released,
    }
}

/// PB-A: `items` grouped by `origin`, each group in the order first seen.
fn by_origin<T>(
    items: Vec<T>,
    origin: impl Fn(&T) -> Option<AccountId>,
) -> Vec<(Option<AccountId>, Vec<T>)> {
    let mut groups: Vec<(Option<AccountId>, Vec<T>)> = Vec::new();
    for item in items {
        let key = origin(&item);
        match groups.iter_mut().find(|(group, _)| *group == key) {
            Some((_, group)) => group.push(item),
            None => groups.push((key, vec![item])),
        }
    }
    groups
}

/// PB-A (Phase B item 2): whether `entry`, buffered, may be judged again in
/// the middle of an admission, by step 4 alone: a writer-lane operation
/// whose signature verified and that waits on no author's authority, which
/// only step 2 of an admission judging the whole buffer judges.
fn wakeable_content(entry: &registry::PendingScopedOperation) -> bool {
    entry.operation.unsigned.id_body.scope.kind == RoomScopeKind::WRITER_LANE
        && entry.token.is_some()
        && entry.stale.is_none()
}

/// The order step 4 judges writer-lane candidates in: each chain in order.
fn content_order(
    operation: &SignedRoomScopedOperation,
) -> (
    Option<hub_core::ids::RoomScopeId>,
    DeviceId,
    u32,
    u64,
    RoomOperationId,
) {
    let body = &operation.unsigned.id_body;
    (
        derive_room_scope_id(&body.scope).ok(),
        body.author_device_id,
        body.author_device_generation,
        body.author_seq,
        operation.unsigned.operation_id,
    )
}

/// RH: `operations`, a matched history page's verified batch, with the
/// operations lying below their chain's floor kept in their places but
/// lowest position first, so the store raises each chain's lower segment
/// one position at a time, every step by its predecessor's link, until it
/// meets the floor (`hub_store`'s lower segment).
fn below_floor_runs_lowest_first(
    store: &hub_store::Store,
    mut operations: Vec<VerifiedRoomScopedOperation>,
) -> Result<Vec<VerifiedRoomScopedOperation>, ScopedRoomError> {
    let mut floors = BTreeMap::new();
    let mut slots = Vec::new();
    for (slot, token) in operations.iter().enumerate() {
        let body = &token.operation().unsigned.id_body;
        if body.scope.kind != RoomScopeKind::WRITER_LANE {
            continue;
        }
        let scope = derive_room_scope_id(&body.scope)?;
        let chain = (scope, body.author_device_id, body.author_device_generation);
        let floor = match floors.entry(chain) {
            btree_map::Entry::Occupied(entry) => *entry.get(),
            btree_map::Entry::Vacant(entry) => *entry.insert(store.room_scoped_lane_floor(
                scope,
                body.author_device_id,
                body.author_device_generation,
            )?),
        };
        if floor.is_some_and(|floor| body.author_seq < floor.seq) {
            slots.push(slot);
        }
    }
    let mut run: Vec<VerifiedRoomScopedOperation> =
        slots.iter().map(|slot| operations[*slot].clone()).collect();
    run.sort_by_key(|token| token.operation().unsigned.id_body.author_seq);
    for (slot, token) in slots.into_iter().zip(run) {
        operations[slot] = token;
    }
    Ok(operations)
}

/// Where one operation lies: its lane scope, device, generation and
/// position on its chain.
type ChainPosition = (RoomScopeId, DeviceId, u32, u64);

/// Slice D: `landing`, a matched history page's commit context, once its
/// rejected operations are left out (`rejected`, the group's rejections;
/// `positions`, where each operation the page required lies on its chain).
/// When one of them lies below its chain's floor, the operations above it
/// on the chain wait on it, so the chain's lower segment ends where the
/// page's landed run does: the cursor goes back to that top, or the
/// segment's own when nothing landed there, and is not done. A page whose
/// cursor would not move, or whose chain holds no segment yet, waits.
fn below_floor_landing(
    store: &hub_store::Store,
    mut landing: hub_store::RoomScopedHistoryAdmissionContext,
    rejected: &[ScopedAdmissionRejection],
    positions: &BTreeMap<RoomOperationId, ChainPosition>,
) -> Result<hub_store::RoomScopedHistoryAdmissionContext, ScopedRoomError> {
    for rejection in rejected {
        let Some(&(scope, device, generation, seq)) = positions.get(&rejection.operation_id) else {
            continue;
        };
        let Some((floor, lower)) = store.room_scoped_lane_chain(scope, device, generation)? else {
            continue;
        };
        if seq >= floor.seq {
            continue;
        }
        let landed = landing
            .required_operations
            .iter()
            .filter_map(|id| {
                let &(at_scope, at_device, at_generation, at_seq) = positions.get(id)?;
                ((at_scope, at_device, at_generation) == (scope, device, generation)
                    && at_seq < floor.seq)
                    .then_some((at_seq, *id))
            })
            .max();
        let top = landed
            .or(lower.map(|lower| (lower.top_seq, lower.top)))
            .ok_or(ScopedRoomError::Pending { missing: 1 })?;
        if landing.next.phase == hub_store::RoomScopedBackfillPhase::Tails {
            if landing.expected_cursor.and_then(|cursor| cursor.before) == Some(top) {
                return Err(ScopedRoomError::Pending { missing: 1 });
            }
            landing.next = hub_store::RoomScopedBackfillCursor {
                before: Some(top),
                within: None,
                phase: hub_store::RoomScopedBackfillPhase::Tails,
                done: false,
                full: landing.next.full,
            };
        }
        break;
    }
    Ok(landing)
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
/// one, appoints or removes a system Admin (ADR 0055 plan slice S33a, owner
/// decision 30), or offers, hands on or closes the Space's ownership (ADR
/// 0063): what
/// changes a member's permissions.
/// B4: what part of its Space a governance record changes, for the scope its
/// admission publishes: one member, the roles, the channels, the moderation
/// settings, or anything else of the Space.
enum SpacePart {
    Member(AccountId),
    Roles,
    Channels,
    Moderation,
    Other,
}

fn space_part(action: &DecodedRoomScopedControlAction) -> SpacePart {
    use DecodedRoomScopedControlAction as Action;
    match action {
        Action::Denial(action) => SpacePart::Member(action.subject_account_id),
        Action::ObservedUnban(action) => SpacePart::Member(action.subject_account_id),
        Action::MemberPurged(action) => SpacePart::Member(action.subject_account_id),
        Action::MemberTimedOut(action) => SpacePart::Member(action.subject_account_id),
        Action::TargetInviteAccepted(action) => SpacePart::Member(action.target_account_id),
        Action::SpaceEveryonePermissionsSet(_) => SpacePart::Roles,
        action if is_role_action(action) => SpacePart::Roles,
        Action::ChannelCreated(_)
        | Action::ChannelUpdated(_)
        | Action::ChannelArchived(_)
        | Action::ChannelAppSet(_)
        | Action::CategoryCreated(_)
        | Action::CategoryUpdated(_)
        | Action::CategoryArchived(_)
        | Action::CategoryPermissionOverrideSet(_)
        | Action::ChannelPlacementSet(_)
        | Action::ChannelAccessGranted(_)
        | Action::ChannelAccessRevoked(_)
        | Action::ChannelPermissionOverrideSet(_)
        | Action::ChannelPermissionSyncSet(_) => SpacePart::Channels,
        Action::WordFilterSet(_)
        | Action::WordFilterEntriesSet(_)
        | Action::ChannelSlowModeSet(_)
        | Action::NewMemberWaitSet(_)
        | Action::MessageApproved(_) => SpacePart::Moderation,
        _ => SpacePart::Other,
    }
}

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
            | DecodedRoomScopedControlAction::OwnershipOffered(_)
            | DecodedRoomScopedControlAction::OwnershipOfferClosed(_)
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

/// The typed reason admission reports for a governance candidate the
/// evaluator never stores (ADR 0055 plan slice S46m): a rule's own reason
/// as the fold's `Authorization` reported it, the evaluator's structural
/// reason as it is, and a header that does not decode as such.
fn rejection_reason(rejection: GovernanceRejection) -> ScopedAdmissionRejectReason {
    match rejection {
        GovernanceRejection::InvalidHeader => ScopedAdmissionRejectReason::InvalidHeader,
        GovernanceRejection::Evaluator(GovernanceRejectReason::Rule(reason)) => {
            ScopedAdmissionRejectReason::Authorization(reason)
        }
        GovernanceRejection::Evaluator(reason) => ScopedAdmissionRejectReason::Governance(reason),
    }
}

/// Drops every pending candidate that waits on an operation `dropped`
/// names, directly or through another it drops: none of them could be
/// admitted before a peer offers the dropped one again, and asking for it
/// would bring back only what is dropped once more.
fn drop_dependents(
    report: &mut ScopedAdmissionReport,
    pending_operations: &mut Vec<SignedRoomScopedOperation>,
    dropped: &mut BTreeSet<RoomOperationId>,
) {
    if dropped.is_empty() {
        return;
    }
    loop {
        let mut waiting = Vec::new();
        for pending in &report.pending {
            let ScopedAdmissionPendingReason::MissingReference { missing } = &pending.reason else {
                continue;
            };
            let cause = missing
                .iter()
                .map(|(_, operation_id)| *operation_id)
                .find(|operation_id| dropped.contains(operation_id));
            if let Some(missing) = cause {
                waiting.push((pending.operation_id, missing));
            }
        }
        if waiting.is_empty() {
            break;
        }
        for (operation_id, missing) in waiting {
            dropped.insert(operation_id);
            report.rejected.push(ScopedAdmissionRejection {
                operation_id,
                reason: ScopedAdmissionRejectReason::DependencyDropped { missing },
            });
        }
        report
            .pending
            .retain(|pending| !dropped.contains(&pending.operation_id));
    }
    pending_operations.retain(|operation| !dropped.contains(&operation.unsigned.operation_id));
}

/// ADR 0055 plan slice S37d: past [`registry::MAX_PENDING_IMPORT_OPERATIONS`]
/// operations still waiting after this call -- a cold pull of a long chain
/// fetched newest first, or a peer offering what never resolves -- drops the
/// oldest of them, each with a typed rejection, rather than failing the
/// whole call and every later one for the room. `pending_operations` lists
/// the room's earlier buffer first; #6: each peer's share goes first
/// ([`registry::over_bounds`]), by the peer each came from (`origins`).
fn trim_pending(
    report: &mut ScopedAdmissionReport,
    pending_operations: &[SignedRoomScopedOperation],
    origins: &BTreeMap<RoomOperationId, AccountId>,
    dropped: &mut BTreeSet<RoomOperationId>,
) {
    let over = registry::over_bounds(pending_operations.iter().map(|operation| {
        let operation_id = operation.unsigned.operation_id;
        (operation_id, origins.get(&operation_id).copied())
    }));
    if over.is_empty() {
        return;
    }
    for operation_id in pending_operations
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .filter(|operation_id| over.contains(operation_id))
    {
        dropped.insert(operation_id);
        report.rejected.push(ScopedAdmissionRejection {
            operation_id,
            reason: ScopedAdmissionRejectReason::PendingBufferFull,
        });
    }
    report
        .pending
        .retain(|pending| !dropped.contains(&pending.operation_id));
}

/// H2 (governance scopes): of the governance `candidates`, those to judge,
/// and the ids of those refused because the scope's heads -- the stored
/// ones, with every candidate added and what the candidates name retired, as
/// the store computes them -- would pass its bound (1,024). Each refusal
/// takes, among the candidates left as heads, the one retiring the fewest
/// heads, then the largest id, one at a time, whatever the arrival order.
/// An honest record names the scope's smallest heads
/// (`authoring::bounded_parents`) and so retires many, while a record adding
/// a head beside them retires none: a member crowding the scope never gets
/// an honest merge refused in its place (never-brick ST-06). A candidate
/// another candidate rests on is never a head, so no refusal strands one.
/// The scope's stored heads are read once per call.
fn bound_governance_heads(
    app: &HubApp,
    candidates: Vec<SignedRoomScopedOperation>,
) -> Result<(Vec<SignedRoomScopedOperation>, Vec<RoomOperationId>), ScopedRoomError> {
    let bound = super::index::governance_head_bound(app);
    let mut by_scope: BTreeMap<RoomScopeId, Vec<usize>> = BTreeMap::new();
    for (position, operation) in candidates.iter().enumerate() {
        by_scope
            .entry(derive_room_scope_id(&operation.unsigned.id_body.scope)?)
            .or_default()
            .push(position);
    }
    let mut refused: BTreeSet<usize> = BTreeSet::new();
    for (scope_id, positions) in by_scope {
        let stored: BTreeSet<RoomOperationId> = app
            .store()
            .room_scoped_heads(scope_id, super::authoring::genesis_generation_id(scope_id)?)?
            .into_iter()
            .collect();
        if stored.len() + positions.len() <= bound {
            continue;
        }
        let known: BTreeSet<RoomOperationId> = stored
            .iter()
            .copied()
            .chain(
                positions
                    .iter()
                    .map(|position| candidates[*position].unsigned.operation_id),
            )
            .collect();
        let retires = |position: usize| {
            let body = &candidates[position].unsigned.id_body;
            body.causal_parents
                .as_slice()
                .iter()
                .chain(body.previous_operation_id.iter())
                .filter(|dependency| known.contains(dependency))
                .count()
        };
        loop {
            let kept: Vec<usize> = positions
                .iter()
                .copied()
                .filter(|position| !refused.contains(position))
                .collect();
            let mut heads = stored.clone();
            heads.extend(
                kept.iter()
                    .map(|position| candidates[*position].unsigned.operation_id),
            );
            for position in &kept {
                let body = &candidates[*position].unsigned.id_body;
                for dependency in body
                    .causal_parents
                    .as_slice()
                    .iter()
                    .chain(body.previous_operation_id.iter())
                {
                    heads.remove(dependency);
                }
            }
            if heads.len() <= bound {
                break;
            }
            let Some(largest) = kept
                .iter()
                .copied()
                .filter(|position| heads.contains(&candidates[*position].unsigned.operation_id))
                .max_by_key(|position| {
                    (
                        std::cmp::Reverse(retires(*position)),
                        candidates[*position].unsigned.operation_id,
                    )
                })
            else {
                break;
            };
            refused.insert(largest);
        }
    }
    let mut kept = Vec::with_capacity(candidates.len());
    let mut over = Vec::new();
    for (position, operation) in candidates.into_iter().enumerate() {
        if refused.contains(&position) {
            over.push(operation.unsigned.operation_id);
        } else {
            kept.push(operation);
        }
    }
    Ok((kept, over))
}

/// SR-A1: the writer-lane operations of `pending_operations` that `report`
/// leaves waiting on their chain's previous position, as the positions they
/// wait for ([`ScopedLaneGap`]).
fn lane_gaps(
    report: &ScopedAdmissionReport,
    pending_operations: &[SignedRoomScopedOperation],
) -> Vec<ScopedLaneGap> {
    let waiting: BTreeMap<RoomOperationId, &[(RoomScopeIdBody, RoomOperationId)]> = report
        .pending
        .iter()
        .filter_map(|pending| match &pending.reason {
            ScopedAdmissionPendingReason::MissingReference { missing } => {
                Some((pending.operation_id, missing.as_slice()))
            }
            _ => None,
        })
        .collect();
    pending_operations
        .iter()
        .filter_map(|operation| {
            let body = &operation.unsigned.id_body;
            if body.scope.kind != RoomScopeKind::WRITER_LANE {
                return None;
            }
            let previous = body.previous_operation_id?;
            let seq = body.author_seq.checked_sub(1).filter(|seq| *seq > 0)?;
            let missing = waiting.get(&operation.unsigned.operation_id)?;
            missing
                .iter()
                .any(|(_, operation_id)| *operation_id == previous)
                .then_some(ScopedLaneGap {
                    scope: body.scope,
                    device_id: body.author_device_id,
                    device_generation: body.author_device_generation,
                    seq,
                    operation_id: previous,
                })
        })
        .collect()
}

/// Whether an operation that has waited `wait` on a newer authority of its
/// author (ADR 0055 plan slice S37d) may be dropped at `now`: only once it saw
/// [`SCOPED_STALE_AUTHORITY_ATTEMPTS`] judgements and
/// [`SCOPED_STALE_AUTHORITY_WAIT`] passed, so neither a burst of admissions
/// nor a long quiet spell alone drops it before its peers were asked again.
fn wait_expired(wait: registry::PendingWait, now: tokio::time::Instant) -> bool {
    wait.attempts >= SCOPED_STALE_AUTHORITY_ATTEMPTS
        && now.saturating_duration_since(wait.since) >= SCOPED_STALE_AUTHORITY_WAIT
}

/// An operation's wait one judgement on from `previous`, its wait so far, or
/// starting at `now` when it waits for the first time (ADR 0055 plan slice
/// S37d).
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

/// The device that signed `operation`, as (account, device, generation).
fn signer_of(operation: &SignedRoomScopedOperation) -> (AccountId, DeviceId, u32) {
    let body = &operation.unsigned.id_body;
    (
        body.author_account_id,
        body.author_device_id,
        body.author_device_generation,
    )
}

/// Whether `authority`'s account never removed the device that signed
/// `operation`, or removed it after `operation` was signed (ADR 0062).
fn signed_before_removal(
    authority: &AcceptedRoomAccountAuthority,
    operation: &SignedRoomScopedOperation,
) -> bool {
    hub_room::verify_signed_before_device_removal(operation, authority).is_ok()
}

/// What `operation` rests on (ADR 0062, GOV-03): its previous operation, its causal parents
/// and, for an acceptance, the invite it accepts.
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

/// GOV-03 (ADR 0062 R1 "rests on"): `removed`, the candidates refused as a removed device's,
/// less each one refused only as signed at or after the removal that a builder rests on,
/// through any verified candidate of the call (the pending buffer's included). A builder is a
/// verified candidate signed by a device its account never removed. A removal's instant is its account's word alone and may name any time
/// before the device's records; what another active device already built on is that
/// device's past on every holder, so a device that admitted it long ago and one catching up
/// today keep the same Space. Only content names what a record rests on, and only a verified
/// builder starts the walk, so no fabricated record stands in it. A device holding the
/// removed one could date a record before the removal anyway; the fixes of the device's past
/// (R2, R3) bound it either way.
fn released_by_builders(
    signature_passed: &BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
    authorities: &BTreeMap<AccountId, Arc<AcceptedRoomAccountAuthority>>,
    removed: Vec<(RoomOperationId, ScopedAdmissionRejectReason)>,
) -> Vec<(RoomOperationId, ScopedAdmissionRejectReason)> {
    let after_removal: BTreeSet<RoomOperationId> = removed
        .iter()
        .filter(|(_, reason)| {
            matches!(
                reason,
                ScopedAdmissionRejectReason::SignedAfterDeviceRemoval { .. }
            )
        })
        .map(|(operation_id, _)| *operation_id)
        .collect();
    if after_removal.is_empty() {
        return removed;
    }
    let refused: BTreeSet<RoomOperationId> = removed
        .iter()
        .map(|(operation_id, _)| *operation_id)
        .collect();
    let mut walk: Vec<RoomOperationId> = signature_passed
        .iter()
        .filter(|(operation_id, operation)| {
            !refused.contains(operation_id)
                && authorities
                    .get(&operation.unsigned.id_body.author_account_id)
                    .is_some_and(|authority| {
                        let (_, device, generation) = signer_of(operation);
                        authority.device_removed_at(device, generation).is_none()
                    })
        })
        .flat_map(|(_, operation)| rests_on(operation))
        .collect();
    let mut reached = BTreeSet::new();
    while let Some(operation_id) = walk.pop() {
        // A candidate refused on other grounds (above a fix's cut) is no builder's past here.
        if reached.insert(operation_id)
            && (!refused.contains(&operation_id) || after_removal.contains(&operation_id))
            && let Some(operation) = signature_passed.get(&operation_id)
        {
            walk.extend(rests_on(operation));
        }
    }
    removed
        .into_iter()
        .filter(|(operation_id, _)| {
            !(after_removal.contains(operation_id) && reached.contains(operation_id))
        })
        .collect()
}

/// Why an operation of a device its author's account removed is refused here (ADR 0062), if
/// it is. Every operation signed at or after the removal is refused (R1, absolute): a fix names
/// only records signed before it, and rests on none signed after it (N2). A writer-lane
/// operation is also refused above the top the device's first fixes name for its lane (R3),
/// unless a fix names it as a top -- an effective first fix `state` holds, or one of
/// `batch_tops`, the tops the verified fixes of the same batch name -- so a batch in any order
/// strands no fix's content (H5). A governance record signed before the removal is stored, with
/// effect only within the fixes, which the evaluator judges.
type TitleChainKey = (AccountId, DeviceId, u32);
type TitleTopKey = (AccountId, DeviceId, u32, RoomOperationId);
type TitleChainCache = BTreeMap<TitleTopKey, BTreeSet<RoomOperationId>>;

#[allow(
    clippy::too_many_arguments,
    reason = "The refusal check needs the batch's fixes, title chain, floors and cache."
)]
fn removed_device_refusal(
    store: &hub_store::Store,
    state: &GovernanceState,
    batch_tops: &BTreeSet<RoomOperationId>,
    batch_titles: &BTreeMap<TitleChainKey, (u64, RoomOperationId)>,
    batch_chain: &BTreeMap<RoomOperationId, (u64, Option<RoomOperationId>)>,
    floors: &BTreeMap<TitleChainKey, u64>,
    title_chains: &mut TitleChainCache,
    authority: &AcceptedRoomAccountAuthority,
    operation: &SignedRoomScopedOperation,
) -> Result<Option<ScopedAdmissionRejectReason>, ScopedRoomError> {
    let body = &operation.unsigned.id_body;
    if authority
        .device_removed_at(body.author_device_id, body.author_device_generation)
        .is_none()
    {
        return Ok(None);
    }
    let (account, device, generation) = signer_of(operation);
    // ADR 0063 F7: a root-signed title record vouches for its own device
    // chain at and below it in the Space scope -- stored, or in this batch --
    // so no removal refuses any record on that actual chain. A fork at or
    // below the title record's position is not on it.
    if body.scope.kind == RoomScopeKind::SPACE_GOVERNANCE {
        let tops = state
            .title_top(account, device, generation)
            .into_iter()
            .chain(batch_titles.get(&(account, device, generation)).copied());
        for (top_seq, top_id) in tops {
            if body.author_seq <= top_seq
                && on_title_chain(
                    store,
                    body.scope,
                    batch_chain,
                    floors,
                    title_chains,
                    (account, device, generation),
                    top_id,
                    operation.unsigned.operation_id,
                )?
            {
                return Ok(None);
            }
        }
    }
    if !signed_before_removal(authority, operation) {
        return Ok(Some(
            ScopedAdmissionRejectReason::SignedAfterDeviceRemoval {
                account_id: account,
                device_id: device,
                device_generation: generation,
            },
        ));
    }
    if body.scope.kind != RoomScopeKind::WRITER_LANE {
        return Ok(None);
    }
    let operation_id = operation.unsigned.operation_id;
    if batch_tops.contains(&operation_id)
        || state.device_fix_names(account, device, generation, operation_id, true)
    {
        return Ok(None);
    }
    let scope_id = derive_room_scope_id(&body.scope)?;
    Ok(state
        .device_fixed_top(account, device, generation, scope_id)
        .is_some_and(|top| body.author_seq > top)
        .then_some(ScopedAdmissionRejectReason::RefusedAboveCut))
}

/// ADR 0063 F7, OWN-5: whether `operation` lies on the title record `top`'s
/// actual device chain. The chain is walked once per (device chain, top) and
/// batch down to the lowest candidate position on that chain, then cached;
/// a fork at the same or a lower position is a different chain.
#[allow(clippy::too_many_arguments)]
fn on_title_chain(
    store: &hub_store::Store,
    scope: RoomScopeIdBody,
    batch_chain: &BTreeMap<RoomOperationId, (u64, Option<RoomOperationId>)>,
    floors: &BTreeMap<TitleChainKey, u64>,
    title_chains: &mut TitleChainCache,
    chain: TitleChainKey,
    top: RoomOperationId,
    operation: RoomOperationId,
) -> Result<bool, ScopedRoomError> {
    let key = (chain.0, chain.1, chain.2, top);
    if let std::collections::btree_map::Entry::Vacant(entry) = title_chains.entry(key) {
        let floor = floors.get(&chain).copied().unwrap_or(0);
        let scope_id = derive_room_scope_id(&scope)?;
        let mut ids = BTreeSet::new();
        let mut current = Some(top);
        while let Some(id) = current {
            ids.insert(id);
            let (seq, previous) = match batch_chain.get(&id) {
                Some(step) => *step,
                None => match store.room_scoped_durable_operation(scope_id, id)? {
                    Some(operation) => {
                        let body = &operation.unsigned.id_body;
                        (body.author_seq, body.previous_operation_id)
                    }
                    None => break,
                },
            };
            if seq <= floor {
                break;
            }
            current = previous;
        }
        entry.insert(ids);
    }
    Ok(title_chains
        .get(&key)
        .is_some_and(|ids| ids.contains(&operation)))
}

/// The lowest Space-scope candidate position of each device chain in a call.
fn title_floors<'a>(
    operations: impl IntoIterator<Item = &'a SignedRoomScopedOperation>,
) -> BTreeMap<TitleChainKey, u64> {
    let mut floors = BTreeMap::new();
    for operation in operations {
        let body = &operation.unsigned.id_body;
        if body.scope.kind != RoomScopeKind::SPACE_GOVERNANCE {
            continue;
        }
        let (account, device, generation) = signer_of(operation);
        let floor = floors
            .entry((account, device, generation))
            .or_insert(body.author_seq);
        *floor = (*floor).min(body.author_seq);
    }
    floors
}

/// The fixes of removed devices' pasts among `operations` (ADR 0062 R3).
fn device_past_fixes<'a>(
    operations: impl IntoIterator<Item = &'a SignedRoomScopedOperation>,
) -> impl Iterator<Item = hub_core::room_scoped_control::RoomDevicePastFixedAction> {
    operations.into_iter().filter_map(|operation| {
        match decode_room_scoped_control_action(operation) {
            Ok(DecodedRoomScopedControlAction::DevicePastFixed(fix)) => Some(fix),
            _ => None,
        }
    })
}

/// The chain tops the fixes among `operations` name (ADR 0062 H5).
/// ADR 0063 F7: the highest Space-scope title record of each device chain
/// among `operations`, by (account, device, generation).
fn title_tops<'a>(
    operations: impl IntoIterator<Item = &'a SignedRoomScopedOperation>,
) -> BTreeMap<(AccountId, DeviceId, u32), (u64, RoomOperationId)> {
    let mut tops = BTreeMap::new();
    for operation in operations {
        if !hub_core::room_scoped_control::is_title_record(operation) {
            continue;
        }
        let body = &operation.unsigned.id_body;
        let candidate = (body.author_seq, operation.unsigned.operation_id);
        let top = tops.entry(signer_of(operation)).or_insert(candidate);
        if candidate > *top {
            *top = candidate;
        }
    }
    tops
}

/// The chain steps of the batch's operations, by id (ADR 0063 F7, OWN-5).
fn batch_chain<'a>(
    operations: impl IntoIterator<Item = &'a SignedRoomScopedOperation>,
) -> BTreeMap<RoomOperationId, (u64, Option<RoomOperationId>)> {
    operations
        .into_iter()
        .map(|operation| {
            let body = &operation.unsigned.id_body;
            (
                operation.unsigned.operation_id,
                (body.author_seq, body.previous_operation_id),
            )
        })
        .collect()
}

fn fix_tops<'a>(
    operations: impl IntoIterator<Item = &'a SignedRoomScopedOperation>,
) -> BTreeSet<RoomOperationId> {
    device_past_fixes(operations)
        .flat_map(|fix| {
            fix.tops
                .as_slice()
                .iter()
                .map(|top| top.operation_id)
                .collect::<Vec<_>>()
        })
        .collect()
}

impl ScopedRoomUseCases {
    /// ADR 0062 R3, H5: once a batch stores a fix of a removed device's past, the removed
    /// devices' content of the batch is judged again against the fixes the room holds now --
    /// what the fix named passed before it landed, and stays only if the fix took effect, and
    /// nothing above a first fix's top passes -- and the room forgets what it refused, so what
    /// the fix covers is fetched again. ADR 0063 F7: the same holds once a batch stores a
    /// root-signed title record, which covers the records on its own device chain below it.
    fn refuse_unfixed_content(
        &self,
        room_id: RoomId,
        authorities: &BTreeMap<AccountId, Arc<AcceptedRoomAccountAuthority>>,
        waiting: &mut Vec<SignedRoomScopedOperation>,
        report: &mut ScopedAdmissionReport,
        dropped: &mut BTreeSet<RoomOperationId>,
    ) -> Result<(), ScopedRoomError> {
        let repairs = self.app.scoped_room_runtime.repairs();
        repairs.forgive_refused(room_id);
        let state = governance::state(&self.app, room_id)?;
        let floors = title_floors(waiting.iter());
        let mut title_chains = TitleChainCache::new();
        let none = BTreeSet::new();
        let mut refused = Vec::new();
        for operation in std::mem::take(waiting) {
            let reason = match authorities.get(&operation.unsigned.id_body.author_account_id) {
                Some(authority) => removed_device_refusal(
                    self.app.store(),
                    &state,
                    &none,
                    &BTreeMap::new(),
                    &BTreeMap::new(),
                    &floors,
                    &mut title_chains,
                    authority,
                    &operation,
                )?,
                None => None,
            };
            match reason {
                Some(reason) => {
                    let operation_id = operation.unsigned.operation_id;
                    report.rejected.push(ScopedAdmissionRejection {
                        operation_id,
                        reason,
                    });
                    dropped.insert(operation_id);
                    refused.push(operation);
                }
                None => waiting.push(operation),
            }
        }
        repairs.refused(room_id, &refused);
        Ok(())
    }

    /// ADR 0055 plan slice S37d: one authority round of `room_id`'s
    /// operations waiting on a newer authority of their author, which
    /// `super::sync` runs on every anti-entropy tick of each session before
    /// asking its peer for those authors' authorities again: each such
    /// buffered operation counts one more attempt, and one past both bounds
    /// ([`wait_expired`]) leaves the pending buffer, with every buffered
    /// operation resting on it in its scope, so a quiet room asks for an
    /// authority that never shows only so long. Returns every
    /// author still waited on, the local account's own left out: account
    /// sync, not a peer, brings its governance. Takes the room lock, like an
    /// admission, so no admission replaces the buffer in between. PB-A: only
    /// when it is free -- the round runs on its session's async worker, and a
    /// group's admission holds the lock off them -- else the round counts and
    /// drops nothing, and only reads which authors the buffer waits on.
    pub(super) fn stale_authority_round(
        &self,
        room_id: RoomId,
    ) -> Result<BTreeSet<AccountId>, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let guard = match owner.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        };
        let counts = guard.is_some();
        let local_account_id = self.local_account_id()?;
        let now = tokio::time::Instant::now();
        let runtime = &self.app.scoped_room_runtime;
        let mut waited_on = BTreeSet::new();
        let mut expired = Vec::new();
        let mut dangling = Vec::new();
        let unverified = runtime.update_pending(room_id, |entries| {
            let unverified = entries.iter().any(|entry| entry.token.is_none());
            if !counts {
                waited_on.extend(
                    entries
                        .iter()
                        .filter(|entry| entry.stale.is_some())
                        .map(|entry| entry.operation.unsigned.id_body.author_account_id)
                        .filter(|author| *author != local_account_id),
                );
                return unverified;
            }
            let dangling_due = |entry: &registry::PendingScopedOperation| {
                entry.stale.is_none()
                    && now.saturating_duration_since(entry.since) >= SCOPED_PENDING_REFERENCE_WAIT
            };
            if entries
                .iter()
                .all(|entry| entry.stale.is_none() && !dangling_due(entry))
            {
                return unverified;
            }
            entries.retain_mut(|entry| {
                // L2: an operation whose references no peer brought in that
                // time leaves the buffer; a peer may offer it again.
                if dangling_due(entry) {
                    dangling.push(entry.operation.unsigned.operation_id);
                    return false;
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
            let mut gone: BTreeSet<RoomOperationId> =
                expired.iter().chain(&dangling).copied().collect();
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
            entries.iter().any(|entry| entry.token.is_none())
        });
        runtime.note_stale_expired(room_id, expired);
        // PB-A (review M2): an authority may land with no admission -- a
        // session's handshake persists its peer's -- and only an admission of
        // the whole buffer judges what waited on it, so every round that finds
        // an operation waiting on its author's authority has one follow.
        if unverified {
            runtime.request_pending_sweep(room_id);
            queue::arm_trailing_sweep(&self.app, room_id);
        }
        Ok(waited_on)
    }

    /// The full S10 inbound admission pipeline, with no known origin
    /// session (see `Self::admit_batch_from_peer`'s own doc for why that
    /// matters): every operation this call admits is published with no
    /// origin (ADR 0055 plan slice S26) and as pulled (ADR 0055 plan slice
    /// M11c), so the gossip driver never re-broadcasts it and nudges every
    /// connected session with its scope's heads instead (plan slice M11d).
    /// [`Self::import_operations`], the public entry point, delegates here.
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
    /// this batch was pulled over (ADR 0055 plan slice S26). See
    /// `registry::ScopedLiveAdmission::origin`'s own doc for what the
    /// distinction is for. Test-only since PB-A: the re-admission a relayed
    /// authority starts in `super::sync` goes through the room's admission
    /// queue like every batch a session hands its room.
    #[cfg(test)]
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
    /// `Self::admit_batch_from_peer`, and the entry point of every caller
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
        let submission = AdmissionSubmission {
            operations,
            objects,
            arrival,
        };
        self.admit_group(room_id, vec![submission], AdmitMode::Full)
            .map(|group| group.report)
    }

    /// PB-A (Phase B items 1 and 2): the full S10 inbound admission
    /// pipeline for one group of `submissions`, each with how it arrived, in
    /// exactly one pass and one commit -- [`Self::admit_batch_with_arrival`]'s
    /// for one, and the room's admission queue's (`queue`) for everything a
    /// room's sessions handed it while its previous group ran. An operation
    /// two submissions carry is the first's. `mode` says how much of the
    /// room's pending buffer the group judges again ([`AdmitMode`]).
    pub(super) fn admit_group(
        &self,
        room_id: RoomId,
        submissions: Vec<AdmissionSubmission>,
        mode: AdmitMode,
    ) -> Result<GroupAdmission, ScopedRoomError> {
        self.admit_group_with_history(room_id, submissions, mode, None)
    }

    pub(super) fn admit_history_page(
        &self,
        room: RoomId,
        origin: AccountId,
        operations: Vec<SignedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
        context: hub_store::RoomScopedHistoryAdmissionContext,
    ) -> Result<ScopedAdmissionReport, ScopedRoomError> {
        self.admit_group_with_history(
            room,
            vec![AdmissionSubmission {
                operations,
                objects,
                arrival: ScopedArrival::Pulled {
                    origin: Some(origin),
                },
            }],
            AdmitMode::Full,
            Some(context),
        )
        .map(|group| group.report)
    }

    fn admit_group_with_history(
        &self,
        room_id: RoomId,
        submissions: Vec<AdmissionSubmission>,
        mode: AdmitMode,
        history: Option<hub_store::RoomScopedHistoryAdmissionContext>,
    ) -> Result<GroupAdmission, ScopedRoomError> {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _admit_batch_timer = super::metrics::Timer::start(super::metrics::Phase::AdmitBatch);
        #[cfg(test)]
        for submission in &submissions {
            self.app
                .scoped_room_runtime
                .count_admissions(&submission.operations);
        }
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let store = self.app.store();
        let runtime = &self.app.scoped_room_runtime;
        // ADR 0055 plan slice S46d: fallout a crash left queued is applied
        // first, so every candidate is judged against a current index.
        index::drain(&self.app, room_id)?;
        if let Some(context) = &history {
            index::require_scope_permission_fresh(store, room_id, context.channel)?;
            let state = governance::state(&self.app, room_id)?;
            let local = self.local_account_id()?;
            if state.channel_lane_basis(context.channel, local).is_none()
                || state
                    .channel_permissions(local, context.channel)
                    .is_none_or(|mask| {
                        !mask.contains(hub_core::room_permissions::RoomPermissions::VIEW_CHANNEL)
                    })
            {
                return Err(ScopedRoomError::Pending { missing: 1 });
            }
            if context.room != room_id
                || self.app.store().room_scoped_history_window(room_id)? != context.window
                || (!context.keep_cursor
                    && self
                        .app
                        .store()
                        .room_scoped_backfill_cursor(room_id, context.channel)?
                        != context.expected_cursor)
                || self.app.store().room_scoped_revision(room_id)? != context.expected_room_revision
            {
                return Err(ScopedRoomError::Pending { missing: 1 });
            }
        }
        // RH: the floors a matched history page's seeds give the chains they
        // seed, which the content index judges the page's runs against, and
        // where on its chain each operation the page requires lies.
        let mut history_floors = BTreeMap::new();
        let mut history_positions: BTreeMap<RoomOperationId, ChainPosition> = BTreeMap::new();
        if let Some(context) = &history {
            for operation in submissions
                .iter()
                .flat_map(|submission| &submission.operations)
            {
                if context
                    .required_operations
                    .contains(&operation.unsigned.operation_id)
                {
                    let body = &operation.unsigned.id_body;
                    history_positions.insert(
                        operation.unsigned.operation_id,
                        (
                            derive_room_scope_id(&body.scope)?,
                            body.author_device_id,
                            body.author_device_generation,
                            body.author_seq,
                        ),
                    );
                }
                if context
                    .seeds
                    .iter()
                    .any(|seed| seed.operation_id == operation.unsigned.operation_id)
                {
                    let body = &operation.unsigned.id_body;
                    history_floors.insert(
                        hub_store::lane_chain_key(
                            derive_room_scope_id(&body.scope)?,
                            body.author_device_id,
                            body.author_device_generation,
                        ),
                        hub_store::RoomScopedLaneFloor::at(operation),
                    );
                }
            }
        }
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _gather_timer = super::metrics::Timer::start(super::metrics::Phase::GatherCandidates);

        // PB-A: which submission carried each operation -- the first that
        // did -- and how each submission arrived.
        let mut arrivals: Vec<ScopedArrival> = Vec::with_capacity(submissions.len());
        let mut supplied_by: BTreeMap<RoomOperationId, usize> = BTreeMap::new();
        let mut operations = Vec::new();
        let mut objects = Vec::new();
        for (position, submission) in submissions.into_iter().enumerate() {
            for operation in submission.operations {
                if let btree_map::Entry::Vacant(entry) =
                    supplied_by.entry(operation.unsigned.operation_id)
                {
                    entry.insert(position);
                    operations.push(operation);
                }
            }
            objects.extend(submission.objects);
            arrivals.push(submission.arrival);
        }
        #[cfg(test)]
        if runtime.admission_queues().poisoned(supplied_by.keys()) {
            return Err(ScopedRoomError::SpaceNotFound { room_id });
        }
        let now = tokio::time::Instant::now();

        // Pool every candidate operation together with every companion
        // object available for this call -- both what this call was
        // freshly handed and whatever an earlier call already buffered
        // alongside a still-pending operation (see the module doc and
        // `registry::PendingScopedOperation`). Later insertions win on a
        // key collision, but a byte-identical resend is expected to be the
        // only way that happens in practice. PB-A (Phase B item 2): the
        // whole buffer when `mode`, or the room's sweep, says so; else only
        // what an operation the group was handed wakes -- its own buffered
        // entry, and what waits on it -- and what else the group stores wakes
        // its own waiters in step 4.
        let sweep = mode == AdmitMode::Full || runtime.pending_sweep_due(room_id, now);
        let existing_pending = if sweep {
            runtime.peek_pending(room_id)
        } else {
            runtime.pending_woken_by(room_id, supplied_by.keys())
        };
        // PB-A: every operation the group handles that the buffer may hold:
        // what it was handed and what it took from the buffer.
        let mut touched: BTreeSet<RoomOperationId> = supplied_by.keys().copied().collect();
        // What a catch-up alone brought, which it never leaves pending.
        let catch_up_own: BTreeSet<RoomOperationId> = if self.catch_up {
            let buffered: BTreeSet<RoomOperationId> = existing_pending
                .iter()
                .map(|entry| entry.operation.unsigned.operation_id)
                .collect();
            touched.difference(&buffered).copied().collect()
        } else {
            BTreeSet::new()
        };
        touched.extend(
            existing_pending
                .iter()
                .map(|entry| entry.operation.unsigned.operation_id),
        );
        // ADR 0055 plan slice S37d: how long each buffered operation has
        // waited on a newer authority of its author so far.
        let previous_waits: BTreeMap<RoomOperationId, registry::PendingWait> = existing_pending
            .iter()
            .filter_map(|entry| Some((entry.operation.unsigned.operation_id, entry.stale?)))
            .collect();
        let mut stale_waits: BTreeMap<RoomOperationId, registry::PendingWait> = BTreeMap::new();
        // L2: when each buffered operation first went pending.
        let buffered_since: BTreeMap<RoomOperationId, tokio::time::Instant> = existing_pending
            .iter()
            .map(|entry| (entry.operation.unsigned.operation_id, entry.since))
            .collect();
        let mut carried_objects: BTreeMap<
            ChannelObjectCommitmentDigest,
            RoomScopedAdmissionObject,
        > = BTreeMap::new();
        // ADR 0055 plan slice S46d: the proof of every buffered candidate
        // whose signature verified on an earlier call.
        let mut tokens: BTreeMap<RoomOperationId, VerifiedRoomScopedOperation> = BTreeMap::new();

        let mut seen = BTreeSet::new();
        let mut candidates = Vec::new();
        // ADR 0055 plan slice S46m: the peer each candidate came from, if
        // any, whose budget of rejected governance records its rejection
        // spends -- a buffered one's too, when a later call releases it.
        let mut origins: BTreeMap<RoomOperationId, AccountId> = BTreeMap::new();
        for entry in existing_pending {
            for object in entry.objects {
                if let Ok(digest) = derive_channel_object_commitment_digest(&object.commitment) {
                    carried_objects.entry(digest).or_insert(object);
                }
            }
            if let Some(token) = entry.token {
                tokens.insert(entry.operation.unsigned.operation_id, token);
            }
            if let Some(origin) = entry.origin {
                origins.insert(entry.operation.unsigned.operation_id, origin);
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
        // opposed to what it re-evaluates from the pending buffer -- PB-A:
        // each operation from the session its own submission arrived over.
        for (operation_id, position) in &supplied_by {
            if let Some(origin) = arrivals.get(*position).and_then(ScopedArrival::origin) {
                origins.insert(*operation_id, origin);
            }
        }
        for operation in operations {
            if seen.insert(operation.unsigned.operation_id) {
                candidates.push(operation);
            }
        }
        #[cfg(any(test, feature = "swarm-hooks"))]
        drop(_gather_timer);

        let mut report = ScopedAdmissionReport::default();
        let mut pending_operations = Vec::new();
        let mut admitted_ops: BTreeMap<RoomOperationId, SignedRoomScopedOperation> =
            BTreeMap::new();
        let mut resolved_authorities: BTreeMap<AccountId, Arc<AcceptedRoomAccountAuthority>> =
            BTreeMap::new();
        let mut signature_passed: BTreeMap<RoomOperationId, SignedRoomScopedOperation> =
            BTreeMap::new();
        let mut dropped: BTreeSet<RoomOperationId> = BTreeSet::new();
        // ADR 0055 plan slice S37d: what this call drops because its
        // author's manifest never arrived, remembered for the room.
        let mut stale_expired = Vec::new();
        // ADR 0062: the room's governance before this call, which tells
        // whether a sibling fixed a removed device's past here.
        let removal_state = governance::state(&self.app, room_id)?;
        let mut refused_removed = Vec::new();
        let local_account_id = self.local_account_id().ok();

        // Steps 1-2: integrity and historical signature, independent of
        // every other candidate and of batch order.
        for operation in candidates {
            #[cfg(any(test, feature = "swarm-hooks"))]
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
            #[cfg(any(test, feature = "swarm-hooks"))]
            drop(_checks_timer);

            if let std::collections::btree_map::Entry::Vacant(entry) =
                resolved_authorities.entry(author_account_id)
            {
                #[cfg(any(test, feature = "swarm-hooks"))]
                let _authority_timer =
                    super::metrics::Timer::start(super::metrics::Phase::ResolveAuthority);
                match self.resolve_authority(room_id, author_account_id) {
                    Ok(authority) => {
                        entry.insert(authority);
                    }
                    Err(ScopedRoomError::AuthorityUnavailable { .. }) => {
                        // Nothing about it is checked yet: anyone may name any author. It
                        // waits as one waiting on a newer authority does, and is dropped
                        // once both bounds passed (or at once when dropped so before).
                        let expired_before = self
                            .app
                            .scoped_room_runtime
                            .stale_expired(room_id, operation_id);
                        let wait = next_wait(previous_waits.get(&operation_id), now);
                        if expired_before || wait_expired(wait, now) {
                            tracing::debug!(
                                room = ?room_id,
                                operation = ?operation_id,
                                author = ?author_account_id,
                                "scoped admission: dropping an operation whose author's                                  authority never arrived"
                            );
                            report.rejected.push(ScopedAdmissionRejection {
                                operation_id,
                                reason: ScopedAdmissionRejectReason::StaleAuthorityExpired {
                                    account_id: author_account_id,
                                },
                            });
                            dropped.insert(operation_id);
                            stale_expired.push(operation_id);
                            continue;
                        }
                        stale_waits.insert(operation_id, wait);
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

            if let std::collections::btree_map::Entry::Vacant(entry) = tokens.entry(operation_id) {
                let record = RoomScopedSupportOperation {
                    version: WireVersion::new(),
                    scope,
                    operation_id,
                };
                #[cfg(any(test, feature = "swarm-hooks"))]
                let _verify_signature_timer =
                    super::metrics::Timer::start(super::metrics::Phase::VerifySignature);
                let verified =
                    hub_room::verify_scoped_support_signature(&record, &operation, authority)
                        .and_then(|verified| {
                            hub_room::verify_device_past_fix_provenance(&operation, authority)?;
                            hub_room::verify_space_title_record_provenance(&operation)?;
                            Ok(verified.into_owned_token())
                        });
                match verified {
                    Ok(token) => {
                        entry.insert(token);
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
                        if expired_before || wait_expired(wait, now) {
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
                            dropped.insert(operation_id);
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

            signature_passed.insert(operation_id, operation);
        }
        // ADR 0062: a removed device's operations, judged once every candidate's signature is
        // checked, so the verified fixes of the batch count (H5).
        let batch_tops = fix_tops(signature_passed.values());
        let batch_titles = title_tops(signature_passed.values());
        let batch_chain = batch_chain(signature_passed.values());
        let floors = title_floors(signature_passed.values());
        let mut title_chains = TitleChainCache::new();
        let mut removed = Vec::new();
        for (operation_id, operation) in &signature_passed {
            let authority = &resolved_authorities[&operation.unsigned.id_body.author_account_id];
            if let Some(reason) = removed_device_refusal(
                self.app.store(),
                &removal_state,
                &batch_tops,
                &batch_titles,
                &batch_chain,
                &floors,
                &mut title_chains,
                authority,
                operation,
            )? {
                removed.push((*operation_id, reason));
            }
        }
        let removed = released_by_builders(&signature_passed, &resolved_authorities, removed);
        for (operation_id, reason) in removed {
            let operation = signature_passed
                .remove(&operation_id)
                .expect("judged above");
            let signer = signer_of(&operation);
            tracing::debug!(
                room = ?room_id,
                operation = ?operation_id,
                author = ?signer.0,
                device = ?signer.1,
                ?reason,
                "scoped admission: refusing an operation of a removed device"
            );
            // GOV-03: a governance record refused only as signed after the removal is not
            // remembered: a builder arriving later asks for it again and releases it then.
            let releasable = matches!(
                reason,
                ScopedAdmissionRejectReason::SignedAfterDeviceRemoval { .. }
            ) && operation.unsigned.id_body.scope.kind
                != RoomScopeKind::WRITER_LANE;
            if !releasable {
                refused_removed.push(operation);
            }
            report.rejected.push(ScopedAdmissionRejection {
                operation_id,
                reason,
            });
            dropped.insert(operation_id);
        }
        self.app
            .scoped_room_runtime
            .note_stale_expired(room_id, stale_expired);
        self.app
            .scoped_room_runtime
            .repairs()
            .refused(room_id, &refused_removed);

        // Step 3 (ADR 0055 plan slice S46m): the surviving governance goes
        // through the room's evaluator in one insert, in any order (see the
        // module doc); writer-lane operations wait for step 4.
        let (content, governance_candidates): (Vec<_>, Vec<_>) =
            signature_passed.into_values().partition(|operation| {
                operation.unsigned.id_body.scope.kind == RoomScopeKind::WRITER_LANE
            });
        let mut newly_admitted = Vec::new();
        let mut stored_governance: Vec<SignedRoomScopedOperation> = Vec::new();
        let mut governance_changed = BTreeSet::new();
        let mut changed_content = BTreeSet::new();
        let mut changed_epochs = BTreeSet::new();
        let mut governance_admitted = false;
        let mut governance_charges = None;
        // H2 (governance scopes): what would take a scope past the store's
        // head bound is refused alone, before the evaluator sees it.
        let (governance_candidates, over_heads) =
            bound_governance_heads(&self.app, governance_candidates)?;
        for operation_id in over_heads {
            report.rejected.push(ScopedAdmissionRejection {
                operation_id,
                reason: ScopedAdmissionRejectReason::HostileChainCapacity,
            });
            dropped.insert(operation_id);
        }
        if !governance_candidates.is_empty() {
            let admitted = governance::admit(&self.app, room_id, governance_candidates, &origins)?;
            for (operation, outcome) in admitted.outcomes {
                let operation_id = operation.unsigned.operation_id;
                match outcome {
                    GovernanceOutcome::Store => {
                        report.admitted.push(operation_id);
                        admitted_ops.insert(operation_id, operation.clone());
                        stored_governance.push(operation);
                    }
                    GovernanceOutcome::Pending(missing) => {
                        report.pending.push(ScopedAdmissionPending {
                            operation_id,
                            reason: ScopedAdmissionPendingReason::MissingReference { missing },
                        });
                        pending_operations.push(operation);
                    }
                    GovernanceOutcome::Reject(rejection) => {
                        report.rejected.push(ScopedAdmissionRejection {
                            operation_id,
                            reason: rejection_reason(rejection),
                        });
                    }
                    GovernanceOutcome::Refused => {
                        report.rejected.push(ScopedAdmissionRejection {
                            operation_id,
                            reason: ScopedAdmissionRejectReason::RefusedAboveCut,
                        });
                    }
                    GovernanceOutcome::Throttled => {
                        report.rejected.push(ScopedAdmissionRejection {
                            operation_id,
                            reason: ScopedAdmissionRejectReason::GovernanceThrottled,
                        });
                    }
                }
            }
            // What the evaluator released that the pending buffer dropped
            // meanwhile is stored from its own copy, its signature checked
            // once more: the evaluator never holds an admitted record the
            // store does not.
            for operation in admitted.released {
                let operation_id = operation.unsigned.operation_id;
                let body = &operation.unsigned.id_body;
                let authority = self.resolve_authority(room_id, body.author_account_id)?;
                let record = RoomScopedSupportOperation {
                    version: WireVersion::new(),
                    scope: body.scope,
                    operation_id,
                };
                let token =
                    hub_room::verify_scoped_support_signature(&record, &operation, &authority)?
                        .into_owned_token();
                tokens.insert(operation_id, token);
                report.admitted.push(operation_id);
                admitted_ops.insert(operation_id, operation.clone());
                stored_governance.push(operation);
            }
            governance_admitted = true;
            governance_changed = admitted.changed;
            changed_content = admitted.changed_content;
            changed_epochs = admitted.changed_epochs;
            governance_charges = Some(admitted.charges);
        }
        newly_admitted.extend(stored_governance.iter().cloned());
        // PB-A (Phase B item 2): governance that moved may release any
        // waiting content -- a grant, a membership, a denial, an epoch -- so
        // a group judging part of the buffer judges every buffered content
        // operation again with its own, and the room's next admission judges
        // the whole buffer.
        let governance_moved = !stored_governance.is_empty() || !governance_changed.is_empty();
        let mut waiting = content;
        if device_past_fixes(&stored_governance).next().is_some()
            || !title_tops(&stored_governance).is_empty()
        {
            self.refuse_unfixed_content(
                room_id,
                &resolved_authorities,
                &mut waiting,
                &mut report,
                &mut dropped,
            )?;
        }
        if !sweep && governance_moved {
            let buffered = runtime.pending_where(room_id, |entry| {
                !touched.contains(&entry.operation.unsigned.operation_id) && wakeable_content(entry)
            });
            waiting.extend(self.take_woken(
                room_id,
                buffered,
                &mut resolved_authorities,
                &mut touched,
                &mut tokens,
                &mut carried_objects,
                &mut origins,
            )?);
        }

        // Step 4 (ADR 0055 plan slice S46d): the content index first plans
        // what the admitted governance changes of it, then judges every
        // writer-lane candidate against that governance, each chain in order
        // and again while any is stored, so a batch in any order stores what
        // it can.
        let mut index_batch = index::IndexBatch::new(&self.app, room_id);
        index_batch.fold_creates();
        index_batch
            .seed_history_floors(history_floors, history_positions.keys().copied().collect());
        index_batch.set_backfill(history.is_some());
        index_batch.plan_governance(&changed_epochs, &stored_governance, &changed_content)?;
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _index_timer = super::metrics::Timer::start(super::metrics::Phase::IndexContent);
        waiting.sort_by_cached_key(content_order);
        let mut missing_of: BTreeMap<RoomOperationId, Vec<(RoomScopeIdBody, RoomOperationId)>> =
            BTreeMap::new();
        // PB-A (review M1): what a pass leaves waiting is judged again only
        // once a later pass stores what it names -- at once when it names
        // nothing -- and waits parked meanwhile.
        let mut parked: Vec<SignedRoomScopedOperation> = Vec::new();
        #[cfg(test)]
        let mut passes = 0_usize;
        loop {
            #[cfg(test)]
            {
                passes += 1;
            }
            let mut stored = BTreeSet::new();
            let mut next = Vec::new();
            for operation in waiting {
                let operation_id = operation.unsigned.operation_id;
                match index_batch.judge(&operation)? {
                    ContentJudgment::Store(row) => {
                        index_batch.store(&operation, row)?;
                        stored.insert(operation_id);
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
                    ContentJudgment::HostileCapacity => {
                        report.rejected.push(ScopedAdmissionRejection {
                            operation_id,
                            reason: ScopedAdmissionRejectReason::HostileChainCapacity,
                        });
                    }
                }
            }
            if stored.is_empty() {
                parked.extend(next);
                break;
            }
            let (mut retry, still): (Vec<_>, Vec<_>) = next
                .into_iter()
                .chain(std::mem::take(&mut parked))
                .partition(|operation| {
                    missing_of
                        .get(&operation.unsigned.operation_id)
                        .is_none_or(|missing| {
                            missing.is_empty()
                                || missing.iter().any(|(_, named)| stored.contains(named))
                        })
                });
            parked = still;
            // PB-A (Phase B item 2, review M1): what this pass stored wakes
            // what the buffer holds waiting on it, directly or through
            // another buffered operation, judged in the next pass in chain
            // order.
            if !sweep {
                let buffered: Vec<registry::PendingScopedOperation> = runtime
                    .pending_woken_by(room_id, stored.iter())
                    .into_iter()
                    .filter(|entry| {
                        !touched.contains(&entry.operation.unsigned.operation_id)
                            && wakeable_content(entry)
                    })
                    .collect();
                if !buffered.is_empty() {
                    retry.extend(self.take_woken(
                        room_id,
                        buffered,
                        &mut resolved_authorities,
                        &mut touched,
                        &mut tokens,
                        &mut carried_objects,
                        &mut origins,
                    )?);
                }
            }
            if retry.is_empty() {
                break;
            }
            retry.sort_by_cached_key(content_order);
            waiting = retry;
        }
        waiting = parked;
        #[cfg(test)]
        runtime.note_content_passes(passes);
        #[cfg(any(test, feature = "swarm-hooks"))]
        drop(_index_timer);
        // SR-A1: an operation a peer brought, its signature verified, lying
        // more than the live window past its chain's tip -- what this call
        // stores counted -- waits for its chain's range repair rather than in
        // the pending buffer, unless that range was given up lately and stays
        // held back (`super::repair::Repairs::far_ahead`).
        let mut far = Vec::new();
        let far_ids = self.far_ahead_ids(
            room_id,
            &waiting,
            &newly_admitted,
            &arrivals,
            &supplied_by,
            &origins,
        )?;
        if !far_ids.is_empty() {
            let (kept, left): (Vec<_>, Vec<_>) = waiting
                .into_iter()
                .partition(|operation| !far_ids.contains(&operation.unsigned.operation_id));
            waiting = kept;
            far = left;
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
        drop_dependents(&mut report, &mut pending_operations, &mut dropped);
        let unsettled: Vec<RoomOperationId> = pending_operations
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .filter(|operation_id| catch_up_own.contains(operation_id))
            .collect();
        // Not dropped: what the buffer held that waits on one of them keeps waiting.
        if !unsettled.is_empty() {
            report
                .pending
                .retain(|pending| !catch_up_own.contains(&pending.operation_id));
            pending_operations
                .retain(|operation| !catch_up_own.contains(&operation.unsigned.operation_id));
            report
                .rejected
                .extend(
                    unsettled
                        .into_iter()
                        .map(|operation_id| ScopedAdmissionRejection {
                            operation_id,
                            reason: ScopedAdmissionRejectReason::CatchUpUnsettled,
                        }),
                );
        }
        // SR-A1: what the pending buffer's bound drops, with what rests on it,
        // is repaired once this call commits (`super::repair`), so an overflow
        // never loses anything for good -- only what verified, so a forgery
        // steers no repair. PB-A: a group that judged only part of the buffer
        // leaves the bound, and what rests on what it dropped, to the buffer
        // itself once it commits (`registry::ScopedRoomRuntime::apply_pending`).
        let mut overflowed = Vec::new();
        if sweep {
            let dropped_before_trim = dropped.clone();
            trim_pending(&mut report, &pending_operations, &origins, &mut dropped);
            if dropped.len() > dropped_before_trim.len() {
                overflowed = pending_operations.clone();
            }
            drop_dependents(&mut report, &mut pending_operations, &mut dropped);
            overflowed.retain(|operation| {
                let operation_id = operation.unsigned.operation_id;
                dropped.contains(&operation_id)
                    && !dropped_before_trim.contains(&operation_id)
                    && tokens.contains_key(&operation_id)
            });
        }
        report.lane_gaps = lane_gaps(&report, &pending_operations);

        // Step 5a: which channel objects this batch may store -- exactly
        // those whose commitment is named by an admitted `MESSAGE`
        // operation's publication, whether newly admitted above or already
        // durable.
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _select_timer = super::metrics::Timer::start(super::metrics::Phase::SelectObjects);
        let mut publication_digests: BTreeMap<RoomOperationId, ChannelObjectCommitmentDigest> =
            BTreeMap::new();
        for (operation_id, operation) in &admitted_ops {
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
            publication_digests.insert(*operation_id, digest);
        }
        let admitted_object_digests: BTreeSet<ChannelObjectCommitmentDigest> =
            publication_digests.values().copied().collect();

        // Sourced from the full carried pool (this call's own objects plus
        // whatever an earlier call buffered alongside a now-admitted
        // pending operation), not only what this exact call was handed --
        // see the module doc. An object this store already holds is left
        // out (ADR 0055 plan slice S27d): an operation can reach a device
        // more than once -- under the flood this slice measured, about nine
        // times at fifty members -- and re-storing its object made each
        // duplicate a full write transaction. A batch of nothing but
        // duplicates now commits nothing at all. Whether the store holds each
        // is one read transaction for the batch (PERF1); a newly admitted
        // publication's object is looked up too, as another publication may
        // have named the same commitment, and an object held is neither
        // stored nor charged again.
        let carried: Vec<ChannelObjectCommitmentDigest> = admitted_object_digests
            .iter()
            .filter(|digest| carried_objects.contains_key(digest))
            .copied()
            .collect();
        let held = store.room_scoped_objects_held(carried.iter().copied())?;
        let mut objects_to_store = BTreeSet::new();
        for digest in carried {
            // Space flood #1: no object a reclaim names is stored again.
            if !held.contains(&digest) && !index_batch.object_reclaimed(digest)? {
                objects_to_store.insert(digest);
            }
        }
        // P-MODERATION-SCALE: no object is kept of content a purge, a prune
        // or a pacing rule leaves without effect.
        let mut moderated_digests = BTreeSet::new();
        for (operation_id, digest) in &publication_digests {
            if objects_to_store.contains(digest) && index_batch.object_moderated(*operation_id)? {
                moderated_digests.insert(*digest);
            }
        }
        // Space flood #1: each object stored is charged to its author's byte
        // rate in its channel; one past it is held without its object for
        // now, listed objectless so a later pass fetches it again once the
        // rate has drained (never-brick SP-2). An
        // object two publications name is charged once. No caps on self
        // actions: the local account's own objects -- a sibling device's
        // messages arriving here -- are never charged, as a rebuild never
        // charges them (`index::flood`).
        let mut charged_digests = BTreeSet::new();
        let mut paced_digests = BTreeSet::new();
        for (operation_id, digest) in &publication_digests {
            if !objects_to_store.contains(digest)
                || moderated_digests.contains(digest)
                || !charged_digests.insert(*digest)
            {
                continue;
            }
            let (Some(operation), Some(object)) =
                (admitted_ops.get(operation_id), carried_objects.get(digest))
            else {
                continue;
            };
            let body = &operation.unsigned.id_body;
            if Some(body.author_account_id) == local_account_id {
                continue;
            }
            let Some(channel_id) = body.scope.channel_id else {
                continue;
            };
            let charge = index::flood::ObjectCharge {
                topic: index::channel_topic(room_id, channel_id)?,
                account: body.author_account_id,
                bytes: u64::try_from(object.ciphertext.len()).unwrap_or(u64::MAX),
            };
            if !index_batch.charge_object(charge)? {
                paced_digests.insert(*digest);
            }
        }
        let mut objects_to_commit = Vec::new();
        let mut committed_digests = BTreeSet::new();
        for (digest, object) in &carried_objects {
            if objects_to_store.contains(digest)
                && !moderated_digests.contains(digest)
                && !paced_digests.contains(digest)
            {
                objects_to_commit.push(object.clone());
                committed_digests.insert(*digest);
            }
        }
        #[cfg(any(test, feature = "swarm-hooks"))]
        drop(_select_timer);

        // Step 5b: exactly one atomic commit for everything this call
        // admits, with the content index's rows, then the rest of the
        // fallout its governance queued. ADR 0055 plan slice S46g (O3): the
        // same transaction lists the publications it stores without their
        // objects, and unlists those whose objects it stores.
        // ADR 0055 plan slice S46f: the channels whose content those objects
        // bring are invalidated once they commit, as a new message's would
        // be.
        //
        // PERF1: a batch that newly stores every publication it admits, each
        // with the object it carries, lists and unlists nothing and brings no
        // object late, so its objectless bookkeeping is skipped.
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _objectless_timer = super::metrics::Timer::start(super::metrics::Phase::Objectless);
        let every_object_carried = admitted_ops.len() == newly_admitted.len()
            && publication_digests
                .values()
                .all(|digest| committed_digests.contains(digest));
        let mut arriving_channels: BTreeSet<RoomChannelId> = BTreeSet::new();
        let mut objectless = None;
        if !every_object_carried {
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
            objectless = Some(objects::objectless_rows(
                store,
                room_id,
                &admitted_ops,
                &newly_admitted,
                &objects_to_commit,
                &moderated_digests,
            )?);
        }
        #[cfg(any(test, feature = "swarm-hooks"))]
        drop(_objectless_timer);
        // RH: a seed whose anchor this batch did not record leaves no anchor
        // covering the positions above it, which then have no effect here,
        // unlike on a device that holds the whole chain: its page does not
        // land.
        let mut seeds_anchored = true;
        if let Some(context) = &history {
            for seed in &context.seeds {
                if let Some(operation) = admitted_ops.get(&seed.operation_id) {
                    seeds_anchored &= index_batch.seed_anchored(operation)?;
                }
            }
        }
        // S5, the decrypt fold: the new creates whose epoch key this process
        // holds already derive in this transaction, from the objects it
        // commits or the store holds, rather than in a worker transaction of
        // their own; their channels are invalidated once it commits, as the
        // worker's would be.
        let mut mentioned_channels = BTreeSet::new();
        let mut thread_notices = Vec::new();
        let folded_channels = index_batch.derive_folded(
            |digest| {
                committed_digests
                    .contains(&digest)
                    .then(|| carried_objects.get(&digest))
                    .flatten()
                    .map(|object| object.ciphertext.as_slice())
            },
            &mut mentioned_channels,
            &mut thread_notices,
        )?;
        arriving_channels.extend(folded_channels);
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _fallout_timer = super::metrics::Timer::start(super::metrics::Phase::IndexFallout);
        let index::IndexFinish {
            rows: mut index_rows,
            fallout_left,
            own_read_candidates,
        } = index_batch.finish()?;
        #[cfg(any(test, feature = "swarm-hooks"))]
        drop(_fallout_timer);
        index_rows.extend(objectless.unwrap_or_default());
        // ADR 0055 plan slice S46m: the governance tables' rows of what this
        // batch stores and of every stored record whose standing it moved,
        // at the revision this commit reaches, in the same transaction.
        if !stored_governance.is_empty() || !governance_changed.is_empty() {
            #[cfg(any(test, feature = "swarm-hooks"))]
            let _rows_timer = super::metrics::Timer::start(super::metrics::Phase::GovernanceRows);
            let order = governance::stored_order(&stored_governance);
            let revision = store.room_scoped_revision(room_id)?.saturating_add(1);
            index_rows.extend(governance::rows(
                &self.app,
                room_id,
                &order,
                &governance_changed,
                revision,
            )?);
        }
        if let Some(context) = &history {
            // Do not advance a window through newly released authority or
            // shared permission work in this group. Ordinary control admission
            // commits it first; the owned history page retries on that source.
            if !stored_governance.is_empty() || !governance_changed.is_empty() {
                return Err(ScopedRoomError::Pending { missing: 1 });
            }
            index::require_scope_permission_fresh(store, room_id, context.channel)?;
            let current = governance::state(&self.app, room_id)?;
            let local = self.local_account_id()?;
            if current.channel_lane_basis(context.channel, local).is_none()
                || current
                    .channel_permissions(local, context.channel)
                    .is_none_or(|mask| {
                        !mask.contains(hub_core::room_permissions::RoomPermissions::VIEW_CHANNEL)
                    })
            {
                return Err(ScopedRoomError::Pending { missing: 1 });
            }
        }
        // RH: a matched page lands when none of its operations waits. One
        // its content rules reject -- a verdict on its signed bytes, which
        // ordinary sync reaches as well -- is left out of the commit, and so
        // is its seed; any other rejection, or a wait, holds the page back.
        let history_complete = history.as_ref().and_then(|context| {
            let required: BTreeSet<RoomOperationId> =
                context.required_operations.iter().copied().collect();
            let mut verdicts = BTreeSet::new();
            for rejected in &report.rejected {
                if !required.contains(&rejected.operation_id) {
                    continue;
                }
                if !matches!(
                    rejected.reason,
                    ScopedAdmissionRejectReason::Authorization(_)
                        | ScopedAdmissionRejectReason::RefusedAboveCut
                        | ScopedAdmissionRejectReason::HostileChainCapacity
                ) {
                    return None;
                }
                verdicts.insert(rejected.operation_id);
            }
            let admitted: BTreeSet<RoomOperationId> = report
                .admitted
                .iter()
                .copied()
                .filter(|id| required.contains(id))
                .collect();
            if admitted.len() + verdicts.len() != required.len()
                || report
                    .pending
                    .iter()
                    .any(|pending| required.contains(&pending.operation_id))
            {
                return None;
            }
            let mut landing = context.clone();
            landing
                .required_operations
                .retain(|id| admitted.contains(id));
            landing
                .required_scopes
                .retain(|id, _| admitted.contains(id));
            landing
                .seeds
                .retain(|seed| admitted.contains(&seed.operation_id));
            Some(landing)
        });
        // Slice D: an operation of a run below its chain's floor the content
        // rules reject ends what the page lands on that chain: the pass goes
        // on from the lower segment's top as landed, never past the
        // rejected position, and a page that would land nothing more there
        // waits instead.
        let history_complete = match history_complete {
            Some(landing) => Some(below_floor_landing(
                store,
                landing,
                &report.rejected,
                &history_positions,
            )?),
            None => None,
        };
        // RH: a matched page lands whole or not at all -- its seeds' floors
        // hold only with every operation above them -- and waits otherwise.
        if history.is_some() && (history_complete.is_none() || !seeds_anchored) {
            return Err(ScopedRoomError::Pending { missing: 1 });
        }
        let mut history_seed_tokens = Vec::new();
        if let Some(context) = &history_complete {
            let mut checked_authors = BTreeMap::new();
            for operation in &newly_admitted {
                if !context
                    .required_operations
                    .contains(&operation.unsigned.operation_id)
                {
                    continue;
                }
                let author = operation.unsigned.id_body.author_account_id;
                let authority = match checked_authors.entry(author) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(self.resolve_authority(room_id, author)?)
                    }
                };
                // No signature proof: no floor from this page (fail closed).
                let token = tokens
                    .get(&operation.unsigned.operation_id)
                    .ok_or(ScopedRoomError::Pending { missing: 1 })?;
                if token.account_authority_commitment() != authority.commitment() {
                    return Err(ScopedRoomError::Pending { missing: 1 });
                }
            }
            for seed in &context.seeds {
                history_seed_tokens.push(
                    tokens
                        .get(&seed.operation_id)
                        .cloned()
                        .ok_or(ScopedRoomError::Pending { missing: 1 })?,
                );
            }
        }
        let committed = if newly_admitted.is_empty()
            && objects_to_commit.is_empty()
            && index_rows.is_empty()
            && history_complete.is_none()
        {
            None
        } else {
            let mut verified = Vec::with_capacity(newly_admitted.len());
            for operation in &newly_admitted {
                let token = tokens
                    .get(&operation.unsigned.operation_id)
                    .expect("every candidate past step 2 holds the proof its signature verified");
                verified.push(token.clone());
            }
            // One that does not land leaves the evaluator ahead of the
            // store, which the room's lock drops (`governance::RoomLock`).
            // PB-A: only a join acceptance, admitted alone, waits for the
            // disk; a group is relayed operations.
            let joiner = arrivals.iter().find_map(|arrival| match arrival {
                ScopedArrival::JoinAcceptance { origin } => Some(*origin),
                _ => None,
            });
            let immediate = joiner.is_some();
            let committing = crate::latency_trace::enabled().then(std::time::Instant::now);
            let committed = self.commit_admitted(
                room_id,
                joiner,
                verified,
                objects_to_commit,
                index_rows,
                history_complete.as_ref(),
                &history_seed_tokens,
            )?;
            #[cfg(feature = "scale-lab")]
            if let Some(device) = local_account_id {
                let at = tokio::time::Instant::now().into_std();
                for operation in &newly_admitted {
                    let id = operation.unsigned.operation_id;
                    let path = match arrival_path(&arrivals, &supplied_by, id) {
                        registry::ScopedAdmissionPath::Broadcast => "authored",
                        registry::ScopedAdmissionPath::Pushed { .. } => "pushed",
                        registry::ScopedAdmissionPath::Released => "released",
                        registry::ScopedAdmissionPath::Pulled => "pulled",
                    };
                    crate::lab_support::record(
                        crate::lab_support::LabCounterEvent::OperationCommitted {
                            device,
                            operation: id,
                            path,
                            at,
                        },
                    );
                }
            }
            tracing::info!(
                target: "hub_latency",
                room = %crate::latency_trace::Short(room_id.as_bytes()),
                ops = newly_admitted.len(),
                op = %crate::latency_trace::first_operation(&newly_admitted),
                immediate,
                commit_us = crate::latency_trace::micros_since(committing),
                "admit.committed"
            );
            // PB-A: when each operation was delivered here, for the tests'
            // harness.
            #[cfg(test)]
            runtime.note_admitted_at(
                newly_admitted
                    .iter()
                    .map(|operation| operation.unsigned.operation_id),
                tokio::time::Instant::now(),
            );
            Some(committed)
        };
        if governance_admitted {
            governance::landed(&self.app, room_id);
            super::viewing::mirror_standing_changed(&self.app, room_id);
        }
        if committed.is_some() {
            super::purge::continue_moderation_deletion(&self.app, room_id);
        }
        // PERF1: the drain reads the fallout queue only when the commit left
        // any there.
        if fallout_left {
            #[cfg(any(test, feature = "swarm-hooks"))]
            let _drain_timer = super::metrics::Timer::start(super::metrics::Phase::IndexFallout);
            index::drain(&self.app, room_id)?;
        }

        if committed.is_some() {
            let fresh_own = newly_admitted
                .iter()
                .map(|operation| operation.unsigned.operation_id)
                .collect();
            index::reconcile_own_read_through(
                &self.app,
                room_id,
                &own_read_candidates,
                &fresh_own,
            )?;
        }
        let mut touch_targets = BTreeMap::new();
        if committed.is_some() {
            report.newly_admitted = newly_admitted
                .iter()
                .map(|operation| ScopedNewlyAdmitted {
                    operation_id: operation.unsigned.operation_id,
                    scope: operation.unsigned.id_body.scope,
                    author_account_id: operation.unsigned.id_body.author_account_id,
                })
                .collect();
            #[cfg(any(test, feature = "swarm-hooks"))]
            let _publish_timer =
                super::metrics::Timer::start(super::metrics::Phase::PublishAdmission);
            // ADR 0055 plan slice S11b1: publish exactly the operations this
            // call newly admitted (never an idempotent re-admission already
            // reported above, and never a rejection) for the room's gossip
            // driver to fan out -- each with how it was admitted (ADR 0055
            // plan slice M11c). PB-A: one event per session a group's
            // operations arrived over, by position in `newly_admitted`.
            let partitions = by_origin((0..newly_admitted.len()).collect(), |position: &usize| {
                newly_admitted.get(*position).and_then(|operation| {
                    arrival_origin(
                        &arrivals,
                        &supplied_by,
                        &origins,
                        operation.unsigned.operation_id,
                    )
                })
            });
            for (origin, positions) in &partitions {
                let operations = positions
                    .iter()
                    .filter_map(|position| newly_admitted.get(*position))
                    .map(|operation| {
                        let operation_id = operation.unsigned.operation_id;
                        registry::ScopedLiveOperation {
                            operation: operation.clone(),
                            path: arrival_path(&arrivals, &supplied_by, operation_id),
                        }
                    })
                    .collect();
                runtime.publish_live(
                    room_id,
                    registry::ScopedLiveAdmission {
                        operations,
                        origin: *origin,
                    },
                );
            }
            // ADR 0055 plan slice S18: this is the *only* path that can
            // wake a reader for an operation admitted from a peer -- see
            // this module's own top doc and `scoped_room::mod`'s
            // `commit_one`, which does the same for a *local* write.
            // `newly_admitted` is exactly this call's own newly admitted
            // operations, never a re-reported duplicate or a rejection, so
            // a batch that turns out to be entirely duplicates or entirely
            // rejected publishes nothing (see the callee's own doc).
            self.publish_admission_invalidations(room_id, &newly_admitted);
            derived::publish_channels(&self.app, room_id, &arriving_channels, &mentioned_channels);
            derived::publish_thread_notices(&self.app, room_id, &thread_notices);
            // ADR 0055 plan slice S37d: the local account's membership
            // admitted here for the first time records how this device came
            // to hold the Space.
            self.record_admitted_membership_origin(room_id, &newly_admitted);
            // SR-A1: what this call admitted moves the room's repairs on,
            // whatever path brought it -- PB-A: each with the session it
            // arrived over, whose round trips it samples.
            if let [(origin, _)] = partitions.as_slice() {
                runtime
                    .repairs()
                    .admitted(room_id, &newly_admitted, *origin);
            } else {
                for (origin, positions) in &partitions {
                    let admitted: Vec<SignedRoomScopedOperation> = positions
                        .iter()
                        .filter_map(|position| newly_admitted.get(*position).cloned())
                        .collect();
                    runtime.repairs().admitted(room_id, &admitted, *origin);
                }
            }
            touch_targets = newly_admitted
                .iter()
                .filter(|operation| {
                    operation.unsigned.id_body.scope.kind == RoomScopeKind::WRITER_LANE
                })
                .map(|operation| {
                    (
                        operation.unsigned.operation_id,
                        index::touch_target(operation),
                    )
                })
                .collect();
        }

        #[cfg(any(test, feature = "swarm-hooks"))]
        let _settle_pending_timer =
            super::metrics::Timer::start(super::metrics::Phase::SettlePending);
        // Bundle each still-pending operation with its own companion
        // object (looked up from the full carried pool, never only this
        // call's own freshly supplied ones) and the proof its signature
        // verified, if it did, before buffering it, exactly the fix this
        // module doc describes.
        // PB-A (Phase B item 2): what each still-pending operation waits on,
        // the admission of which wakes it again.
        let waits: BTreeMap<RoomOperationId, Vec<RoomOperationId>> = report
            .pending
            .iter()
            .filter_map(|pending| match &pending.reason {
                ScopedAdmissionPendingReason::MissingReference { missing }
                    if missing.len() <= registry::MAX_PENDING_WAITS_PER_ENTRY =>
                {
                    Some((
                        pending.operation_id,
                        missing
                            .iter()
                            .map(|(_, operation_id)| *operation_id)
                            .collect(),
                    ))
                }
                _ => None,
            })
            .collect();
        let mut pending_entries = Vec::with_capacity(pending_operations.len());
        for operation in pending_operations {
            let operation_id = operation.unsigned.operation_id;
            let token = tokens.remove(&operation_id);
            let pending_objects = object_for_operation(&operation, &carried_objects);
            let stale = stale_waits.get(&operation_id).copied();
            let origin = origins.get(&operation_id).copied();
            let waits_on = waits.get(&operation_id).cloned().unwrap_or_default();
            let since = buffered_since.get(&operation_id).copied().unwrap_or(now);
            pending_entries.push(registry::PendingScopedOperation {
                since,
                operation,
                token,
                objects: pending_objects,
                stale,
                origin,
                waits_on,
            });
        }
        // ADR 0055 plan slice S46g: what this call dropped unadmitted keeps
        // a topic pull running meanwhile from counting as a catch-up, and so
        // does what it left to a chain's range (SR-A1).
        runtime.note_pending_drops(room_id, dropped.len() + far.len());
        // PB-A (Phase B item 2): a group that judged the whole buffer
        // replaces it; one that judged part of it changes that part, and the
        // buffer applies its bound and what rests on what the group dropped,
        // whose drops the group reports as its own.
        let pending_before = runtime.pending_ids(room_id);
        let pending_ids = if sweep {
            overflowed.extend(runtime.set_pending(room_id, pending_entries));
            runtime.pending_ids(room_id)
        } else {
            let applied = runtime.apply_pending(room_id, &touched, pending_entries, &dropped);
            let gone: BTreeSet<RoomOperationId> = applied
                .dependency_dropped
                .iter()
                .map(|(operation_id, _)| *operation_id)
                .chain(applied.trimmed.iter().copied())
                .collect();
            report
                .pending
                .retain(|pending| !gone.contains(&pending.operation_id));
            for operation_id in applied.trimmed {
                report.rejected.push(ScopedAdmissionRejection {
                    operation_id,
                    reason: ScopedAdmissionRejectReason::PendingBufferFull,
                });
            }
            for (operation_id, missing) in applied.dependency_dropped {
                report.rejected.push(ScopedAdmissionRejection {
                    operation_id,
                    reason: ScopedAdmissionRejectReason::DependencyDropped { missing },
                });
            }
            for (operation, origin) in applied.overflowed {
                if let Some(origin) = origin {
                    origins.insert(operation.unsigned.operation_id, origin);
                }
                overflowed.push(operation);
            }
            applied.ids
        };
        // R5: only operations the buffer did not hold before this call are
        // newly pending; a repeat of one still waiting is not a store.
        report.newly_pending = report
            .pending
            .iter()
            .map(|pending| pending.operation_id)
            .filter(|operation_id| !pending_before.contains(operation_id))
            .collect();
        #[cfg(feature = "scale-lab")]
        if let Some(device) = local_account_id {
            let at = tokio::time::Instant::now().into_std();
            for pending in report
                .pending
                .iter()
                .filter(|pending| pending_ids.contains(&pending.operation_id))
            {
                let missing = match &pending.reason {
                    ScopedAdmissionPendingReason::MissingReference { missing } => {
                        missing.iter().map(|(_, id)| *id).collect()
                    }
                    _ => Vec::new(),
                };
                crate::lab_support::record(crate::lab_support::LabCounterEvent::PendingBuffered {
                    device,
                    operation: pending.operation_id,
                    missing,
                    at,
                });
            }
        }
        let buffered = !pending_ids.is_empty();
        if governance_moved {
            runtime.request_pending_sweep(room_id);
        }
        // PB-A (review M2, m3): what this group left in the buffer, judged in
        // part, or after governance this group stored, may wait on what only
        // a judgement of the whole buffer releases -- an author's authority
        // that landed, a source of access -- so an admission of the whole
        // buffer follows, with no further traffic (`queue`'s trailing sweep):
        // once the sweep is due, or at once after a governance move.
        if buffered && (!sweep || !stored_governance.is_empty()) {
            queue::arm_trailing_sweep(&self.app, room_id);
        }
        // SR-A1: best-effort, like the publishes above -- the commit has
        // landed, and a repair not opened here opens again from the room's
        // next heads round. PB-A: each with the session it arrived over.
        let dropped_by_origin = by_origin(
            overflowed
                .into_iter()
                .map(|operation| (false, operation))
                .chain(far.into_iter().map(|operation| (true, operation)))
                .collect(),
            |(_, operation): &(bool, SignedRoomScopedOperation)| {
                arrival_origin(
                    &arrivals,
                    &supplied_by,
                    &origins,
                    operation.unsigned.operation_id,
                )
            },
        );
        // RH: what a chain held nothing of in a channel still backfilling
        // drops waits for its seed rather than a repair from its start.
        let book = runtime.history_backfill();
        for (origin, operations) in dropped_by_origin {
            // A cold chain's dropped operation asks for its tail segment at
            // once (G3), instead of waiting for the pass.
            for (_, operation) in &operations {
                let body = &operation.unsigned.id_body;
                if book
                    .holds_cold(
                        &self.app,
                        room_id,
                        &body.scope,
                        body.author_device_id,
                        body.author_device_generation,
                    )
                    .unwrap_or(false)
                    && let Some(channel) = body.scope.channel_id
                    && let Ok(lane) = derive_room_scope_id(&body.scope)
                {
                    let _ = book.target_chain(
                        room_id,
                        channel,
                        lane,
                        body.author_device_id,
                        body.author_device_generation,
                        body.author_account_id,
                        tokio::time::Instant::now(),
                    );
                }
            }
            let (far, overflowed): (Vec<_>, Vec<_>) = operations
                .into_iter()
                .filter(|(_, operation)| {
                    let body = &operation.unsigned.id_body;
                    !book
                        .holds_cold(
                            &self.app,
                            room_id,
                            &body.scope,
                            body.author_device_id,
                            body.author_device_generation,
                        )
                        .unwrap_or(false)
                })
                .partition(|(far, _)| *far);
            let far: Vec<SignedRoomScopedOperation> =
                far.into_iter().map(|(_, operation)| operation).collect();
            let overflowed: Vec<SignedRoomScopedOperation> = overflowed
                .into_iter()
                .map(|(_, operation)| operation)
                .collect();
            if let Err(error) = runtime
                .repairs()
                .dropped(store, room_id, &overflowed, &far, origin)
            {
                tracing::warn!(
                    room = ?room_id,
                    ?error,
                    "scoped admission: the pending buffer's overflow was not scheduled for repair"
                );
            }
        }
        // PB-A (review m4): the rejections step 3 charged spend their peers'
        // budgets only now, nothing failing after: a group that fails is
        // judged again, and must charge nobody twice.
        if let Some(charges) = governance_charges {
            governance::charge(&self.app, room_id, charges);
        }
        // PB-A: whose authority the buffer's operations wait on, read off
        // their entries: one without a proof waits on its author's.
        let awaited_authors = runtime.update_pending(room_id, |entries| {
            let mut authors = BTreeSet::new();
            for entry in entries.iter().filter(|entry| entry.token.is_none()) {
                let author = entry.operation.unsigned.id_body.author_account_id;
                if entry.stale.is_none() || Some(author) != local_account_id {
                    authors.insert(author);
                }
            }
            authors
        });

        Ok(GroupAdmission {
            report,
            pending_ids,
            touch_targets,
            origins,
            awaited_authors,
        })
    }

    /// PB-A (Phase B item 2): of `entries`, buffered content woken in the
    /// middle of an admission ([`wakeable_content`]), what this group judges
    /// in step 4 -- each that is neither durable nor at a position its chain
    /// refused, as step 1 checks, and not signed by a removed device after its
    /// removal (ADR 0062), as step 2 checks; any other stays buffered for
    /// a sweep -- merged into the group's pools and marked `touched`.
    #[allow(clippy::too_many_arguments)]
    fn take_woken(
        &self,
        room_id: RoomId,
        entries: Vec<registry::PendingScopedOperation>,
        resolved_authorities: &mut BTreeMap<AccountId, Arc<AcceptedRoomAccountAuthority>>,
        touched: &mut BTreeSet<RoomOperationId>,
        tokens: &mut BTreeMap<RoomOperationId, VerifiedRoomScopedOperation>,
        carried_objects: &mut BTreeMap<ChannelObjectCommitmentDigest, RoomScopedAdmissionObject>,
        origins: &mut BTreeMap<RoomOperationId, AccountId>,
    ) -> Result<Vec<SignedRoomScopedOperation>, ScopedRoomError> {
        let store = self.app.store();
        let floors = title_floors(entries.iter().map(|entry| &entry.operation));
        let mut title_chains = TitleChainCache::new();
        let mut woken = Vec::new();
        for entry in entries {
            let operation_id = entry.operation.unsigned.operation_id;
            if touched.contains(&operation_id) {
                continue;
            }
            let scope_id = derive_room_scope_id(&entry.operation.unsigned.id_body.scope)?;
            if store
                .room_scoped_durable_operation(scope_id, operation_id)?
                .is_some()
                || index::refused(store, &entry.operation)?
            {
                continue;
            }
            let author = entry.operation.unsigned.id_body.author_account_id;
            let authority = match resolved_authorities.get(&author) {
                Some(authority) => Arc::clone(authority),
                None => match self.resolve_authority(room_id, author) {
                    Ok(authority) => {
                        resolved_authorities.insert(author, Arc::clone(&authority));
                        authority
                    }
                    Err(_) => continue,
                },
            };
            let state = governance::state(&self.app, room_id)?;
            if removed_device_refusal(
                self.app.store(),
                &state,
                &BTreeSet::new(),
                &BTreeMap::new(),
                &BTreeMap::new(),
                &floors,
                &mut title_chains,
                &authority,
                &entry.operation,
            )?
            .is_some()
            {
                continue;
            }
            let registry::PendingScopedOperation {
                operation,
                token,
                objects,
                origin,
                ..
            } = entry;
            let Some(token) = token else {
                continue;
            };
            touched.insert(operation_id);
            tokens.insert(operation_id, token);
            for object in objects {
                if let Ok(digest) = derive_channel_object_commitment_digest(&object.commitment) {
                    carried_objects.entry(digest).or_insert(object);
                }
            }
            if let Some(origin) = origin {
                origins.insert(operation_id, origin);
            }
            woken.push(operation);
        }
        Ok(woken)
    }

    /// SR-A1's far-ahead check ([`super::repair::Repairs::far_ahead`]) over
    /// `waiting`, what a group leaves pending, of which `stored` is what it
    /// stores: for one submission, over all of it with that submission's
    /// session, as every admission checked it; for a group, over what each
    /// session brought, with that session. Nothing without a session.
    fn far_ahead_ids(
        &self,
        room_id: RoomId,
        waiting: &[SignedRoomScopedOperation],
        stored: &[SignedRoomScopedOperation],
        arrivals: &[ScopedArrival],
        supplied_by: &BTreeMap<RoomOperationId, usize>,
        origins: &BTreeMap<RoomOperationId, AccountId>,
    ) -> Result<BTreeSet<RoomOperationId>, ScopedRoomError> {
        let store = self.app.store();
        let repairs = self.app.scoped_room_runtime.repairs();
        if let [only] = arrivals {
            return match only.origin() {
                Some(origin) => repairs.far_ahead(store, room_id, waiting, stored, Some(origin)),
                None => Ok(BTreeSet::new()),
            };
        }
        let groups = by_origin(waiting.to_vec(), |operation| {
            arrival_origin(
                arrivals,
                supplied_by,
                origins,
                operation.unsigned.operation_id,
            )
        });
        let mut far = BTreeSet::new();
        for (origin, operations) in groups {
            if origin.is_some() {
                far.extend(repairs.far_ahead(store, room_id, &operations, stored, origin)?);
            }
        }
        Ok(far)
    }

    /// Step 5's commit of `operations`, the proofs of what this call newly
    /// admitted, `objects`, the channel objects they may store, and `index`,
    /// the content index's rows beside them, in one atomic admission commit
    /// -- relayed, not waiting for the disk, unless it is `joiner`'s join
    /// acceptance (see the module doc), which commits durably with the debt of
    /// the join's key seals (M17) -- returning the room revision it reached.
    #[expect(
        clippy::too_many_arguments,
        reason = "The atomic writer commits verified operations, objects and index work under the captured history admission."
    )]
    fn commit_admitted(
        &self,
        room_id: RoomId,
        joiner: Option<AccountId>,
        operations: Vec<VerifiedRoomScopedOperation>,
        objects: Vec<RoomScopedAdmissionObject>,
        index: RoomScopedIndexDelta,
        history: Option<&hub_store::RoomScopedHistoryAdmissionContext>,
        seed_tokens: &[VerifiedRoomScopedOperation],
    ) -> Result<u64, ScopedRoomError> {
        #[cfg(test)]
        self.app.scoped_room_runtime.index_knobs().note_admission(
            operations.len(),
            objects.len(),
            &index,
        );
        let store = self.app.store();
        let operations = if history.is_some() {
            below_floor_runs_lowest_first(store, operations)?
        } else {
            operations
        };
        let deletion_work = super::purge::batch_has_deletion_work(&operations);
        let batch = RoomScopedAdmissionBatch {
            room_id,
            operations: BoundedVec::new(operations)?,
            objects: BoundedVec::new(objects)?,
            index,
            deletion_work,
            key_bundle_listings: Vec::new(),
        };
        let limit = super::authoring::SCOPED_ROOM_WORK_LIMIT;
        // ADR 0055 plan slice P1: operations that arrived from peers are
        // committed without waiting for the disk; the joiner's acceptance
        // the issuer of a join exchange admits stays immediately durable,
        // since the issuer confirms it to the joiner. Each commit is timed
        // narrowly, by durability.
        let changed = batch
            .index
            .writes()
            .any(|(table, _, _)| table == hub_store::RoomScopedIndexTable::GovRecords);
        let local = self.local_account_id()?;
        let membership = if changed {
            let state = governance::state(&self.app, room_id)?;
            super::action_capacity::committed_membership(state.as_ref(), local)
        } else {
            None
        };
        let mut occupancy = membership.map(|_| self.app.action_slots.space_commit(local));
        let outcome = if let Some(context) = history {
            match store.commit_room_scoped_history_admission(&batch, context, seed_tokens, limit) {
                Ok(outcome) => outcome,
                // A page this device's own state cannot land, as now, waits
                // and is retried, then given up with its session's ranged
                // history; it never ends the session.
                Err(
                    hub_store::RoomScopedAdmissionError::StaleHistoryContext
                    | hub_store::RoomScopedAdmissionError::InvalidHistoryContext,
                ) => {
                    return Err(ScopedRoomError::Pending { missing: 1 });
                }
                Err(error) => return Err(error.into()),
            }
        } else if let Some(joiner) = joiner {
            #[cfg(any(test, feature = "swarm-hooks"))]
            let _timer =
                super::metrics::Timer::start(super::metrics::Phase::AdmissionCommitDurable);
            store.commit_room_scoped_join_acceptance(&batch, limit, joiner)?
        } else {
            #[cfg(any(test, feature = "swarm-hooks"))]
            let _timer =
                super::metrics::Timer::start(super::metrics::Phase::AdmissionCommitDeferred);
            store.commit_room_scoped_relayed_admission(&batch, limit)?
        };
        governance::note_mirror_commit(&self.app, room_id, &outcome);
        if let (Some(live), Some(occupancy)) = (membership, occupancy.as_mut()) {
            occupancy.committed(room_id, live);
        }
        drop(occupancy);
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
    /// included at most once -- and only when an operation outside a writer
    /// lane landed (MC3 F1-d): a Space or channel record may change the
    /// members, roles, moderation or channels the Space scope stands for,
    /// while a writer lane's content (messages, their edits and tombstones,
    /// reactions, key seals) changes only what its channel shows, so a batch
    /// of content names its channels alone. Each operation additionally
    /// names a channel through its own `scope.channel_id` exactly when it was
    /// written into a `CHANNEL_AUTHORITY` or `WRITER_LANE` scope
    /// (`authoring::channel_scope`/`writer_scope` both set it;
    /// `authoring::space_scope` never does), so reading it straight off the
    /// operation is enough: its proofs' wider scopes would also name a
    /// genesis scope a candidate only *depended on* for admission, not one
    /// this commit changed. The
    /// one exception (ADR 0055 plan slice S31b) is a Space-scope kick, ban,
    /// leave or unban, or since plan slice S37g a device loss: it carries no
    /// channel, yet it changes what every channel shows (a denial takes
    /// effect from its subject's content signed after it; an unban releases
    /// content only a ban held back), so every locally known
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
    /// remaining slot in every chunk is for the room-wide scope above). A batch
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
        // MC3 F1-d: whether anything outside a writer lane landed.
        let mut space_changed = false;
        // B4: the parts of the Space the batch changed, published in place of
        // the whole Space when nothing else of it did.
        let mut space_parts: BTreeSet<StateInvalidationScope> = BTreeSet::new();
        // Batch 15: another account's channel message, a push catch-up's progress.
        let mut foreign_message = false;
        for operation in newly_admitted {
            let scope = &operation.unsigned.id_body.scope;
            foreign_message |= scope.channel_id.is_some()
                && operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE
                && operation.unsigned.id_body.author_account_id != local_account_id;
            // Sibling wake hints only while another device of the account wants them.
            if let Some(channel) = scope.channel_id
                && self.app.sibling_wake.sibling_interests()
                && operation.unsigned.id_body.author_account_id != local_account_id
                && operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE
                && !super::blocks::is_blocked(
                    &self.app,
                    operation.unsigned.id_body.author_account_id,
                )
                && decode_scoped_channel_publication(operation)
                    .is_ok_and(|p| p.kind == ChannelPublicationKind::MESSAGE_CREATED)
            {
                self.app.sibling_wake.admitted(
                    local_account_id,
                    (room_id, channel, operation.unsigned.operation_id),
                    operation.unsigned.id_body.created_at_ms,
                );
            }
            // #170: a waker sees every newly admitted live Space message,
            // whoever wrote it; its due pass decides the typed targets.
            if let Some(channel) = scope.channel_id
                && self.app.sibling_wake.space_wake_wanted()
                && operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE
                && decode_scoped_channel_publication(operation)
                    .is_ok_and(|p| p.kind == ChannelPublicationKind::MESSAGE_CREATED)
            {
                self.app.sibling_wake.space_wake_admitted(
                    (room_id, channel, operation.unsigned.operation_id),
                    operation.unsigned.id_body.created_at_ms,
                );
            }
            if let Some(channel_id) = scope.channel_id {
                channel_ids.insert(channel_id);
                // B4: a channel's governance changes the Space's channels.
                if scope.kind != RoomScopeKind::WRITER_LANE {
                    space_parts.insert(StateInvalidationScope::SpaceChannels { room_id });
                }
                // ADR 0055 plan slice S41c: the Space list counts the
                // channels that exist, are not deleted and the local account
                // reads.
                space_summary_changed |= changes_space_summary(operation, local_account_id);
                continue;
            }
            let decoded = decode_room_scoped_control_action(operation);
            match decoded.as_ref().map(space_part) {
                Ok(SpacePart::Member(account_id)) => {
                    space_parts.insert(StateInvalidationScope::SpaceMember {
                        room_id,
                        account_id,
                    });
                }
                Ok(SpacePart::Roles) => {
                    space_parts.insert(StateInvalidationScope::SpaceRoles { room_id });
                }
                Ok(SpacePart::Channels) => {
                    space_parts.insert(StateInvalidationScope::SpaceChannels { room_id });
                }
                Ok(SpacePart::Moderation) => {
                    space_parts.insert(StateInvalidationScope::SpaceModeration { room_id });
                }
                Ok(SpacePart::Other) | Err(_) => space_changed = true,
            }
            match decoded {
                Ok(DecodedRoomScopedControlAction::Denial(action)) => {
                    every_channel = true;
                    local_account_denied |= action.subject_account_id == local_account_id;
                }
                Ok(DecodedRoomScopedControlAction::ObservedUnban(_)) => every_channel = true,
                // #47: a member's purge hides what it wrote in every channel.
                Ok(DecodedRoomScopedControlAction::MemberPurged(_)) => every_channel = true,
                // Moderation pack: a timeout hides what its subject signs in
                // every channel while it is in force.
                Ok(DecodedRoomScopedControlAction::MemberTimedOut(_)) => every_channel = true,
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
                // QA 2026-12-04: the Space list carries the icon's summary too,
                // so a member sees a new icon without waiting for another change.
                Ok(
                    DecodedRoomScopedControlAction::SpaceUpdated(_)
                    | DecodedRoomScopedControlAction::SpaceAvatarSet(_),
                ) => space_summary_changed = true,
                Ok(DecodedRoomScopedControlAction::SpaceArchived(_)) => {
                    space_summary_changed = true;
                    every_channel = true;
                }
                // ADR 0063: the owner reads every channel whatever a grant
                // says, so a handover changes who reads each one, and it
                // holds back what the old owner did in each until a record
                // there states it, as a denial does.
                Ok(DecodedRoomScopedControlAction::OwnershipAccepted(_)) => {
                    roles_changed = true;
                    every_channel = true;
                }
                // Test round 1, T34: the word filter masks and holds what
                // every channel shows.
                Ok(
                    DecodedRoomScopedControlAction::WordFilterSet(_)
                    | DecodedRoomScopedControlAction::WordFilterEntriesSet(_),
                ) => every_channel = true,
                Ok(action) => roles_changed |= is_role_action(&action),
                Err(_) => {}
            }
        }
        // Best-effort, like the rest of this publish: a registry read that
        // fails here only means fewer channels are woken.
        if every_channel && let Ok(known) = super::projection::known_channel_ids(&self.app, room_id)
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
            let _ = self.app.publish_state_invalidation(
                local_account_id,
                [
                    StateInvalidationScope::SpaceList,
                    StateInvalidationScope::SpaceDashboard { room_id },
                ],
            );
        }
        // B4: the whole Space only when something besides its members, roles,
        // channels and moderation changed; else just the parts that did.
        // S1: until the desktop consumes the four part scopes, the Space is
        // published beside them too.
        let mut space_scopes: Vec<StateInvalidationScope> = if space_changed {
            vec![StateInvalidationScope::Space { room_id }]
        } else {
            let mut scopes: Vec<StateInvalidationScope> = space_parts.into_iter().collect();
            if !scopes.is_empty() {
                scopes.push(StateInvalidationScope::Space { room_id });
            }
            scopes
        };
        if channel_ids.is_empty() {
            if space_scopes.is_empty() {
                space_scopes.push(StateInvalidationScope::Space { room_id });
            }
            for scopes in space_scopes.chunks(MAX_STATE_INVALIDATION_SCOPES) {
                let _ = self
                    .app
                    .publish_state_invalidation(local_account_id, scopes.iter().copied());
            }
            return;
        }
        for scopes in space_scopes.chunks(MAX_STATE_INVALIDATION_SCOPES) {
            let _ = self
                .app
                .publish_state_invalidation(local_account_id, scopes.iter().copied());
        }
        const CHANNELS_PER_EVENT: usize = MAX_STATE_INVALIDATION_SCOPES;
        let channel_ids: Vec<RoomChannelId> = channel_ids.into_iter().collect();
        for chunk in channel_ids.chunks(CHANNELS_PER_EVENT) {
            let mut scopes = Vec::with_capacity(chunk.len());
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
        // After the invalidations: the local notice observers have already heard them.
        if foreign_message {
            self.app.sibling_wake.space_progressed();
        }
    }
}
