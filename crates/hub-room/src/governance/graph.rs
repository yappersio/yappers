//! The record store the governance evaluator reads (ADR 0055 plan slice
//! S46k): records numbered densely as they arrive, their device chains,
//! which of them are structurally present, and the frontiers walked from a
//! loss's causal past (errata E2, E3 and E11).

use std::{
    collections::{BTreeMap, BTreeSet, BinaryHeap},
    sync::{Arc, Mutex, OnceLock},
};

use hub_core::{
    ids::{
        AccountId, ChainRef, ChannelKeyEpochId, DeviceId, RoomCategoryId, RoomChannelId,
        RoomOperationId, RoomScopeId,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_control::DecodedRoomScopedControlAction,
    room_scoped_governance::{
        GovernanceHeader, RoomScopedChainRefIdBody, decode_governance_record,
        derive_room_scoped_chain_ref,
    },
    room_scoped_operation::{
        RoomScopedAnchor, RoomScopedOperationIdBody, SignedRoomScopedOperation,
    },
    wire::WireVersion,
};

use super::{
    GovernanceRejectReason, GovernanceVerdict, GovernanceWait,
    checkpoint::{CheckpointDigest, KEPT_DIGEST_IDLE_MS, KeptCoverage},
    member_chains::MemberChains,
    stub::Stub,
    subject::{self, SubjectId},
};
use crate::ScopedRejectReason;

/// A record's dense number: its place in arrival order, among the records
/// a compaction kept ([`Graph::compact`]).
pub(super) type NodeId = usize;

/// What a judgment reads: one record by id, or the bucket of every present
/// record writing one subject or one family of subjects. A record whose
/// presence or verdict changes re-judges its readers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Watch {
    Id(RoomOperationId),
    Subject(SubjectId),
    /// Every `ASSIGN(incarnation, *)`.
    AssignOf(RoomOperationId),
    /// Every `ASSIGN(*, role)`.
    RoleHolders(RoomOperationId),
    /// Every `ACCESS(channel, *)`.
    AccessOf(RoomChannelId),
    OverridesOf(RoomChannelId),
    /// Every `CATEGORY_OVERRIDE(category, *)` (ADR 0061).
    CategoryOverridesOf(RoomCategoryId),
    /// Every `EPOCH(*, epoch)`.
    EpochId(ChannelKeyEpochId),
    /// Every INITIAL `EPOCH(line, *)` (no previous epoch): what a later
    /// INITIAL of the line is judged against (review R1, R3). A rotation
    /// never touches it, so a rotation costs the line's INITIAL no judgment
    /// (ROOM-D01 NEW-2).
    EpochLineInitial(RoomChannelId),
    /// Every ownership record of one link (ADR 0063 OWN-4).
    OwnershipLink(RoomOperationId),
    /// Every acceptance or close of one ownership offer.
    OwnershipOffer(RoomOperationId),
    /// Every acceptance of one kept logical-link class (ADR 0063 R1), by the
    /// class's content key: what grows it. A notification only, with no
    /// bucket.
    LinkClass([u8; 32]),
    /// Every denial of one account signed by another account (ADR 0063 F1).
    ForeignDenial(AccountId),
    /// Every record this build cannot apply whose unknown part is critical
    /// (P-FORWARD-COMPAT slice 4): what holds key management back
    /// ([`super::GovernanceEvaluator::keys_need_update`]).
    CriticalUnknown,
    /// Every title record (ADR 0063 F7: an ownership offer, acceptance or
    /// close) of one device chain, so a removed device's record reads only
    /// its own chain's title records (opus-governance M2).
    ChainTitles(ChainRef),
    /// The earlier creations of one channel creation's author device that its rate reads
    /// ([`hub_core::limits::ROOM_CHANNEL_CREATION_BURST`], never-brick SP-1): a notification
    /// only, with no bucket. A creation arriving or leaving wakes only the next burst's worth
    /// of the device's creations after it by signed time.
    CreationRank(RoomOperationId),
    /// The Space's ownership chain the rules memo keeps (round 9): a
    /// notification only, with no bucket; the evaluator wakes its readers
    /// when the kept chain is dropped.
    OwnershipChain,
    /// The incarnations one effective denial ends, as the state's denial row
    /// reads them (round 11): a notification only, with no bucket; the
    /// evaluator touches it whenever that answer may change.
    DenialEnds(RoomOperationId),
    /// The effective denials ending one incarnation, as `Ctx::ended_by`
    /// reads them (round 11): a notification only, with no bucket; the
    /// evaluator touches it whenever the rules memo says they may change.
    IncarnationEnds(RoomOperationId),
    /// Every void of one loss (ADR 0066 section 7).
    LossVoids(RoomOperationId),
    /// Every `MEMBER_TIMED_OUT` of one account (moderation pack): what a
    /// thread record of that account is judged against.
    TimeoutsOf(AccountId),
    /// Every `THREAD_UPDATED` of one thread (its `THREAD_CREATED` id) that
    /// sets `locked` or `hidden`: what a creator's update of it reads, so an
    /// ordinary update never reads, nor wakes, the thread's other updates.
    ThreadFlags(RoomOperationId),
    /// Every `ADMIN_APPOINTED` of the Space: whom a prune spares as an Admin (hostile audit
    /// GV-1), so an appointment arriving later wakes the prunes that read it.
    AdminAppointments,
    /// Every channel or category override targeting one role and every access
    /// grant or revocation naming it (hostile audit of land/c2): what an
    /// onboarding offering the role and a self-assignment of it read of what
    /// the role carries beyond its mask.
    RoleTargets(RoomOperationId),
}

impl Watch {
    /// Whether the graph keeps a bucket of the records touching this watch;
    /// a notification-only watch has none.
    fn has_bucket(&self) -> bool {
        !matches!(
            self,
            Watch::LinkClass(_)
                | Watch::OwnershipChain
                | Watch::DenialEnds(_)
                | Watch::IncarnationEnds(_)
                | Watch::CreationRank(_)
        )
    }
}

/// Whether a stored record is present (see the parent module's
/// documentation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Presence {
    /// Waiting for these records to be stored and present.
    Waiting(Vec<RoomOperationId>),
    Present,
    /// Structurally invalid: never present.
    Refused(GovernanceRejectReason),
}

/// One stored record.
pub(super) struct Node {
    pub(super) operation: Arc<SignedRoomScopedOperation>,
    pub(super) header: GovernanceHeader,
    pub(super) action: DecodedRoomScopedControlAction,
    /// The Space-scope heads a channel-scope record was written under
    /// (P-SPACE-AUTHZ).
    pub(super) anchor: Option<RoomScopedAnchor>,
    pub(super) chain: usize,
    /// The record's scope id, derived once when stored (ADR 0063 R3/F1).
    pub(super) scope_id: RoomScopeId,
    pub(super) presence: Presence,
    /// `up[k]` is the chain operation `2^k` positions below this one.
    pub(super) up: Vec<NodeId>,
    /// The lowest sequence `up` reaches down its chain: its own when its
    /// previous operation is pruned to a stub (P-SPACE-CHECKPOINTS SC4b), or
    /// when it has none.
    pub(super) held_from: u64,
    /// One more than the deepest record it depends on -- a parent, or a
    /// record its header names in any scope: judging in this order judges
    /// those first.
    pub(super) depth: u32,
    pub(super) frontier: Option<Derived>,
    /// A loss's whole causal past frontier, kept beside the reduced one its
    /// rules read so a later loss can use it as a base (P1). `None` when the
    /// loss's frontier is whole already, or a stored reduced one was seeded.
    pub(super) whole_past_frontier: Option<Box<Derived>>,
    /// A checkpoint's covered causal frontier. Kept separate from loss frontiers so
    /// existing standing/ownership rules never treat a checkpoint as a loss.
    pub(super) checkpoint_frontier: OnceLock<Derived>,
    /// Explicit locally verified frontier restoration through seed(), not
    /// merely a frontier lazily inferred from an incomplete graph.
    pub(super) restored_checkpoint_frontier: bool,
    /// The newest losses seen (P-SPACE-CHECKPOINTS section 1): the losses of
    /// its scope in its causal past, itself included if it is one, that no
    /// other of them has in its own past. Fixed once present, from its
    /// parents' own; a pruned record's stub keeps them. Shared with the
    /// previous operation when nothing new is seen (A3).
    pub(super) newest_losses: Arc<Vec<NodeId>>,
    /// Every self-leave in its causal past, itself included when it is one
    /// (ADR 0063 F1).
    pub(super) self_leaves_seen: Vec<NodeId>,
    /// Every denial of its own author in its causal past, itself included.
    pub(super) self_denials_seen: Vec<NodeId>,
    /// The clock of each subject this record writes or reads, derived locally
    /// from the clocks of the heads it names (design note 25, W2).
    pub(super) clocks: BTreeMap<SubjectId, subject::DerivedClock>,
    /// Whether this record or a previous operation on its chain is a
    /// frontier loss: a stored frontier maximum's loss chain, without a walk
    /// (P1).
    pub(super) saw_loss: bool,
    /// Test-only: every author's denials in its causal past, the list the
    /// author index replaces, kept to check the index against the old
    /// derivation.
    #[cfg(test)]
    pub(super) self_denials_seen_all: Vec<NodeId>,
    pub(super) verdict: GovernanceVerdict,
    /// Whether the record was removed ([`Graph::remove`]): its slot stays,
    /// reached by no index, until the next compaction drops it.
    pub(super) removed: bool,
    /// A checkpoint's recomputation at its causal frontier, once a judgment
    /// asked for it (P-SPACE-CHECKPOINTS): fixed, since its past is.
    pub(super) digest: OnceLock<CheckpointDigest>,
    /// The stub delta this checkpoint's judgment committed, once computed
    /// locally: what a later checkpoint's delta subtracts, since the set
    /// eligible when it was written is not the set eligible on a later graph.
    pub(super) stub_delta: OnceLock<Vec<Vec<u8>>>,
    /// The covered replaceable records of this checkpoint's scope that its
    /// previous chain and its own delta left unpruned, set with
    /// `stub_delta`: the next checkpoint's delta weighs these and what it
    /// newly covers, not the whole history (round 8, W1b).
    pub(super) stub_open: OnceLock<Vec<RoomOperationId>>,
    /// GOV-05: whether this record, of its device's own Space chain, saw a record of another
    /// account that its own previous record had not ([`Graph::bucket_witnessed`]). Fixed once
    /// present: its causal past and its previous record's are.
    pub(super) bucket_witness: OnceLock<bool>,
    /// What a checkpoint's own causal past covers and the checkpoints in it,
    /// measured by its judgment even when it has no effect: what a later
    /// checkpoint's due check subtracts and its "had seen" answers read.
    pub(super) coverage: OnceLock<super::checkpoint::Coverage>,
}

impl Node {
    pub(super) fn id(&self) -> RoomOperationId {
        self.operation.unsigned.operation_id
    }

    pub(super) fn body(&self) -> &RoomScopedOperationIdBody {
        &self.operation.unsigned.id_body
    }

    pub(super) fn author(&self) -> AccountId {
        self.body().author_account_id
    }

    pub(super) fn seq(&self) -> u64 {
        self.body().author_seq
    }

    pub(super) fn channel(&self) -> Option<RoomChannelId> {
        self.body().scope.channel_id
    }

    pub(super) fn is_present(&self) -> bool {
        self.presence == Presence::Present
    }

    /// The previous operation and causal parents, each once.
    pub(super) fn parents(&self) -> Vec<RoomOperationId> {
        let body = self.body();
        let mut parents = body.causal_parents.as_slice().to_vec();
        parents.extend(body.previous_operation_id);
        parents.sort_unstable();
        parents.dedup();
        parents
    }

    /// Every other record the header names: superseded and seen heads, then
    /// the named authority, and every Space head the record's anchor names --
    /// a channel-scope record's and a Space-scope root carrier's alike, so
    /// the carrier waits for a head this device does not hold instead of
    /// being refused. The genesis names itself as its authority, which it
    /// does not wait for.
    pub(super) fn named(&self) -> Vec<RoomOperationId> {
        let header = &self.header;
        let mut named: Vec<RoomOperationId> = header
            .writes
            .as_slice()
            .iter()
            .flat_map(|write| write.supersedes.as_slice().iter().copied())
            .collect();
        for read in header.reads.as_slice() {
            named.extend(read.seen.as_slice().iter().copied());
        }
        named.extend(header.authority.as_slice().iter().copied());
        // ROOM-D01: a Space-scope root carrier anchors its audience root to
        // Space heads too. Include them so the carrier waits for one this
        // device has not seen yet; `anchor_covers_parents` checks their scope
        // once they arrive.
        named.extend(
            self.anchor
                .as_ref()
                .into_iter()
                .flat_map(|anchor| anchor.space.as_slice().iter().copied()),
        );
        named.extend(self.anchor_heads());
        named.retain(|named| *named != self.id());
        named.sort_unstable();
        named.dedup();
        named
    }
}

impl Node {
    /// The Space heads the record's anchor names: a channel-scope record's
    /// alone, since a Space record's parents are its anchor.
    pub(super) fn anchor_heads(&self) -> impl Iterator<Item = RoomOperationId> + '_ {
        self.anchor
            .as_ref()
            .filter(|_| self.channel().is_some())
            .into_iter()
            .flat_map(|anchor| anchor.space.as_slice().iter().copied())
    }
}

/// One device chain: a scope, an account, a device and a generation.
pub(super) struct Chain {
    pub(super) chain_ref: ChainRef,
    pub(super) account: AccountId,
    pub(super) device: DeviceId,
    pub(super) generation: u32,
    pub(super) scope: RoomScopeIdBody,
    /// Every present record of the chain.
    pub(super) nodes: Vec<NodeId>,
    /// Whether `nodes` is strictly ascending by sequence (no fork), so a
    /// suffix above a checkpoint's covered top can be read without scanning
    /// the whole chain.
    pub(super) monotonic_seq: bool,
    /// How many stubs this chain holds at each sequence: more than one, or
    /// one where a present record sits, is a fork.
    pub(super) stub_positions: BTreeMap<u64, usize>,
    /// The newest signed time of the stubs this chain holds at each sequence (B1.3): a
    /// channel creation is never dated before its device's own Space records its anchor holds,
    /// pruned or not.
    pub(super) stub_signed: BTreeMap<u64, u64>,
    /// GOV-05: the sequences of this chain's stubs that open a creation bucket (their stub
    /// says so: an effective Space-chain record that saw another account's record its own
    /// previous record had not).
    pub(super) stub_opening: BTreeSet<u64>,
    /// Whether any two records or stubs share a sequence: a chain is linear
    /// by sequence only until it forks.
    pub(super) forked: bool,
    /// The chain's present seq-1 records, the roots that decide whether any
    /// record of the chain is in a past closed under `previous` (P1). A
    /// chain can carry more than one when a device signed a seq-1 fork.
    pub(super) roots: BTreeSet<NodeId>,
}

/// A loss's or channel record's frontier (ADR 0055 design section 3.1.7, errata E2
/// and E3): every chain its causal past in its own scope holds, to every
/// maximal operation of that chain there. A record lies inside it exactly
/// when it is an ancestor-or-self of one of those operations. Derived once,
/// from signed parents every device holds, so it is the same on every
/// device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frontier {
    maxima: BTreeMap<ChainRef, Vec<RoomOperationId>>,
}

impl Frontier {
    /// Every chain the frontier holds, with its maximal operations in
    /// ascending id order.
    pub fn chains(&self) -> impl Iterator<Item = (&ChainRef, &[RoomOperationId])> {
        self.maxima
            .iter()
            .map(|(chain, maxima)| (chain, maxima.as_slice()))
    }

    /// One chain's maximal operations, none when the frontier does not hold
    /// it.
    #[must_use]
    pub fn maxima(&self, chain: &ChainRef) -> &[RoomOperationId] {
        self.maxima.get(chain).map_or(&[], Vec::as_slice)
    }

    /// The frontier holding `chains`, each with its maximal operations, as
    /// the governance frontiers table stored them (P-SPACE-CHECKPOINTS
    /// slice SC2).
    #[must_use]
    pub fn from_chains(chains: impl IntoIterator<Item = (ChainRef, Vec<RoomOperationId>)>) -> Self {
        let mut maxima: BTreeMap<ChainRef, Vec<RoomOperationId>> = BTreeMap::new();
        for (chain, mut operations) in chains {
            operations.sort_unstable();
            operations.dedup();
            maxima.insert(chain, operations);
        }
        Self { maxima }
    }
}

/// A [`Frontier`] with the evaluator's own index of it: each chain's maximal
/// operations by record number.
#[derive(Clone)]
pub(super) struct Derived {
    pub(super) public: Frontier,
    pub(super) maxima: BTreeMap<usize, Vec<NodeId>>,
    /// Each chain's maximal operations pruned to stubs, by sequence and id
    /// (P-SPACE-CHECKPOINTS SC4b): one on a linear chain, one per branch on a
    /// forked one.
    pub(super) stubbed: BTreeMap<usize, Vec<(u64, RoomOperationId)>>,
    /// A loss's frontier keeps only the chains its rules read by chain (see
    /// [`Graph::reduce_frontier`]); a stub graph answers every missing chain,
    /// since a stub's newest losses have no stored record there. For another
    /// chain, whether a record lies inside it is this loss's causal past
    /// ([`Graph::in_past`]).
    pub(super) partial_of: Option<RoomOperationId>,
    /// Whether a stub on the walk named a frontier top this graph neither
    /// holds nor stubs: `contains` must then read the causal past, not the
    /// maxima alone.
    pub(super) incomplete: bool,
}

#[cfg(test)]
thread_local! {
    /// Test-only: the make-present step, derived-frontier walk or coverage
    /// walk whose ancestry visits are being counted.
    static ANCESTRY_SITE: std::cell::Cell<&'static str> =
        const { std::cell::Cell::new("other") };
    /// Test-only: losses on this thread keep their whole frontier, so a test
    /// can show the reduced one judges every record the same.
    pub(super) static WHOLE_LOSS_FRONTIERS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
    /// Test-only: every self-denial list read from the author index is also
    /// derived by the parent union and compared. On by default; the scale
    /// measurement turns it off.
    static CROSS_CHECK_SELF_DENIALS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
    /// Test-only: read self-denial lists from the author index. Off, the old
    /// parent union runs, so the measurement can take its before numbers from
    /// the same build.
    static SELF_DENIAL_INDEX: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
    /// Test-only: the trim visits its frontier index instead of every stored
    /// record. Off, the old full scan runs, so the measurement can take its
    /// before numbers from the same build.
    static FRONTIER_INDEX: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
    /// Test-only: judgments read a present acceptance's kept logical-link
    /// class. Off, they walk the handover chain as before round 8, so the
    /// measurement takes its before numbers from the same build.
    static LINK_CLASS_INDEX: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
    /// Test-only: every trim's index is also collected by the old full scan
    /// and compared. On by default; the scale measurement turns it off.
    static CROSS_CHECK_FRONTIER_INDEX: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
    /// Test-only: every reduced loss frontier is also built by the old walk
    /// and compared, kept chains and frontier alike. On by default; the
    /// scale measurement turns it off.
    static CROSS_CHECK_REDUCED_FRONTIERS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
    /// Test-only: every newest-loss merge is also computed by the old
    /// pairwise scan and compared. On by default; the scale measurement
    /// turns it off.
    static CROSS_CHECK_NEWEST_LOSSES: std::cell::Cell<bool> =
        const { std::cell::Cell::new(true) };
}

#[cfg(test)]
fn frontier_index() -> bool {
    FRONTIER_INDEX.with(std::cell::Cell::get)
}

#[cfg(test)]
fn cross_check_frontier_index() -> bool {
    CROSS_CHECK_FRONTIER_INDEX.with(std::cell::Cell::get)
}

#[cfg(test)]
fn cross_check_reduced_frontiers() -> bool {
    CROSS_CHECK_REDUCED_FRONTIERS.with(std::cell::Cell::get)
}

#[cfg(test)]
fn cross_check_newest_losses() -> bool {
    CROSS_CHECK_NEWEST_LOSSES.with(std::cell::Cell::get)
}

