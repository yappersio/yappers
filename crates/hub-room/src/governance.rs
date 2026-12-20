//! The subject-model governance evaluator (ADR 0055 plan slice S46k): every
//! room-scoped GOVERNANCE operation is a *record* with a header (plan slice
//! S46j) naming the subjects it writes and reads, their clocks, and the
//! records that prove its author's right. Its verdict is judged from those
//! named records and from the *frontiers* of the losses that may take what it
//! relies on, never by refolding history. Since plan slice S46m admission
//! and authoring go through it: a record's body carries its header
//! (`input`), an author drafts the header it signs (`author`), every
//! governance read goes through the [`GovernanceState`] it builds (`state`),
//! and the store keeps what `store` reads off it. Today's fold
//! (`scoped_space`) stays the oracle it is tested against.
//!
//! # Records, presence and verdicts
//!
//! [`GovernanceEvaluator::insert`] takes records with their headers, in any
//! order and any batch split. A record is *present* once every record it
//! names is present -- its previous operation, its causal parents, every
//! record its header names, and the record an unassignment, Admin removal,
//! access revocation or unpin reads its subject off -- and its structure
//! holds:
//!
//! - its chain is continuous (ADR 0055 design erratum E2): `author_seq` 1
//!   has no previous operation, and any later one names its own chain's
//!   operation at `author_seq - 1`; a gap is `Reject(ChainGap)`;
//! - its header writes exactly the subjects its action implies and reads
//!   only subjects its kind may consult (see `subject`);
//! - each subject's clock is derived from the heads its write supersedes or
//!   its read names as seen: their pointwise maximum, plus a write's own dot.
//!   A named head must write the subject, and a write whose join already
//!   holds its own chain at or past its dot is refused. A head pruned to a
//!   stub contributes the write clock the stub kept for that subject, so a
//!   pruned head never makes the clock fall back to the causal past.
//!
//! `Reject` is only ever self-contained invalidity -- shape, clocks, chain
//! continuity, a record the action names being of the wrong kind or for
//! another subject, or a permission its named sources never gave. A record
//! refused because of another record's standing (an invite accepted or
//! cancelled already, a live duplicate grant or pin, a deleted role, a
//! category archived already, another channel's epoch, a loss that takes
//! nothing from a record's subject, another account's record of a device
//! loss in a channel the device's account still reads) is stored without
//! effect instead, so no verdict depends on arrival order. A creation of a
//! channel, category or key epoch is refused as a duplicate only by one of
//! the same id with a lower operation id that has effect or is held: a
//! copy that cannot have effect -- dated ahead, waiting, or signed without
//! the right to create -- never takes the id from the creation that has it.
//!
//! A present record's verdict ([`GovernanceVerdict`]) is `Pending` while it
//! is dated more than [`FUTURE_DATED_MS`] ahead of the supplied clock or a
//! parent is neither admitted nor held, else its kind's rule: today's rule
//! (`scoped_space`), with every "had seen" read either off a clock of a
//! subject both records share or off a loss's frontier. A device fork voids
//! nothing by itself (erratum E1).
//!
//! # Frontiers
//!
//! When a loss -- a denial, an unassignment, a role update or deletion, an
//! Admin removal, a channel access revocation, a device loss -- becomes
//! present, its causal past in
//! its own scope is walked once and stored as every maximal operation of
//! every chain found there ([`Frontier`], errata E2, E3 and E11). A record
//! lies inside a frontier exactly when it is an ancestor-or-self of one of
//! those operations, which a jump table over each chain answers in
//! O(log n). The chain set comes from the past alone, so every device
//! derives the same frontier whatever it admitted first.
//!
//! In the Space scope a record keeps a source a valid loss takes only when
//! it lies inside that loss's frontier; in a channel, only when it lies
//! inside the frontier of every valid record of that loss there, and it is
//! `Held` while there is none. A loss never judges itself (erratum E9), and
//! a record of a loss authored by the loss's own subject is judged against
//! the loss's other records, or only itself where there is none (E4).
//!
//! # Ownership
//!
//! The Space's ownership is a chain of records (ADR 0063): its genesis
//! makes the founder owner, and each handover hands it on. The owner offers
//! the Space (`OWNERSHIP_OFFERED`, naming its ownership record first, the
//! heir and the heir's incarnation); the heir's `OWNERSHIP_ACCEPTED` of the
//! offer is the new owner's ownership record and the old owner's loss;
//! either side closes an open offer (`OWNERSHIP_OFFER_CLOSED`). All three
//! write the `OWNER` subject (`SPACE_FIELD(owner)`), and no clock a record
//! states and no timestamp decides an owner: "had seen" is the frontier of a
//! loss or the causal past.
//!
//! An acceptance stands when it and its offer bind -- the offer's author
//! owns the link it names, the named incarnation founds one of the heir,
//! the acceptance's author is the heir -- both are due, and it had seen no
//! close of the offer. One that had seen another standing acceptance of the
//! same link is late. The rest are the link's contenders: one is the
//! handover; several are a dispute, in which none has effect and the Space
//! has no owner until all but one heir step back (a close of its own offer
//! that had seen its acceptance and a rival). Once a link has a contender
//! it is spent: ownership never flows back to its old owner. None of this
//! reads a verdict of a membership, a denial or a permission. The handover
//! itself has effect unless a kick, ban or leave of the heir's incarnation
//! lies in its frontier. [`GovernanceEvaluator::owner`] and the snapshot's
//! view report the owner of the chain's last unspent link.
//!
//! An owner names its ownership record first. It stands at a record while
//! every contender of its handover keeps the record: inside the
//! contender's frontier in the Space scope, inside the frontiers of its
//! records in a channel -- an acceptance reaches a channel as every loss
//! does. The owner keeps every right until the acceptance. Where its
//! ownership is taken the author stands as a member of the incarnation the
//! record names, having held every bit, and for the content judge the
//! ownership counts as an Admin appointment the acceptance removed. A
//! denial of an owner it faces -- the owner of the latest link it had seen,
//! or of a later link whose frontier does not hold it, so a lagging chain's
//! kick of the new owner, or a leave from the heir's own lagging device,
//! meets the owner too (ADR 0055 owner decision 91 as amended) -- and a role
//! assigned to the owner the assignment had seen have no effect. No loss
//! cuts an acceptance, and an acceptance keeps the join it rests on from
//! every denial it had not seen. Admin appointments and removals, offers and
//! the Space's deletion need the author's ownership to stand at the record.
//!
//! An acceptance also rests on its invite's issuer's right to invite (plan
//! slice S39): the invite's named sources are judged again at the
//! acceptance, so a loss taking `invite` from the issuer in the
//! acceptance's causal past leaves it without effect; one whose frontier
//! holds the acceptance, or one concurrent with it however either is dated
//! -- a lagging device's leave or kick -- keeps it (ADR 0055 decision 92 as
//! amended 2026-11-12). The owner's invite loses effect only through a transfer of its
//! ownership, when the old owner's member standing lacks `invite`.
//!
//! # Cuts and ranking
//!
//! Losses that cut each other's authors form strongly connected components
//! of the *cut graph*, rebuilt whenever a loss arrives or a loss's verdict
//! changes. Only admitted or held losses join one: a pending, future-dated
//! or refused record never suppresses a loss. Inside one, losses are ranked
//! by the precedence their named authority proves (owner, Admin, role
//! holder, member) -- an owner naming the genesis it founded or an effective
//! transfer to it, an Admin naming an effective appointment of the
//! incarnation it names: a loss that a higher-ranked accepted loss cuts is
//! suppressed, and so is one that a loss of equal standing cuts -- no time
//! or id tie-break (erratum E5), so peers kicking each other are both void.
//! An accepted loss ignores the cuts of its own component.
//!
//! # Incremental evaluation
//!
//! Every evaluation logs what it read: records by id, and the buckets of
//! records writing a subject or a family of subjects. A record whose
//! presence or verdict changes re-judges exactly the records that read it.
//! Evaluation is a pure function of the stored records and the supplied
//! clock, so an incremental evaluation equals a from-scratch one in any
//! arrival order.
//!
//! # Removal
//!
//! [`GovernanceEvaluator::remove`] takes out records a device does not
//! store -- rejected, or still waiting -- and every stored record naming one
//! of them however indirectly, since a device storing a record stores what
//! it names. Their slots stay, reached by no index: their ids, chains,
//! buckets, the records they wait for or name, their reads, and their place
//! in the cut graph go. Exactly the records whose judgments read one of them
//! -- by id or through a bucket it wrote -- and the losses the cut graph
//! connected to one are judged again, so the evaluator equals one that
//! never saw them. It costs what inserting them did, never a reload.
//!
//! # Store bound
//!
//! A device stores at most [`REMOVED_CHAIN_BOUND`] Space-scope records of a
//! chain above the frontier of a valid loss that removed its author or
//! revoked its device (erratum E6): while no later valid incarnation of the
//! author exists. For an author removed, rejoined and removed again, the
//! floor is that of the removal of its latest incarnation. A record another
//! account's stored record names is exempt. The bound is checked on
//! insertion against the verdicts held then; a refused record is not stored,
//! and the device pulls it again later.
//!
//! # Costs
//!
//! A frontier is walked once, over its loss's causal past. Admitting a loss
//! checks it against every stored loss once, and a loss's verdict change
//! ranks again only the losses the cut graph connects it to (see `cuts`).
//! Three judgments scan one subject's
//! records pairwise, O(k^2) in the k records of that subject: an invite's
//! acceptances and cancellations, a message's pins and unpins, and a role's
//! writes (its mask and its reductions). Honest subjects hold a handful;
//! bounding a hot one is T-G13, which plan slice S46i measures. The
//! [`GovernanceState`] every read goes through, with the
//! [`GovernanceSnapshot`] a content judgment reads, is kept one change at a
//! time (P-SPACE-CHECKPOINTS slice SC1, [`GovernanceEvaluator::current_state`]):
//! a change recomputes the parts of the records, channels and accounts that
//! read what it changed, never the whole state.
//!
//! # Differences from today's fold
//!
//! Each is intentional (design section 3.1.12 and the errata); the oracle test
//! leaves the records they touch out of its comparison:
//!
//! 1. Grants must be named: a use counts only the sources its header names,
//!    so a grant, role version or access grant it did not name never
//!    validates it, and a role update it did not see adds no bit.
//! 2. Keep is set membership in a frontier, not `author_seq <= cutoff`: a
//!    denial's or record's stated cutoffs only have to cover its causal past.
//! 3. Mutual cuts are ranked (above), not settled by up to eight passes.
//! 4. Races are decided by clocks and the conflict order, not canonical
//!    order: an acceptance beats any cancellation outside its causal past
//!    (erratum E8), concurrent acceptances of one invite are ordered by
//!    precedence, time and id, and concurrent archives of one category
//!    both stand.
//! 5. A second `INITIAL` epoch announcement of a channel is its own `EPOCH`
//!    subject and stands.
//! 6. A reference that names no operation -- a channel, a category, an epoch
//!    id, the Space's genesis -- waits (`Pending`) instead of being refused,
//!    since it may still arrive.
//! 7. Concurrent acceptances of one ownership are a dispute with no owner
//!    (ADR 0063), not settled by canonical order.
//! 8. An acceptance weighs only the sources its invite names, again
//!    difference 1: a grant or role write the invite did not name keeps no
//!    issuer's `invite` right at the acceptance (plan slice S39).
//! 9. The fold has no ownership chain like this one: it reads the owner of
//!    whatever its passes admitted, positionally in the Space scope and as
//!    the final owner in channels, and it has no disputes or spent links
//!    (ADR 0063). Plan slice S46h removes the fold, so the oracle test
//!    leaves histories with ownership offers, acceptances and closes out
//!    whole instead of chasing parity; the evaluator's own
//!    order-independence, fixed-point and frontier tests still run over
//!    them.
//!
//! Pins keep today's set semantics and a role deletion stays final (erratum
//! E12).
//!
//! # Records this build cannot apply
//!
//! A record whose action kind, a value or critical field of its action, or a
//! subject its header names this build does not know (P-FORWARD-COMPAT slice
//! 4) is stored as signed and becomes present as any record does -- its
//! parents, its named records and its clocks -- with no check of its subjects
//! against its action. Its verdict is
//! `NoEffect(UnknownToThisBuild)` when its author stands as a member there,
//! so every record resting on it is judged as usual and keeps the member
//! list, bans and key epochs moving. A critical one (an odd code or a
//! critical field) is no different (owner decision 2026-11-29, never-brick
//! SP-3): it lacks effect itself, changes no other record's verdict and never
//! stops a device from signing, so no single record can freeze a Space. Only key management
//! waits, for every device but the owner's, while one stands whose author
//! holds `MANAGE_SPACE` now (`GovernanceState::keys_held_back_for`): a rule
//! this build cannot read may have narrowed who reads the channels. A newer build folds the same
//! stored bytes with the kind known.
//!
//! So a kind added later must never be refused from a member by a build that
//! knows it: devices without it have stored the record, and what they signed
//! next rests on it and would wait for good. `SPACE_PERSONAL_SOUNDS_SET`,
//! which 0.0.2 does not know, is the first. One whose author lacks
//! `manage_sounds` has no effect; one that does not say what the kind means
//! -- its body does not read, it lies in a channel's scope, or its header
//! names another subject -- is a record this build cannot apply.
//!
//! # Checkpoints
//!
//! A `GOVERNANCE_CHECKPOINT` (P-SPACE-CHECKPOINTS sections 2 and 3) commits to
//! the Space's governance at its own causal frontier: the covered frontier,
//! the current-state rows and the stubs of what it lets a device prune. It
//! needs no bit, only its author's standing as a member, and has effect once
//! due -- `GOVERNANCE_CHECKPOINT_DUE_RECORDS` records or
//! `GOVERNANCE_CHECKPOINT_DUE_BYTES` above the effective checkpoint it names --
//! when its roots equal this device's recomputation from the covered records
//! alone (`checkpoint`), which every device holding them reaches alike. It
//! changes no other record's verdict.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scoped_control::{RoomChannelAccessMode, decode_room_scoped_control_action},
    room_scoped_governance::GovernanceHeader,
    room_scoped_operation::SignedRoomScopedOperation,
};