/// Test-only guard naming the make-present step, derived-frontier walk or
/// coverage walk whose ancestry visits are counted.
#[cfg(test)]
pub(super) struct AncestrySiteGuard(&'static str);

#[cfg(test)]
impl Drop for AncestrySiteGuard {
    fn drop(&mut self) {
        ANCESTRY_SITE.with(|site| site.set(self.0));
    }
}

/// Test-only: attributes ancestry visits to `site` while the guard lives.
#[cfg(test)]
pub(super) fn ancestry_site(site: &'static str) -> AncestrySiteGuard {
    ANCESTRY_SITE.with(|current| {
        let previous = current.get();
        current.set(site);
        AncestrySiteGuard(previous)
    })
}

#[cfg(test)]
fn self_denial_index() -> bool {
    SELF_DENIAL_INDEX.with(std::cell::Cell::get)
}

#[cfg(test)]
fn cross_check_self_denials() -> bool {
    CROSS_CHECK_SELF_DENIALS.with(std::cell::Cell::get)
}

/// Test-only guard that restores the self-denial cross-check on drop.
#[cfg(test)]
pub(crate) struct SelfDenialCrossCheckGuard(bool);

#[cfg(test)]
impl Drop for SelfDenialCrossCheckGuard {
    fn drop(&mut self) {
        CROSS_CHECK_SELF_DENIALS.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the self-denial cross-check off while the guard lives.
#[cfg(test)]
pub(crate) fn without_self_denial_cross_check() -> SelfDenialCrossCheckGuard {
    CROSS_CHECK_SELF_DENIALS.with(|flag| SelfDenialCrossCheckGuard(flag.replace(false)))
}

/// Test-only guard that restores the self-denial index on drop.
#[cfg(test)]
pub(crate) struct SelfDenialIndexGuard(bool);

#[cfg(test)]
impl Drop for SelfDenialIndexGuard {
    fn drop(&mut self) {
        SELF_DENIAL_INDEX.with(|flag| flag.set(self.0));
    }
}

/// Test-only: runs the old parent-union derivation while the guard lives, so
/// the measurement can take its before numbers from the same build.
#[cfg(test)]
pub(crate) fn without_self_denial_index() -> SelfDenialIndexGuard {
    SELF_DENIAL_INDEX.with(|flag| SelfDenialIndexGuard(flag.replace(false)))
}

/// Test-only guard that restores the link-class index on drop.
#[cfg(test)]
pub(crate) struct LinkClassIndexGuard(bool);

#[cfg(test)]
impl Drop for LinkClassIndexGuard {
    fn drop(&mut self) {
        LINK_CLASS_INDEX.with(|flag| flag.set(self.0));
    }
}

/// Test-only: judgments walk the handover chain while the guard lives.
#[cfg(test)]
pub(crate) fn without_link_class_index() -> LinkClassIndexGuard {
    LINK_CLASS_INDEX.with(|flag| LinkClassIndexGuard(flag.replace(false)))
}

/// Test-only guard that restores the frontier index on drop.
#[cfg(test)]
pub(crate) struct FrontierIndexGuard(bool);

#[cfg(test)]
impl Drop for FrontierIndexGuard {
    fn drop(&mut self) {
        FRONTIER_INDEX.with(|flag| flag.set(self.0));
    }
}

/// Test-only: runs the old full-scan trim while the guard lives.
#[cfg(test)]
pub(crate) fn without_frontier_index() -> FrontierIndexGuard {
    FRONTIER_INDEX.with(|flag| FrontierIndexGuard(flag.replace(false)))
}

/// Test-only guard that restores the frontier-index cross-check on drop.
#[cfg(test)]
pub(crate) struct FrontierIndexCrossCheckGuard(bool);

#[cfg(test)]
impl Drop for FrontierIndexCrossCheckGuard {
    fn drop(&mut self) {
        CROSS_CHECK_FRONTIER_INDEX.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the frontier-index cross-check off while the guard lives.
#[cfg(test)]
pub(crate) fn without_frontier_index_cross_check() -> FrontierIndexCrossCheckGuard {
    CROSS_CHECK_FRONTIER_INDEX.with(|flag| FrontierIndexCrossCheckGuard(flag.replace(false)))
}

/// Test-only guard that restores the reduced-frontier cross-check on drop.
#[cfg(test)]
pub(crate) struct ReducedFrontierCrossCheckGuard(bool);

#[cfg(test)]
impl Drop for ReducedFrontierCrossCheckGuard {
    fn drop(&mut self) {
        CROSS_CHECK_REDUCED_FRONTIERS.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the reduced-frontier cross-check off while the guard
/// lives, so the scale measurement times the indexed path alone.
#[cfg(test)]
pub(crate) fn without_reduced_frontier_cross_check() -> ReducedFrontierCrossCheckGuard {
    CROSS_CHECK_REDUCED_FRONTIERS.with(|flag| ReducedFrontierCrossCheckGuard(flag.replace(false)))
}

/// Test-only guard that restores the newest-loss cross-check on drop.
#[cfg(test)]
pub(crate) struct NewestLossCrossCheckGuard(bool);

#[cfg(test)]
impl Drop for NewestLossCrossCheckGuard {
    fn drop(&mut self) {
        CROSS_CHECK_NEWEST_LOSSES.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the newest-loss cross-check off while the guard lives, so
/// the scale measurement times the merge alone.
#[cfg(test)]
pub(crate) fn without_newest_loss_cross_check() -> NewestLossCrossCheckGuard {
    CROSS_CHECK_NEWEST_LOSSES.with(|flag| NewestLossCrossCheckGuard(flag.replace(false)))
}

/// How many non-restored checkpoint frontiers a finished insert keeps. The
/// rest are derived again on demand ([`Graph::checkpoint_frontier`]).
pub(super) const KEPT_CHECKPOINT_FRONTIERS: usize = 4;

/// One cached checkpoint digest and the covered root and previous checkpoint
/// it was computed for.
pub(super) type CheckpointDigestCache = std::collections::VecDeque<(
    [u8; 32],
    Option<RoomOperationId>,
    super::checkpoint::CheckpointDigest,
)>;

/// Every stored record, indexed.
/// What an acceptance's logical-link class rests on: the class of the link
/// its offer hands on, or that link itself when it is no acceptance (the
/// genesis).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum LinkBase {
    Raw(NodeId),
    Class(usize),
}

/// The domain of a logical-link class's content key.
const LINK_CLASS_CONTEXT: &str = "iroh-hub governance logical link class v1";

/// The logical-link classes of the present ownership acceptances (ADR 0063
/// R1): one account's acceptances of offers handing on any member of one
/// class, or of one raw link. A class only grows as acceptances become
/// present; a removal or renumbering builds them all again.
#[derive(Debug, Default)]
struct LinkClasses {
    class_of: BTreeMap<NodeId, usize>,
    /// Each class's members, ascending.
    members: Vec<Vec<NodeId>>,
    /// Whether each class rests on a whole chain down to a raw link: one of
    /// an acceptance whose offer or link is missing, or that rests on such a
    /// class, stays that acceptance alone, as the walk finds it.
    whole: Vec<bool>,
    /// Each class's content key: the hash of its author and its base's key
    /// (a raw link's id), or of its lone acceptance's id. Renumbering and
    /// rebuilding keep it, so a judgment's read of the class stays valid.
    keys: Vec<[u8; 32]>,
    by_key: BTreeMap<(AccountId, LinkBase), usize>,
}

impl LinkClasses {
    /// Puts `acceptance` of `author` in the class over `base`, or in one of
    /// its own when it has none.
    fn insert(
        &mut self,
        acceptance: NodeId,
        author: AccountId,
        base: Option<(LinkBase, RoomOperationId)>,
        acceptance_id: RoomOperationId,
    ) {
        let class = match base.and_then(|(base, _)| self.by_key.get(&(author, base)).copied()) {
            Some(class) => class,
            None => {
                let class = self.members.len();
                let mut hasher = blake3::Hasher::new_derive_key(LINK_CLASS_CONTEXT);
                match base {
                    Some((LinkBase::Class(base), _)) => {
                        hasher.update(&[1]);
                        hasher.update(author.as_bytes());
                        hasher.update(&self.keys[base]);
                    }
                    Some((LinkBase::Raw(_), link)) => {
                        hasher.update(&[2]);
                        hasher.update(author.as_bytes());
                        hasher.update(link.as_bytes());
                    }
                    None => {
                        hasher.update(&[3]);
                        hasher.update(acceptance_id.as_bytes());
                    }
                }
                self.keys.push(*hasher.finalize().as_bytes());
                let base = base.map(|(base, _)| base);
                self.members.push(Vec::new());
                self.whole.push(base.is_some());
                if let Some(base) = base {
                    self.by_key.insert((author, base), class);
                }
                class
            }
        };
        let members = &mut self.members[class];
        if let Err(at) = members.binary_search(&acceptance) {
            members.insert(at, acceptance);
        }
        self.class_of.insert(acceptance, class);
    }
}

/// Hostile audit review of land/c2 (B1.3): the bucket a channel creation counts in: its author
/// device (account, device, generation) and the highest sequence of that device's own Space
/// chain its anchor holds (0 for none), present or pruned to a stub, so a full holder and one
/// past a checkpoint key it alike. At most [`hub_core::limits::ROOM_CHANNEL_CREATION_BURST`]
/// creations of a bucket, by (signed time, id), have effect, the Space owner's aside: a spread
/// dated back over one old anchor stays in one bucket, while an honest device about to fill
/// its bucket first signs a `CREATION_BUCKET_OPENED` record of its own Space chain, so its next
/// creations open a new one.
pub(super) type CreationBucket = (AccountId, DeviceId, u32, u64);

/// A channel creation's author device: (account, device, generation).
pub(super) type CreationDevice = (AccountId, DeviceId, u32);

/// The most answers [`Graph::reaches_memo`] keeps before it starts over.
const REACH_MEMO_ENTRIES: usize = 1 << 20;

#[derive(Default)]
pub(super) struct Graph {
    pub(super) member_chains: MemberChains,
    /// Checkpoint digests by the root of the records they cover and the
    /// previous checkpoint the stub delta subtracts, the most recent first
    /// (verified-6 H3): a checkpoint covering a frontier already digested --
    /// its author's own draft, a concurrent one -- replays nothing again.
    pub(super) checkpoint_digests: Mutex<CheckpointDigestCache>,
    /// The one nested evaluator the last digest left for the next checkpoint
    /// of its scope to extend (P-SPACE-CHECKPOINTS N6): one copy of the
    /// covered governance, extended in place instead of replayed. Dropped by
    /// [`Graph::remove`] and when it goes 60 s without a digest. Keyed by
    /// operation id, so a compaction does not matter.
    pub(super) last_digest: Mutex<Option<Box<super::checkpoint::KeptDigest>>>,
    /// The live evaluator's state, when it is current for the whole graph:
    /// what a checkpoint covering every present record of its scope commits
    /// to, without a nested replay (B6/B7). `live_state_ready` is false while
    /// a record is future-dated or deferred, a member is removed, or the
    /// clock moves. `present_revision` counts every record that became
    /// present or left; a live digest must add exactly the checkpoint it is
    /// for to the revision its snapshot was taken at.
    pub(super) live_state: Option<Arc<super::GovernanceState>>,
    pub(super) live_state_ready: bool,
    pub(super) live_state_revision: u64,
    pub(super) present_revision: u64,
    /// Each scope's last measured checkpoint coverage: its covered set as one
    /// bit per record number, with its per-chain tops, counts and checkpoint
    /// list. Dropped by [`Graph::remove`] and [`Graph::compact`], whose record
    /// numbers change; a full walk replaces it.
    pub(super) kept_coverage: Mutex<BTreeMap<Option<RoomChannelId>, KeptCoverage>>,
    /// Every non-restored checkpoint frontier derived lazily, so a trim skips
    /// its scan while no more than [`KEPT_CHECKPOINT_FRONTIERS`] exist.
    pub(super) checkpoint_frontiers_derived: std::sync::atomic::AtomicUsize,
    /// The nodes holding a non-restored derived frontier, so a trim visits
    /// only them instead of every stored record (A4).
    pub(super) checkpoint_frontier_index: Mutex<BTreeSet<NodeId>>,
    /// [`Self::reaches_memo`]'s answers, by the record asked about, then the
    /// record asked from: a fact of the causal graph, so each record is
    /// walked at most once per target. Cleared when a record leaves.
    pub(super) reach_memo: Mutex<BTreeMap<NodeId, BTreeMap<NodeId, bool>>>,
    /// Each node's last read of its derived frontier, so a trim keeps what
    /// this batch is still reading (A5).
    pub(super) checkpoint_frontier_uses: Mutex<BTreeMap<NodeId, u64>>,
    pub(super) checkpoint_frontier_clock: std::sync::atomic::AtomicU64,
    /// Nodes a trim visited (the index, or every record for the scan), for
    /// the A4 measurement.
    #[cfg(test)]
    pub(super) trim_visited: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) ancestry_walk_visits: std::sync::atomic::AtomicU64,
    /// Every ancestry visit by the make-present step or derived-frontier,
    /// self-denial, incarnation or coverage walk that made it, for the A3
    /// measurement.
    #[cfg(test)]
    pub(super) ancestry_visits_by_site: Mutex<BTreeMap<&'static str, u64>>,
    /// The nanoseconds of each `make_present` step, for the A3 measurement.
    #[cfg(test)]
    pub(super) make_present_nanos_by_step: Mutex<BTreeMap<&'static str, u64>>,
    /// Newest-loss lists shared with a parent, and lists merged instead, for
    /// the A3 measurement.
    #[cfg(test)]
    pub(super) newest_loss_shares: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) newest_loss_merges: std::sync::atomic::AtomicU64,
    /// Every judgment of a record, for tests that bound the work a batch
    /// costs.
    #[cfg(test)]
    pub(super) judgments: std::sync::atomic::AtomicU64,
    /// Every walk of the ownership chain, for the round 9 growth test.
    #[cfg(test)]
    pub(super) ownership_chain_walks: std::sync::atomic::AtomicU64,
    /// Every causal test of one record against another
    /// ([`super::subject::dominates`]), for the same tests.
    #[cfg(test)]
    pub(super) causal_tests: std::sync::atomic::AtomicU64,
    /// Every causal test that had to walk the causal past instead
    /// ([`Self::in_past`]), for the scale measurements.
    #[cfg(test)]
    pub(super) causal_fallbacks: std::sync::atomic::AtomicU64,
    /// Every checkpoint this evaluator's latest-checkpoint rule looked at
    /// across all checkpoint judgments, for the scale measurements.
    #[cfg(test)]
    pub(super) checkpoint_subject_scans: std::sync::atomic::AtomicU64,
    /// Every full past `coverage_of` walked, for the scale measurements.
    #[cfg(test)]
    pub(super) coverage_walks: std::sync::atomic::AtomicU64,
    /// Every record and stub those walks visited, for the scale measurements.
    #[cfg(test)]
    pub(super) coverage_walk_visits: std::sync::atomic::AtomicU64,
    /// The nanoseconds those walks took, for the scale measurements.
    #[cfg(test)]
    pub(super) coverage_nanos: std::sync::atomic::AtomicU64,
    /// Every checkpoint coverage measured from the kept set, the records its
    /// delta walk visited and the nanoseconds it took, for the scale
    /// measurements.
    #[cfg(test)]
    pub(super) incremental_coverage_walks: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) incremental_coverage_visits: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) incremental_coverage_nanos: std::sync::atomic::AtomicU64,
    /// Every checkpoint frontier built from a kept one, and the nanoseconds
    /// all frontier builds on the incremental coverage path took.
    #[cfg(test)]
    pub(super) incremental_frontier_extensions: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) incremental_frontier_nanos: std::sync::atomic::AtomicU64,
    /// The nanoseconds `checkpoints_seen` took, for the scale measurements.
    #[cfg(test)]
    pub(super) checkpoints_seen_nanos: std::sync::atomic::AtomicU64,
    /// The nanoseconds `unresolved_stub` took, and its covered walk and
    /// judged-from walk parts, for the scale measurements.
    #[cfg(test)]
    pub(super) stub_check_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) stub_covered_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) stub_judged_nanos: std::sync::atomic::AtomicU64,
    /// The nanoseconds every `Ctx::judge` took, all records and every
    /// re-judgment, for the scale measurements.
    #[cfg(test)]
    pub(super) judgment_nanos: std::sync::atomic::AtomicU64,
    /// Every judgment by its action kind, its count and nanoseconds, for the
    /// per-kind table of the A3 measurement.
    #[cfg(test)]
    pub(super) judgments_by_kind: Mutex<BTreeMap<&'static str, (u64, u64)>>,
    /// The checkpoint, invite and cut-refresh parts of those judgments.
    #[cfg(test)]
    pub(super) checkpoint_judgment_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) invite_judgment_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) cut_refresh_nanos: std::sync::atomic::AtomicU64,
    /// The nanoseconds `Graph::settle` and the checkpoint-frontier trim took,
    /// with the settle split into its check and make-present halves and the
    /// loss-frontier build, for the scale measurements.
    #[cfg(test)]
    pub(super) settle_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) settle_check_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) settle_present_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) settle_frontier_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) settle_checks: std::sync::atomic::AtomicU64,
    /// The nanoseconds `derive_self_denials_seen` took in `make_present`,
    /// for the A3 measurement.
    #[cfg(test)]
    pub(super) self_denial_nanos: std::sync::atomic::AtomicU64,
    /// Every loss frontier build, the records its base walk visited, the
    /// bases it found, and the full walks it fell back to, for the scale
    /// measurements.
    #[cfg(test)]
    pub(super) loss_frontier_builds: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) loss_frontier_visits: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) loss_frontier_bases: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) loss_frontier_full_walks: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) trim_nanos: std::sync::atomic::AtomicU64,
    /// The nanoseconds an insert spent bringing the kept state up to date
    /// around a checkpoint, and propagating, for the P1 profile.
    #[cfg(test)]
    pub(super) insert_state_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) propagate_nanos: std::sync::atomic::AtomicU64,
    /// The nanoseconds an insert spent storing its records, and marking what
    /// they change (dependents, memo invalidation, the cut graph).
    #[cfg(test)]
    pub(super) store_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) mark_nanos: std::sync::atomic::AtomicU64,
    /// Every causal-past visit `reaches` made from `checkpoints_seen`, for
    /// the scale measurements.
    #[cfg(test)]
    pub(super) checkpoint_reaches_visits: std::sync::atomic::AtomicU64,
    /// Every checkpoint digest recomputed (`checkpoint::verify`), for the
    /// scale measurements.
    #[cfg(test)]
    pub(super) digest_replays: std::sync::atomic::AtomicU64,
    /// The nanoseconds those replays took, and their split for the scale
    /// measurements: frontier derivation, the nested insert, the nested
    /// evaluator's own coverage walks, `current_state`, row encoding, the
    /// state commit, `stubs()` and the stub commit.
    #[cfg(test)]
    pub(super) digest_replay_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) digest_frontier_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) digest_extension_insert_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) digest_replay_insert_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) digest_nested_coverage_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) digest_current_state_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) digest_row_encode_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) digest_state_commit_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) digest_stubs_nanos: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) digest_stub_commit_nanos: std::sync::atomic::AtomicU64,
    /// Every nested evaluator a digest built from scratch, for the scale
    /// measurements.
    #[cfg(test)]
    pub(super) digest_fresh_builds: std::sync::atomic::AtomicU64,
    /// Every digest taken from the live state instead of a nested evaluator,
    /// and the nanoseconds those took, for the scale measurements.
    #[cfg(test)]
    pub(super) live_digest_uses: std::sync::atomic::AtomicU64,
    /// Every authoring digest replayed from scratch, for the B6 measurement.
    #[cfg(test)]
    pub(super) authoring_fresh_builds: std::sync::atomic::AtomicU64,
    /// Every digest that extended the kept evaluator instead of replaying,
    /// and the records those extensions inserted, for the scale measurements.
    #[cfg(test)]
    pub(super) digest_extensions: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    pub(super) digest_extended_records: std::sync::atomic::AtomicU64,
    /// The records every digest replay from scratch inserted, for the GOV-07
    /// cost measurement.
    #[cfg(test)]
    pub(super) digest_replayed_records: std::sync::atomic::AtomicU64,
    /// How many records of checkpoint replay this graph may still run (ADR
    /// 0068): every stored record adds
    /// [`super::checkpoint::CHECKPOINT_REPLAY_CREDIT_PER_RECORD`], every
    /// replay from scratch spends its covered records.
    pub(super) replay_credit: std::sync::atomic::AtomicU64,
    pub(super) nodes: Vec<Node>,
    pub(super) by_id: BTreeMap<RoomOperationId, NodeId>,
    /// Bumped whenever records leave or are renumbered. A cache keyed by the
    /// `NodeId`s of an earlier shape must drop its entries: the same number
    /// then names a different record, even when the node and id counts return
    /// to what they were.
    pub(super) shape: u64,
    pub(super) chains: Vec<Chain>,
    /// Every present Space record no present Space record has as a causal
    /// parent or previous operation: the heads a channel checkpoint's Space
    /// anchors must all name (see [`Graph::space_anchor_covers_present`]).
    pub(super) space_heads: BTreeSet<NodeId>,
    /// Each channel to its present heads, as `space_heads` for the Space: the
    /// records a checkpoint written now names as its parents.
    pub(super) channel_heads: BTreeMap<RoomChannelId, BTreeSet<NodeId>>,
    chain_by_ref: BTreeMap<ChainRef, usize>,
    /// Each record id to the stored records waiting for it to be present.
    waiting: BTreeMap<RoomOperationId, Vec<NodeId>>,
    /// Each record id to every stored record naming it: as a parent, in its
    /// header or in its action.
    pub(super) namers: BTreeMap<RoomOperationId, Vec<NodeId>>,
    /// Each ownership link to the offers handing it on (ADR 0063 OWN-4).
    pub(super) offers_by_link: BTreeMap<RoomOperationId, Vec<NodeId>>,
    /// Each ownership offer to its acceptances.
    pub(super) acceptances_by_offer: BTreeMap<RoomOperationId, Vec<NodeId>>,
    /// Each ownership offer to its closes.
    pub(super) closes_by_offer: BTreeMap<RoomOperationId, Vec<NodeId>>,
    /// Each device chain's stored replaceable records by sequence: what a
    /// checkpoint newly covers there (round 8, W1b).
    pub(super) replaceable_by_chain: BTreeMap<usize, BTreeMap<u64, Vec<NodeId>>>,
    /// Each subject's stored writers of a kind a checkpoint never prunes: the
    /// dominators a stub delta weighs beside the unpruned replaceable ones.
    pub(super) kept_writers: BTreeMap<SubjectId, Vec<NodeId>>,
    /// Each present ownership acceptance's logical link (ADR 0063 R1), kept
    /// as it becomes present, so a judgment reads its group at once rather
    /// than walking every handover down to the genesis (round 8, own4).
    link_classes: LinkClasses,
    /// Each subject incarnation's self-losses (OWN-7): its own leaves and
    /// cutoffs naming one, by (kind, subject, incarnation, scope).
    pub(super) self_losses_by_key:
        BTreeMap<(u8, AccountId, RoomOperationId, RoomScopeId), Vec<NodeId>>,
    /// Each subject's denials authored by another account (ADR 0063 F1).
    pub(super) foreign_denials: BTreeMap<AccountId, Vec<NodeId>>,
    /// Each subject and device chain to the stored denials of the subject
    /// on that chain, ascending by sequence (round 10): what a join reads
    /// for the denials its invite had not seen.
    denials_by_chain: BTreeMap<(AccountId, usize), Vec<NodeId>>,
    /// Each subject to its stored bans (round 10).
    bans_of: BTreeMap<AccountId, Vec<NodeId>>,
    /// Each incarnation id to the stored denials naming it (round 11).
    denials_naming: BTreeMap<RoomOperationId, Vec<NodeId>>,
    /// Each account to its present Space acceptances, by depth (round 11):
    /// what a rejoin reads for the incarnations deeper than every denial it
    /// had seen.
    acceptances_by_depth: BTreeMap<AccountId, BTreeSet<(u32, NodeId)>>,
    /// Each account to its own denials: what a record's self-denial list is
    /// filtered from by its author, instead of carrying every author's list
    /// (A3).
    pub(super) self_denials_by_author: BTreeMap<AccountId, Vec<NodeId>>,
    /// Each account and device chain to the present records of that chain
    /// founding or denying one of the account's incarnations: the chains a
    /// loss's reduced frontier keeps (P1), read per chain of the frontier so
    /// an account's many devices cost no loss a scan of them all (round 8,
    /// OWN-7).
    pub(super) incarnation_records: BTreeMap<(AccountId, usize), Vec<NodeId>>,
    /// Each bucket to its present records, in arrival order.
    buckets: BTreeMap<Watch, Vec<NodeId>>,
    /// Never-brick SP-1: every present channel creation, by author device (account, device,
    /// generation), ordered by (signed time, operation id).
    pub(super) channel_creations: BTreeMap<CreationDevice, BTreeSet<(u64, RoomOperationId)>>,
    /// Hostile audit review of land/c2 (B1.3): every present channel creation by its bucket
    /// ([`CreationBucket`]), ordered by (signed time, operation id).
    pub(super) creation_buckets: BTreeMap<CreationBucket, BTreeSet<(u64, RoomOperationId)>>,
    /// Each present channel creation's bucket.
    pub(super) creation_bucket: BTreeMap<NodeId, CreationBucket>,
    /// Each present channel creation's floor: the newest signed time of its device's own Space
    /// records its anchor holds ([`Graph::own_space_held`]), read once as it arrives.
    pub(super) creation_floor: BTreeMap<NodeId, (usize, u64)>,
    /// Whether this graph is a checkpoint's recomputation: the checkpoints it
    /// holds are judged without recomputing their own (P-SPACE-CHECKPOINTS).
    pub(super) nested: bool,
    /// Frontiers and checkpoint digests derived before, by record, taken by
    /// the record as it is stored or becomes present (SC2).
    pub(super) seeded_frontiers: BTreeMap<RoomOperationId, Frontier>,
    pub(super) seeded_digests: BTreeMap<RoomOperationId, CheckpointDigest>,
    /// The stubs standing in for records pruned below a final checkpoint
    /// (P-SPACE-CHECKPOINTS SC4b), by the pruned record's id.
    pub(super) stubs: BTreeMap<RoomOperationId, Stub>,
    /// ROOM-D01: each epoch a stub stands for, by its line and epoch id, to
    /// the stub's operation id and epoch number. A successor can then be
    /// judged when the announcement itself is pruned.
    pub(super) stub_epochs: BTreeMap<(RoomChannelId, ChannelKeyEpochId), (RoomOperationId, u32)>,
    /// Each present record that reaches a stub to the lowest stub id its
    /// parents and named records reach (see [`Graph::derive_stub_reach`]):
    /// what [`super::checkpoint::unresolved_stub`] reads instead of walking.
    /// Empty while no stub is stored, and never built by a nested evaluator.
    pub(super) stub_reach: BTreeMap<RoomOperationId, RoomOperationId>,
    /// Each governance scope -- the Space's (`None`) or a channel's -- to how
    /// many present records it holds and how many bytes of bodies: what says
    /// whether a checkpoint is due, kept as records come and go.
    pub(super) totals: BTreeMap<Option<RoomChannelId>, (u64, u64)>,
    /// Scope-local authoring guard until stub-inclusive digest equivalence is complete.
    pub(super) stub_counts: BTreeMap<Option<RoomChannelId>, u64>,
}