use crate::ScopedRejectReason;

mod author;
mod checkpoint;
mod cuts;
mod graph;

#[cfg(test)]
pub(crate) use checkpoint::{
    with_rules_version, without_coverage_cross_check, without_digest_cross_check,
    without_frontier_cross_check, without_live_digest_cross_check, without_live_digest_fast_path,
    without_space_rows_cross_check, without_stub_cross_check, without_stub_delta_cross_check,
};

/// Test-only: whether an acceptance binds to an invite through the decoded
/// records alone.
#[cfg(test)]
impl GovernanceEvaluator {
    pub(crate) fn acceptance_context_for_test(
        &self,
        acceptance: RoomOperationId,
        invite: RoomOperationId,
    ) -> bool {
        let (Some(acceptance), Some(invite)) = (self.graph.get(acceptance), self.graph.get(invite))
        else {
            return false;
        };
        rules::Ctx::new(&self.graph, &self.cuts, self.now_ms).acceptance_context(acceptance, invite)
    }
}

/// Test-only: runs `run` with every loss keeping its whole frontier (see
/// `graph::Graph::reduce_frontier`).
#[cfg(test)]
pub(crate) fn with_whole_loss_frontiers<T>(run: impl FnOnce() -> T) -> T {
    graph::WHOLE_LOSS_FRONTIERS.with(|whole| whole.set(true));
    let result = run();
    graph::WHOLE_LOSS_FRONTIERS.with(|whole| whole.set(false));
    result
}
#[cfg(test)]
pub(crate) use cuts::{without_cut_index, without_cut_index_cross_check};
#[cfg(test)]
pub(crate) use graph::{
    without_frontier_index, without_frontier_index_cross_check, without_link_class_index,
    without_newest_loss_cross_check, without_reduced_frontier_cross_check,
    without_self_denial_cross_check, without_self_denial_index,
};
#[cfg(test)]
pub(crate) use reader_index::{dependents_nanos, reader_visits, without_reader_index};
#[cfg(test)]
pub(crate) use rules::{role_folds, without_role_extension};
#[cfg(test)]
pub(crate) use rules::{
    without_enders_memo, without_join_denial_index, without_live_incarnation_index,
    without_ownership_chain_memo, without_unseen_reads, without_unseen_skip_cross_check,
};
#[cfg(test)]
pub(crate) use state::{without_incarnation_parts, without_kept_space_rows};
mod input;
mod member_chains;
mod reader_index;
mod rules;
#[cfg(test)]
pub(crate) use rules::take_initial_scans_for_test;
mod sharded;
mod state;
mod store;
mod stub;
pub(crate) mod subject;
mod view;

pub use author::{GovernanceDraft, GovernanceDraftError, acceptance_header};
pub use checkpoint::CheckpointDigest;
#[cfg(test)]
pub(crate) use checkpoint::replaceable;
pub use graph::Frontier;
pub use input::governance_chain_ref;
pub use state::{
    BundleEpochStanding, GovernanceAutoModPart, GovernanceAutoModVersion, GovernanceDenial,
    GovernanceJoinLink, GovernanceOwnershipOffer, GovernanceState, GovernanceWordFilterPart,
    GovernanceWordFilterVersion,
};
pub use store::{GovernanceReference, SubjectHeads};
pub use stub::GovernanceStub;
#[cfg(test)]
pub(crate) use subject::DerivedClock;
/// Whether a record of this action gets a frontier when it becomes present:
/// a loss, or a channel's record of one.
pub use subject::is_loss as has_frontier;
#[cfg(test)]
pub(crate) use subject::{action_references, implied_subject_keys, limited_link};
pub use subject::{is_clock_bounded, is_voidable};
pub use view::GovernanceSnapshot;

use cuts::Cuts;
use graph::{Graph, NodeId, Watch};
use rules::{Ctx, JudgedReads, Unseen};
use state::StateTracker;

/// How far ahead of the receiver's clock a record may be dated before it
/// waits (ADR 0055 design section 3.1.6): five minutes.
pub const FUTURE_DATED_MS: u64 = 5 * 60 * 1_000;

/// The most Space-scope records of one chain a device stores above the
/// frontier of a loss that removed its author or revoked its device (ADR
/// 0055 design section 3.1.10, erratum E6).
pub const REMOVED_CHAIN_BOUND: usize = 256;

/// How many times one batch lets one record's verdict change before
/// deferring it to the next batch. Judging in dependency order changes a
/// verdict about once per dependency that settles after it, and no acyclic
/// dependency changes one this often, so a debug build asserts it is never
/// hit: reaching it means a verdict oscillates.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_VERDICT_CHANGES: u32 = 64;

#[cfg(test)]
thread_local! {
    /// Test-only: every insert reports one capped record while set. A real
    /// cap means an oscillating verdict, which the debug assert in
    /// `propagate` rejects, so a debug test reaches the cap through this.
    static FORCED_CAPPED_INSERTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Test-only guard that restores the forced-capped flag on drop.
#[cfg(test)]
pub(crate) struct ForcedCappedInserts(bool);

#[cfg(test)]
impl Drop for ForcedCappedInserts {
    fn drop(&mut self) {
        FORCED_CAPPED_INSERTS.with(|flag| flag.set(self.0));
    }
}

/// Test-only: every insert reports one capped record while the guard lives.
#[cfg(test)]
pub(crate) fn force_capped_inserts() -> ForcedCappedInserts {
    FORCED_CAPPED_INSERTS.with(|flag| ForcedCappedInserts(flag.replace(true)))
}

#[cfg(test)]
fn forced_capped_inserts() -> bool {
    FORCED_CAPPED_INSERTS.with(std::cell::Cell::get)
}

/// One governance record as the evaluator takes it: the signed operation
/// and its header, which since plan slice S46m its body carries
/// ([`GovernanceInput::from_operation`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceInput {
    pub operation: Arc<SignedRoomScopedOperation>,
    pub header: GovernanceHeader,
}

/// A governance record's verdict (ADR 0055 design section 3.1.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GovernanceVerdict {
    /// Valid, with effect.
    Effective,
    /// Stored as causal evidence without effect: a loss took what it needed,
    /// or it rests on a record without effect.
    NoEffect(ScopedRejectReason),
    /// Stored, but a channel record of a loss it may rest on is missing.
    Held,
    /// Not judged yet: see [`GovernanceWait`].
    Pending(GovernanceWait),
    /// Never valid; a device does not store it.
    Reject(GovernanceRejectReason),
}

impl GovernanceVerdict {
    /// Whether the record is admitted, with effect or without: what a record
    /// resting on it needs.
    #[must_use]
    pub fn is_admitted(&self) -> bool {
        matches!(self, Self::Effective | Self::NoEffect(_))
    }

    /// Whether the record is valid with effect.
    #[must_use]
    pub fn is_effective(&self) -> bool {
        matches!(self, Self::Effective)
    }
}

/// Why a record is not judged yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GovernanceWait {
    /// Records it names are not stored yet, or not present.
    Missing(Vec<RoomOperationId>),
    /// A record it rests on is not admitted.
    Dependency,
    /// It is dated more than [`FUTURE_DATED_MS`] ahead of the supplied clock.
    FutureDated,
    /// Governance it names by something other than an operation id -- a
    /// channel, a category, an epoch, the Space's genesis -- is not held yet.
    Unresolved,
}

/// Why a record is never valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GovernanceRejectReason {
    /// Today's rule refuses it.
    Rule(ScopedRejectReason),
    /// Its header does not write exactly the subjects its action implies, or
    /// reads one its kind may not consult.
    SubjectMismatch,
    /// Its previous operation is not its chain's operation at `author_seq -
    /// 1` (erratum E2).
    ChainGap,
    /// A clock is not the exact join of the heads it names plus its own dot.
    InvalidClock,
    /// It supersedes or reads as seen a record that does not write the
    /// subject.
    InvalidSupersedes,
    /// Its named authority is not its author's: the genesis for anyone but
    /// the owner's, another account's incarnation, or a record of a kind
    /// that proves no right.
    InvalidAuthority,
    /// A channel-scope record's anchor does not hold the anchor of a parent
    /// it names there (P-SPACE-AUTHZ rule 3): anchors only move forward.
    InvalidAnchor,
}

/// Why [`GovernanceEvaluator::insert`] did not store a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GovernanceRefusal {
    /// It belongs to another room.
    WrongRoom,
    /// It is not a GOVERNANCE operation.
    NotGovernance,
    /// Its action does not decode, or its chain reference does not derive.
    Undecodable,
    /// Its header's shape is invalid.
    InvalidHeader,
    /// A record of the same id is stored already.
    Duplicate,
    /// Its chain is past [`REMOVED_CHAIN_BOUND`] above a removing loss.
    StoreBound,
    /// It was pruned below a final checkpoint, and its stub stands in for it
    /// (P-SPACE-CHECKPOINTS slice SC4b): settled, never stored again.
    Settled,
}

/// What one [`GovernanceEvaluator::remove`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoveReport {
    /// Every record it removed, as it held them: those asked for and every
    /// stored record naming one of them, however indirectly.
    pub removed: Vec<GovernanceInput>,
    /// Every remaining record whose verdict changed.
    pub changed: BTreeSet<RoomOperationId>,
}

/// What one [`GovernanceEvaluator::insert`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InsertReport {
    /// Every record it did not store, and why.
    pub refused: Vec<(RoomOperationId, GovernanceRefusal)>,
    /// Every stored record whose verdict changed, new ones included.
    pub changed: BTreeSet<RoomOperationId>,
    /// How many records hit [`MAX_VERDICT_CHANGES`] and were deferred to the
    /// next insert: zero unless a history needs more rounds than the bound.
    pub capped: usize,
}

/// Test-only counters for the scale benches (N4, N6).
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GovernanceMeasurement {
    pub(crate) causal_tests: u64,
    pub(crate) causal_fallbacks: u64,
    pub(crate) ancestry_walk_visits: u64,
    pub(crate) checkpoint_subject_scans: u64,
    pub(crate) coverage_walks: u64,
    pub(crate) coverage_walk_visits: u64,
    pub(crate) coverage_nanos: u64,
    pub(crate) incremental_coverage_walks: u64,
    pub(crate) incremental_coverage_visits: u64,
    pub(crate) incremental_coverage_nanos: u64,
    pub(crate) incremental_frontier_extensions: u64,
    pub(crate) incremental_frontier_nanos: u64,
    pub(crate) checkpoints_seen_nanos: u64,
    pub(crate) stub_check_nanos: u64,
    pub(crate) stub_covered_nanos: u64,
    pub(crate) stub_judged_nanos: u64,
    pub(crate) judgment_nanos: u64,
    pub(crate) checkpoint_judgment_nanos: u64,
    pub(crate) invite_judgment_nanos: u64,
    pub(crate) cut_refresh_nanos: u64,
    pub(crate) settle_nanos: u64,
    pub(crate) settle_check_nanos: u64,
    pub(crate) settle_present_nanos: u64,
    pub(crate) settle_frontier_nanos: u64,
    pub(crate) settle_checks: u64,
    pub(crate) self_denial_nanos: u64,
    pub(crate) newest_loss_shares: u64,
    pub(crate) newest_loss_merges: u64,
    pub(crate) loss_frontier_builds: u64,
    pub(crate) loss_frontier_visits: u64,
    pub(crate) loss_frontier_bases: u64,
    pub(crate) loss_frontier_full_walks: u64,
    pub(crate) trim_nanos: u64,
    pub(crate) insert_state_nanos: u64,
    pub(crate) propagate_nanos: u64,
    pub(crate) store_nanos: u64,
    pub(crate) mark_nanos: u64,
    pub(crate) trim_visited: u64,
    pub(crate) checkpoint_reaches_visits: u64,
    pub(crate) digest_replays: u64,
    pub(crate) digest_replay_nanos: u64,
    pub(crate) digest_frontier_nanos: u64,
    pub(crate) digest_extension_insert_nanos: u64,
    pub(crate) digest_replay_insert_nanos: u64,
    pub(crate) digest_nested_coverage_nanos: u64,
    pub(crate) digest_current_state_nanos: u64,
    pub(crate) digest_row_encode_nanos: u64,
    pub(crate) digest_state_commit_nanos: u64,
    pub(crate) digest_stubs_nanos: u64,
    pub(crate) digest_stub_commit_nanos: u64,
    pub(crate) digest_fresh_builds: u64,
    pub(crate) live_digest_uses: u64,
    pub(crate) authoring_fresh_builds: u64,
    pub(crate) digest_extensions: u64,
    pub(crate) digest_extended_records: u64,
    pub(crate) digest_replayed_records: u64,
}

/// Test-only frontier memory a finished evaluation keeps (N5).
#[cfg(test)]
#[derive(Clone, Debug, Default)]
pub(crate) struct FrontierMeasurement {
    pub(crate) nodes: usize,
    pub(crate) frontier_nodes: usize,
    pub(crate) entries: usize,
    pub(crate) bytes: usize,
    pub(crate) max_entries: usize,
    pub(crate) by_kind: std::collections::BTreeMap<String, (usize, usize, usize)>,
}

/// The entries and estimated heap bytes a derived frontier keeps (its public
/// chain map and the evaluator's node index of the same maxima).
#[cfg(test)]
fn derived_frontier_size(frontier: &graph::Derived) -> (usize, usize) {
    use std::mem::size_of;
    let public_chains = frontier.public.chains().count();
    let public_entries: usize = frontier
        .public
        .chains()
        .map(|(_, maxima)| maxima.len())
        .sum();
    let index_entries: usize = frontier.maxima.values().map(Vec::len).sum();
    let entries = public_entries + index_entries;
    let bytes = size_of::<graph::Derived>()
        + public_chains * size_of::<(hub_core::ids::ChainRef, Vec<RoomOperationId>)>()
        + public_entries * size_of::<RoomOperationId>()
        + frontier.maxima.len() * size_of::<(usize, Vec<graph::NodeId>)>()
        + index_entries * size_of::<graph::NodeId>()
        + frontier.stubbed.len() * size_of::<(usize, Vec<(u64, RoomOperationId)>)>()
        + frontier.stubbed.values().map(Vec::len).sum::<usize>()
            * size_of::<(u64, RoomOperationId)>();
    (entries, bytes)
}

/// The subject-model evaluator of one room's governance records (see the
/// module documentation).
pub struct GovernanceEvaluator {
    room_id: RoomId,
    now_ms: u64,
    graph: Graph,
    cuts: Cuts,
    /// Each thing a judgment read, to the records whose judgment read it,
    /// indexed by how they read it (round 12).
    readers: reader_index::Readers,
    /// What each record's last judgment read, by record.
    reads: Vec<Vec<Watch>>,
    /// The watches each record's last judgment read only through a site that
    /// ignores some of the bucket's records, sorted, with what those sites
    /// ignore (round 9): a change to an ignored record does not judge the
    /// reader again ([`Self::dependents`]).
    unseen: Vec<Vec<(Watch, Box<[Unseen]>)>>,
    /// Test-only: the readers a change did not judge again for an unseen-only
    /// read since the last batch, judged again at its end by the oracle.
    #[cfg(test)]
    skipped: std::sync::Mutex<BTreeSet<NodeId>>,
    /// Test-only: how many times a change did not judge a reader again.
    #[cfg(test)]
    skips: std::sync::atomic::AtomicU64,
    /// Records a batch stopped re-judging at [`MAX_VERDICT_CHANGES`], judged
    /// again first thing next time.
    deferred: BTreeSet<NodeId>,
    /// Records waiting for the clock: what [`Self::set_now`] judges again.
    future_dated: BTreeSet<NodeId>,
    /// The governance state kept one change at a time, once read
    /// ([`Self::current_state`]).
    pub(crate) tracker: Option<StateTracker>,
}

#[cfg(test)]
/// The action kind a judgment is tallied under in the A3 measurement: the
/// variant name, without the payload's `Debug` formatting.
pub(super) fn action_kind(
    action: &hub_core::room_scoped_control::DecodedRoomScopedControlAction,
) -> &'static str {
    use hub_core::room_scoped_control::DecodedRoomScopedControlAction as Action;
    match action {
        Action::Denial(_) => "Denial",
        Action::ObservedUnban(_) => "ObservedUnban",
        Action::ChannelAccessGranted(_) => "ChannelAccessGranted",
        Action::TargetInviteCreated(_) => "TargetInviteCreated",
        Action::TargetInviteAccepted(_) => "TargetInviteAccepted",
        Action::TargetInviteCancelled(_) => "TargetInviteCancelled",
        Action::SpaceCreated(_) => "SpaceCreated",
        Action::ChannelCreated(_) => "ChannelCreated",
        Action::ChannelAppSet(_) => "ChannelAppSet",
        Action::ChannelKeyEpoch(_) => "ChannelKeyEpoch",
        Action::CategoryCreated(_) => "CategoryCreated",
        Action::CategoryUpdated(_) => "CategoryUpdated",
        Action::CategoryArchived(_) => "CategoryArchived",
        Action::ChannelPlacementSet(_) => "ChannelPlacementSet",
        Action::SpaceAvatarSet(_) => "SpaceAvatarSet",
        Action::SpaceJoinPolicySet(_) => "SpaceJoinPolicySet",
        Action::SpaceInfrastructureSet(_) => "SpaceInfrastructureSet",
        Action::RoleDefined(_) => "RoleDefined",
        Action::RoleUpdated(_) => "RoleUpdated",
        Action::RoleDeleted(_) => "RoleDeleted",
        Action::RoleAssigned(_) => "RoleAssigned",
        Action::RoleUnassigned(_) => "RoleUnassigned",
        Action::AdminAppointed(_) => "AdminAppointed",
        Action::AdminRemoved(_) => "AdminRemoved",
        Action::ChannelAccessRevoked(_) => "ChannelAccessRevoked",
        Action::SpaceHistoryPolicySet(_) => "SpaceHistoryPolicySet",
        Action::ChannelUpdated(_) => "ChannelUpdated",
        Action::ChannelArchived(_) => "ChannelArchived",
        Action::SpaceUpdated(_) => "SpaceUpdated",
        Action::SpaceArchived(_) => "SpaceArchived",
        Action::MessagePinned(_) => "MessagePinned",
        Action::MessageUnpinned(_) => "MessageUnpinned",
        Action::OwnershipOffered(_) => "OwnershipOffered",
        Action::OwnershipAccepted(_) => "OwnershipAccepted",
        Action::OwnershipOfferClosed(_) => "OwnershipOfferClosed",
        Action::WordFilterSet(_) => "WordFilterSet",
        Action::WordFilterEntriesSet(_) => "WordFilterEntriesSet",
        Action::AutoModSet(_) => "AutoModSet",
        Action::AutoModLinkDomainsSet(_) => "AutoModLinkDomainsSet",
        Action::MessageApproved(_) => "MessageApproved",
        Action::GovernanceCheckpoint(_) => "GovernanceCheckpoint",
        Action::SpaceEveryonePermissionsSet(_) => "SpaceEveryonePermissionsSet",
        Action::ChannelPermissionOverrideSet(_) => "ChannelPermissionOverrideSet",
        Action::CategoryPermissionOverrideSet(_) => "CategoryPermissionOverrideSet",
        Action::ChannelPermissionSyncSet(_) => "ChannelPermissionSyncSet",
        Action::MemberPurged(_) => "MemberPurged",
        Action::DevicePastFixed(_) => "DevicePastFixed",
        Action::ContentPruned(_) => "ContentPruned",
        Action::LossVoided(_) => "LossVoided",
        Action::ChannelSlowModeSet(_) => "ChannelSlowModeSet",
        Action::NewMemberWaitSet(_) => "NewMemberWaitSet",
        Action::MemberTimedOut(_) => "MemberTimedOut",
        Action::OnboardingSet(_) => "OnboardingSet",
        Action::OnboardingAccepted(_) => "OnboardingAccepted",
        Action::SpaceJoinGuardSet(_) => "SpaceJoinGuardSet",
        Action::JoinLinkCreated(_) => "JoinLinkCreated",
        Action::JoinLinkRevoked(_) => "JoinLinkRevoked",
        Action::SpaceSoundAdded(_) => "SpaceSoundAdded",
        Action::SpaceSoundUpdated(_) => "SpaceSoundUpdated",
        Action::SpaceSoundRemoved(_) => "SpaceSoundRemoved",
        Action::SpacePersonalSoundsSet(_) => "SpacePersonalSoundsSet",
        Action::ThreadCreated(_) => "ThreadCreated",
        Action::ThreadUpdated(_) => "ThreadUpdated",
        Action::ForumTagsSet(_) => "ForumTagsSet",
        Action::CreationBucketOpened(_) => "CreationBucketOpened",
        Action::Unknown(_) => "Unknown",
    }
}

/// Hostile audit review of land/c2 (B1.3): where a device's next channel creation stands
/// ([`GovernanceEvaluator::own_creation_standing`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnCreationStanding {
    /// The signed time of the device's newest own Space record, present or pruned: a creation
    /// is never dated before it.
    pub newest_space_signed_ms: Option<u64>,
    /// How many creations of the device count in the bucket its next creation would: at
    /// [`hub_core::limits::ROOM_CHANNEL_CREATION_BURST`] or more, a further one has no effect
    /// unless the device first opens a new bucket (the Space's owner is never bucketed).
    pub bucket_creations: usize,
    /// Whether the device made a burst of creations within the signed-time window before then:
    /// a creation now would have no effect.
    pub rate_reached: bool,
    /// GOV-05: whether a record of the device's own Space chain signed now, over everything
    /// held, would open a new bucket: it would see a record of another account its newest own
    /// record had not. A full bucket with none to open is a refusal.
    pub bucket_opens: bool,
}