impl Graph {
    pub(super) fn get(&self, operation_id: RoomOperationId) -> Option<NodeId> {
        self.by_id.get(&operation_id).copied()
    }

    /// The raw link of the offer `offer`: the record its `authority[0]`
    /// names, once present.
    pub(super) fn offer_link(&self, offer: NodeId) -> Option<NodeId> {
        let first = self.nodes[offer].header.authority.as_slice().first()?;
        self.get(*first)
            .filter(|link| self.nodes[*link].is_present())
    }

    /// One account's acceptances of one logical link (ADR 0063 R1): the
    /// kept class of a present acceptance, else [`Graph::link_group_walk`].
    pub(super) fn link_group(&self, node: NodeId) -> Vec<NodeId> {
        match self.indexed_link_group(node) {
            Some(members) => members.to_vec(),
            None => self.link_group_walk(node),
        }
    }

    /// The kept logical-link class of `node`, when it is a present
    /// ownership acceptance the index holds: its members, ascending.
    pub(super) fn indexed_link_group(&self, node: NodeId) -> Option<&[NodeId]> {
        #[cfg(test)]
        if !LINK_CLASS_INDEX.with(std::cell::Cell::get) {
            return None;
        }
        let class = *self.link_classes.class_of.get(&node)?;
        Some(&self.link_classes.members[class])
    }

    /// One account's acceptances of one logical link, walked: up the
    /// acceptance chain without recursion until an offer or raw link is
    /// missing, the record is not an acceptance, or the index holds the
    /// record's class, then resolved top down. Every present acceptance of
    /// the same author whose offer names a member of the parent group joins
    /// this group. With `use_index` false it walks down to the genesis: the
    /// oracle the kept classes are checked against.
    pub(super) fn link_group_walk(&self, node: NodeId) -> Vec<NodeId> {
        self.link_group_walked(node, true)
    }

    fn link_group_walked(&self, node: NodeId, use_index: bool) -> Vec<NodeId> {
        let mut chain = Vec::new();
        let mut current = node;
        let mut seen = BTreeSet::new();
        let mut group = loop {
            if !seen.insert(current) {
                return vec![node];
            }
            if use_index
                && current != node
                && let Some(members) = self.indexed_link_group(current)
            {
                break members.iter().copied().collect::<BTreeSet<NodeId>>();
            }
            if !matches!(
                self.nodes[current].action,
                DecodedRoomScopedControlAction::OwnershipAccepted(_)
            ) {
                break BTreeSet::new();
            }
            let Some((offer, _)) = super::cuts::accepted_offer(self, current) else {
                return vec![node];
            };
            if !self.nodes[offer].is_present() {
                return vec![node];
            }
            let Some(link) = self.offer_link(offer) else {
                return vec![node];
            };
            chain.push(current);
            current = link;
        };
        if group.is_empty() {
            group.insert(current);
        }
        for acceptance in chain.into_iter().rev() {
            let author = self.nodes[acceptance].author();
            let mut members = BTreeSet::from([acceptance]);
            for link in &group {
                let Some(offers) = self.offers_by_link.get(&self.nodes[*link].id()) else {
                    continue;
                };
                for offer in offers {
                    if !self.nodes[*offer].is_present() {
                        continue;
                    }
                    let Some(acceptances) = self.acceptances_by_offer.get(&self.nodes[*offer].id())
                    else {
                        continue;
                    };
                    for other in acceptances {
                        if self.nodes[*other].is_present() && self.nodes[*other].author() == author
                        {
                            members.insert(*other);
                        }
                    }
                }
            }
            group = members;
        }
        group.into_iter().collect()
    }

    /// The key of a self-loss (OWN-7): one subject's leave of itself, or one
    /// of its cutoffs naming that same leave.
    pub(super) fn self_loss_key(
        &self,
        node: NodeId,
    ) -> Option<(u8, AccountId, RoomOperationId, RoomScopeId)> {
        let record = &self.nodes[node];
        let author = record.author();
        let scope = record.scope_id;
        match &record.action {
            DecodedRoomScopedControlAction::Denial(denial)
                if denial.kind
                    == hub_core::room_scoped_control::RoomScopedDenialKind::MEMBER_LEFT
                    && denial.subject_account_id == author =>
            {
                denial
                    .grant_operation_id
                    .map(|incarnation| (0, author, incarnation, scope))
            }
            _ => None,
        }
    }

    /// Every stored denial of `account`, by the device chain it stands on,
    /// each chain's ascending by sequence (round 10).
    pub(super) fn denials_by_chain(
        &self,
        account: AccountId,
    ) -> impl Iterator<Item = (usize, &[NodeId])> + '_ {
        self.denials_by_chain
            .range((account, 0)..=(account, usize::MAX))
            .map(|((_, chain), nodes)| (*chain, nodes.as_slice()))
    }

    /// Every stored denial naming `incarnation` (round 11).
    pub(super) fn denials_naming(&self, incarnation: RoomOperationId) -> &[NodeId] {
        self.denials_naming
            .get(&incarnation)
            .map_or(&[], Vec::as_slice)
    }

    /// `account`'s present Space acceptances with a depth in `depths`, by
    /// depth (round 11).
    pub(super) fn acceptances_by_depth(
        &self,
        account: AccountId,
        depths: impl std::ops::RangeBounds<u32>,
    ) -> impl Iterator<Item = NodeId> + '_ {
        use std::ops::Bound;
        let start = match depths.start_bound() {
            Bound::Included(depth) => Bound::Included((*depth, 0)),
            Bound::Excluded(depth) => Bound::Excluded((*depth, usize::MAX)),
            Bound::Unbounded => Bound::Unbounded,
        };
        let end = match depths.end_bound() {
            Bound::Included(depth) => Bound::Included((*depth, usize::MAX)),
            Bound::Excluded(depth) => Bound::Excluded((*depth, 0)),
            Bound::Unbounded => Bound::Unbounded,
        };
        self.acceptances_by_depth
            .get(&account)
            .into_iter()
            .flat_map(move |nodes| nodes.range((start, end)).map(|(_, node)| *node))
    }

    /// Every stored ban of `account` (round 10).
    pub(super) fn bans_of(&self, account: AccountId) -> &[NodeId] {
        self.bans_of.get(&account).map_or(&[], Vec::as_slice)
    }

    /// Every stored denial of `account` signed by another account.
    pub(super) fn foreign_denials(&self, account: AccountId) -> &[NodeId] {
        self.foreign_denials
            .get(&account)
            .map_or(&[], Vec::as_slice)
    }

    /// A bucket's present records.
    pub(super) fn bucket(&self, watch: Watch) -> &[NodeId] {
        self.buckets.get(&watch).map_or(&[], Vec::as_slice)
    }

    /// CLK-1: the newest record of `chain`, present or stubbed, signed at or
    /// before `at_most_ms`: its sequence, id and signed time; of two at one
    /// sequence, the greater id. Reads the chain's records and every stub, so
    /// only an author resuming below a record dated far ahead asks.
    pub(super) fn chain_newest_within(
        &self,
        chain: &ChainRef,
        at_most_ms: u64,
    ) -> Option<(u64, RoomOperationId, u64)> {
        let index = *self.chain_by_ref.get(chain)?;
        let present = self.chains[index]
            .nodes
            .iter()
            .map(|node| &self.nodes[*node])
            .filter(|node| node.is_present())
            .map(|node| (node.seq(), node.id(), node.body().created_at_ms));
        let stubbed = self
            .stubs
            .iter()
            .filter(|(_, stub)| stub.chain == index)
            .map(|(id, stub)| (stub.seq, *id, stub.created_at_ms));
        present
            .chain(stubbed)
            .filter(|(_, _, signed_at)| *signed_at <= at_most_ms)
            .max_by_key(|(seq, id, _)| (*seq, *id))
    }

    /// The device chain of the channel record `node`'s author in its Space scope, if held.
    fn own_space_chain(&self, node: NodeId) -> Option<usize> {
        let record = &self.nodes[node];
        let head = record.anchor_heads().find_map(|head| {
            self.get(head)
                .map(|head| self.nodes[head].body().scope)
                .or_else(|| self.stubs.get(&head).map(|stub| *self.stub_scope(stub)))
        })?;
        let body = record.body();
        let chain_ref = hub_core::room_scoped_governance::derive_room_scoped_chain_ref(
            &hub_core::room_scoped_governance::RoomScopedChainRefIdBody {
                version: hub_core::wire::WireVersion::new(),
                scope: head,
                account_id: body.author_account_id,
                device_id: body.author_device_id,
                device_generation: body.author_device_generation,
            },
        )
        .ok()?;
        self.chain_index(&chain_ref)
    }

    /// The highest record of `node`'s author device's own Space chain that `node`'s anchor
    /// holds, present or pruned to a stub, read off each anchor head and its causal frontier's
    /// top on that chain, and the newest signed time of that chain's records up to it: the
    /// same on a full holder and one past a checkpoint (review MAJOR 4). Read once per creation
    /// as it arrives ([`Graph::creation_bucket`], [`Graph::creation_floor`]).
    pub(super) fn own_space_held(&self, node: NodeId) -> Option<(usize, u64, u64)> {
        let index = self.own_space_chain(node)?;
        let chain_ref = self.chains[index].chain_ref;
        let mut top: Option<(u64, RoomOperationId)> = None;
        let mut note = |seq: u64, id: RoomOperationId| {
            if top.is_none_or(|held| (seq, id) > held) {
                top = Some((seq, id));
            }
        };
        for head in self.nodes[node].anchor_heads() {
            match self.get(head) {
                Some(head) => {
                    let record = &self.nodes[head];
                    if record.chain == index {
                        note(record.seq(), record.id());
                    }
                    let frontier = self.past_frontier(head);
                    for (seq, id) in frontier.stubbed.get(&index).into_iter().flatten() {
                        note(*seq, *id);
                    }
                    for maximal in frontier.maxima.get(&index).into_iter().flatten() {
                        let maximal = &self.nodes[*maximal];
                        note(maximal.seq(), maximal.id());
                    }
                }
                None => {
                    if let Some(stub) = self.stubs.get(&head) {
                        if stub.chain == index {
                            note(stub.seq, head);
                        }
                        for (chain, seq, id) in &stub.frontier {
                            if *chain == chain_ref {
                                note(*seq, *id);
                            }
                        }
                    }
                }
            }
        }
        let (top, _) = top?;
        // Every record of the chain up to the top is held on a linear chain; a forked one
        // (only a hostile device forks) is read the same way, so every holder agrees.
        let chain = &self.chains[index];
        let present = chain
            .nodes
            .iter()
            .map(|own| &self.nodes[*own])
            .filter(|own| own.seq() <= top)
            .map(|own| own.body().created_at_ms);
        let stubbed = chain.stub_signed.range(..=top).map(|(_, signed)| *signed);
        Some((index, top, present.chain(stubbed).max().unwrap_or(0)))
    }

    /// Re-review of fix/security-fixes (B1.3): the creation bucket a creation whose own
    /// Space-chain record is `held` on the chain `chain` counts in, as a range of the static
    /// keys `[start, end)`: `start` is the highest record of that chain at or below `held` that
    /// `effective` takes (a stub counts: only admitted records are pruned), 0 for none, and
    /// `end` the next such record above it. A record the chain signed that has no effect -- a
    /// bucket record a loss stripped -- never opens a bucket.
    pub(super) fn effective_bucket(
        &self,
        chain: usize,
        held: u64,
        effective: impl Fn(NodeId) -> bool,
    ) -> (u64, u64) {
        let chain = &self.chains[chain];
        let opening = chain
            .nodes
            .iter()
            .filter(|own| effective(**own) && self.bucket_witnessed(**own))
            .map(|own| self.nodes[*own].seq())
            .chain(chain.stub_opening.iter().copied());
        let mut start = 0;
        let mut above = Vec::new();
        for seq in opening {
            if seq <= held {
                start = start.max(seq);
            } else {
                above.push(seq);
            }
        }
        let end = above
            .into_iter()
            .filter(|seq| *seq > start)
            .min()
            .unwrap_or(u64::MAX);
        (start, end)
    }

    /// GOV-05: whether the present record `node`, of its device's own Space chain, saw a
    /// record of another account that its own previous record had not: some other account's
    /// chain stands higher in `node`'s causal past than in its previous record's (or that one
    /// holds none of it). Only such a record opens a creation bucket, so a quiet Space allows
    /// one burst per sign of anyone else's activity, never one per hour the device dates its
    /// own records back over. Structural (the two causal pasts), so every holder, full or
    /// past a checkpoint, agrees; a pruned record's stub keeps the answer.
    pub(super) fn bucket_witnessed(&self, node: NodeId) -> bool {
        *self.nodes[node]
            .bucket_witness
            .get_or_init(|| self.derive_bucket_witness(node))
    }

    fn derive_bucket_witness(&self, node: NodeId) -> bool {
        let record = &self.nodes[node];
        let account = self.chains[record.chain].account;
        let tops = self.frontier_tops(&self.causal_frontier(node));
        let previous: BTreeMap<ChainRef, u64> = match record.body().previous_operation_id {
            None => BTreeMap::new(),
            Some(previous) => match self.get(previous) {
                Some(previous) if self.nodes[previous].is_present() => self
                    .frontier_tops(&self.causal_frontier(previous))
                    .into_iter()
                    .map(|(chain, (seq, _))| (self.chains[chain].chain_ref, seq))
                    .collect(),
                _ => self
                    .stubs
                    .get(&previous)
                    .map_or_else(BTreeMap::new, |stub| {
                        stub.frontier
                            .iter()
                            .map(|(chain, seq, _)| (*chain, *seq))
                            .collect()
                    }),
            },
        };
        tops.iter().any(|(chain, (seq, _))| {
            let chain = &self.chains[*chain];
            chain.account != account && previous.get(&chain.chain_ref).is_none_or(|held| held < seq)
        })
    }

    /// GOV-05: whether a record of the Space chain `chain` (of `account`) signed now, over
    /// every record this graph holds, would open a creation bucket: some other account's chain
    /// of its scope stands higher here than in the causal past of the chain's newest record.
    pub(super) fn bucket_would_open(&self, chain: &ChainRef, account: AccountId) -> bool {
        let index = self.chain_by_ref.get(chain).copied();
        let scope = index.map(|index| self.chains[index].scope);
        // The newest own record's past, read as its stub keeps it or derived.
        let mut seen: BTreeMap<ChainRef, u64> = BTreeMap::new();
        if let Some(index) = index {
            let own = &self.chains[index];
            let newest_present = own
                .nodes
                .iter()
                .copied()
                .filter(|node| self.nodes[*node].is_present())
                .max_by_key(|node| (self.nodes[*node].seq(), self.nodes[*node].id()));
            let newest_stub = self
                .stubs
                .iter()
                .filter(|(_, stub)| stub.chain == index)
                .max_by_key(|(id, stub)| (stub.seq, **id));
            match (newest_present, newest_stub) {
                (Some(node), stub)
                    if stub.is_none_or(|(_, stub)| stub.seq <= self.nodes[node].seq()) =>
                {
                    for (other, (seq, _)) in self.frontier_tops(&self.causal_frontier(node)) {
                        seen.insert(self.chains[other].chain_ref, seq);
                    }
                }
                (_, Some((_, stub))) => {
                    for (other, seq, _) in &stub.frontier {
                        seen.insert(*other, *seq);
                    }
                }
                _ => {}
            }
        }
        self.chains.iter().any(|other| {
            other.account != account
                && scope.is_none_or(|scope| other.scope == scope)
                && self.chain_top(&other.chain_ref).is_some_and(|(top, _)| {
                    seen.get(&other.chain_ref).is_none_or(|held| *held < top)
                })
        })
    }

    /// The static creation buckets of `device` keyed in `[start, end)`.
    pub(super) fn creations_in(
        &self,
        device: CreationDevice,
        (start, end): (u64, u64),
    ) -> impl Iterator<Item = &BTreeSet<(u64, RoomOperationId)>> + '_ {
        let (account, id, generation) = device;
        self.creation_buckets
            .range((account, id, generation, start)..(account, id, generation, end))
            .map(|(_, creations)| creations)
    }

    /// The effective bucket range of the present creation `node` by the verdicts this graph
    /// holds now (what a creation's arrival wakes; the rule reads the verdicts itself).
    fn creation_range(&self, node: NodeId) -> Option<(CreationDevice, (u64, u64))> {
        let (account, device, generation, held) = *self.creation_bucket.get(&node)?;
        let range = match self.creation_floor.get(&node) {
            Some((chain, _)) => self.effective_bucket(*chain, held, |own| {
                self.nodes[own].verdict == GovernanceVerdict::Effective
            }),
            None => (0, u64::MAX),
        };
        Some(((account, device, generation), range))
    }

    /// B1.3: the highest sequence of the device chain `chain`, present or stubbed, and the
    /// newest signed time of its records and stubs: what a channel creation of that device,
    /// anchored on everything it signed, counts under.
    pub(super) fn chain_top(&self, chain: &ChainRef) -> Option<(u64, u64)> {
        let chain = &self.chains[*self.chain_by_ref.get(chain)?];
        let present = chain.nodes.iter().map(|node| {
            (
                self.nodes[*node].seq(),
                self.nodes[*node].body().created_at_ms,
            )
        });
        let stubbed = chain
            .stub_signed
            .iter()
            .map(|(seq, signed)| (*seq, *signed));
        present
            .chain(stubbed)
            .fold(None, |top: Option<(u64, u64)>, (seq, signed)| {
                Some(top.map_or((seq, signed), |(top, newest)| {
                    (top.max(seq), newest.max(signed))
                }))
            })
    }

    /// Whether the chain `chain` holds two records or stubs at one sequence.
    pub(super) fn chain_forked(&self, chain: &ChainRef) -> bool {
        self.chain_by_ref
            .get(chain)
            .is_some_and(|index| self.chains[*index].forked)
    }

    /// The chain `operation` belongs to, once one of its records is stored.
    pub(super) fn chain_of(&self, operation: &SignedRoomScopedOperation) -> Option<usize> {
        let chain_ref = chain_ref(&operation.unsigned.id_body)?;
        self.chain_by_ref.get(&chain_ref).copied()
    }

    /// The scope the stub `stub` stands in (ROOM-D01: an anchor head may be
    /// pruned, and its scope still decides whether it can witness a loss).
    pub(super) fn stub_scope(&self, stub: &Stub) -> &RoomScopeIdBody {
        &self.chains[stub.chain].scope
    }

    /// The stub standing for `channel`'s epoch `epoch_id`, if this device
    /// pruned it (ROOM-D01): its operation id and epoch number.
    pub(super) fn stub_epoch(
        &self,
        channel: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    ) -> Option<(RoomOperationId, u32)> {
        self.stub_epochs.get(&(channel, epoch_id)).copied()
    }

    /// The audience root a stubbed root carrier named: its root id and root
    /// epoch. `None` when the stub is not a root carrier or this device never
    /// stored that context.
    pub(super) fn stub_epoch_root(
        &self,
        channel: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    ) -> Option<([u8; 32], u32)> {
        let (operation, _) = self.stub_epoch(channel, epoch_id)?;
        let stub = self.stubs.get(&operation)?;
        Some((stub.root_id?, stub.root_epoch?))
    }

    /// The scope of the record or stub `anchor_id` names, if this device
    /// knows it.
    fn anchor_head_scope(&self, anchor_id: RoomOperationId) -> Option<&RoomScopeIdBody> {
        match self.get(anchor_id) {
            Some(node) => Some(&self.nodes[node].body().scope),
            None => self.stubs.get(&anchor_id).map(|stub| self.stub_scope(stub)),
        }
    }

    /// Stores a record as waiting; `None` when its chain reference does not
    /// derive.
    pub(super) fn add(
        &mut self,
        operation: Arc<SignedRoomScopedOperation>,
        header: GovernanceHeader,
        action: DecodedRoomScopedControlAction,
    ) -> Option<NodeId> {
        let body = &operation.unsigned.id_body;
        let chain = self.chain(
            body.scope,
            body.author_account_id,
            body.author_device_id,
            body.author_device_generation,
        )?;
        let scope_id = derive_room_scope_id(&body.scope).ok()?;
        let node = self.nodes.len();
        let operation_id = operation.unsigned.operation_id;
        let control = decode_governance_record(&operation)
            .ok()
            .map(|record| record.action);
        let anchor = control.and_then(|control| control.ext.anchor);
        let seeded_digest = self.seeded_digests.remove(&operation_id);
        self.nodes.push(Node {
            operation,
            header,
            action,
            anchor,
            chain,
            scope_id,
            presence: Presence::Waiting(Vec::new()),
            up: Vec::new(),
            held_from: 0,
            depth: 0,
            frontier: None,
            whole_past_frontier: None,
            checkpoint_frontier: OnceLock::new(),
            restored_checkpoint_frontier: false,
            newest_losses: Arc::new(Vec::new()),
            self_leaves_seen: Vec::new(),
            self_denials_seen: Vec::new(),
            clocks: BTreeMap::new(),
            saw_loss: false,
            #[cfg(test)]
            self_denials_seen_all: Vec::new(),
            verdict: GovernanceVerdict::Pending(GovernanceWait::Missing(Vec::new())),
            removed: false,
            digest: seeded_digest.map_or_else(OnceLock::new, OnceLock::from),
            stub_delta: OnceLock::new(),
            stub_open: OnceLock::new(),
            bucket_witness: OnceLock::new(),
            coverage: OnceLock::new(),
        });
        self.by_id.insert(operation_id, node);
        let offered_link = match &self.nodes[node].action {
            DecodedRoomScopedControlAction::OwnershipOffered(_) => self.nodes[node]
                .header
                .authority
                .as_slice()
                .first()
                .copied(),
            _ => None,
        };
        let (accepted_offer, closed_offer) = match &self.nodes[node].action {
            DecodedRoomScopedControlAction::OwnershipAccepted(acceptance) => {
                (Some(acceptance.offer_operation_id), None)
            }
            DecodedRoomScopedControlAction::OwnershipOfferClosed(close) => {
                (None, Some(close.offer_operation_id))
            }
            _ => (None, None),
        };
        let self_loss = self.self_loss_key(node);
        if let Some(key) = self_loss {
            self.self_losses_by_key.entry(key).or_default().push(node);
        }
        if let DecodedRoomScopedControlAction::Denial(denial) = &self.nodes[node].action {
            let seq = self.nodes[node].seq();
            let on_chain = self
                .denials_by_chain
                .entry((denial.subject_account_id, chain))
                .or_default();
            let at = on_chain.partition_point(|other| self.nodes[*other].seq() <= seq);
            on_chain.insert(at, node);
            if let Some(grant) = denial.grant_operation_id {
                self.denials_naming.entry(grant).or_default().push(node);
            }
            if denial.kind == hub_core::room_scoped_control::RoomScopedDenialKind::ACCOUNT_BANNED {
                self.bans_of
                    .entry(denial.subject_account_id)
                    .or_default()
                    .push(node);
            }
            if denial.subject_account_id != self.nodes[node].author() {
                self.foreign_denials
                    .entry(denial.subject_account_id)
                    .or_default()
                    .push(node);
            } else {
                self.self_denials_by_author
                    .entry(self.nodes[node].author())
                    .or_default()
                    .push(node);
            }
        }
        if let Some(link) = offered_link {
            self.offers_by_link.entry(link).or_default().push(node);
        }
        if let Some(offer) = accepted_offer {
            self.acceptances_by_offer
                .entry(offer)
                .or_default()
                .push(node);
        }
        if let Some(offer) = closed_offer {
            self.closes_by_offer.entry(offer).or_default().push(node);
        }
        for id in self.references(node) {
            self.namers.entry(id).or_default().push(node);
        }
        self.index_stub_writers(node, true);
        Some(node)
    }

    /// The graph's index of the chain `chain`.
    pub(super) fn chain_index(&self, chain: &ChainRef) -> Option<usize> {
        self.chain_by_ref.get(chain).copied()
    }

    /// Keeps `node`'s place in the stub delta's indexes as it is stored
    /// (`add`) or leaves: a replaceable record by its chain and sequence, any
    /// other record under each subject it writes.
    fn index_stub_writers(&mut self, node: NodeId, add: bool) {
        let record = &self.nodes[node];
        if super::checkpoint::replaceable(&record.action) {
            let (chain, seq) = (record.chain, record.seq());
            let by_seq = self.replaceable_by_chain.entry(chain).or_default();
            let nodes = by_seq.entry(seq).or_default();
            if add {
                nodes.push(node);
            } else {
                nodes.retain(|other| *other != node);
                if nodes.is_empty() {
                    by_seq.remove(&seq);
                }
            }
            return;
        }
        let subjects: Vec<SubjectId> = record
            .header
            .writes
            .as_slice()
            .iter()
            .map(|write| SubjectId::of(&write.subject))
            .collect();
        for subject in subjects {
            let kept = self.kept_writers.entry(subject).or_default();
            if add {
                kept.push(node);
            } else {
                kept.retain(|other| *other != node);
                if kept.is_empty() {
                    self.kept_writers.remove(&subject);
                }
            }
        }
    }

    /// Builds the stub delta's indexes again from the stored records.
    fn rebuild_stub_writers(&mut self) {
        self.replaceable_by_chain.clear();
        self.kept_writers.clear();
        for node in 0..self.nodes.len() {
            if !self.nodes[node].removed {
                self.index_stub_writers(node, true);
            }
        }
    }

    /// The device chain of `account`'s `device` at `generation` in `scope`,
    /// added when new; `None` when its reference does not derive.
    pub(super) fn chain(
        &mut self,
        scope: RoomScopeIdBody,
        account: AccountId,
        device: DeviceId,
        generation: u32,
    ) -> Option<usize> {
        let chain_ref = derive_room_scoped_chain_ref(&RoomScopedChainRefIdBody {
            version: WireVersion::new(),
            scope,
            account_id: account,
            device_id: device,
            device_generation: generation,
        })
        .ok()?;
        if let Some(chain) = self.chain_by_ref.get(&chain_ref) {
            return Some(*chain);
        }
        self.chains.push(Chain {
            chain_ref,
            account,
            device,
            generation,
            scope,
            nodes: Vec::new(),
            monotonic_seq: true,
            stub_positions: BTreeMap::new(),
            stub_signed: BTreeMap::new(),
            stub_opening: BTreeSet::new(),
            forked: false,
            roots: BTreeSet::new(),
        });
        let chain = self.chains.len() - 1;
        self.chain_by_ref.insert(chain_ref, chain);
        Some(chain)
    }

    /// Whether `node` is a loss that gets a frontier
    /// ([`subject::is_loss`]); fixed at insert.
    pub(super) fn is_frontier_loss(&self, node: NodeId) -> bool {
        subject::is_loss(&self.nodes[node].action)
    }

    /// Every record `node` names, each once: as a parent, in its header or
    /// in its action.
    fn references(&self, node: NodeId) -> Vec<RoomOperationId> {
        let record = &self.nodes[node];
        let mut named = record.parents();
        named.extend(record.named());
        named.extend(subject::action_references(&record.action));
        named.sort_unstable();
        named.dedup();
        named
    }

    /// `roots` and every stored record naming one of them, however
    /// indirectly: what cannot stay stored once they go.
    pub(super) fn namer_closure(
        &self,
        roots: impl IntoIterator<Item = NodeId>,
    ) -> BTreeSet<NodeId> {
        let mut closure = BTreeSet::new();
        let mut stack: Vec<NodeId> = roots.into_iter().collect();
        while let Some(node) = stack.pop() {
            if !closure.insert(node) {
                continue;
            }
            let namers = self
                .namers
                .get(&self.nodes[node].id())
                .into_iter()
                .flatten();
            stack.extend(namers.copied().filter(|namer| !closure.contains(namer)));
        }
        closure
    }

    /// Takes `nodes` out of every index -- their ids, chains, buckets, the
    /// records they name and wait for -- as if they never arrived, sweeping
    /// the waiting map once for the batch. Their slots stay, reached by
    /// nothing. Every record naming one must go with it
    /// ([`Graph::namer_closure`]): no frontier, jump table or presence of a
    /// record staying reads it.
    pub(super) fn remove(&mut self, nodes: &[NodeId]) {
        self.shape = self.shape.wrapping_add(1);
        self.live_state_ready = false;
        let mut removed = BTreeSet::new();
        let mut operation_ids = Vec::with_capacity(nodes.len());
        for node in nodes {
            operation_ids.push(self.remove_one(*node));
            removed.insert(*node);
        }
        self.waiting.retain(|_, waiters| {
            waiters.retain(|waiter| !removed.contains(waiter));
            !waiters.is_empty()
        });
        for operation_id in operation_ids {
            self.waiting.remove(&operation_id);
        }
        self.rebuild_link_classes();
        // A kept digest evaluator holds the records as they were before the
        // removal; only a fresh replay may answer for them again.
        self.release_digest_scratch();
        self.release_kept_coverage();
    }

    /// One node's part of [`Graph::remove`], returning its operation id.
    fn remove_one(&mut self, node: NodeId) -> RoomOperationId {
        self.reach_memo
            .get_mut()
            .unwrap_or_else(|poison| poison.into_inner())
            .clear();
        self.index_stub_writers(node, false);
        let operation_id = self.nodes[node].id();
        let was_present = self.nodes[node].is_present();
        let offered_link = match &self.nodes[node].action {
            DecodedRoomScopedControlAction::OwnershipOffered(_) => self.nodes[node]
                .header
                .authority
                .as_slice()
                .first()
                .copied(),
            _ => None,
        };
        let (accepted_offer, closed_offer) = match &self.nodes[node].action {
            DecodedRoomScopedControlAction::OwnershipAccepted(acceptance) => {
                (Some(acceptance.offer_operation_id), None)
            }
            DecodedRoomScopedControlAction::OwnershipOfferClosed(close) => {
                (None, Some(close.offer_operation_id))
            }
            _ => (None, None),
        };
        let self_loss = self.self_loss_key(node);
        let foreign_denial = match &self.nodes[node].action {
            DecodedRoomScopedControlAction::Denial(denial)
                if denial.subject_account_id != self.nodes[node].author() =>
            {
                Some(denial.subject_account_id)
            }
            _ => None,
        };
        let self_denial = match &self.nodes[node].action {
            DecodedRoomScopedControlAction::Denial(denial)
                if denial.subject_account_id == self.nodes[node].author() =>
            {
                Some(self.nodes[node].author())
            }
            _ => None,
        };
        let incarnation = match &self.nodes[node].action {
            DecodedRoomScopedControlAction::SpaceCreated(action) => {
                Some(action.genesis.creator_account_id)
            }
            DecodedRoomScopedControlAction::TargetInviteAccepted(action) => {
                Some(action.target_account_id)
            }
            DecodedRoomScopedControlAction::Denial(denial) => Some(denial.subject_account_id),
            _ => None,
        };
        let drop_node = |index: &mut BTreeMap<RoomOperationId, Vec<NodeId>>,
                         key: RoomOperationId,
                         node: NodeId| {
            if let Some(nodes) = index.get_mut(&key) {
                nodes.retain(|other| *other != node);
                if nodes.is_empty() {
                    index.remove(&key);
                }
            }
        };
        if let Some(link) = offered_link {
            drop_node(&mut self.offers_by_link, link, node);
        }
        if let Some(offer) = accepted_offer {
            drop_node(&mut self.acceptances_by_offer, offer, node);
        }
        if let Some(offer) = closed_offer {
            drop_node(&mut self.closes_by_offer, offer, node);
        }
        if let Some(key) = self_loss
            && let Some(nodes) = self.self_losses_by_key.get_mut(&key)
        {
            nodes.retain(|other| *other != node);
            if nodes.is_empty() {
                self.self_losses_by_key.remove(&key);
            }
        }
        if let DecodedRoomScopedControlAction::Denial(denial) = &self.nodes[node].action {
            let key = (denial.subject_account_id, self.nodes[node].chain);
            if let Some(nodes) = self.denials_by_chain.get_mut(&key) {
                nodes.retain(|other| *other != node);
                if nodes.is_empty() {
                    self.denials_by_chain.remove(&key);
                }
            }
            if let Some(nodes) = self.bans_of.get_mut(&denial.subject_account_id) {
                nodes.retain(|other| *other != node);
                if nodes.is_empty() {
                    self.bans_of.remove(&denial.subject_account_id);
                }
            }
            if let Some(grant) = denial.grant_operation_id
                && let Some(nodes) = self.denials_naming.get_mut(&grant)
            {
                nodes.retain(|other| *other != node);
                if nodes.is_empty() {
                    self.denials_naming.remove(&grant);
                }
            }
        }
        if let DecodedRoomScopedControlAction::TargetInviteAccepted(action) =
            &self.nodes[node].action
            && let Some(nodes) = self.acceptances_by_depth.get_mut(&action.target_account_id)
        {
            nodes.remove(&(self.nodes[node].depth, node));
            if nodes.is_empty() {
                self.acceptances_by_depth.remove(&action.target_account_id);
            }
        }
        if let Some(subject) = foreign_denial
            && let Some(nodes) = self.foreign_denials.get_mut(&subject)
        {
            nodes.retain(|other| *other != node);
            if nodes.is_empty() {
                self.foreign_denials.remove(&subject);
            }
        }
        if let Some(author) = self_denial
            && let Some(nodes) = self.self_denials_by_author.get_mut(&author)
        {
            nodes.retain(|other| *other != node);
            if nodes.is_empty() {
                self.self_denials_by_author.remove(&author);
            }
        }
        if let Some(account) = incarnation {
            let key = (account, self.nodes[node].chain);
            if let Some(nodes) = self.incarnation_records.get_mut(&key) {
                nodes.retain(|other| *other != node);
                if nodes.is_empty() {
                    self.incarnation_records.remove(&key);
                }
            }
        }
        self.by_id.remove(&operation_id);
        self.stub_reach.remove(&operation_id);
        if self.nodes[node].is_present() {
            self.count(node, false);
            self.present_revision = self.present_revision.wrapping_add(1);
            let chain = self.nodes[node].chain;
            self.chains[chain].nodes.retain(|other| *other != node);
            self.chains[chain].roots.remove(&node);
            for watch in self.touched(node).into_iter().filter(Watch::has_bucket) {
                if let Some(bucket) = self.buckets.get_mut(&watch) {
                    bucket.retain(|other| *other != node);
                    if bucket.is_empty() {
                        self.buckets.remove(&watch);
                    }
                }
            }
            if matches!(
                self.nodes[node].action,
                DecodedRoomScopedControlAction::ChannelCreated(_)
            ) {
                let chain = &self.chains[chain];
                let device = (chain.account, chain.device, chain.generation);
                let signed = self.nodes[node].body().created_at_ms;
                if let Some(creations) = self.channel_creations.get_mut(&device) {
                    creations.remove(&(signed, operation_id));
                    if creations.is_empty() {
                        self.channel_creations.remove(&device);
                    }
                }
                self.creation_floor.remove(&node);
                if let Some(bucket) = self.creation_bucket.remove(&node)
                    && let Some(creations) = self.creation_buckets.get_mut(&bucket)
                {
                    creations.remove(&(signed, operation_id));
                    if creations.is_empty() {
                        self.creation_buckets.remove(&bucket);
                    }
                }
            }
        }
        for id in self.references(node) {
            if let Some(namers) = self.namers.get_mut(&id) {
                namers.retain(|namer| *namer != node);
                if namers.is_empty() {
                    self.namers.remove(&id);
                }
            }
        }
        self.namers.remove(&operation_id);
        if self.nodes[node].checkpoint_frontier.get().is_some()
            && !self.nodes[node].restored_checkpoint_frontier
        {
            self.checkpoint_frontiers_derived
                .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
            self.checkpoint_frontier_index
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .remove(&node);
            self.checkpoint_frontier_uses
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .remove(&node);
        }
        let record = &mut self.nodes[node];
        record.removed = true;
        record.presence = Presence::Waiting(Vec::new());
        record.up = Vec::new();
        record.frontier = None;
        record.whole_past_frontier = None;
        record.checkpoint_frontier = OnceLock::new();
        record.coverage = OnceLock::new();
        record.stub_delta = OnceLock::new();
        record.stub_open = OnceLock::new();
        record.bucket_witness = OnceLock::new();
        record.restored_checkpoint_frontier = false;
        record.newest_losses = Arc::new(Vec::new());
        record.self_leaves_seen = Vec::new();
        record.self_denials_seen = Vec::new();
        record.clocks = BTreeMap::new();
        record.saw_loss = false;
        #[cfg(test)]
        {
            record.self_denials_seen_all = Vec::new();
        }
        record.verdict = GovernanceVerdict::Pending(GovernanceWait::Missing(Vec::new()));
        if was_present {
            let parents = self.nodes[node].parents();
            match self.nodes[node].channel() {
                None => {
                    self.space_heads.remove(&node);
                    for parent in parents {
                        let Some(parent) = self.get(parent) else {
                            continue;
                        };
                        if self.nodes[parent].channel().is_none()
                            && self.nodes[parent].is_present()
                            && !self.has_present_child(parent)
                        {
                            self.space_heads.insert(parent);
                        }
                    }
                }
                Some(channel) => {
                    if let Some(heads) = self.channel_heads.get_mut(&channel) {
                        heads.remove(&node);
                        if heads.is_empty() {
                            self.channel_heads.remove(&channel);
                        }
                    }
                    let restored: Vec<NodeId> = parents
                        .into_iter()
                        .filter_map(|parent| self.get(parent))
                        .filter(|parent| {
                            self.nodes[*parent].channel() == Some(channel)
                                && self.nodes[*parent].is_present()
                                && !self.has_present_child(*parent)
                        })
                        .collect();
                    let heads = self.channel_heads.entry(channel).or_default();
                    heads.extend(restored);
                    if heads.is_empty() {
                        self.channel_heads.remove(&channel);
                    }
                }
            }
        }
        operation_id
    }

    /// Whether a present record other than `parent` names it as a causal
    /// parent or its previous operation: a child edge in the Space-head test.
    fn has_present_child(&self, parent: NodeId) -> bool {
        let id = self.nodes[parent].id();
        self.namers.get(&id).into_iter().flatten().any(|other| {
            *other != parent
                && self.nodes[*other].is_present()
                && self.nodes[*other].parents().contains(&id)
        })
    }

    /// How many slots removed records hold ([`Graph::remove`]).
    pub(super) fn removed_slots(&self) -> usize {
        self.nodes.len() - self.by_id.len()
    }

    /// Drops the nested evaluator the last digest kept for the next
    /// checkpoint of its scope, if any. Only [`Graph::remove`] uses this
    /// unconditional drop; a timed sweep releases only a stale one.
    pub(super) fn release_digest_scratch(&self) {
        *self
            .last_digest
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = None;
    }

    /// Drops every scope's kept coverage: its record numbers no longer name
    /// the records the set held.
    pub(super) fn release_kept_coverage(&self) {
        self.kept_coverage
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clear();
    }

    /// Drops the kept digest evaluator once `now_ms` is
    /// [`KEPT_DIGEST_IDLE_MS`] past its last use: while checkpoints keep
    /// arriving it stays, so a cold sync keeps extending it.
    pub(super) fn release_stale_digest_scratch(&self, now_ms: u64) {
        let mut kept = self
            .last_digest
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if kept
            .as_ref()
            .is_some_and(|kept| now_ms.saturating_sub(kept.last_used_ms) >= KEPT_DIGEST_IDLE_MS)
        {
            *kept = None;
        }
    }

    /// Drops every removed record's slot, with its operation, header and
    /// action, numbering the others again in the same order. Returns each old
    /// number's new one, `None` for a slot dropped: what every index outside
    /// the graph renumbers by.
    pub(super) fn compact(&mut self) -> Vec<Option<NodeId>> {
        self.shape = self.shape.wrapping_add(1);
        self.live_state_ready = false;
        self.release_kept_coverage();
        let mut map = Vec::with_capacity(self.nodes.len());
        let mut next = 0;
        for record in &self.nodes {
            if record.removed {
                map.push(None);
            } else {
                map.push(Some(next));
                next += 1;
            }
        }
        let renumber = |nodes: &mut Vec<NodeId>| {
            *nodes = nodes
                .iter()
                .filter_map(|node| map.get(*node).copied().flatten())
                .collect();
        };
        let mut kept = Vec::with_capacity(next);
        for mut record in std::mem::take(&mut self.nodes) {
            if record.removed {
                continue;
            }
            renumber(&mut record.up);
            renumber(Arc::make_mut(&mut record.newest_losses));
            renumber(&mut record.self_leaves_seen);
            renumber(&mut record.self_denials_seen);
            #[cfg(test)]
            renumber(&mut record.self_denials_seen_all);
            if let Some(frontier) = &mut record.frontier {
                for maxima in frontier.maxima.values_mut() {
                    renumber(maxima);
                }
            }
            if let Some(frontier) = &mut record.whole_past_frontier {
                for maxima in frontier.maxima.values_mut() {
                    renumber(maxima);
                }
            }
            if let Some(frontier) = record.checkpoint_frontier.get_mut() {
                for maxima in frontier.maxima.values_mut() {
                    renumber(maxima);
                }
            }
            kept.push(record);
        }
        self.nodes = kept;
        self.space_heads = std::mem::take(&mut self.space_heads)
            .into_iter()
            .filter_map(|node| map.get(node).copied().flatten())
            .collect();
        self.channel_heads = std::mem::take(&mut self.channel_heads)
            .into_iter()
            .filter_map(|(channel, heads)| {
                let heads: BTreeSet<NodeId> = heads
                    .into_iter()
                    .filter_map(|node| map.get(node).copied().flatten())
                    .collect();
                (!heads.is_empty()).then_some((channel, heads))
            })
            .collect();
        self.member_chains = MemberChains::default();
        self.incarnation_records.clear();
        self.acceptances_by_depth.clear();
        for chain in &mut self.chains {
            chain.roots.clear();
        }
        for node in 0..self.nodes.len() {
            if self.nodes[node].is_present() {
                self.index_member(node);
            }
        }
        self.by_id
            .retain(|_, node| match map.get(*node).copied().flatten() {
                Some(renumbered) => {
                    *node = renumbered;
                    true
                }
                None => false,
            });
        for chain in &mut self.chains {
            renumber(&mut chain.nodes);
        }
        for nodes in self
            .waiting
            .values_mut()
            .chain(self.namers.values_mut())
            .chain(self.offers_by_link.values_mut())
            .chain(self.acceptances_by_offer.values_mut())
            .chain(self.closes_by_offer.values_mut())
            .chain(self.self_losses_by_key.values_mut())
            .chain(self.foreign_denials.values_mut())
            .chain(self.denials_by_chain.values_mut())
            .chain(self.bans_of.values_mut())
            .chain(self.denials_naming.values_mut())
            .chain(self.self_denials_by_author.values_mut())
            .chain(self.buckets.values_mut())
        {
            renumber(nodes);
        }
        let index: BTreeSet<NodeId> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, record)| {
                !record.restored_checkpoint_frontier && record.checkpoint_frontier.get().is_some()
            })
            .map(|(node, _)| node)
            .collect();
        *self
            .checkpoint_frontier_index
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = index;
        self.checkpoint_frontier_uses
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clear();
        self.rebuild_link_classes();
        self.rebuild_stub_writers();
        map
    }

    /// Keeps the logical-link class of `node`, just made present: an
    /// acceptance joins the class of its author over the class of the link
    /// its offer hands on, or one of its own when that offer or link is not
    /// present. An offer made present after some of its acceptances
    /// (possible only for a forged or reordered history) classes everything
    /// again, so the kept classes stay those the walk finds.
    fn class_link(&mut self, node: NodeId) {
        match &self.nodes[node].action {
            DecodedRoomScopedControlAction::OwnershipAccepted(_) => {
                let base = self.link_base(node);
                let (author, id) = (self.nodes[node].author(), self.nodes[node].id());
                self.link_classes.insert(node, author, base, id);
            }
            DecodedRoomScopedControlAction::OwnershipOffered(_) => {
                let early = self
                    .acceptances_by_offer
                    .get(&self.nodes[node].id())
                    .is_some_and(|acceptances| {
                        acceptances
                            .iter()
                            .any(|acceptance| self.nodes[*acceptance].is_present())
                    });
                if early {
                    self.rebuild_link_classes();
                }
            }
            _ => {}
        }
    }

    /// The base of a present acceptance's class: the kept class of the link
    /// its present offer hands on, that link itself when it is no
    /// acceptance, or none when the offer or link is not present or the
    /// link's class does not rest on a whole chain.
    fn link_base(&self, acceptance: NodeId) -> Option<(LinkBase, RoomOperationId)> {
        let (offer, _) = super::cuts::accepted_offer(self, acceptance)?;
        if !self.nodes[offer].is_present() {
            return None;
        }
        let link = self.offer_link(offer)?;
        let base = match self.link_classes.class_of.get(&link) {
            Some(class) => self.link_classes.whole[*class].then_some(LinkBase::Class(*class))?,
            None => LinkBase::Raw(link),
        };
        Some((base, self.nodes[link].id()))
    }

    /// The content key of the kept class of `node`, a present acceptance.
    pub(super) fn link_class_key(&self, node: NodeId) -> Option<[u8; 32]> {
        let class = *self.link_classes.class_of.get(&node)?;
        Some(self.link_classes.keys[class])
    }

    /// Classes every present acceptance again, in depth order, so each
    /// link's class is kept before an acceptance of an offer handing it on.
    fn rebuild_link_classes(&mut self) {
        self.link_classes = LinkClasses::default();
        let mut acceptances: Vec<NodeId> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, record)| {
                record.is_present()
                    && matches!(
                        record.action,
                        DecodedRoomScopedControlAction::OwnershipAccepted(_)
                    )
            })
            .map(|(node, _)| node)
            .collect();
        acceptances.sort_by_key(|node| (self.nodes[*node].depth, *node));
        for acceptance in acceptances {
            let base = self.link_base(acceptance);
            let record = &self.nodes[acceptance];
            let (author, id) = (record.author(), record.id());
            self.link_classes.insert(acceptance, author, base, id);
        }
    }

    /// Test oracle: [`Graph::link_group`] walked down to the genesis without
    /// the kept classes.
    #[cfg(test)]
    pub(super) fn link_group_oracle(&self, node: NodeId) -> Vec<NodeId> {
        self.link_group_walked(node, false)
    }

    /// Makes present every record of `added`, and every record waiting on
    /// one, that can be. Returns every record whose presence changed.
    pub(super) fn settle(&mut self, added: &[NodeId]) -> Vec<NodeId> {
        let mut changed = Vec::new();
        let mut queue: Vec<NodeId> = added.iter().rev().copied().collect();
        while let Some(node) = queue.pop() {
            if !self.try_present(node) {
                continue;
            }
            changed.push(node);
            if !self.nodes[node].is_present() {
                continue;
            }
            let operation_id = self.nodes[node].id();
            if let Some(waiters) = self.waiting.remove(&operation_id) {
                queue.extend(waiters.into_iter().rev());
            }
        }
        changed
    }

    /// Checks a waiting record once more; whether its presence changed,
    /// what it waits for included.
    fn try_present(&mut self, node: NodeId) -> bool {
        if !matches!(self.nodes[node].presence, Presence::Waiting(_)) {
            return false;
        }
        #[cfg(test)]
        let check_started = std::time::Instant::now();
        let checked = self.check(node);
        #[cfg(test)]
        self.settle_check_nanos.fetch_add(
            check_started.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        #[cfg(test)]
        self.settle_checks
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        match checked {
            Ok(clocks) => {
                #[cfg(test)]
                let present_started = std::time::Instant::now();
                self.make_present(node, clocks);
                #[cfg(test)]
                self.settle_present_nanos.fetch_add(
                    present_started.elapsed().as_nanos() as u64,
                    std::sync::atomic::Ordering::Relaxed,
                );
                true
            }
            Err(Presence::Waiting(missing)) => {
                for id in &missing {
                    let waiters = self.waiting.entry(*id).or_default();
                    if !waiters.contains(&node) {
                        waiters.push(node);
                    }
                }
                let waiting = Presence::Waiting(missing);
                let changed = self.nodes[node].presence != waiting;
                self.nodes[node].presence = waiting;
                changed
            }
            Err(refused) => {
                self.nodes[node].presence = refused;
                true
            }
        }
    }

    /// Whether a record can be present: `Err(Waiting)` names what it waits
    /// for, `Err(Refused)` why it never can be. On success, the clock of each
    /// subject it writes or reads, derived from the heads it names.
    fn check(&self, node: NodeId) -> Result<BTreeMap<SubjectId, subject::DerivedClock>, Presence> {
        let refused = |reason| Err(Presence::Refused(reason));
        let record = &self.nodes[node];
        let body = record.body();
        let mut missing = Vec::new();
        match (body.author_seq, body.previous_operation_id) {
            (0, _) | (1, Some(_)) => return refused(GovernanceRejectReason::ChainGap),
            (_, None) if body.author_seq > 1 => {
                return refused(GovernanceRejectReason::ChainGap);
            }
            (_, Some(previous)) => match (self.get(previous), self.stubs.get(&previous)) {
                (Some(parent), _) if self.nodes[parent].is_present() => {
                    let parent = &self.nodes[parent];
                    if parent.chain != record.chain || parent.seq() + 1 != body.author_seq {
                        return refused(GovernanceRejectReason::ChainGap);
                    }
                }
                (None, Some(stub)) => {
                    if stub.chain != record.chain || stub.seq + 1 != body.author_seq {
                        return refused(GovernanceRejectReason::ChainGap);
                    }
                    self.stub_losses_missing(stub, &mut missing);
                }
                _ => missing.push(previous),
            },
            (_, None) => {}
        }
        for parent_id in body.causal_parents.as_slice() {
            let scope = match (self.get(*parent_id), self.stubs.get(parent_id)) {
                (Some(parent), _) if self.nodes[parent].is_present() => {
                    &self.nodes[parent].body().scope
                }
                (None, Some(stub)) => {
                    self.stub_losses_missing(stub, &mut missing);
                    &self.chains[stub.chain].scope
                }
                _ => {
                    missing.push(*parent_id);
                    continue;
                }
            };
            if *scope != body.scope {
                return refused(GovernanceRejectReason::Rule(
                    ScopedRejectReason::CrossScopeDependency,
                ));
            }
        }
        let mut named = record.named();
        named.extend(subject::subject_references(&record.action));
        for named_id in named {
            match (self.get(named_id), self.stubs.get(&named_id)) {
                (Some(named), _) if self.nodes[named].is_present() => {}
                (None, Some(stub)) => self.stub_losses_missing(stub, &mut missing),
                _ => missing.push(named_id),
            }
        }
        if !missing.is_empty() {
            missing.sort_unstable();
            missing.dedup();
            return Err(Presence::Waiting(missing));
        }
        subject::check_subjects(self, node).map_err(Presence::Refused)?;
        let clocks = subject::derive_clocks(self, node, self.chains[record.chain].chain_ref)
            .map_err(Presence::Refused)?;
        if !self.anchor_covers_parents(node) {
            return refused(GovernanceRejectReason::InvalidAnchor);
        }
        Ok(clocks)
    }

    /// Whether a channel-scope record names an anchor (P-SPACE-AUTHZ section
    /// 1), and it holds the anchor of every parent it names in its scope
    /// (rule 3): each of that anchor's heads is one of its own, or lies in
    /// one's causal past. A record of another scope needs none: its parents
    /// are its anchor.
    fn anchor_covers_parents(&self, node: NodeId) -> bool {
        let record = &self.nodes[node];
        let room = record.body().scope.room_id;
        // ROOM-D01: an anchor's `space` part holds Space-scope heads only,
        // whatever the record's own scope. A mixed anchor must not lend a
        // channel-scope loss to another channel or to the Space line.
        if let Some(anchor) = &record.anchor
            && !anchor.space.as_slice().iter().all(|head| {
                self.anchor_head_scope(*head).is_some_and(|scope| {
                    scope.kind == RoomScopeKind::SPACE_GOVERNANCE && scope.room_id == room
                })
            })
        {
            return false;
        }
        if record.channel().is_none() {
            return true;
        }
        if record.anchor.is_none() {
            return false;
        }
        let own: Vec<RoomOperationId> = record.anchor_heads().collect();
        record
            .parents()
            .into_iter()
            .filter_map(|parent| self.get(parent))
            .flat_map(|parent| self.nodes[parent].anchor_heads().collect::<Vec<_>>())
            .all(|required| own.iter().any(|head| self.head_holds(*head, required)))
    }

    /// Makes a checked record present: its jump table, depth, buckets, its
    /// derived subject clocks and, for a loss or channel record, its frontier.
    fn make_present(&mut self, node: NodeId, clocks: BTreeMap<SubjectId, subject::DerivedClock>) {
        #[cfg(test)]
        let started = std::time::Instant::now();
        let previous = self.nodes[node]
            .body()
            .previous_operation_id
            .and_then(|previous| self.get(previous));
        let mut up = Vec::new();
        let mut held_from = self.nodes[node].seq();
        if let Some(previous) = previous {
            up.push(previous);
            held_from = self.nodes[previous].held_from;
            let mut level = 0;
            while let Some(next) = self.nodes[up[level]].up.get(level).copied() {
                up.push(next);
                level += 1;
            }
        }
        #[cfg(test)]
        let dependencies_started = std::time::Instant::now();
        let mut depends = self.nodes[node].parents();
        depends.extend(self.nodes[node].named());
        let depth = depends
            .iter()
            .filter_map(|parent| match self.get(*parent) {
                Some(parent) => Some(self.nodes[parent].depth),
                None => self.stubs.get(parent).map(|stub| stub.depth),
            })
            .map(|depth| depth + 1)
            .max()
            .unwrap_or(0);
        let stub_reach = self.derive_stub_reach(&depends);
        #[cfg(test)]
        self.add_make_present_step_nanos("dependencies", dependencies_started.elapsed());
        let chain = self.nodes[node].chain;
        let operation_id = self.nodes[node].id();
        self.nodes[node].up = up;
        self.nodes[node].held_from = held_from;
        self.nodes[node].depth = depth;
        self.nodes[node].clocks = clocks;
        if let Some(stub) = stub_reach {
            self.stub_reach.insert(operation_id, stub);
        }
        self.nodes[node].presence = Presence::Present;
        self.present_revision = self.present_revision.wrapping_add(1);
        self.class_link(node);
        let sequence = self.nodes[node].seq();
        let duplicate = self.chains[chain]
            .nodes
            .last()
            .is_some_and(|last| self.nodes[*last].seq() >= sequence);
        if duplicate {
            self.chains[chain].monotonic_seq = false;
        }
        let stub_at_sequence = self.chains[chain].stub_positions.contains_key(&sequence);
        if duplicate || stub_at_sequence {
            self.chains[chain].forked = true;
        }
        self.chains[chain].nodes.push(node);
        #[cfg(test)]
        let heads_started = std::time::Instant::now();
        let parents = self.nodes[node].parents();
        let channel = self.nodes[node].channel();
        match channel {
            None => {
                for parent in parents {
                    if let Some(parent) = self.get(parent)
                        && self.nodes[parent].channel().is_none()
                        && self.nodes[parent].is_present()
                    {
                        self.space_heads.remove(&parent);
                    }
                }
                self.space_heads.insert(node);
            }
            Some(channel) => {
                let followed: Vec<NodeId> = parents
                    .into_iter()
                    .filter_map(|parent| self.get(parent))
                    .filter(|parent| {
                        self.nodes[*parent].channel() == Some(channel)
                            && self.nodes[*parent].is_present()
                    })
                    .collect();
                let heads = self.channel_heads.entry(channel).or_default();
                for parent in followed {
                    heads.remove(&parent);
                }
                heads.insert(node);
            }
        }
        #[cfg(test)]
        self.add_make_present_step_nanos("space heads", heads_started.elapsed());
        let loss = self.is_frontier_loss(node)
            || previous.is_some_and(|previous| self.nodes[previous].saw_loss);
        self.nodes[node].saw_loss = loss;
        #[cfg(test)]
        let index_started = std::time::Instant::now();
        self.index_member(node);
        #[cfg(test)]
        self.add_make_present_step_nanos("index member", index_started.elapsed());
        #[cfg(test)]
        let count_started = std::time::Instant::now();
        self.count(node, true);
        #[cfg(test)]
        self.add_make_present_step_nanos("count", count_started.elapsed());
        #[cfg(test)]
        let touched_started = std::time::Instant::now();
        if matches!(
            self.nodes[node].action,
            DecodedRoomScopedControlAction::ChannelCreated(_)
        ) {
            let chain = &self.chains[self.nodes[node].chain];
            let device = (chain.account, chain.device, chain.generation);
            let key = (self.nodes[node].body().created_at_ms, self.nodes[node].id());
            self.channel_creations
                .entry(device)
                .or_default()
                .insert(key);
            let held = self.own_space_held(node);
            let chain = &self.chains[self.nodes[node].chain];
            let bucket = (
                chain.account,
                chain.device,
                chain.generation,
                held.map_or(0, |(_, seq, _)| seq),
            );
            if let Some((chain, _, signed)) = held {
                self.creation_floor.insert(node, (chain, signed));
            }
            self.creation_bucket.insert(node, bucket);
            self.creation_buckets.entry(bucket).or_default().insert(key);
        }
        for watch in self.touched(node).into_iter().filter(Watch::has_bucket) {
            self.buckets.entry(watch).or_default().push(node);
        }
        #[cfg(test)]
        self.add_make_present_step_nanos("touched", touched_started.elapsed());
        if self.is_frontier_loss(node)
            || matches!(
                self.nodes[node].action,
                DecodedRoomScopedControlAction::GovernanceCheckpoint(_)
            )
        {
            let seeded = self
                .seeded_frontiers
                .remove(&self.nodes[node].id())
                .and_then(|frontier| self.resolve_frontier(frontier));
            if self.is_frontier_loss(node) {
                let subject = self.loss_subject(node);
                let mut frontier = match seeded {
                    // A stored frontier is whole or already reduced: either
                    // answers through `partial_of` exactly.
                    Some(seeded) => seeded,
                    None => {
                        #[cfg(test)]
                        let frontier_started = std::time::Instant::now();
                        #[cfg(test)]
                        let _site = ancestry_site("loss frontier");
                        let whole = self.derive_past_frontier(node);
                        let frontier = if subject.is_some() {
                            self.nodes[node].whole_past_frontier = Some(Box::new(whole.clone()));
                            self.reduce_frontier(node, subject, whole)
                        } else {
                            whole
                        };
                        #[cfg(test)]
                        {
                            let elapsed = frontier_started.elapsed();
                            self.settle_frontier_nanos.fetch_add(
                                elapsed.as_nanos() as u64,
                                std::sync::atomic::Ordering::Relaxed,
                            );
                            self.add_make_present_step_nanos("loss frontier", elapsed);
                        }
                        frontier
                    }
                };
                // A stub graph has no stored record for the chains a stub's
                // newest losses stand on, so every loss frontier answers a
                // missing chain through its own causal past, not only a
                // reduced one. Without stubs an absent chain is truly absent.
                if subject.is_some() || !self.stubs.is_empty() {
                    frontier.partial_of = Some(self.nodes[node].id());
                }
                self.nodes[node].frontier = Some(frontier);
            } else if let Some(frontier) = seeded {
                let _ = self.nodes[node].checkpoint_frontier.set(frontier);
                self.nodes[node].restored_checkpoint_frontier = true;
            }
        }
        #[cfg(test)]
        let newest_started = std::time::Instant::now();
        self.nodes[node].newest_losses = self.derive_newest_losses(node);
        #[cfg(test)]
        self.add_make_present_step_nanos("newest losses", newest_started.elapsed());
        #[cfg(test)]
        if cross_check_self_denials() {
            let all = self.derive_self_denials_seen_all(node);
            self.nodes[node].self_denials_seen_all = all;
        }
        // Only two readers ask for the lists: a self-leave's standing reads
        // its own past leaves, and a rejoin reads its author's denials. No
        // other record needs them, so they stay empty (A3).
        let leaves_needed = self.self_loss_key(node).is_some_and(|key| key.0 == 0);
        let denials_needed = matches!(
            self.nodes[node].action,
            DecodedRoomScopedControlAction::TargetInviteAccepted(_)
        );
        #[cfg(test)]
        let all_lists = cross_check_self_denials();
        #[cfg(not(test))]
        let all_lists = false;
        let denials = if leaves_needed || denials_needed || all_lists {
            #[cfg(test)]
            let denials_started = std::time::Instant::now();
            #[cfg(test)]
            let _site = ancestry_site("self denials");
            let denials = self.derive_self_denials_seen(node);
            #[cfg(test)]
            {
                let elapsed = denials_started.elapsed();
                self.self_denial_nanos.fetch_add(
                    elapsed.as_nanos() as u64,
                    std::sync::atomic::Ordering::Relaxed,
                );
                self.add_make_present_step_nanos("self denials", elapsed);
            }
            denials
        } else {
            Vec::new()
        };
        self.nodes[node].self_leaves_seen = denials
            .iter()
            .copied()
            .filter(|denial| self.self_loss_key(*denial).is_some_and(|key| key.0 == 0))
            .collect();
        self.nodes[node].self_denials_seen = denials;
        #[cfg(test)]
        self.add_make_present_step_nanos("total", started.elapsed());
    }

    /// ADR 0061: a channel record's causal past in its scope, derived once
    /// and kept in the slot a checkpoint keeps its own in (a checkpoint's is
    /// the same walk). Whether a record lies in it is then a sequence check
    /// per chain, and stays the same once records below a final checkpoint
    /// are pruned to stubs.
    pub(super) fn past_frontier(&self, node: NodeId) -> &Derived {
        self.checkpoint_frontier(node)
    }

    /// Lazily derives a checkpoint's covered frontier. Loading an old stored digest must not
    /// invoke this; the fresh digest computation or the member-count consumer asks on first need.
    pub(super) fn checkpoint_frontier(&self, node: NodeId) -> &Derived {
        let frontier = self.nodes[node].checkpoint_frontier.get_or_init(|| {
            self.checkpoint_frontiers_derived
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.checkpoint_frontier_index
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .insert(node);
            self.derive_frontier(node)
        });
        // Only a trim can drop a frontier, and it never runs while the count
        // is at the limit; recording uses until then would be unbounded.
        if self
            .checkpoint_frontiers_derived
            .load(std::sync::atomic::Ordering::Relaxed)
            > KEPT_CHECKPOINT_FRONTIERS
        {
            let clock = self
                .checkpoint_frontier_clock
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.checkpoint_frontier_uses
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .insert(node, clock);
        }
        frontier
    }

    /// Drops every non-restored checkpoint frontier beyond the
    /// [`KEPT_CHECKPOINT_FRONTIERS`] read most recently; readers derive a
    /// dropped one again on demand. A restored frontier was loaded from the
    /// store and is never dropped, and neither is the frontier of a checkpoint
    /// a scope's kept coverage extends from: trimming it would make the next
    /// checkpoint walk its whole past again. Called once after a batch judges,
    /// never inside a judgment.
    pub(super) fn trim_checkpoint_frontiers(&mut self) {
        #[cfg(test)]
        if !frontier_index() {
            return self.trim_checkpoint_frontiers_scan();
        }
        use std::sync::atomic::Ordering::Relaxed;
        // Every scope whose kept coverage extends from a checkpoint pins that
        // checkpoint's frontier. Once there are more of them than the limit,
        // the count stays above it after every trim: a batch may skip while
        // only the pinned frontiers are held.
        let pinned_scopes = self
            .kept_coverage
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .len();
        if self.checkpoint_frontiers_derived.load(Relaxed)
            <= KEPT_CHECKPOINT_FRONTIERS.max(pinned_scopes)
        {
            return;
        }
        let kept: BTreeSet<RoomOperationId> = self
            .kept_coverage
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .values()
            .map(|coverage| coverage.checkpoint)
            .collect();
        let mut index = self
            .checkpoint_frontier_index
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        #[cfg(test)]
        self.trim_visited.fetch_add(index.len() as u64, Relaxed);
        index.retain(|node| {
            let record = &self.nodes[*node];
            !record.removed
                && !record.restored_checkpoint_frontier
                && record.checkpoint_frontier.get().is_some()
        });
        #[cfg(test)]
        {
            if cross_check_frontier_index() {
                let scanned: BTreeSet<NodeId> = self
                    .nodes
                    .iter()
                    .enumerate()
                    .filter(|(_, record)| {
                        !record.restored_checkpoint_frontier
                            && record.checkpoint_frontier.get().is_some()
                    })
                    .map(|(node, _)| node)
                    .collect();
                assert_eq!(
                    *index, scanned,
                    "the frontier index differs from a scan of every record"
                );
            }
        }
        let pinned: BTreeSet<NodeId> = index
            .iter()
            .copied()
            .filter(|node| kept.contains(&self.nodes[*node].id()))
            .collect();
        let limit = KEPT_CHECKPOINT_FRONTIERS.max(pinned.len());
        let mut keep = pinned;
        // Keep what this batch read last: a channel record's past frontier is
        // derived by a walk, so evicting a frontier still in use repeats it
        // (A5). The index is the only set scanned (A4).
        let uses = self
            .checkpoint_frontier_uses
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut recent: Vec<(u64, NodeId)> = index
            .iter()
            .copied()
            .filter(|node| !keep.contains(node))
            .map(|node| (uses.get(&node).copied().unwrap_or(0), node))
            .collect();
        recent.sort_unstable_by(|left, right| right.cmp(left));
        for (_, node) in recent {
            if keep.len() >= limit {
                break;
            }
            keep.insert(node);
        }
        for node in index.iter().copied().collect::<Vec<_>>() {
            if !keep.contains(&node) {
                let _ = self.nodes[node].checkpoint_frontier.take();
                index.remove(&node);
            }
        }
        drop(uses);
        drop(index);
        self.checkpoint_frontier_uses
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clear();
        self.checkpoint_frontiers_derived.store(keep.len(), Relaxed);
    }

    /// The full-scan trim the index replaces, for the A4 before measurement
    /// and as the candidate-set oracle. Keeps the deepest frontiers.
    #[cfg(test)]
    fn trim_checkpoint_frontiers_scan(&mut self) {
        use std::sync::atomic::Ordering::Relaxed;
        if self.checkpoint_frontiers_derived.load(Relaxed) <= KEPT_CHECKPOINT_FRONTIERS {
            return;
        }
        #[cfg(test)]
        self.trim_visited
            .fetch_add(self.nodes.len() as u64, Relaxed);
        let kept: BTreeSet<RoomOperationId> = self
            .kept_coverage
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .values()
            .map(|coverage| coverage.checkpoint)
            .collect();
        let mut candidates: Vec<(u32, NodeId)> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, record)| {
                !record.restored_checkpoint_frontier && record.checkpoint_frontier.get().is_some()
            })
            .map(|(node, record)| (record.depth, node))
            .collect();
        candidates.sort_unstable();
        let pinned: BTreeSet<NodeId> = candidates
            .iter()
            .filter(|(_, node)| kept.contains(&self.nodes[*node].id()))
            .map(|(_, node)| *node)
            .collect();
        let limit = KEPT_CHECKPOINT_FRONTIERS.max(pinned.len());
        let mut keep = pinned;
        for (_, node) in candidates.iter().rev() {
            if keep.len() >= limit {
                break;
            }
            keep.insert(*node);
        }
        for (_, node) in &candidates {
            if !keep.contains(node) {
                let _ = self.nodes[*node].checkpoint_frontier.take();
            }
        }
        self.checkpoint_frontiers_derived.store(keep.len(), Relaxed);
        let index: BTreeSet<NodeId> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, record)| {
                !record.restored_checkpoint_frontier && record.checkpoint_frontier.get().is_some()
            })
            .map(|(node, _)| node)
            .collect();
        *self
            .checkpoint_frontier_index
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = index;
        self.checkpoint_frontier_uses
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clear();
    }

    fn index_member(&mut self, node: NodeId) {
        let record = &self.nodes[node];
        let seq = record.seq();
        let chain = record.chain;
        let channel = record.channel();
        let incarnation = match &record.action {
            DecodedRoomScopedControlAction::SpaceCreated(action) => {
                Some(action.genesis.creator_account_id)
            }
            DecodedRoomScopedControlAction::TargetInviteAccepted(action) => {
                Some(action.target_account_id)
            }
            DecodedRoomScopedControlAction::Denial(action) => Some(action.subject_account_id),
            _ => None,
        };
        let (founder, denied) = if channel.is_none() {
            match &record.action {
                DecodedRoomScopedControlAction::SpaceCreated(action) => {
                    (Some(action.genesis.creator_account_id), None)
                }
                DecodedRoomScopedControlAction::TargetInviteAccepted(action) => {
                    (Some(action.target_account_id), None)
                }
                DecodedRoomScopedControlAction::Denial(action) => {
                    (None, Some(action.subject_account_id))
                }
                _ => (None, None),
            }
        } else {
            (None, None)
        };
        if seq == 1 {
            self.chains[chain].roots.insert(node);
        }
        if let Some(account) = incarnation {
            self.incarnation_records
                .entry((account, chain))
                .or_default()
                .push(node);
        }
        if channel.is_none()
            && let DecodedRoomScopedControlAction::TargetInviteAccepted(action) =
                &self.nodes[node].action
        {
            let depth = self.nodes[node].depth;
            self.acceptances_by_depth
                .entry(action.target_account_id)
                .or_default()
                .insert((depth, node));
        }
        if let Some(account) = founder {
            self.member_chains.record_founder(account, chain);
        }
        if let Some(account) = denied {
            self.member_chains.record_denier(account, chain);
        }
    }

    /// `node`'s newest losses seen, by id, ascending.
    pub(super) fn newest_loss_ids(&self, node: NodeId) -> Vec<RoomOperationId> {
        let mut ids: Vec<RoomOperationId> = self.nodes[node]
            .newest_losses
            .iter()
            .map(|loss| self.nodes[*loss].id())
            .collect();
        ids.sort_unstable();
        ids
    }

    /// The lowest-id stub `depends` (a record's parents and named records)
    /// reaches: itself when it is a stub, else the fixed answer of the stored
    /// record, and a stub's newest losses as the walk continues through them.
    /// Exactly what a `judged_from` walk meets, computed once per present
    /// record. A nested evaluator never answers `unresolved_stub`, so it
    /// keeps no index.
    fn derive_stub_reach(&self, depends: &[RoomOperationId]) -> Option<RoomOperationId> {
        if self.stubs.is_empty() || self.nested {
            return None;
        }
        let mut least: Option<RoomOperationId> = None;
        let mut take = |id: RoomOperationId| {
            if least.is_none_or(|current| id < current) {
                least = Some(id);
            }
        };
        for id in depends {
            if let Some(stored) = self.get(*id) {
                if let Some(stub) = self.stub_reach.get(&self.nodes[stored].id()) {
                    take(*stub);
                }
            } else if let Some(stub) = self.stubs.get(id) {
                take(*id);
                for loss in &stub.newest_losses {
                    if let Some(stored) = self.get(*loss)
                        && let Some(stub) = self.stub_reach.get(&self.nodes[stored].id())
                    {
                        take(*stub);
                    }
                }
            }
        }
        least
    }

    /// A present record's newest losses seen, from those of the records its
    /// past continues through and itself: of their union, every loss no
    /// other one's frontier holds. A record with one parent and nothing new
    /// shares its list instead of copying it (A3). Without stubs the merge
    /// inserts each loss against an exact relation; below a stub it keeps the
    /// whole union until the pairwise filter, since a loss dropped as
    /// dominated can still dominate another one.
    fn derive_newest_losses(&self, node: NodeId) -> Arc<Vec<NodeId>> {
        #[cfg(test)]
        let _site = ancestry_site("newest losses");
        let parents: Vec<NodeId> = self.walk_edges(node).collect();
        // Merge the longest list first, breaking ties by record number, so
        // the merge never depends on the order the records arrived in.
        let mut sources: Vec<(usize, NodeId)> = parents
            .iter()
            .filter(|parent| !self.nodes[**parent].newest_losses.is_empty())
            .map(|parent| (self.nodes[*parent].newest_losses.len(), *parent))
            .collect();
        sources.sort_unstable_by(|left, right| {
            right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1))
        });
        sources.dedup_by_key(|(_, parent)| *parent);
        // Every list is an antichain, so when the other parents add nothing
        // the longest list is the answer: share it instead of copying it.
        // This is what keeps a linear history's copies O(1) per record (A3).
        if let Some((_, first)) = sources.first()
            && self.stubs.is_empty()
            && !self.is_frontier_loss(node)
            && sources.iter().skip(1).all(|(_, parent)| {
                self.nodes[*parent].newest_losses.iter().all(|candidate| {
                    self.nodes[*first]
                        .newest_losses
                        .binary_search(candidate)
                        .is_ok()
                })
            })
        {
            let shared = Arc::clone(&self.nodes[*first].newest_losses);
            #[cfg(test)]
            self.newest_loss_shares
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            #[cfg(test)]
            if cross_check_newest_losses() {
                assert_eq!(
                    *shared,
                    self.derive_newest_losses_walk(node),
                    "the shared newest losses differ at {node}"
                );
            }
            return shared;
        }
        let mut merged: Vec<NodeId> = Vec::new();
        if self.stubs.is_empty() {
            // Without stubs "frontier holds loss" is exact and transitive, so
            // the incremental merge keeps the whole antichain in one pass.
            if let Some((_, first)) = sources.first() {
                merged.extend(self.nodes[*first].newest_losses.iter().copied());
            }
            for (_, parent) in sources.iter().skip(1) {
                for candidate in self.nodes[*parent].newest_losses.iter() {
                    self.merge_newest_loss(&mut merged, *candidate);
                }
            }
            if self.is_frontier_loss(node) {
                merged.retain(|loss| !self.frontier_holds_loss(node, *loss));
                merged.push(node);
            }
            merged.sort_unstable();
        } else {
            for (_, parent) in &sources {
                merged.extend(self.nodes[*parent].newest_losses.iter().copied());
            }
            merged.extend(
                self.stub_edges(node)
                    .flat_map(|stub| stub.newest_losses.iter().filter_map(|loss| self.get(*loss))),
            );
            if self.is_frontier_loss(node) {
                merged.push(node);
            }
            merged.sort_unstable();
            merged.dedup();
            // "Frontier holds loss" is not transitive below a stub: a chain
            // taken as linear by sequence can hold one loss whose own frontier
            // holds another the first never names. Filter the whole union
            // pairwise, as the definition "no other of them has in its own
            // past" states, so a loss dropped as dominated still drops the
            // ones it dominates.
            let dominated: BTreeSet<NodeId> = merged
                .iter()
                .filter(|loss| {
                    merged
                        .iter()
                        .any(|other| other != *loss && self.frontier_holds_loss(*other, **loss))
                })
                .copied()
                .collect();
            merged.retain(|loss| !dominated.contains(loss));
        }
        #[cfg(test)]
        self.newest_loss_merges
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        #[cfg(test)]
        if cross_check_newest_losses() {
            assert_eq!(
                merged,
                self.derive_newest_losses_walk(node),
                "the newest-loss merge differs at {node}"
            );
        }
        Arc::new(merged)
    }

    /// Adds one loss to an exact newest-loss merge, kept sorted: skipped when
    /// the merge already holds it or a kept loss's frontier holds it, and
    /// dropping every kept loss its own frontier holds.
    fn merge_newest_loss(&self, merged: &mut Vec<NodeId>, candidate: NodeId) {
        if merged.binary_search(&candidate).is_ok()
            || merged
                .iter()
                .any(|other| self.frontier_holds_loss(*other, candidate))
        {
            return;
        }
        merged.retain(|other| !self.frontier_holds_loss(candidate, *other));
        let at = merged.partition_point(|other| *other < candidate);
        merged.insert(at, candidate);
    }

    /// Whether `loss`'s frontier holds `other`.
    fn frontier_holds_loss(&self, loss: NodeId, other: NodeId) -> bool {
        self.nodes[loss]
            .frontier
            .as_ref()
            .is_some_and(|frontier| self.contains(frontier, other))
    }

    /// The full pairwise scan the merge replaces: the stub fallback's old
    /// computation and the test oracle.
    #[cfg(test)]
    fn derive_newest_losses_walk(&self, node: NodeId) -> Vec<NodeId> {
        let mut seen: BTreeSet<NodeId> = self
            .walk_edges(node)
            .flat_map(|parent| self.nodes[parent].newest_losses.iter().copied())
            .collect();
        for stub in self.stub_edges(node) {
            seen.extend(stub.newest_losses.iter().filter_map(|loss| self.get(*loss)));
        }
        if self.is_frontier_loss(node) {
            seen.insert(node);
        }
        seen.iter()
            .copied()
            .filter(|loss| {
                !seen.iter().any(|other| {
                    other != loss
                        && self.nodes[*other]
                            .frontier
                            .as_ref()
                            .is_some_and(|frontier| self.contains(frontier, *loss))
                })
            })
            .collect()
    }

    /// A stub replaces one original record in exactly one scope's cadence.
    pub(super) fn count_stub(&mut self, chain: usize, body_bytes: u32, add: bool) {
        let channel = self.chains[chain].scope.channel_id;
        let stub_count = self.stub_counts.entry(channel).or_default();
        *stub_count = if add {
            stub_count.saturating_add(1)
        } else {
            stub_count.saturating_sub(1)
        };
        if *stub_count == 0 {
            self.stub_counts.remove(&channel);
        }
        let totals = self.totals.entry(channel).or_default();
        let measured = u64::from(body_bytes);
        if add {
            totals.0 = totals.0.saturating_add(1);
            totals.1 = totals.1.saturating_add(measured);
        } else {
            totals.0 = totals.0.saturating_sub(1);
            totals.1 = totals.1.saturating_sub(measured);
        }
    }

    /// Notes a stub at `seq` on `chain`: a second stub there, or one where a
    /// present record already sits, means the chain forked.
    pub(super) fn chain_stub_position(&mut self, chain: usize, seq: u64, signed: u64) {
        let newest = self.chains[chain].stub_signed.entry(seq).or_insert(signed);
        *newest = (*newest).max(signed);
        let duplicated = {
            let position = self.chains[chain].stub_positions.entry(seq).or_insert(0);
            *position += 1;
            *position > 1
        };
        let present = !self.chains[chain].monotonic_seq
            || self.chains[chain]
                .nodes
                .binary_search_by_key(&seq, |node| self.nodes[*node].seq())
                .is_ok();
        if duplicated || present {
            self.chains[chain].forked = true;
        }
    }

    /// Counts a present record in, or out of, its scope's totals.
    fn count(&mut self, node: NodeId, add: bool) {
        let record = &self.nodes[node];
        let bytes = u64::try_from(record.body().operation_body.as_slice().len()).unwrap_or(0);
        let totals = self.totals.entry(record.channel()).or_default();
        if add {
            totals.0 += 1;
            totals.1 = totals.1.saturating_add(bytes);
        } else {
            totals.0 = totals.0.saturating_sub(1);
            totals.1 = totals.1.saturating_sub(bytes);
        }
    }

    /// A frontier derived before, indexed against the stored records:
    /// `None` when one of its chains or maximal records is not stored.
    fn resolve_frontier(&self, frontier: Frontier) -> Option<Derived> {
        let mut maxima: BTreeMap<usize, Vec<NodeId>> = BTreeMap::new();
        let mut stubbed: BTreeMap<usize, Vec<(u64, RoomOperationId)>> = BTreeMap::new();
        for (chain, operations) in &frontier.maxima {
            let chain = *self.chain_by_ref.get(chain)?;
            for operation in operations {
                if let Some(node) = self.get(*operation) {
                    maxima.entry(chain).or_default().push(node);
                } else {
                    let stub = self.stubs.get(operation)?;
                    let entries = stubbed.entry(chain).or_default();
                    if !entries.iter().any(|(_, id)| id == operation) {
                        entries.push((stub.seq, *operation));
                    }
                }
            }
        }
        for entries in stubbed.values_mut() {
            entries.sort_unstable();
        }
        Some(Derived {
            public: frontier,
            maxima,
            stubbed,
            partial_of: None,
            incomplete: false,
        })
    }

    /// The account a loss's rules read its frontier by chain for: the
    /// subject of a denial or a device loss (its live incarnation), and of
    /// a role or Admin loss.
    /// `None` keeps the whole frontier.
    fn loss_subject(&self, node: NodeId) -> Option<AccountId> {
        use DecodedRoomScopedControlAction as Action;
        let named_subject = |id: RoomOperationId| {
            self.get(id)
                .and_then(|named| match &self.nodes[named].action {
                    Action::RoleAssigned(assigned) => Some(assigned.subject_account_id),
                    Action::AdminAppointed(appointed) => Some(appointed.subject_account_id),
                    _ => None,
                })
        };
        match &self.nodes[node].action {
            Action::Denial(denial) => Some(denial.subject_account_id),
            Action::RoleUnassigned(unassigned) => named_subject(unassigned.assignment_operation_id),
            Action::AdminRemoved(removed) => named_subject(removed.appointment_operation_id),
            _ => None,
        }
    }

    /// A loss's frontier ([`Self::derive_frontier`]) reduced, for a loss of
    /// `subject`, to the chains its rules read chain by chain: those where its
    /// causal past holds a record of the subject, one founding or denying an
    /// incarnation of the subject, or another loss. Every other chain is
    /// answered by the loss's causal past ([`Derived::partial_of`]), so
    /// [`Graph::contains`] answers exactly as with the whole frontier, while a
    /// kick in a large Space keeps a handful of chains instead of one per
    /// member. The kept chains come from the past alone, so every device and
    /// every arrival order derives the same frontier.
    fn reduce_frontier(
        &self,
        node: NodeId,
        subject: Option<AccountId>,
        mut derived: Derived,
    ) -> Derived {
        #[cfg(test)]
        let _site = ancestry_site("reduced frontier");
        let Some(subject) = subject else {
            return derived;
        };
        #[cfg(test)]
        if WHOLE_LOSS_FRONTIERS.with(std::cell::Cell::get) {
            return derived;
        }
        // A stub graph keeps the walk: a stub stands in for records the
        // indexes no longer hold.
        if !self.stubs.is_empty() {
            return self.reduce_frontier_walk(node, subject, derived);
        }
        #[cfg(test)]
        let oracle = cross_check_reduced_frontiers()
            .then(|| self.reduce_frontier_walk(node, subject, derived.clone()));
        // Only a chain of the whole frontier can be kept, so each is weighed
        // once and no index of the subject is scanned whole (round 8, OWN-7):
        // - the subject's own chains: one in the frontier has a record in the
        //   past, and the past is closed under `previous`;
        // - a chain holding a record in the past founding or denying one of
        //   the subject's incarnations;
        // - a chain whose frontier maximum saw a loss (the boolean is
        //   inherited from the previous operation at `make_present`).
        let mut kept: BTreeSet<usize> = BTreeSet::new();
        for (chain, maxima) in &derived.maxima {
            let own = self.chains[*chain].account == subject;
            let incarnation = || {
                self.incarnation_records
                    .get(&(subject, *chain))
                    .into_iter()
                    .flatten()
                    .any(|record| {
                        self.nodes[*record].is_present() && self.contains(&derived, *record)
                    })
            };
            let saw_loss = || maxima.iter().any(|maximum| self.nodes[*maximum].saw_loss);
            if own || incarnation() || saw_loss() {
                kept.insert(*chain);
            }
        }
        derived.maxima.retain(|chain, _| kept.contains(chain));
        let refs: BTreeSet<ChainRef> = derived
            .maxima
            .keys()
            .chain(derived.stubbed.keys())
            .map(|chain| self.chains[*chain].chain_ref)
            .collect();
        derived
            .public
            .maxima
            .retain(|chain_ref, _| refs.contains(chain_ref));
        #[cfg(test)]
        if let Some(oracle) = oracle {
            let kept_chains = |frontier: &Derived| -> BTreeSet<usize> {
                frontier
                    .maxima
                    .keys()
                    .chain(frontier.stubbed.keys())
                    .copied()
                    .collect()
            };
            assert_eq!(
                kept_chains(&derived),
                kept_chains(&oracle),
                "the kept chains differ at {node}"
            );
            assert_eq!(
                derived.maxima, oracle.maxima,
                "the reduced maxima differ at {node}"
            );
            assert_eq!(
                derived.stubbed, oracle.stubbed,
                "the reduced stubs differ at {node}"
            );
            assert_eq!(
                derived.public, oracle.public,
                "the reduced public frontier differs at {node}"
            );
        }
        derived
    }

    /// The walk [`Graph::reduce_frontier`]'s indexes replace: every record of
    /// the past decides a chain. The stub fallback and the test oracle.
    fn reduce_frontier_walk(
        &self,
        node: NodeId,
        subject: AccountId,
        mut derived: Derived,
    ) -> Derived {
        use DecodedRoomScopedControlAction as Action;
        #[cfg(test)]
        let _site = ancestry_site("reduction walk");
        let mut kept: BTreeSet<usize> = BTreeSet::new();
        let mut visited = BTreeSet::new();
        let mut stack: Vec<NodeId> = self.walk_edges(node).collect();
        while let Some(current) = stack.pop() {
            if !visited.insert(current) {
                continue;
            }
            let record = &self.nodes[current];
            let relevant = record.author() == subject
                || self.is_frontier_loss(current)
                || match &record.action {
                    Action::SpaceCreated(action) => action.genesis.creator_account_id == subject,
                    Action::TargetInviteAccepted(action) => action.target_account_id == subject,
                    Action::Denial(action) => action.subject_account_id == subject,
                    _ => false,
                };
            if relevant {
                kept.insert(record.chain);
            }
            stack.extend(self.walk_edges(current));
        }
        // Below a stub a chain's records are pruned: it is kept when it is
        // the subject's or founds or denies the subject's incarnations.
        let founders: BTreeSet<usize> = self
            .member_chains
            .founders(subject)
            .chain(self.member_chains.deniers(subject))
            .collect();
        derived.maxima.retain(|chain, _| kept.contains(chain));
        derived.stubbed.retain(|chain, _| {
            kept.contains(chain)
                || founders.contains(chain)
                || self.chains[*chain].account == subject
        });
        let refs: BTreeSet<ChainRef> = derived
            .maxima
            .keys()
            .chain(derived.stubbed.keys())
            .map(|chain| self.chains[*chain].chain_ref)
            .collect();
        derived
            .public
            .maxima
            .retain(|chain_ref, _| refs.contains(chain_ref));
        derived
    }

    /// The buckets a present record writes into: its written subjects and
    /// their families, [`Watch::ChainTitles`] for a title record,
    /// [`Watch::ForeignDenial`] for a denial of another account,
    /// [`Watch::TimeoutsOf`] for a timeout, [`Watch::ThreadFlags`] for a
    /// thread update setting `locked` or `hidden`, [`Watch::AdminAppointments`]
    /// for an Admin appointment, and for a
    /// critical record this build cannot apply,
    /// [`Watch::CriticalUnknown`].
    pub(super) fn touched(&self, node: NodeId) -> Vec<Watch> {
        let record = &self.nodes[node];
        let mut touched = Vec::new();
        for write in record.header.writes.as_slice() {
            let subject = SubjectId::of(&write.subject);
            touched.push(Watch::Subject(subject));
            touched.extend(subject.families());
        }
        if matches!(
            record.action,
            DecodedRoomScopedControlAction::ChannelCreated(_)
        ) {
            // The creations whose rate may read this one: the device's next burst's worth after
            // it by signed time. Every other creation keeps its verdict.
            let chain = &self.chains[record.chain];
            if let Some(creations) =
                self.channel_creations
                    .get(&(chain.account, chain.device, chain.generation))
            {
                let own = (record.body().created_at_ms, record.id());
                touched.extend(
                    creations
                        .range((std::ops::Bound::Excluded(own), std::ops::Bound::Unbounded))
                        .take(hub_core::limits::ROOM_CHANNEL_CREATION_BURST)
                        .map(|(_, id)| Watch::CreationRank(*id)),
                );
            }
            // B1.3: and the next burst's worth of its effective bucket, across the static
            // keys it spans. A bucket record's later verdict change wakes the creations that
            // read it (`Watch::Id`).
            if let Some((device, range)) = self.creation_range(node) {
                let own = (record.body().created_at_ms, record.id());
                let mut next: Vec<(u64, RoomOperationId)> = self
                    .creations_in(device, range)
                    .flat_map(|creations| {
                        creations
                            .range((std::ops::Bound::Excluded(own), std::ops::Bound::Unbounded))
                            .take(hub_core::limits::ROOM_CHANNEL_CREATION_BURST)
                            .copied()
                    })
                    .collect();
                next.sort_unstable();
                touched.extend(
                    next.into_iter()
                        .take(hub_core::limits::ROOM_CHANNEL_CREATION_BURST)
                        .map(|(_, id)| Watch::CreationRank(id)),
                );
            }
        }
        if matches!(
            record.action,
            DecodedRoomScopedControlAction::OwnershipOffered(_)
                | DecodedRoomScopedControlAction::OwnershipAccepted(_)
                | DecodedRoomScopedControlAction::OwnershipOfferClosed(_)
        ) {
            touched.push(Watch::ChainTitles(self.chains[record.chain].chain_ref));
        }
        match &record.action {
            DecodedRoomScopedControlAction::OwnershipOffered(_) => {
                if let Some(link) = record.header.authority.as_slice().first() {
                    touched.push(Watch::OwnershipLink(*link));
                }
            }
            DecodedRoomScopedControlAction::OwnershipAccepted(acceptance) => {
                touched.push(Watch::OwnershipOffer(acceptance.offer_operation_id));
                if let Some(key) = self.link_class_key(node) {
                    touched.push(Watch::LinkClass(key));
                }
            }
            DecodedRoomScopedControlAction::OwnershipOfferClosed(close) => {
                touched.push(Watch::OwnershipOffer(close.offer_operation_id));
            }
            DecodedRoomScopedControlAction::ChannelKeyEpoch(announcement)
                if announcement.epoch.previous_epoch_id.is_none() =>
            {
                touched.push(Watch::EpochLineInitial(announcement.epoch.channel_id));
            }
            DecodedRoomScopedControlAction::LossVoided(void) => {
                touched.push(Watch::LossVoids(void.loss_operation_id));
            }
            DecodedRoomScopedControlAction::Denial(denial)
                if denial.subject_account_id != record.author() =>
            {
                touched.push(Watch::ForeignDenial(denial.subject_account_id));
            }
            DecodedRoomScopedControlAction::MemberTimedOut(timeout) => {
                touched.push(Watch::TimeoutsOf(timeout.subject_account_id));
            }
            DecodedRoomScopedControlAction::AdminAppointed(_) => {
                touched.push(Watch::AdminAppointments);
            }
            DecodedRoomScopedControlAction::ThreadUpdated(update) if update.moderates() => {
                touched.push(Watch::ThreadFlags(update.thread_id));
            }
            _ => {}
        }
        if let DecodedRoomScopedControlAction::Unknown(unknown) = record.action
            && unknown.is_critical()
        {
            touched.push(Watch::CriticalUnknown);
        }
        touched
    }

    /// The records a record's causal past continues through in its own
    /// scope: its previous operation, its causal parents and every record
    /// its header names there.
    pub(super) fn walk_edges(&self, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let record = &self.nodes[node];
        let scope = record.body().scope;
        let mut ids = record.parents();
        ids.extend(record.named());
        ids.into_iter()
            .filter_map(move |id| self.get(id))
            .filter(move |other| self.nodes[*other].body().scope == scope)
    }

    /// Walks a present record's causal past in its own scope once and keeps
    /// every chain's maximal operations there.
    pub(super) fn derive_frontier(&self, node: NodeId) -> Derived {
        #[cfg(test)]
        let _site = ancestry_site("frontier walk");
        let mut visited = BTreeSet::new();
        let mut stack: Vec<NodeId> = self.walk_edges(node).collect();
        let mut past = Vec::new();
        // Maxima a stub's own frontier names on chains its walk cannot enter:
        // its newest losses root the loss chains, and its frontier tops root
        // every other chain.
        let mut stub_tops: BTreeMap<usize, Vec<(u64, RoomOperationId)>> = BTreeMap::new();
        let mut incomplete = false;
        while let Some(current) = stack.pop() {
            if !visited.insert(current) {
                continue;
            }
            past.push(current);
            stack.extend(self.walk_edges(current));
            // A stub stands for a past the walk stops at: its newest losses
            // hold that past's losses and everything each one rests on, so
            // walk them as roots too.
            for stub in self.stub_edges(current) {
                for loss in &stub.newest_losses {
                    if let Some(loss) = self.get(*loss) {
                        stack.push(loss);
                    }
                }
                for (chain_ref, seq, id) in &stub.frontier {
                    let Some(chain) = self.chain_by_ref.get(chain_ref).copied() else {
                        incomplete = true;
                        continue;
                    };
                    if !self.stubs.contains_key(id)
                        && !self
                            .get(*id)
                            .is_some_and(|node| self.nodes[node].is_present())
                    {
                        incomplete = true;
                    }
                    if let Some(node) = self.get(*id)
                        && self.nodes[node].is_present()
                    {
                        stack.push(node);
                    }
                    stub_tops.entry(chain).or_default().push((*seq, *id));
                }
            }
        }
        let shadowed: BTreeSet<RoomOperationId> = past
            .iter()
            .filter_map(|current| self.nodes[*current].body().previous_operation_id)
            .collect();
        // A chain is linear only until it forks: on a linear chain its highest
        // stub shadows every record below it; on a forked one a stub shadows
        // only the records its own branch continued, and a record or stub
        // above it on that branch shadows it.
        let mut stubbed: BTreeMap<usize, Vec<(u64, RoomOperationId)>> = BTreeMap::new();
        for current in std::iter::once(node).chain(past.iter().copied()) {
            for (id, stub) in self.stub_edges_by_id(current) {
                let entries = stubbed.entry(stub.chain).or_default();
                if !entries.iter().any(|(_, other)| *other == id) {
                    entries.push((stub.seq, id));
                }
            }
        }
        for (chain, entries) in stub_tops {
            let target = stubbed.entry(chain).or_default();
            for entry in entries {
                if !target.contains(&entry) {
                    target.push(entry);
                }
            }
        }
        for (chain, entries) in &mut stubbed {
            entries.sort_unstable();
            if !self.chains[*chain].forked {
                *entries = entries.last().copied().into_iter().collect();
                continue;
            }
            let all = entries.clone();
            entries.retain(|(seq, id)| {
                !all.iter().any(|(other_seq, other_id)| {
                    other_id != id
                        && *other_seq > *seq
                        && self
                            .stubs
                            .get(other_id)
                            .is_some_and(|stub| self.stub_holds_id(stub, *id, *seq))
                })
            });
        }
        let mut maxima: BTreeMap<usize, Vec<NodeId>> = BTreeMap::new();
        for current in past {
            let record = &self.nodes[current];
            let below_stub = stubbed.get(&record.chain).is_some_and(|entries| {
                if !self.chains[record.chain].forked {
                    return entries.iter().any(|(seq, _)| record.seq() < *seq);
                }
                entries
                    .iter()
                    .any(|(seq, id)| self.stub_top_holds(*id, *seq, current, &mut BTreeSet::new()))
            });
            if !shadowed.contains(&record.id()) && !below_stub {
                maxima.entry(record.chain).or_default().push(current);
            }
        }
        for (chain, entries) in &mut stubbed {
            entries.retain(|(seq, id)| {
                !maxima.get(chain).is_some_and(|nodes| {
                    nodes.iter().any(|node| {
                        self.nodes[*node].seq() > *seq
                            && self.chain_prefix_holds(
                                self.nodes[*node].body().previous_operation_id,
                                *chain,
                                *id,
                                *seq,
                            )
                    })
                })
            });
        }
        stubbed.retain(|_, entries| !entries.is_empty());
        let mut public: BTreeMap<ChainRef, Vec<RoomOperationId>> = BTreeMap::new();
        for (chain, nodes) in &mut maxima {
            nodes.sort_unstable_by_key(|node| self.nodes[*node].id());
            let ids = nodes.iter().map(|node| self.nodes[*node].id()).collect();
            public.insert(self.chains[*chain].chain_ref, ids);
        }
        for (chain, entries) in &stubbed {
            let ids = public.entry(self.chains[*chain].chain_ref).or_default();
            ids.extend(entries.iter().map(|(_, id)| *id));
            ids.sort_unstable();
            ids.dedup();
        }
        Derived {
            public: Frontier { maxima: public },
            maxima,
            stubbed,
            partial_of: None,
            incomplete,
        }
    }

    /// Any record's causal frontier: from the stored frontiers its causal
    /// past reaches, else the full walk. What a stub records as its past.
    pub(super) fn causal_frontier(&self, node: NodeId) -> Derived {
        self.derive_frontier_from_bases(node)
            .unwrap_or_else(|| self.derive_frontier(node))
    }

    /// A loss's past frontier: from the stored frontiers its causal past
    /// reaches instead of walking it whole. Falls back to the full walk in a
    /// stub graph, which stays the oracle for the test cross-check.
    fn derive_past_frontier(&self, node: NodeId) -> Derived {
        #[cfg(test)]
        self.loss_frontier_builds
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(derived) = self.derive_frontier_from_bases(node) else {
            #[cfg(test)]
            self.loss_frontier_full_walks
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return self.derive_frontier(node);
        };
        #[cfg(test)]
        if super::checkpoint::cross_check_incremental_frontiers() {
            let fresh = self.derive_frontier(node);
            assert_eq!(
                derived.public, fresh.public,
                "a loss frontier differs from the full walk at {node}"
            );
            assert_eq!(
                self.frontier_tops(&derived),
                self.frontier_tops(&fresh),
                "a loss frontier's tops differ from the full walk at {node}"
            );
        }
        derived
    }

    /// The frontier of `node`'s causal past built from the stored frontiers
    /// of the records it reaches, walking only what lies above them: `None`
    /// when the graph holds a stub (the full walk handles its linear chains).
    ///
    /// A stored frontier is its own record's past, so its maxima are maxima
    /// of `node`'s past too. The walk stops at such a record; the records it
    /// visits are the delta. The deepest record is visited first, so every
    /// base is found before any of the records it holds: a base is deeper
    /// than all of them and is reached through deeper records. A delta record
    /// another frontier holds is already in that base's past and drops out,
    /// and a maximum a delta record names as its previous operation no longer
    /// is one. A checkpoint's kept frontier is a whole base too.
    fn derive_frontier_from_bases(&self, node: NodeId) -> Option<Derived> {
        #[cfg(test)]
        let _site = ancestry_site("frontier bases");
        if !self.stubs.is_empty() {
            return None;
        }
        let mut visited = BTreeSet::new();
        let mut bases = Vec::new();
        let mut heap: BinaryHeap<(u32, NodeId)> = BinaryHeap::new();
        self.push_frontier_edges(&mut heap, node);
        while let Some((_, current)) = heap.pop() {
            // A base found already holds this record's whole past: what the
            // walk would find below it is that base's maxima again.
            if bases.iter().any(|base| self.frontier_holds(*base, current)) {
                continue;
            }
            if !visited.insert(current) {
                continue;
            }
            if self.whole_frontier(current).is_some() {
                bases.push(current);
            } else {
                self.push_frontier_edges(&mut heap, current);
            }
        }
        #[cfg(test)]
        {
            use std::sync::atomic::Ordering::Relaxed;
            self.loss_frontier_visits
                .fetch_add(visited.len() as u64, Relaxed);
            self.loss_frontier_bases
                .fetch_add(bases.len() as u64, Relaxed);
        }
        // A base inside another base's past adds nothing.
        let bases: Vec<NodeId> = bases
            .iter()
            .copied()
            .filter(|base| {
                !bases
                    .iter()
                    .any(|other| other != base && self.frontier_holds(*other, *base))
            })
            .collect();
        let delta: Vec<NodeId> = visited
            .into_iter()
            .filter(|member| !bases.iter().any(|base| self.frontier_holds(*base, *member)))
            .collect();
        let shadowed: BTreeSet<RoomOperationId> = delta
            .iter()
            .filter_map(|member| self.nodes[*member].body().previous_operation_id)
            .collect();
        let mut maxima: BTreeMap<usize, Vec<NodeId>> = BTreeMap::new();
        let mut kept = BTreeSet::new();
        for base in &bases {
            let Some(frontier) = self.whole_frontier(*base) else {
                continue;
            };
            for member in frontier.maxima.values().flatten().copied() {
                if !kept.insert(member) || shadowed.contains(&self.nodes[member].id()) {
                    continue;
                }
                // A base that holds this maximum but does not keep it holds
                // another of its past's records above it.
                if bases.iter().any(|other| {
                    self.frontier_holds(*other, member) && !self.frontier_maximal(*other, member)
                }) {
                    continue;
                }
                maxima
                    .entry(self.nodes[member].chain)
                    .or_default()
                    .push(member);
            }
        }
        for member in delta {
            if shadowed.contains(&self.nodes[member].id()) {
                continue;
            }
            maxima
                .entry(self.nodes[member].chain)
                .or_default()
                .push(member);
        }
        let mut public: BTreeMap<ChainRef, Vec<RoomOperationId>> = BTreeMap::new();
        for (chain, nodes) in &mut maxima {
            nodes.sort_unstable_by_key(|member| self.nodes[*member].id());
            public.insert(
                self.chains[*chain].chain_ref,
                nodes
                    .iter()
                    .map(|member| self.nodes[*member].id())
                    .collect(),
            );
        }
        Some(Derived {
            public: Frontier::from_chains(public),
            maxima,
            stubbed: BTreeMap::new(),
            partial_of: None,
            incomplete: false,
        })
    }

    /// Pushes `node`'s walk edges into the deepest-first heap.
    fn push_frontier_edges(&self, heap: &mut BinaryHeap<(u32, NodeId)>, node: NodeId) {
        for edge in self.walk_edges(node) {
            heap.push((self.nodes[edge].depth, edge));
        }
    }

    /// A record's whole stored frontier, a loss's or a checkpoint's: reduced
    /// ones keep only the chains their rules read and cannot serve as a base.
    fn whole_frontier(&self, node: NodeId) -> Option<&Derived> {
        let record = &self.nodes[node];
        let whole =
            |frontier: &Derived| frontier.partial_of.is_none() && frontier.stubbed.is_empty();
        record
            .frontier
            .as_ref()
            .filter(|frontier| whole(frontier))
            .or_else(|| {
                record
                    .whole_past_frontier
                    .as_deref()
                    .filter(|frontier| whole(frontier))
            })
            .or_else(|| {
                record
                    .checkpoint_frontier
                    .get()
                    .filter(|frontier| whole(frontier))
            })
    }

    /// Whether the whole stored frontier of `base` holds `node`.
    fn frontier_holds(&self, base: NodeId, node: NodeId) -> bool {
        self.whole_frontier(base)
            .is_some_and(|frontier| self.contains(frontier, node))
    }

    /// Whether `node` is one of the maxima of `base`'s whole stored frontier.
    fn frontier_maximal(&self, base: NodeId, node: NodeId) -> bool {
        self.whole_frontier(base).is_some_and(|frontier| {
            frontier
                .maxima
                .get(&self.nodes[node].chain)
                .is_some_and(|maxima| maxima.contains(&node))
        })
    }

    /// Every denial of `node`'s own author in its causal past, itself
    /// included when it is one. Reads the author's own index and keeps the
    /// denials `node` reaches, instead of carrying every author's list (A3).
    fn derive_self_denials_seen(&self, node: NodeId) -> Vec<NodeId> {
        #[cfg(test)]
        let _site = ancestry_site("self denials");
        #[cfg(test)]
        if !self_denial_index() {
            return self.derive_self_denials_seen_walk(node);
        }
        let record = &self.nodes[node];
        let author = record.author();
        let scope = record.body().scope;
        let mut seen: Vec<NodeId> = self
            .self_denials_by_author
            .get(&author)
            .into_iter()
            .flatten()
            .copied()
            .filter(|denial| {
                // A record's past holds only shallower records: a denial at
                // its depth or deeper, such as a concurrent fork's, is
                // skipped without a frontier test (round 8, OWN-7).
                let earlier = &self.nodes[*denial];
                earlier.is_present()
                    && (*denial == node || earlier.depth < record.depth)
                    && earlier.body().scope == scope
                    && self.self_denial_in_past(node, *denial)
            })
            .collect();
        seen.sort_unstable();
        seen.dedup();
        #[cfg(test)]
        if cross_check_self_denials() && self.stubs.is_empty() {
            // A stub's kept evidence is its newest losses, not its whole
            // past, so the parent-union list cannot state this answer there;
            // pruned peers are checked against the unpruned ones instead (see
            // the pruned-rejoin test).
            let mut oracle: Vec<NodeId> = self.nodes[node]
                .self_denials_seen_all
                .iter()
                .copied()
                .filter(|denial| self.nodes[*denial].author() == author)
                .collect();
            oracle.sort_unstable();
            oracle.dedup();
            assert_eq!(seen, oracle, "the self-denial index differs at {node}");
        }
        seen
    }

    /// Whether `denial` lies in `node`'s causal past, itself included. The
    /// newest losses in that past already hold every older loss in their
    /// frontiers, so a denial is one of them or lies in one's frontier: no
    /// walk is needed. A stub graph falls back to the stub-aware `in_past`.
    fn self_denial_in_past(&self, node: NodeId, denial: NodeId) -> bool {
        if denial == node {
            return true;
        }
        if self.stubs.is_empty() {
            let newest = &self.nodes[node].newest_losses;
            if newest.contains(&denial) {
                return true;
            }
            return newest.iter().any(|loss| {
                self.nodes[*loss]
                    .frontier
                    .as_ref()
                    .is_some_and(|frontier| self.contains(frontier, denial))
            });
        }
        self.nodes[denial].depth < self.nodes[node].depth && self.in_past(node, denial)
    }

    /// The test-only parent union the author index is checked against: every
    /// author's denials in the node's causal past, itself included.
    #[cfg(test)]
    fn derive_self_denials_seen_all(&self, node: NodeId) -> Vec<NodeId> {
        let author = self.nodes[node].author();
        let mut seen: Vec<NodeId> = self
            .walk_edges(node)
            .flat_map(|parent| self.nodes[parent].self_denials_seen_all.iter().copied())
            .collect();
        if matches!(
            self.nodes[node].action,
            DecodedRoomScopedControlAction::Denial(ref denial)
                if denial.subject_account_id == author
        ) {
            seen.push(node);
        }
        seen.sort_unstable();
        seen.dedup();
        seen
    }

    /// The parent-union derivation the index replaces, kept for the A3
    /// measurement's before numbers. It misses a denial reachable only
    /// through a stub, which the author index's stub-aware `in_past` finds.
    #[cfg(test)]
    fn derive_self_denials_seen_walk(&self, node: NodeId) -> Vec<NodeId> {
        let mut seen: Vec<NodeId> = self
            .walk_edges(node)
            .flat_map(|parent| self.nodes[parent].self_denials_seen.iter().copied())
            .collect();
        if matches!(
            self.nodes[node].action,
            DecodedRoomScopedControlAction::Denial(ref denial)
                if denial.subject_account_id == self.nodes[node].author()
        ) {
            seen.push(node);
        }
        seen.sort_unstable();
        seen.dedup();
        seen
    }

    /// On `chain`, when no fork touches it, the highest sequence up to which
    /// every record lies inside `frontier` ([`Graph::contains`]), and whether
    /// a record above it may still lie inside (round 12): `None` on a forked
    /// chain. On a linear chain a record lies inside when a stub's top there
    /// lies above it, or a maximal operation's sequence is at least its own:
    /// below the maximal's `held_from` by its sequence alone, and from there
    /// as the one ancestor at its sequence. Above that, only a frontier with
    /// no maxima on the chain that reads its loss's causal past, or an
    /// incomplete one, may still hold a record.
    pub(super) fn inside_up_to(&self, frontier: &Derived, chain: usize) -> Option<(u64, bool)> {
        if self.chains[chain].forked {
            return None;
        }
        let stubbed = frontier
            .stubbed
            .get(&chain)
            .into_iter()
            .flatten()
            .map(|(top, _)| top.saturating_sub(1))
            .max()
            .unwrap_or(0);
        Some(match frontier.maxima.get(&chain) {
            Some(maxima) => {
                let top = maxima
                    .iter()
                    .map(|maximal| self.nodes[*maximal].seq())
                    .max()
                    .unwrap_or(0);
                (stubbed.max(top), frontier.incomplete)
            }
            None => (stubbed, frontier.partial_of.is_some()),
        })
    }

    /// Whether `node` lies inside `frontier`: an ancestor-or-self of one of
    /// its chain's maximal operations there. On a linear chain a record below
    /// a stub is inside by its sequence alone; once the chain forks, only the
    /// stub's own branch holds it (P-SPACE-CHECKPOINTS SC4b).
    pub(super) fn contains(&self, frontier: &Derived, node: NodeId) -> bool {
        let record = &self.nodes[node];
        let seq = record.seq();
        if let Some(entries) = frontier.stubbed.get(&record.chain) {
            if !self.chains[record.chain].forked {
                if entries.iter().any(|(top, _)| seq < *top) {
                    return true;
                }
            } else if entries
                .iter()
                .any(|(top_seq, id)| self.stub_top_holds(*id, *top_seq, node, &mut BTreeSet::new()))
            {
                return true;
            }
        }
        let Some(maxima) = frontier.maxima.get(&record.chain) else {
            return frontier
                .partial_of
                .and_then(|loss| self.get(loss))
                .is_some_and(|loss| self.in_past(loss, node));
        };
        let forked = self.chains[record.chain].forked;
        let inside = maxima.iter().any(|maximal| {
            let maximal_record = &self.nodes[*maximal];
            let top = maximal_record.seq();
            top >= seq
                && (if seq < maximal_record.held_from {
                    !forked
                        || self.chain_prefix_holds(
                            maximal_record.body().previous_operation_id,
                            record.chain,
                            record.id(),
                            seq,
                        )
                } else {
                    self.ancestor(*maximal, top - seq) == Some(node)
                })
        });
        inside
            || (frontier.incomplete
                && frontier
                    .partial_of
                    .and_then(|loss| self.get(loss))
                    .is_some_and(|loss| self.in_past(loss, node)))
    }

    /// Whether every present Space record lies in the causal past of the
    /// Space anchors the same-scope `roots` name. Anchors only move forward
    /// along a chain, so naming every present Space head covers every record
    /// below it: each present record is an ancestor-or-self of one head. A
    /// fork's other branch is a head of its own, so naming only the highest
    /// sequence cannot hide it.
    pub(super) fn space_anchor_covers_present(
        &self,
        roots: impl IntoIterator<Item = NodeId>,
    ) -> bool {
        #[cfg(test)]
        if super::checkpoint::cross_check_live_digests() {
            assert_eq!(
                self.space_heads,
                self.derive_space_heads(),
                "the maintained Space heads differ from the present records"
            );
        }
        let mut named = BTreeSet::new();
        for root in roots {
            for head in self.nodes[root].anchor_heads() {
                let Some(node) = self.get(head) else {
                    return false;
                };
                let record = &self.nodes[node];
                if record.channel().is_some() {
                    continue;
                }
                named.insert(node);
            }
        }
        self.space_heads.is_subset(&named)
    }

    /// The present Space heads from every present record's parent and
    /// previous edges, the oracle [`Graph::space_heads`] is checked against.
    #[cfg(test)]
    fn derive_space_heads(&self) -> BTreeSet<NodeId> {
        let present: BTreeSet<NodeId> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, record)| record.channel().is_none() && record.is_present())
            .map(|(node, _)| node)
            .collect();
        let mut followed = BTreeSet::new();
        for node in &present {
            for parent in self.nodes[*node].parents() {
                if let Some(parent) = self.get(parent)
                    && present.contains(&parent)
                {
                    followed.insert(parent);
                }
            }
        }
        present.difference(&followed).copied().collect()
    }

    /// Each chain `frontier` holds to its top: its highest maximal operation,
    /// by sequence and then id, a stub's included (P-SPACE-CHECKPOINTS SC4b).
    pub(super) fn frontier_tops(
        &self,
        frontier: &Derived,
    ) -> BTreeMap<usize, (u64, RoomOperationId)> {
        let mut tops: BTreeMap<usize, (u64, RoomOperationId)> = BTreeMap::new();
        for (chain, entries) in &frontier.stubbed {
            for (seq, id) in entries {
                let top = tops.entry(*chain).or_insert((*seq, *id));
                *top = (*top).max((*seq, *id));
            }
        }
        for (chain, maxima) in &frontier.maxima {
            for maximal in maxima {
                let record = &self.nodes[*maximal];
                let top = tops.entry(*chain).or_insert((record.seq(), record.id()));
                *top = (*top).max((record.seq(), record.id()));
            }
        }
        tops
    }

    /// The chain operation `steps` positions below `node`.
    pub(super) fn ancestor(&self, node: NodeId, mut steps: u64) -> Option<NodeId> {
        let mut current = node;
        let mut level = 0;
        while steps > 0 {
            if steps & 1 == 1 {
                current = *self.nodes[current].up.get(level)?;
            }
            steps >>= 1;
            level += 1;
        }
        Some(current)
    }

    /// Whether `other` lies in `node`'s causal past in its own scope, walking
    /// only records deeper than `other`: one no deeper never rests on it
    /// (P-SPACE-AUTHZ, an anchor's past).
    pub(super) fn reaches(&self, node: NodeId, other: NodeId) -> bool {
        let floor = self.nodes[other].depth;
        let mut visited = BTreeSet::new();
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            #[cfg(test)]
            self.count_ancestry_visit();
            if current == other && current != node {
                return true;
            }
            let deeper = current == node || self.nodes[current].depth > floor;
            if deeper && visited.insert(current) {
                if self
                    .stub_edges(current)
                    .any(|stub| stub.depth > floor && self.stub_holds(stub, other))
                {
                    return true;
                }
                stack.extend(self.walk_edges(current));
            }
        }
        false
    }

    /// [`Self::reaches`], memoised per `other`: every record the walk decides
    /// is kept, so asking from many records -- a chain of them each deeper
    /// than `other` -- walks each record above `other` once, never once per
    /// record asked from. Only records deeper than `other` are entered, as
    /// in [`Self::reaches`].
    ///
    /// The memo stays exact because a present record never gains a new
    /// same-scope ancestor (later arrivals are descendants) and a stub's
    /// recorded frontier is never edited in place. A path that breaks either
    /// must clear `reach_memo`, as [`Self::remove_one`] does.
    pub(super) fn reaches_memo(&self, node: NodeId, other: NodeId) -> bool {
        if node == other {
            return false;
        }
        let floor = self.nodes[other].depth;
        let mut all = self
            .reach_memo
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if all.values().map(BTreeMap::len).sum::<usize>() > REACH_MEMO_ENTRIES {
            all.clear();
        }
        let memo = all.entry(other).or_default();
        let mut stack = vec![node];
        while let Some(&current) = stack.last() {
            if memo.contains_key(&current) {
                stack.pop();
                continue;
            }
            if current != node && self.nodes[current].depth <= floor {
                memo.insert(current, false);
                stack.pop();
                continue;
            }
            #[cfg(test)]
            self.count_ancestry_visit();
            if self
                .stub_edges(current)
                .any(|stub| stub.depth > floor && self.stub_holds(stub, other))
            {
                memo.insert(current, true);
                stack.pop();
                continue;
            }
            let parents: Vec<NodeId> = self.walk_edges(current).collect();
            if parents
                .iter()
                .any(|parent| *parent == other || memo.get(parent) == Some(&true))
            {
                memo.insert(current, true);
                stack.pop();
                continue;
            }
            let unknown: Vec<NodeId> = parents
                .into_iter()
                .filter(|parent| !memo.contains_key(parent))
                .collect();
            if unknown.is_empty() {
                memo.insert(current, false);
                stack.pop();
            } else {
                stack.extend(unknown);
            }
        }
        memo.get(&node).copied().unwrap_or(false)
    }

    /// Whether `other` lies in `node`'s causal past in its own scope: the
    /// fallback for a derived clock naming a stub, which contributes no
    /// entries for the chains it held. Without a stub it walks only records
    /// deeper than `other`: one no deeper never rests on it. A stub makes a
    /// chain linear by sequence below it (P-SPACE-CHECKPOINTS SC4b), so a
    /// fork there can sit at any depth and the full walk decides.
    pub(super) fn in_past(&self, node: NodeId, other: NodeId) -> bool {
        if !self.stubs.is_empty() {
            return self.in_past_through_stubs(node, other);
        }
        let floor = self.nodes[other].depth;
        if node == other || self.nodes[node].depth <= floor {
            return false;
        }
        let mut visited = BTreeSet::new();
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            #[cfg(test)]
            self.count_ancestry_visit();
            if current == other && current != node {
                return true;
            }
            if visited.insert(current) && (current == node || self.nodes[current].depth > floor) {
                if self
                    .stub_edges(current)
                    .any(|stub| self.stub_holds(stub, other))
                {
                    return true;
                }
                stack.extend(self.walk_edges(current));
            }
        }
        false
    }

    /// The full causal-past walk, for a graph holding a stub: no depth bound,
    /// since a record below a stub is inside it by its chain sequence alone.
    fn in_past_through_stubs(&self, node: NodeId, other: NodeId) -> bool {
        let mut visited = BTreeSet::new();
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            #[cfg(test)]
            self.count_ancestry_visit();
            if current == other && current != node {
                return true;
            }
            if visited.insert(current) {
                if self
                    .stub_edges(current)
                    .any(|stub| self.stub_holds(stub, other))
                {
                    return true;
                }
                stack.extend(self.walk_edges(current));
            }
        }
        false
    }

    /// Test oracle for [`Graph::in_past`]: the full causal-past walk it ran
    /// before the depth bound, kept as an independent copy of the fallback.
    #[cfg(test)]
    pub(super) fn in_past_oracle(&self, node: NodeId, other: NodeId) -> bool {
        let mut visited = BTreeSet::new();
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            if current == other && current != node {
                return true;
            }
            if visited.insert(current) {
                if self
                    .stub_edges(current)
                    .any(|stub| self.stub_holds(stub, other))
                {
                    return true;
                }
                stack.extend(self.walk_edges(current));
            }
        }
        false
    }
}