impl GovernanceEvaluator {
    /// An evaluator of `room_id` holding no record, judging future dates
    /// against `now_ms`.
    #[must_use]
    pub fn new(room_id: RoomId, now_ms: u64) -> Self {
        let graph = Graph::default();
        Self {
            room_id,
            now_ms,
            graph,
            cuts: Cuts::default(),
            readers: reader_index::Readers::default(),
            reads: Vec::new(),
            unseen: Vec::new(),
            #[cfg(test)]
            skipped: std::sync::Mutex::new(BTreeSet::new()),
            #[cfg(test)]
            skips: std::sync::atomic::AtomicU64::new(0),
            deferred: BTreeSet::new(),
            future_dated: BTreeSet::new(),
            tracker: None,
        }
    }

    #[cfg(test)]
    #[doc(hidden)]
    /// Actual record examinations in `in_past` and `reaches` ancestry walks,
    /// including repeated stack entries and successful terminal comparisons.
    /// Independent of member-count map or checkpoint diagnostics.
    pub fn ancestry_walk_visits(&self) -> u64 {
        self.graph
            .ancestry_walk_visits
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(test)]
    #[doc(hidden)]
    /// Every ancestry visit by the make-present step or frontier, self-denial,
    /// incarnation or coverage walk that made it, for the A3 measurement.
    pub(crate) fn ancestry_visits_by_site(&self) -> BTreeMap<&'static str, u64> {
        self.graph
            .ancestry_visits_by_site
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    #[cfg(test)]
    #[doc(hidden)]
    /// The nanoseconds of each `make_present` step, for the A3 measurement.
    pub(crate) fn make_present_nanos_by_step(&self) -> BTreeMap<&'static str, u64> {
        self.graph
            .make_present_nanos_by_step
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    #[cfg(test)]
    #[doc(hidden)]
    /// Every judgment of a record since this evaluator was built.
    pub fn judgments(&self) -> u64 {
        self.graph
            .judgments
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(test)]
    /// How many incarnation rows the kept state computed (round 11).
    pub(crate) fn incarnation_rows_computed(&self) -> u64 {
        self.tracker
            .as_ref()
            .map_or(0, StateTracker::incarnation_rows_computed)
    }

    #[cfg(test)]
    /// How many times the ownership chain was walked rather than read from
    /// the rules memo (round 9).
    pub(crate) fn ownership_chain_walks(&self) -> u64 {
        self.graph
            .ownership_chain_walks
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(test)]
    /// How many times a change did not judge a reader again because every
    /// site that read the changed record's bucket ignores it (round 9).
    pub(crate) fn unseen_skips(&self) -> u64 {
        self.skips.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(test)]
    #[doc(hidden)]
    /// Every judgment by its action kind, with its count and nanoseconds,
    /// for the A3 measurement's per-kind table.
    pub(crate) fn judgment_kinds(&self) -> BTreeMap<&'static str, (u64, u64)> {
        self.graph
            .judgments_by_kind
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    #[cfg(test)]
    #[doc(hidden)]
    /// Every pair of losses the cut graph checked for a cut since this
    /// evaluator was built.
    pub fn cut_checks(&self) -> u64 {
        self.cuts.checks
    }