/// The chain reference of an operation's device chain in its scope.
fn chain_ref(body: &RoomScopedOperationIdBody) -> Option<ChainRef> {
    derive_room_scoped_chain_ref(&RoomScopedChainRefIdBody {
        version: WireVersion::new(),
        scope: body.scope,
        account_id: body.author_account_id,
        device_id: body.author_device_id,
        device_generation: body.author_device_generation,
    })
    .ok()
}

#[cfg(test)]
impl Graph {
    /// Counts one record examination in an ancestry walk, by call site.
    fn count_ancestry_visit(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        self.ancestry_walk_visits.fetch_add(1, Relaxed);
        let site = ANCESTRY_SITE.with(std::cell::Cell::get);
        *self
            .ancestry_visits_by_site
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .entry(site)
            .or_default() += 1;
    }

    /// Adds one `make_present` step's elapsed time, by step.
    fn add_make_present_step_nanos(&self, step: &'static str, elapsed: std::time::Duration) {
        *self
            .make_present_nanos_by_step
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .entry(step)
            .or_default() += elapsed.as_nanos() as u64;
    }

    /// Estimated bytes of this graph's own structures, excluding the signed
    /// operation bodies every record shares by `Arc`: what a kept digest
    /// evaluator costs on top of the live graph.
    pub(super) fn estimated_bytes(&self) -> usize {
        use std::mem::size_of;
        fn index_bytes<K>(map: &BTreeMap<K, Vec<NodeId>>) -> usize {
            map.len() * 48
                + map
                    .values()
                    .map(|nodes| nodes.capacity() * size_of::<NodeId>())
                    .sum::<usize>()
        }
        let mut bytes = size_of::<Self>();
        // A clock's inline entries or wide parts are shared between every
        // record holding that clock: count each allocation once.
        let mut clock_allocations = std::collections::BTreeSet::new();
        let mut newest_loss_arenas: BTreeSet<*const Vec<NodeId>> = BTreeSet::new();
        for record in &self.nodes {
            bytes += size_of::<Node>();
            bytes += record.up.capacity() * size_of::<NodeId>();
            if newest_loss_arenas.insert(Arc::as_ptr(&record.newest_losses)) {
                bytes += record.newest_losses.capacity() * size_of::<NodeId>();
            }
            bytes += record.self_leaves_seen.capacity() * size_of::<NodeId>();
            bytes += record.self_denials_seen.capacity() * size_of::<NodeId>();
            bytes += record.clocks.len() * (size_of::<(SubjectId, subject::DerivedClock)>() + 24);
            for clock in record.clocks.values() {
                bytes += clock.estimated_bytes(&mut clock_allocations);
            }
            bytes += size_of_val(record.header.writes.as_slice());
            bytes += size_of_val(record.header.reads.as_slice());
            bytes += size_of_val(record.header.authority.as_slice());
            for frontier in record
                .frontier
                .iter()
                .chain(record.whole_past_frontier.as_deref())
                .chain(record.checkpoint_frontier.get())
            {
                // The frontier's own struct sits inline in the node; only its
                // maps are heap.
                bytes += super::derived_frontier_size(frontier)
                    .1
                    .saturating_sub(size_of::<Derived>());
            }
            if let Some(coverage) = record.coverage.get() {
                bytes += coverage
                    .seen
                    .as_ref()
                    .map_or(0, |seen| seen.capacity() * size_of::<RoomOperationId>());
            }
        }
        bytes += self.by_id.len() * (size_of::<(RoomOperationId, NodeId)>() + 24);
        for chain in &self.chains {
            bytes += size_of::<Chain>() + chain.nodes.capacity() * size_of::<NodeId>();
        }
        bytes += self.chain_by_ref.len() * (size_of::<(ChainRef, usize)>() + 24);
        bytes += index_bytes(&self.waiting)
            + index_bytes(&self.namers)
            + index_bytes(&self.offers_by_link)
            + index_bytes(&self.acceptances_by_offer)
            + index_bytes(&self.closes_by_offer)
            + index_bytes(&self.self_losses_by_key)
            + index_bytes(&self.foreign_denials)
            + index_bytes(&self.denials_by_chain)
            + index_bytes(&self.bans_of)
            + index_bytes(&self.denials_naming)
            + index_bytes(&self.self_denials_by_author)
            + index_bytes(&self.buckets);
        for stub in self.stubs.values() {
            bytes += size_of::<Stub>() + stub.newest_losses.capacity() * size_of::<NodeId>();
        }
        bytes += self.stub_reach.len() * (size_of::<(RoomOperationId, RoomOperationId)>() + 24);
        for frontier in self.seeded_frontiers.values() {
            bytes += size_of::<Frontier>()
                + frontier
                    .maxima
                    .values()
                    .map(|maxima| maxima.capacity() * size_of::<RoomOperationId>() + 24)
                    .sum::<usize>();
        }
        bytes += self.seeded_digests.len() * size_of::<CheckpointDigest>();
        bytes
    }
}