    #[cfg(test)]
    #[doc(hidden)]
    /// Every causal test of one record against another since this evaluator
    /// was built.
    pub fn causal_tests(&self) -> u64 {
        self.graph
            .causal_tests
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Test oracle for the exact scope -> (records, ORIGINAL bytes) map.
    /// The reused scoped_space test module must not expose Graph internals.
    #[cfg(test)]
    pub(crate) fn cadence_totals_snapshot(
        &self,
    ) -> std::collections::BTreeMap<Option<hub_core::ids::RoomChannelId>, (u64, u64)> {
        self.graph.totals.clone()
    }

    /// The causal-test, fallback and checkpoint-scan counters this evaluation
    /// accumulated, for the ignored scale benches.
    #[cfg(test)]
    pub(crate) fn measurements(&self) -> GovernanceMeasurement {
        use std::sync::atomic::Ordering::Relaxed;
        GovernanceMeasurement {
            causal_tests: self.graph.causal_tests.load(Relaxed),
            causal_fallbacks: self.graph.causal_fallbacks.load(Relaxed),
            ancestry_walk_visits: self.graph.ancestry_walk_visits.load(Relaxed),
            checkpoint_subject_scans: self.graph.checkpoint_subject_scans.load(Relaxed),
            coverage_walks: self.graph.coverage_walks.load(Relaxed),
            coverage_walk_visits: self.graph.coverage_walk_visits.load(Relaxed),
            coverage_nanos: self.graph.coverage_nanos.load(Relaxed),
            incremental_coverage_walks: self.graph.incremental_coverage_walks.load(Relaxed),
            incremental_coverage_visits: self.graph.incremental_coverage_visits.load(Relaxed),
            incremental_coverage_nanos: self.graph.incremental_coverage_nanos.load(Relaxed),
            incremental_frontier_extensions: self
                .graph
                .incremental_frontier_extensions
                .load(Relaxed),
            incremental_frontier_nanos: self.graph.incremental_frontier_nanos.load(Relaxed),
            checkpoints_seen_nanos: self.graph.checkpoints_seen_nanos.load(Relaxed),
            stub_check_nanos: self.graph.stub_check_nanos.load(Relaxed),
            stub_covered_nanos: self.graph.stub_covered_nanos.load(Relaxed),
            stub_judged_nanos: self.graph.stub_judged_nanos.load(Relaxed),
            judgment_nanos: self.graph.judgment_nanos.load(Relaxed),
            checkpoint_judgment_nanos: self.graph.checkpoint_judgment_nanos.load(Relaxed),
            invite_judgment_nanos: self.graph.invite_judgment_nanos.load(Relaxed),
            cut_refresh_nanos: self.graph.cut_refresh_nanos.load(Relaxed),
            settle_nanos: self.graph.settle_nanos.load(Relaxed),
            settle_check_nanos: self.graph.settle_check_nanos.load(Relaxed),
            settle_present_nanos: self.graph.settle_present_nanos.load(Relaxed),
            settle_frontier_nanos: self.graph.settle_frontier_nanos.load(Relaxed),
            settle_checks: self.graph.settle_checks.load(Relaxed),
            self_denial_nanos: self.graph.self_denial_nanos.load(Relaxed),
            newest_loss_shares: self.graph.newest_loss_shares.load(Relaxed),
            newest_loss_merges: self.graph.newest_loss_merges.load(Relaxed),
            loss_frontier_builds: self.graph.loss_frontier_builds.load(Relaxed),
            loss_frontier_visits: self.graph.loss_frontier_visits.load(Relaxed),
            loss_frontier_bases: self.graph.loss_frontier_bases.load(Relaxed),
            loss_frontier_full_walks: self.graph.loss_frontier_full_walks.load(Relaxed),
            trim_nanos: self.graph.trim_nanos.load(Relaxed),
            insert_state_nanos: self.graph.insert_state_nanos.load(Relaxed),
            propagate_nanos: self.graph.propagate_nanos.load(Relaxed),
            store_nanos: self.graph.store_nanos.load(Relaxed),
            mark_nanos: self.graph.mark_nanos.load(Relaxed),
            trim_visited: self.graph.trim_visited.load(Relaxed),
            checkpoint_reaches_visits: self.graph.checkpoint_reaches_visits.load(Relaxed),
            digest_replays: self.graph.digest_replays.load(Relaxed),
            digest_replay_nanos: self.graph.digest_replay_nanos.load(Relaxed),
            digest_frontier_nanos: self.graph.digest_frontier_nanos.load(Relaxed),
            digest_extension_insert_nanos: self.graph.digest_extension_insert_nanos.load(Relaxed),
            digest_replay_insert_nanos: self.graph.digest_replay_insert_nanos.load(Relaxed),
            digest_nested_coverage_nanos: self.graph.digest_nested_coverage_nanos.load(Relaxed),
            digest_current_state_nanos: self.graph.digest_current_state_nanos.load(Relaxed),
            digest_row_encode_nanos: self.graph.digest_row_encode_nanos.load(Relaxed),
            digest_state_commit_nanos: self.graph.digest_state_commit_nanos.load(Relaxed),
            digest_stubs_nanos: self.graph.digest_stubs_nanos.load(Relaxed),
            digest_stub_commit_nanos: self.graph.digest_stub_commit_nanos.load(Relaxed),
            digest_fresh_builds: self.graph.digest_fresh_builds.load(Relaxed),
            live_digest_uses: self.graph.live_digest_uses.load(Relaxed),
            authoring_fresh_builds: self.graph.authoring_fresh_builds.load(Relaxed),
            digest_extensions: self.graph.digest_extensions.load(Relaxed),
            digest_extended_records: self.graph.digest_extended_records.load(Relaxed),
            digest_replayed_records: self.graph.digest_replayed_records.load(Relaxed),
        }
    }

    /// The two records' causal answers to each other, for the base fixture's
    /// concurrency assertion.
    #[cfg(test)]
    pub(crate) fn reaches_each_other(
        &self,
        left: RoomOperationId,
        right: RoomOperationId,
    ) -> Option<(bool, bool)> {
        let left = self.graph.get(left)?;
        let right = self.graph.get(right)?;
        Some((
            self.graph.reaches(left, right),
            self.graph.reaches(right, left),
        ))
    }

    /// The graph numbers of the present records, for the past-walk test.
    #[cfg(test)]
    pub(crate) fn present_records(&self) -> Vec<usize> {
        self.graph
            .by_id
            .values()
            .copied()
            .filter(|node| self.graph.nodes[*node].is_present())
            .collect()
    }

    /// Test-only: how many derived values the rules memo holds.
    #[cfg(test)]
    pub(crate) fn rule_memo_entries(&self) -> usize {
        self.cuts.memo.entries(&self.graph)
    }

    /// Test-only: one role's effective versions as the incremental maxima and
    /// the pairwise oracle, for the order test.
    #[cfg(test)]
    pub(crate) fn role_maxima_for_test(
        &self,
        role: RoomOperationId,
    ) -> (Vec<RoomOperationId>, Vec<RoomOperationId>) {
        let subject = subject::SubjectId::Role(role);
        let versions: Vec<graph::NodeId> = self
            .graph
            .bucket(graph::Watch::Subject(subject))
            .iter()
            .copied()
            .filter(|node| self.graph.nodes[*node].verdict.is_effective())
            .collect();
        let ids = |nodes: Vec<graph::NodeId>| {
            nodes
                .into_iter()
                .map(|node| self.graph.nodes[node].id())
                .collect()
        };
        (
            ids(rules::maxima_for_test(&self.graph, subject, &versions)),
            ids(rules::maxima_pairwise(&self.graph, subject, &versions)),
        )
    }

    /// Whether the bounded past walk answers as the full walk for `node` and
    /// `other`, for the equality test.
    #[cfg(test)]
    pub(crate) fn past_walk_agrees(&self, node: usize, other: usize) -> bool {
        self.graph.in_past(node, other) == self.graph.in_past_oracle(node, other)
    }

    /// The past-walk answer and the full-walk oracle for two records, and
    /// their depths, for the fork-below-a-stub test.
    #[cfg(test)]
    pub(crate) fn past_walk_answers(
        &self,
        node: RoomOperationId,
        other: RoomOperationId,
    ) -> Option<(u32, u32, bool, bool)> {
        let node = self.graph.get(node)?;
        let other = self.graph.get(other)?;
        Some((
            self.graph.nodes[node].depth,
            self.graph.nodes[other].depth,
            self.graph.in_past(node, other),
            self.graph.in_past_oracle(node, other),
        ))
    }

    /// Test-only: whether `node`'s derived clock for `subject` dominates
    /// `other`'s dot.
    #[cfg(test)]
    pub(crate) fn subject_dominates(
        &self,
        node: RoomOperationId,
        subject: &hub_core::room_scoped_governance::SubjectKey,
        other: RoomOperationId,
    ) -> Option<bool> {
        let node = self.graph.get(node)?;
        let other = self.graph.get(other)?;
        Some(subject::dominates(
            &self.graph,
            node,
            subject::SubjectId::of(subject),
            other,
        ))
    }

    /// Test-only: a record's derived clock entries for `subject`, ascending.
    #[cfg(test)]
    pub(crate) fn subject_clock_entries(
        &self,
        operation_id: RoomOperationId,
        subject: &hub_core::room_scoped_governance::SubjectKey,
    ) -> Option<Vec<(hub_core::ids::ChainRef, u64)>> {
        let node = self.graph.get(operation_id)?;
        self.graph.nodes[node]
            .clocks
            .get(&subject::SubjectId::of(subject))
            .map(|clock| clock.entries().collect())
    }

    /// Test-only: a record's device chain and sequence.
    #[cfg(test)]
    pub(crate) fn chain_and_seq(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<(hub_core::ids::ChainRef, u64)> {
        let node = self.graph.get(operation_id)?;
        let record = &self.graph.nodes[node];
        Some((self.graph.chains[record.chain].chain_ref, record.seq()))
    }

    /// Whether a checkpoint's kept coverage holds the list of checkpoints in
    /// its past (`None` after a stub or a restored boundary).
    #[cfg(test)]
    pub(crate) fn checkpoint_coverage_has_checkpoint_list(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<bool> {
        let node = self.graph.get(operation_id)?;
        self.graph.nodes[node]
            .coverage
            .get()
            .map(|coverage| coverage.seen.is_some())
    }

    /// Derives (or reads) a checkpoint's kept frontier, for the trim tests.
    #[cfg(test)]
    pub(crate) fn derive_checkpoint_frontier(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<Frontier> {
        let node = self.graph.get(operation_id)?;
        Some(self.graph.checkpoint_frontier(node).public.clone())
    }

    /// Runs the checkpoint-frontier trim, for the trim tests.
    #[cfg(test)]
    pub(crate) fn trim_checkpoint_frontiers(&mut self) {
        self.graph.trim_checkpoint_frontiers();
    }

    /// How many checkpoint frontiers the graph holds, restored ones included.
    #[cfg(test)]
    pub(crate) fn checkpoint_frontiers_held(&self) -> usize {
        self.graph
            .nodes
            .iter()
            .filter(|record| record.checkpoint_frontier.get().is_some())
            .count()
    }

    /// How many derived frontiers the trim's index holds, for A4.
    #[cfg(test)]
    pub(crate) fn checkpoint_frontier_index_len(&self) -> usize {
        self.graph
            .checkpoint_frontier_index
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .len()
    }

    /// Whether a record's kept checkpoint frontier was restored from the
    /// store rather than derived.
    #[cfg(test)]
    pub(crate) fn checkpoint_frontier_is_restored(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<bool> {
        let node = self.graph.get(operation_id)?;
        Some(self.graph.nodes[node].restored_checkpoint_frontier)
    }

    /// Whether a record holds its derived past frontier right now, for the
    /// trim tests.
    #[cfg(test)]
    pub(crate) fn checkpoint_frontier_held(&self, operation_id: RoomOperationId) -> bool {
        self.graph
            .get(operation_id)
            .is_some_and(|node| self.graph.nodes[node].checkpoint_frontier.get().is_some())
    }

    /// How many non-restored checkpoint frontiers the trim keeps.
    #[cfg(test)]
    pub(crate) fn kept_checkpoint_frontier_limit() -> usize {
        graph::KEPT_CHECKPOINT_FRONTIERS
    }

    /// The frontier memory this evaluation keeps, by record kind, for the
    /// ignored scale benches.
    #[cfg(test)]
    pub(crate) fn frontier_measurement(&self) -> FrontierMeasurement {
        let mut measurement = FrontierMeasurement {
            nodes: self.graph.nodes.len(),
            ..FrontierMeasurement::default()
        };
        for node in &self.graph.nodes {
            let mut entries = 0_usize;
            let mut bytes = 0_usize;
            if let Some(frontier) = &node.frontier {
                let (count, size) = derived_frontier_size(frontier);
                entries += count;
                bytes += size;
            }
            if let Some(frontier) = node.checkpoint_frontier.get() {
                let (count, size) = derived_frontier_size(frontier);
                entries += count;
                bytes += size;
            }
            if entries == 0 {
                continue;
            }
            measurement.frontier_nodes += 1;
            measurement.entries += entries;
            measurement.bytes += bytes;
            measurement.max_entries = measurement.max_entries.max(entries);
            let kind = format!("{:?}", node.action)
                .split(['(', '{', ' '])
                .next()
                .unwrap_or("Unknown")
                .to_owned();
            let tally = measurement.by_kind.entry(kind).or_default();
            tally.0 += 1;
            tally.1 += entries;
            tally.2 += bytes;
        }
        measurement
    }

    /// Stores `records` and judges every record they change (see the module
    /// documentation).
    pub fn insert(&mut self, records: Vec<GovernanceInput>) -> InsertReport {
        let mut report = InsertReport::default();
        // Any stored record can change the state; only a snapshot taken after
        // the batch is current again.
        self.graph.live_state_ready = false;
        let mut added = Vec::new();
        #[cfg(test)]
        let started = std::time::Instant::now();
        for record in records {
            let operation_id = record.operation.unsigned.operation_id;
            match self.store(record) {
                Ok(node) => added.push(node),
                Err(refusal) => report.refused.push((operation_id, refusal)),
            }
        }
        #[cfg(test)]
        self.graph.store_nanos.fetch_add(
            started.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        if added.is_empty() {
            return report;
        }
        checkpoint::add_replay_credit(&self.graph, added.len());
        let checkpoint_added = added.iter().any(|node| {
            matches!(
                self.graph.nodes[*node].action,
                hub_core::room_scoped_control::DecodedRoomScopedControlAction::GovernanceCheckpoint(
                    _
                )
            )
        });
        // Take the live state while the new records still wait: a checkpoint
        // covering the graph before this batch has it for free (B7). The
        // state is refreshed again once the batch has judged.
        #[cfg(test)]
        let started = std::time::Instant::now();
        if checkpoint_added && self.tracker.is_some() {
            let _ = self.current_state();
        }
        #[cfg(test)]
        self.graph.insert_state_nanos.fetch_add(
            started.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        self.reads.resize(self.graph.nodes.len(), Vec::new());
        self.unseen.resize(self.graph.nodes.len(), Vec::new());
        #[cfg(test)]
        let started = std::time::Instant::now();
        let settled = self.graph.settle(&added);
        #[cfg(test)]
        self.graph.settle_nanos.fetch_add(
            started.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        let mut dirty = BTreeSet::new();
        #[cfg(test)]
        let started = std::time::Instant::now();
        for node in added.iter().chain(&settled) {
            self.mark(&mut dirty, *node);
            self.mark_dependents(&mut dirty, *node);
            touch(&mut self.tracker, &self.graph, *node);
            // A record stored or made present changes what a kept rules value
            // read by id or through a bucket, whatever its verdict.
            self.cuts.memo.record_changed(&self.graph, *node);
            self.cuts
                .memo
                .invalidate(&self.graph, &Watch::Id(self.graph.nodes[*node].id()));
            for watch in self.graph.touched(*node) {
                self.cuts.memo.invalidate(&self.graph, &watch);
            }
        }
        self.wake_chain_readers(&mut dirty);
        for node in self.cuts.add(&self.graph, &settled) {
            self.mark(&mut dirty, node);
            touch(&mut self.tracker, &self.graph, node);
        }
        #[cfg(test)]
        self.graph.mark_nanos.fetch_add(
            started.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        #[cfg(test)]
        let started = std::time::Instant::now();
        report.capped = self.propagate(dirty, &mut report.changed);
        #[cfg(test)]
        self.graph.propagate_nanos.fetch_add(
            started.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        #[cfg(test)]
        if forced_capped_inserts() {
            report.capped = report.capped.max(1);
        }
        // ADR 0068: no verdict reads a checkpoint's roots; recompute the ones
        // this batch judged effective while the live state taken before it
        // still answers, as far as the replay credit goes.
        if checkpoint_added || !report.changed.is_empty() {
            let judged: Vec<NodeId> = added
                .iter()
                .chain(&settled)
                .copied()
                .chain(report.changed.iter().filter_map(|id| self.graph.get(*id)))
                .collect();
            self.verify_judged_checkpoints(judged);
        }
        #[cfg(test)]
        let started = std::time::Instant::now();
        self.graph.trim_checkpoint_frontiers();
        #[cfg(test)]
        self.graph.trim_nanos.fetch_add(
            started.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        #[cfg(test)]
        let started = std::time::Instant::now();
        if checkpoint_added && self.tracker.is_some() {
            let _ = self.current_state();
        }
        #[cfg(test)]
        self.graph.insert_state_nanos.fetch_add(
            started.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        self.graph.release_stale_digest_scratch(self.now_ms);
        report
    }

    /// Removes `records`, and every stored record naming one of them however
    /// indirectly, as if they never arrived, judging again only the records
    /// that read them (see the module documentation). For records a device
    /// does not store; an id not stored here is ignored.
    pub fn remove(&mut self, records: &[RoomOperationId]) -> RemoveReport {
        // A removal changes the state; a checkpoint re-judged here falls back
        // to the replay until a later read rebuilds the live state.
        self.graph.live_state_ready = false;
        let roots: Vec<NodeId> = records
            .iter()
            .filter_map(|operation_id| self.graph.get(*operation_id))
            .collect();
        let removed = self.graph.namer_closure(roots);
        let mut report = RemoveReport::default();
        if removed.is_empty() {
            return report;
        }
        // What read a removed record: by id, or through a bucket it wrote
        // into, which only a present one did.
        let mut dirty = BTreeSet::new();
        for node in &removed {
            let record = &self.graph.nodes[*node];
            let mut watches = vec![Watch::Id(record.id())];
            if record.is_present() {
                watches.extend(self.graph.touched(*node));
            }
            for watch in &watches {
                for reader in self.readers.every(watch).iter() {
                    if !removed.contains(reader) {
                        self.mark(&mut dirty, *reader);
                    }
                }
            }
            touch(&mut self.tracker, &self.graph, *node);
        }
        // A removed denial or incarnation may change what any denial of its
        // subject ends, and which denials end any incarnation of it (round
        // 11): both are read through notifications no record's watch reaches.
        {
            use hub_core::room_scoped_control::DecodedRoomScopedControlAction as Action;
            let accounts: BTreeSet<AccountId> = removed
                .iter()
                .filter_map(|node| match &self.graph.nodes[*node].action {
                    Action::Denial(denial) => Some(denial.subject_account_id),
                    Action::TargetInviteAccepted(acceptance) => Some(acceptance.target_account_id),
                    _ => None,
                })
                .collect();
            for account in accounts {
                for incarnation in rules::incarnation_records_of(&self.graph, account) {
                    let watch = Watch::IncarnationEnds(self.graph.nodes[incarnation].id());
                    for reader in self.readers.every(&watch).iter() {
                        if !removed.contains(reader) {
                            self.mark(&mut dirty, *reader);
                        }
                    }
                    if let Some(tracker) = &mut self.tracker {
                        tracker.touch(watch);
                    }
                }
                if let Some(tracker) = &mut self.tracker {
                    for denial in every_denial_of(&self.graph, account) {
                        tracker.touch(Watch::DenialEnds(self.graph.nodes[denial].id()));
                    }
                }
            }
        }
        for node in &removed {
            let record = &self.graph.nodes[*node];
            report.removed.push(GovernanceInput {
                operation: Arc::clone(&record.operation),
                header: record.header.clone(),
            });
            self.replace_reads(
                *node,
                JudgedReads {
                    watches: Vec::new(),
                    unseen: Vec::new(),
                },
            );
            self.deferred.remove(node);
            self.future_dated.remove(node);
        }
        self.graph
            .remove(&removed.iter().copied().collect::<Vec<_>>());
        for loss in self.cuts.remove(&self.graph, &removed) {
            if !removed.contains(&loss) {
                self.mark(&mut dirty, loss);
                touch(&mut self.tracker, &self.graph, loss);
            }
        }
        // The new shape drops the kept ownership chain; its readers read it
        // through no record's watch, so they are judged again here.
        self.cuts.memo.drop_chain(&self.graph);
        self.wake_chain_readers(&mut dirty);
        self.propagate(dirty, &mut report.changed);
        if self.graph.removed_slots() * 2 > self.graph.by_id.len() {
            self.compact();
        }
        report
    }

    /// Test-only: runs the compaction [`Self::remove`] triggers when dead
    /// slots outnumber half the stored records.
    #[cfg(test)]
    pub(crate) fn compact_for_test(&mut self) {
        self.compact();
    }

    /// Drops the slots of removed records, once they outnumber half the
    /// stored ones, and numbers every index by record again: amortized over
    /// the removals that left them, O(1) each.
    fn compact(&mut self) {
        self.graph.live_state_ready = false;
        let map = self.graph.compact();
        let new = |node: &NodeId| map.get(*node).copied().flatten();
        let reads = std::mem::take(&mut self.reads);
        self.reads = reads
            .into_iter()
            .enumerate()
            .filter(|(node, _)| new(node).is_some())
            .map(|(_, reads)| reads)
            .collect();
        self.reads.resize(self.graph.nodes.len(), Vec::new());
        let unseen = std::mem::take(&mut self.unseen);
        self.unseen = unseen
            .into_iter()
            .enumerate()
            .filter(|(node, _)| new(node).is_some())
            .map(|(_, unseen)| unseen)
            .collect();
        self.unseen.resize(self.graph.nodes.len(), Vec::new());
        #[cfg(test)]
        self.skipped
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clear();
        // The readers are indexed by chain and sequence, which the new
        // numbering keeps; they are put back under their new numbers.
        self.readers = reader_index::Readers::default();
        for node in 0..self.reads.len() {
            let place = self.place(node);
            self.readers
                .add(node, place, &self.reads[node], &self.unseen[node]);
        }
        self.deferred = self.deferred.iter().filter_map(new).collect();
        self.future_dated = self.future_dated.iter().filter_map(new).collect();
        self.cuts.renumber(&self.graph, &map);
    }

    /// Moves the clock future dates are judged against to `now_ms`, judging
    /// again every record waiting on it. Returns every record whose verdict
    /// changed.
    pub fn set_now(&mut self, now_ms: u64) -> BTreeSet<RoomOperationId> {
        self.now_ms = now_ms;
        self.graph.live_state_ready = false;
        let mut dirty = BTreeSet::new();
        for node in &self.future_dated {
            self.mark(&mut dirty, *node);
        }
        // A future-dated record's gate reads the clock, and so may the kept
        // ownership chain's walk.
        if !self.future_dated.is_empty() {
            self.cuts.memo.drop_chain(&self.graph);
            self.wake_chain_readers(&mut dirty);
        }
        let judged = !dirty.is_empty();
        let mut changed = BTreeSet::new();
        self.propagate(dirty, &mut changed);
        if judged {
            self.graph.trim_checkpoint_frontiers();
            self.graph.release_stale_digest_scratch(self.now_ms);
        }
        changed
    }

    /// Drops the nested evaluator the last checkpoint digest kept for the
    /// next checkpoint of its scope (N6) once `now_ms` is its idle lifetime
    /// past the last digest: a room that goes quiet right after one holds no
    /// copy until another checkpoint needs it, while a busy sync keeps it.
    pub fn release_digest_scratch(&self, now_ms: u64) {
        self.graph.release_stale_digest_scratch(now_ms);
    }

    /// The number of record slots held: every stored record, and every
    /// removed one whose slot the next compaction drops
    /// ([`GovernanceEvaluator::remove`]).
    #[must_use]
    pub fn len(&self) -> usize {
        self.graph.nodes.len()
    }

    /// Whether no record slot is held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.graph.nodes.is_empty()
    }

    /// Whether a stored record waits for the clock ([`GovernanceWait::FutureDated`]): the
    /// state may still change once the clock moves ([`Self::set_now`]), with no new record.
    #[must_use]
    pub fn has_future_dated(&self) -> bool {
        !self.future_dated.is_empty()
    }

    /// CLK-1: the newest record of `chain`, present or stubbed, signed at or
    /// before `at_most_ms`, as `(sequence, id, signed time)`: where an author
    /// whose own chain holds records dated far ahead goes on from.
    #[must_use]
    pub fn chain_newest_within(
        &self,
        chain: &hub_core::ids::ChainRef,
        at_most_ms: u64,
    ) -> Option<(u64, RoomOperationId, u64)> {
        self.graph.chain_newest_within(chain, at_most_ms)
    }

    /// Hostile audit review of land/c2 (B1.3): where the next channel creation of the device
    /// `(account, device, generation)`, whose own Space chain is `space_chain`, stands at
    /// `at_ms`, as the rules will judge it under an anchor holding all of that chain: see
    /// [`OwnCreationStanding`].
    #[must_use]
    pub fn own_creation_standing(
        &self,
        space_chain: &hub_core::ids::ChainRef,
        author: (AccountId, hub_core::ids::DeviceId, u32),
        at_ms: u64,
    ) -> OwnCreationStanding {
        let top = self.graph.chain_top(space_chain);
        let (account, device, generation) = author;
        let held = top.map_or(0, |(seq, _)| seq);
        let range = match self.graph.chain_index(space_chain) {
            Some(chain) => self.graph.effective_bucket(chain, held, |own| {
                self.graph.nodes[own].verdict == GovernanceVerdict::Effective
            }),
            None => (0, u64::MAX),
        };
        let bucket_creations = self
            .graph
            .creations_in((account, device, generation), range)
            .map(BTreeSet::len)
            .sum();
        let rate_reached = self
            .graph
            .channel_creations
            .get(&author)
            .and_then(|creations| {
                creations
                    .range(
                        ..(
                            at_ms.saturating_add(1),
                            RoomOperationId::from_bytes([0; 32]),
                        ),
                    )
                    .rev()
                    .nth(hub_core::limits::ROOM_CHANNEL_CREATION_BURST - 1)
            })
            .is_some_and(|(signed, _)| {
                at_ms.saturating_sub(*signed) < hub_core::limits::ROOM_CHANNEL_CREATION_WINDOW_MS
            });
        OwnCreationStanding {
            newest_space_signed_ms: top.map(|(_, signed)| signed),
            bucket_creations,
            rate_reached,
            bucket_opens: self.graph.bucket_would_open(space_chain, account),
        }
    }

    /// A stored record's verdict.
    #[must_use]
    pub fn verdict(&self, operation_id: RoomOperationId) -> Option<&GovernanceVerdict> {
        let node = self.graph.get(operation_id)?;
        Some(&self.graph.nodes[node].verdict)
    }

    /// Every stored record's verdict, in ascending operation id order.
    pub fn verdicts(&self) -> impl Iterator<Item = (RoomOperationId, &GovernanceVerdict)> {
        self.graph
            .by_id
            .iter()
            .map(|(operation_id, node)| (*operation_id, &self.graph.nodes[*node].verdict))
    }

    /// A present loss's, channel record's, or checkpoint's covered frontier.
    #[must_use]
    pub fn frontier(&self, operation_id: RoomOperationId) -> Option<&Frontier> {
        let node = self.graph.get(operation_id)?;
        let record = &self.graph.nodes[node];
        // The checkpoint slot also caches a Space head's past when a channel
        // record's anchor check reads it (`anchor_head_holds`), on demand and
        // so in an order the insertion decides: only a checkpoint's and a
        // channel record's own past is a frontier of the record.
        let own_slot = record.channel().is_some()
            || matches!(
                record.action,
                hub_core::room_scoped_control::DecodedRoomScopedControlAction::GovernanceCheckpoint(
                    _
                )
            );
        record
            .frontier
            .as_ref()
            .or(record.checkpoint_frontier.get().filter(|_| own_slot))
            .map(|derived| &derived.public)
    }

    /// How many losses share `operation_id`'s component of the cut graph: 1
    /// for a record in no cycle of cuts.
    #[must_use]
    pub fn cut_component_size(&self, operation_id: RoomOperationId) -> usize {
        self.graph
            .get(operation_id)
            .map_or(1, |node| self.cuts.size(node))
    }

    /// Whether an anchor naming `heads` holds the loss `loss` (P-SPACE-AUTHZ
    /// section 2): it is one of them, or lies in the causal past of one in
    /// its own scope. False while the loss or the head is not stored.
    #[must_use]
    pub fn anchor_holds(&self, heads: &[RoomOperationId], loss: RoomOperationId) -> bool {
        let Some(loss) = self.graph.get(loss) else {
            return false;
        };
        heads
            .iter()
            .filter_map(|head| self.graph.get(*head))
            .any(|head| head == loss || self.graph.reaches(head, loss))
    }

    /// The Space heads the stored channel-scope record `operation_id`'s
    /// anchor names (P-SPACE-AUTHZ), `None` for a record without one.
    #[must_use]
    pub fn record_anchor_heads(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<Vec<RoomOperationId>> {
        let node = self.graph.get(operation_id)?;
        let record = &self.graph.nodes[node];
        record.anchor.as_ref()?;
        Some(record.anchor_heads().collect())
    }

    /// Whether an anchor naming `heads` holds every one of `earlier`: what
    /// an anchor naming `earlier` holds, since anchors only move forward.
    #[must_use]
    pub fn anchor_covers(&self, heads: &[RoomOperationId], earlier: &[RoomOperationId]) -> bool {
        earlier.iter().all(|head| self.anchor_holds(heads, *head))
    }

    /// The Space's owner now, once its genesis is effective: the one the
    /// last record of its chain of ownership makes owner (plan slice S38).
    #[must_use]
    pub fn owner(&self) -> Option<AccountId> {
        self.quiet().owner()
    }

    /// `account_id`'s current membership incarnation: its latest effective
    /// one no denial ended, while no ban holds it.
    #[must_use]
    pub fn membership(&self, account_id: AccountId) -> Option<RoomOperationId> {
        let ctx = self.quiet();
        let node = ctx.current_membership(account_id)?;
        Some(self.graph.nodes[node].id())
    }

    /// `account_id`'s current permission mask, as today's
    /// `ScopedSpaceState::permission_of` reads it.
    #[must_use]
    pub fn permission_of(&self, account_id: AccountId) -> Option<RoomPermissions> {
        self.quiet().permission_of(account_id)
    }

    /// How `account_id` may use `channel_id` now, as today's
    /// `ScopedSpaceState::channel_access` reads it.
    #[must_use]
    pub fn channel_access(
        &self,
        account_id: AccountId,
        channel_id: RoomChannelId,
    ) -> Option<RoomChannelAccessMode> {
        self.quiet().current_channel_access(account_id, channel_id)
    }

    /// The governance a content judgment reads, built from nothing as
    /// [`Self::state`] is.
    #[must_use]
    pub fn snapshot(&self) -> Arc<GovernanceSnapshot> {
        Arc::clone(&self.state().view)
    }

    /// The governance every read goes through, kept one change at a time
    /// (P-SPACE-CHECKPOINTS slice SC1): built from the stored records on the
    /// first call, then brought up to date with only the parts that read
    /// what changed since, sharing everything else with the version a
    /// reader still holds. Equal to [`Self::state`] at every point.
    pub fn current_state(&mut self) -> Arc<GovernanceState> {
        let tracker = self
            .tracker
            .get_or_insert_with(|| StateTracker::new(self.room_id, &self.graph));
        tracker.apply(&self.graph, &self.cuts, self.now_ms);
        let state = tracker.state();
        // A checkpoint covering every present record of its scope may take
        // its digest from this state instead of replaying history (B6/B7).
        // The nested evaluator judges with `now = u64::MAX`, so a future-dated
        // or deferred record makes the live state a different judgement.
        self.graph.live_state_ready = self.deferred.is_empty() && self.future_dated.is_empty();
        self.graph.live_state_revision = self.graph.present_revision;
        self.graph.live_state = Some(Arc::clone(&state));
        state
    }

    /// A judging context whose reads nobody keeps.
    fn quiet(&self) -> Ctx<'_> {
        Ctx::new(&self.graph, &self.cuts, self.now_ms)
    }

    /// Stores one record, or says why not.
    fn store(&mut self, record: GovernanceInput) -> Result<NodeId, GovernanceRefusal> {
        let body = &record.operation.unsigned.id_body;
        if body.scope.room_id != self.room_id {
            return Err(GovernanceRefusal::WrongRoom);
        }
        if body.operation_kind != RoomOperationKind::GOVERNANCE {
            return Err(GovernanceRefusal::NotGovernance);
        }
        let operation_id = record.operation.unsigned.operation_id;
        if self.graph.get(operation_id).is_some() {
            return Err(GovernanceRefusal::Duplicate);
        }
        if self.graph.stubs.contains_key(&operation_id) {
            return Err(GovernanceRefusal::Settled);
        }
        if record.header.validate_shape().is_err() {
            return Err(GovernanceRefusal::InvalidHeader);
        }
        let action = decode_room_scoped_control_action(&record.operation)
            .map_err(|_| GovernanceRefusal::Undecodable)?;
        let action = subject::as_headed(action, &record.header);
        if self.bound_refuses(&record.operation) {
            return Err(GovernanceRefusal::StoreBound);
        }
        self.graph
            .add(record.operation, record.header, action)
            .ok_or(GovernanceRefusal::Undecodable)
    }

    /// Whether the store bound refuses `operation` (see the module
    /// documentation): its chain holds [`REMOVED_CHAIN_BOUND`] records above
    /// the frontier of a valid loss that removed its author or revoked its
    /// device, and no stored record of another account names it.
    fn bound_refuses(&self, operation: &SignedRoomScopedOperation) -> bool {
        let Some(chain) = self.graph.chain_of(operation) else {
            return false;
        };
        // Fewer stored records than the bound on the chain cannot reach it
        // above any floor, so the floors, which read every incarnation's
        // takers, are not derived (round 10).
        if self.graph.chains[chain].nodes.len() < REMOVED_CHAIN_BOUND {
            return false;
        }
        let ctx = self.quiet();
        let floors = ctx.removal_floor(chain);
        if floors.is_empty() {
            return false;
        }
        let above = self.graph.chains[chain]
            .nodes
            .iter()
            .filter(|node| {
                !floors
                    .iter()
                    .any(|floor| self.graph.contains(floor, **node))
            })
            .count();
        if above < REMOVED_CHAIN_BOUND {
            return false;
        }
        let author = operation.unsigned.id_body.author_account_id;
        let named_by_another = self
            .graph
            .namers
            .get(&operation.unsigned.operation_id)
            .into_iter()
            .flatten()
            .any(|namer| self.graph.nodes[*namer].author() != author);
        !named_by_another
    }

    /// Queues `node` for judgment, causally earlier records first.
    fn mark(&self, dirty: &mut BTreeSet<(u32, NodeId)>, node: NodeId) {
        dirty.insert((self.graph.nodes[node].depth, node));
    }

    /// Queues every record whose last judgment read `node`: by id, or
    /// through a bucket `node` writes into.
    fn mark_dependents(&self, dirty: &mut BTreeSet<(u32, NodeId)>, node: NodeId) {
        for reader in self.dependents(node) {
            dirty.insert((self.graph.nodes[reader].depth, reader));
        }
    }

    /// Tells the state tracker which denials' ended incarnations may have
    /// changed with `node`'s effect (round 11, see
    /// `Ctx::denial_ended_incarnations`): every denial of the subject when a
    /// denial lost effect, or gained it while another holds it in its
    /// frontier, or an incarnation lost effect; the denials a new effective
    /// incarnation may not have seen. A new denial no other holds changes
    /// no other denial's answer, and its own row follows its own change.
    fn touch_denial_ends(&mut self, node: NodeId, was_effective: bool) {
        use hub_core::room_scoped_control::DecodedRoomScopedControlAction as Action;
        let Some(tracker) = &mut self.tracker else {
            return;
        };
        let graph = &self.graph;
        let record = &graph.nodes[node];
        let effective = record.verdict.is_effective();
        if effective == was_effective {
            return;
        }
        let touched: Vec<NodeId> = match &record.action {
            Action::Denial(denial) => {
                let account = denial.subject_account_id;
                if effective && !rules::held_by_another_denial(graph, account, node) {
                    return;
                }
                every_denial_of(graph, account)
            }
            Action::TargetInviteAccepted(acceptance) if record.channel().is_none() => {
                let account = acceptance.target_account_id;
                if effective {
                    rules::denials_maybe_unseen_by(graph, account, node)
                } else {
                    every_denial_of(graph, account)
                }
            }
            _ => return,
        };
        for denial in touched {
            tracker.touch(Watch::DenialEnds(graph.nodes[denial].id()));
        }
    }

    /// Queues every reader of the denials ending each incarnation `change`
    /// names, and tells the state tracker (round 11): they read them
    /// through [`Watch::IncarnationEnds`] alone, so no record's own watch
    /// reaches them.
    fn touch_incarnation_ends(
        &mut self,
        change: rules::EndersChange,
        dirty: &mut BTreeSet<(u32, NodeId)>,
    ) {
        let incarnations = match change {
            rules::EndersChange::Unchanged => return,
            rules::EndersChange::Incarnations(incarnations) => incarnations,
            rules::EndersChange::Account(account) => {
                rules::incarnation_records_of(&self.graph, account)
            }
        };
        for incarnation in incarnations {
            let watch = Watch::IncarnationEnds(self.graph.nodes[incarnation].id());
            for reader in self.readers.every(&watch).iter() {
                dirty.insert((self.graph.nodes[*reader].depth, *reader));
            }
            if let Some(tracker) = &mut self.tracker {
                tracker.touch(watch);
            }
        }
    }

    /// Queues every reader of the kept ownership chain once the rules memo
    /// dropped it (round 9): they read it through [`Watch::OwnershipChain`]
    /// alone, so no record's own watch reaches them.
    fn wake_chain_readers(&mut self, dirty: &mut BTreeSet<(u32, NodeId)>) {
        if !self.cuts.memo.take_chain_dropped() {
            return;
        }
        for reader in &self.readers.every(&Watch::OwnershipChain) {
            dirty.insert((self.graph.nodes[*reader].depth, *reader));
        }
        if let Some(tracker) = &mut self.tracker {
            tracker.touch(Watch::OwnershipChain);
        }
    }

    /// Every record whose last judgment read `node`: by id, or through a
    /// bucket `node` writes into, unless every site that read the bucket
    /// ignores `node` for that reader (round 9: see [`Unseen`]). Only a
    /// present record is ignored; a read by id is always whole.
    ///
    /// Round 12: the readers are visited through the reader index
    /// ([`reader_index`]), so a reader whose read the change ignores by its
    /// place alone is counted, never visited.
    fn dependents(&self, node: NodeId) -> BTreeSet<NodeId> {
        #[cfg(test)]
        let started = std::time::Instant::now();
        let dependents = self.dependents_untimed(node);
        #[cfg(test)]
        reader_index::note_dependents_nanos(started.elapsed().as_nanos() as u64);
        dependents
    }

    /// [`Self::dependents`], untimed.
    fn dependents_untimed(&self, node: NodeId) -> BTreeSet<NodeId> {
        #[cfg(test)]
        if !reader_index::reader_index() {
            return self.dependents_by_walk(node, true);
        }
        let id = Watch::Id(self.graph.nodes[node].id());
        let mut dependents = self.readers.every(&id);
        let present = self.graph.nodes[node].is_present();
        for watch in self.graph.touched(node) {
            for reader in self.readers.whole(&watch) {
                self.weigh(&mut dependents, reader, &watch, node, present);
            }
            self.denial_readers(&mut dependents, &watch, node, present);
            self.seen_readers(&mut dependents, &watch, node, present);
        }
        #[cfg(test)]
        if rules::cross_check_unseen_skips() {
            assert_eq!(
                dependents,
                self.dependents_by_walk(node, false),
                "the indexed readers of {} differ",
                self.describe(node)
            );
        }
        dependents
    }

    /// Adds `reader` to `dependents` unless every site through which it read
    /// `watch` ignores `changed`, a record that is present when `present`.
    fn weigh(
        &self,
        dependents: &mut BTreeSet<NodeId>,
        reader: NodeId,
        watch: &Watch,
        changed: NodeId,
        present: bool,
    ) {
        #[cfg(test)]
        reader_index::note_visits(1);
        if dependents.contains(&reader) {
            return;
        }
        if present && self.ignores(reader, watch, changed) {
            self.note_skipped(reader);
            return;
        }
        dependents.insert(reader);
    }

    /// The readers of `watch` that weigh only denials outside their
    /// frontier: a present record that is no denial affects none of them.
    fn denial_readers(
        &self,
        dependents: &mut BTreeSet<NodeId>,
        watch: &Watch,
        changed: NodeId,
        present: bool,
    ) {
        use hub_core::room_scoped_control::DecodedRoomScopedControlAction as Action;
        let Some(readers) = self.readers.denials(watch) else {
            return;
        };
        let record = &self.graph.nodes[changed];
        if present && !matches!(record.action, Action::Denial(_)) {
            self.note_skips(readers.iter().copied());
            return;
        }
        for reader in readers {
            self.weigh(dependents, *reader, watch, changed, present);
        }
    }

    /// The readers of `watch` that weigh only what they had not seen on one
    /// subject. A present record ignores such a reader when it had seen it
    /// there ([`subject::dominates`]). When neither its own chain nor the
    /// reader's is forked and the subject is no checkpoint subject, that is
    /// when its clock for the subject holds the reader's sequence: each clock
    /// entry is a record of the holder's causal past, so the reader's clock
    /// cannot hold the changed record back. Those readers are a prefix of the
    /// chain's readers by sequence, counted and never visited; the rest are
    /// all affected. Anything else is asked reader by reader. A reader that
    /// also weighs denials outside its frontier is ignored by a denial only
    /// within both bounds.
    fn seen_readers(
        &self,
        dependents: &mut BTreeSet<NodeId>,
        watch: &Watch,
        changed: NodeId,
        present: bool,
    ) {
        let Some(subjects) = self.readers.seen(watch) else {
            return;
        };
        use hub_core::room_scoped_control::DecodedRoomScopedControlAction as Action;
        let graph = &self.graph;
        let record = &graph.nodes[changed];
        let own = (record.seq(), changed);
        let denial = matches!(record.action, Action::Denial(_));
        for ((subject, also_denials), chains) in subjects {
            let clock = (present
                && !graph.chains[record.chain].forked
                && !subject::is_checkpoint_subject(*subject, record.channel()))
            .then(|| subject::derived_clock(graph, changed, *subject))
            .flatten();
            for (chain, readers) in chains {
                let Some(clock) = clock.filter(|_| !graph.chains[*chain].forked) else {
                    for (_, reader) in readers {
                        self.weigh(dependents, *reader, watch, changed, present);
                    }
                    continue;
                };
                let held = clock.get(&graph.chains[*chain].chain_ref).unwrap_or(0);
                // A reader that also weighs denials outside its frontier is
                // ignored by a denial only when that frontier holds it too:
                // on this chain, up to the sequence the frontier holds whole
                // ([`Graph::inside_up_to`]); above it, each is asked when the
                // frontier may still hold it, else it is affected.
                let (ignored, ask) = match (*also_denials && denial, record.frontier.as_ref()) {
                    (false, _) => (held, false),
                    (true, None) => (0, false),
                    (true, Some(frontier)) => match graph.inside_up_to(frontier, *chain) {
                        Some((inside, ask)) => (held.min(inside), ask),
                        None => (0, true),
                    },
                };
                let above = (held.saturating_add(1), 0);
                let lowest = (ignored.saturating_add(1), 0);
                let affected = readers.range(above..).map(|(_, reader)| *reader);
                #[cfg(test)]
                let affected = affected.inspect(|_| reader_index::note_visits(1));
                dependents.extend(affected);
                for (_, reader) in readers.range(lowest..above) {
                    if ask {
                        self.weigh(dependents, *reader, watch, changed, present);
                    } else {
                        #[cfg(test)]
                        reader_index::note_visits(1);
                        dependents.insert(*reader);
                    }
                }
                // A record never had seen itself.
                if readers.contains(&own) && own.0 <= ignored {
                    dependents.insert(changed);
                }
                self.note_seen_skips(readers, lowest, own);
            }
        }
    }

    /// Test-only bookkeeping of a reader a change did not judge again.
    #[cfg_attr(not(test), allow(unused_variables))]
    fn note_skipped(&self, reader: NodeId) {
        #[cfg(test)]
        {
            self.skips
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if rules::cross_check_unseen_skips() {
                self.skipped
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .insert(reader);
            }
        }
    }

    /// [`Self::note_skipped`] for readers skipped as a whole; they are
    /// walked only while the oracle that judges them again is on.
    #[cfg_attr(not(test), allow(unused_variables))]
    fn note_skips(&self, readers: impl ExactSizeIterator<Item = NodeId>) {
        #[cfg(test)]
        {
            self.skips
                .fetch_add(readers.len() as u64, std::sync::atomic::Ordering::Relaxed);
            if rules::cross_check_unseen_skips() {
                self.skipped
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .extend(readers);
            }
        }
    }

    /// [`Self::note_skips`] for one chain's readers below `above`, but the
    /// changed record itself.
    #[cfg_attr(not(test), allow(unused_variables))]
    fn note_seen_skips(
        &self,
        readers: &reader_index::ChainReaders,
        above: (u64, NodeId),
        own: (u64, NodeId),
    ) {
        #[cfg(test)]
        {
            if rules::cross_check_unseen_skips() {
                let below: Vec<NodeId> = readers
                    .range(..above)
                    .filter(|place| **place != own)
                    .map(|(_, reader)| *reader)
                    .collect();
                self.note_skips(below.into_iter());
            } else {
                let after = readers.range(above..).count();
                let mine = usize::from(readers.contains(&own) && own < above);
                self.skips.fetch_add(
                    (readers.len() - after - mine) as u64,
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
        }
    }

    /// Test-only: [`Self::dependents`] by walking every reader of each watch
    /// `node` touches and asking each whether its reads ignore `node`, as
    /// before round 12: the before path when `note`, and the oracle.
    #[cfg(test)]
    fn dependents_by_walk(&self, node: NodeId, note: bool) -> BTreeSet<NodeId> {
        let id = Watch::Id(self.graph.nodes[node].id());
        let mut dependents = self.readers.every(&id);
        let present = self.graph.nodes[node].is_present();
        for watch in self.graph.touched(node) {
            for reader in self.readers.every(&watch) {
                if note {
                    reader_index::note_visits(1);
                }
                if dependents.contains(&reader) {
                    continue;
                }
                if present && self.ignores(reader, &watch, node) {
                    if note {
                        self.note_skipped(reader);
                    }
                    continue;
                }
                dependents.insert(reader);
            }
        }
        dependents
    }

    /// Whether `reader`'s last judgment read `watch` only through sites that
    /// all ignore `changed`.
    fn ignores(&self, reader: NodeId, watch: &Watch, changed: NodeId) -> bool {
        let reads = &self.unseen[reader];
        let Ok(at) = reads.binary_search_by(|(read, _)| read.cmp(watch)) else {
            return false;
        };
        reads[at]
            .1
            .iter()
            .all(|test| test.ignores(&self.graph, reader, changed))
    }

    /// One record, briefly, for a diagnostic: its kind, its author device
    /// and position, its id.
    fn describe(&self, node: NodeId) -> String {
        let record = &self.graph.nodes[node];
        let action = format!("{:?}", record.action);
        let kind = action.split('(').next().unwrap_or_default();
        format!(
            "{kind} by device {:02x?} at seq {} ({:02x?})",
            &record.body().author_device_id.as_bytes()[..2],
            record.seq(),
            &record.id().as_bytes()[..4],
        )
    }

    /// Judges every queued record, and every record deferred before, until
    /// nothing changes any more, queueing the readers of each record whose
    /// verdict changed. Records are judged in dependency order (depth, then
    /// arrival), so a record is judged after what it depends on settles. A
    /// record whose verdict would change more than [`MAX_VERDICT_CHANGES`]
    /// times in this batch is deferred to the next one; returns how many
    /// were.
    fn propagate(
        &mut self,
        mut dirty: BTreeSet<(u32, NodeId)>,
        changed: &mut BTreeSet<RoomOperationId>,
    ) -> usize {
        for node in std::mem::take(&mut self.deferred) {
            self.mark(&mut dirty, node);
        }
        let mut changes: BTreeMap<NodeId, u32> = BTreeMap::new();
        // Each record's last verdicts in this batch, and which records'
        // changes queued it how often: what an oscillation's report names.
        let mut history: BTreeMap<NodeId, Vec<GovernanceVerdict>> = BTreeMap::new();
        let mut causes: BTreeMap<NodeId, BTreeMap<NodeId, u32>> = BTreeMap::new();
        let mut oscillation = None;
        // Only admitted or held losses are ranked, by the precedence their
        // named authority proves (see `cuts`): every verdict change of a
        // batch reseeds the cut graph once, not once per record, so many
        // self-losses on one key do not recompute their component N times.
        let mut cut_seeds = BTreeSet::new();
        loop {
            while let Some((_, node)) = dirty.pop_first() {
                if self.deferred.contains(&node) {
                    continue;
                }
                let (verdict, reads) = {
                    let ctx = Ctx::new(&self.graph, &self.cuts, self.now_ms);
                    #[cfg(test)]
                    self.graph
                        .judgments
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    #[cfg(test)]
                    let started = std::time::Instant::now();
                    let verdict = ctx.judge(node);
                    #[cfg(test)]
                    {
                        use std::sync::atomic::Ordering::Relaxed;
                        let nanos = started.elapsed().as_nanos() as u64;
                        self.graph.judgment_nanos.fetch_add(nanos, Relaxed);
                        let kind = action_kind(&self.graph.nodes[node].action);
                        let mut tallies = self
                            .graph
                            .judgments_by_kind
                            .lock()
                            .unwrap_or_else(|poison| poison.into_inner());
                        let tally = tallies.entry(kind).or_insert((0, 0));
                        tally.0 += 1;
                        tally.1 += nanos;
                        use hub_core::room_scoped_control::DecodedRoomScopedControlAction;
                        match &self.graph.nodes[node].action {
                            DecodedRoomScopedControlAction::GovernanceCheckpoint(_) => {
                                self.graph
                                    .checkpoint_judgment_nanos
                                    .fetch_add(nanos, Relaxed);
                            }
                            DecodedRoomScopedControlAction::TargetInviteCreated(_) => {
                                self.graph.invite_judgment_nanos.fetch_add(nanos, Relaxed);
                            }
                            _ => {}
                        }
                    }
                    (verdict, ctx.into_judged_reads())
                };
                self.replace_reads(node, reads);
                if self.graph.nodes[node].verdict == verdict {
                    continue;
                }
                let count = changes.entry(node).or_insert(0);
                if *count >= MAX_VERDICT_CHANGES {
                    self.deferred.insert(node);
                    if oscillation.is_none() {
                        oscillation = Some(self.oscillation(node, &history, &causes));
                    }
                    continue;
                }
                *count += 1;
                let recent = history.entry(node).or_default();
                recent.push(verdict.clone());
                if recent.len() > 6 {
                    recent.remove(0);
                }
                if verdict == GovernanceVerdict::Pending(GovernanceWait::FutureDated) {
                    self.future_dated.insert(node);
                } else {
                    self.future_dated.remove(&node);
                }
                let was_effective = self.graph.nodes[node].verdict.is_effective();
                self.graph.nodes[node].verdict = verdict;
                let enders = self
                    .cuts
                    .memo
                    .denial_effect_changed(&self.graph, node, was_effective);
                self.touch_incarnation_ends(enders, &mut dirty);
                self.touch_denial_ends(node, was_effective);
                changed.insert(self.graph.nodes[node].id());
                touch(&mut self.tracker, &self.graph, node);
                cut_seeds.insert(node);
                for reader in self.dependents(node) {
                    *causes.entry(reader).or_default().entry(node).or_insert(0) += 1;
                    dirty.insert((self.graph.nodes[reader].depth, reader));
                }
                self.wake_chain_readers(&mut dirty);
            }
            if cut_seeds.is_empty() {
                break;
            }
            let seeds = std::mem::take(&mut cut_seeds);
            #[cfg(test)]
            let started = std::time::Instant::now();
            let refreshed = self.cuts.refresh_many(&self.graph, seeds);
            #[cfg(test)]
            self.graph.cut_refresh_nanos.fetch_add(
                started.elapsed().as_nanos() as u64,
                std::sync::atomic::Ordering::Relaxed,
            );
            for loss in refreshed {
                *causes.entry(loss).or_default().entry(loss).or_insert(0) += 1;
                dirty.insert((self.graph.nodes[loss].depth, loss));
                touch(&mut self.tracker, &self.graph, loss);
            }
        }
        #[cfg(test)]
        if oscillation.is_none() {
            self.cross_check_skipped();
        }
        debug_assert!(
            oscillation.is_none(),
            "a governance verdict changed more than {MAX_VERDICT_CHANGES} times in one batch: {}",
            oscillation.unwrap_or_default()
        );
        self.deferred.len()
    }

    /// Test-only oracle (round 9): every reader a change did not judge again
    /// for an unseen-only read is judged again once the batch settles, and
    /// must keep its verdict.
    #[cfg(test)]
    fn cross_check_skipped(&self) {
        let skipped = std::mem::take(
            &mut *self
                .skipped
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()),
        );
        if !rules::cross_check_unseen_skips() {
            return;
        }
        for node in skipped {
            if self.deferred.contains(&node) || node >= self.graph.nodes.len() {
                continue;
            }
            let verdict = Ctx::new(&self.graph, &self.cuts, self.now_ms).judge(node);
            assert_eq!(
                verdict,
                self.graph.nodes[node].verdict,
                "a reader not judged again for an unseen-only read changed: {}",
                self.describe(node)
            );
        }
    }

    /// What an oscillating record's report says: the record, its last
    /// verdicts, and the records whose changes queued it most often.
    fn oscillation(
        &self,
        node: NodeId,
        history: &BTreeMap<NodeId, Vec<GovernanceVerdict>>,
        causes: &BTreeMap<NodeId, BTreeMap<NodeId, u32>>,
    ) -> String {
        let mut queued_by: Vec<(u32, NodeId)> = causes
            .get(&node)
            .into_iter()
            .flatten()
            .map(|(cause, count)| (*count, *cause))
            .collect();
        queued_by.sort_unstable_by(|left, right| right.cmp(left));
        let queued_by: Vec<String> = queued_by
            .iter()
            .take(4)
            .map(|(count, cause)| {
                let recent = history.get(cause).cloned().unwrap_or_default();
                format!("{} x{count}, last {recent:?}", self.describe(*cause))
            })
            .collect();
        format!(
            "{}, last verdicts {:?}; queued by: {}",
            self.describe(node),
            history.get(&node).cloned().unwrap_or_default(),
            queued_by.join("; ")
        )
    }

    /// Records what `node`'s last judgment read.
    fn replace_reads(&mut self, node: NodeId, reads: JudgedReads) {
        let place = self.place(node);
        self.readers
            .remove(node, place, &self.reads[node], &self.unseen[node]);
        self.readers.add(node, place, &reads.watches, &reads.unseen);
        self.reads[node] = reads.watches;
        self.unseen[node] = reads.unseen;
    }

    /// A record's chain and sequence: where the reader index keeps it.
    fn place(&self, node: NodeId) -> (usize, u64) {
        let record = &self.graph.nodes[node];
        (record.chain, record.seq())
    }
}

/// Every stored denial of `account`.
fn every_denial_of(graph: &Graph, account: AccountId) -> Vec<NodeId> {
    graph
        .denials_by_chain(account)
        .flat_map(|(_, denials)| denials.iter().copied())
        .collect()
}

/// Tells `tracker`, once a state is kept, that `node` changed: the record
/// itself, by id, and every bucket it writes while present.
fn touch(tracker: &mut Option<StateTracker>, graph: &Graph, node: NodeId) {
    let Some(tracker) = tracker else {
        return;
    };
    let record = &graph.nodes[node];
    tracker.touch_record(record.id());
    tracker.touch(Watch::Id(record.id()));
    if record.is_present() {
        for watch in graph.touched(node) {
            tracker.touch(watch);
        }
    }
}
