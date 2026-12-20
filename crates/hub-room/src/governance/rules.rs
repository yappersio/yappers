//! Each kind's rule in the subject model (ADR 0055 design section 3.1.5 and
//! section 3.1.9, plan slice S46k): today's rule (`scoped_space`), with every
//! "had seen" read off a clock both records share or a loss's frontier, and
//! an author's rights read off the records its header names.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::Arc,
};

use hub_core::{
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    ids::{AccountId, ChainRef, ChannelKeyEpochId, RoomCategoryId, RoomChannelId, RoomOperationId},
    room_category::derive_room_category_id,
    room_permissions::RoomPermissions,
    room_scope::{RoomScopeKind, derive_room_scope_id},
    room_scoped_control::{
        DecodedRoomScopedControlAction as Action, RoomChannelAccessGrantee, RoomChannelAccessMode,
        RoomChannelAppSetAction, RoomChannelType, RoomGovernanceCheckpointAction,
        RoomScopedDenialKind, validate_admin_removal_context, validate_category_created_context,
        validate_channel_access_revocation_context, validate_channel_created_context,
        validate_channel_key_epoch_context, validate_channel_key_epoch_context_after_stub,
        validate_device_past_fixed_context, validate_message_unpin_context,
        validate_ownership_acceptance_context, validate_ownership_offer_closed_context,
        validate_ownership_offer_context, validate_role_reference_context,
        validate_role_unassignment_context, validate_scoped_denial_context,
        validate_space_created_context, validate_target_invite_cancellation_context,
    },
};

#[cfg(test)]
use hub_core::room_scoped_control::validate_target_invite_acceptance_context;

use super::{
    FUTURE_DATED_MS, GovernanceRejectReason, GovernanceVerdict, GovernanceWait, checkpoint,
    cuts::{Cuts, Precedence, accepted_offer, named_precedence, ownership_of},
    graph::{Derived, Graph, Node, NodeId, Presence, Watch},
    subject::{self, GranteeId, OWNER, SubjectId, conflict_class},
};
use crate::{AccessLevel, ScopedRejectReason};

/// A judgment, or the verdict that ends it early.
type Judged<T> = Result<T, GovernanceVerdict>;

#[cfg(test)]
thread_local! {
    /// Test-only: how many INITIAL epoch judgments read the line's INITIALs
    /// (holders review finding 5).
    static INITIAL_SCANS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Test-only: how many INITIAL epoch judgments this thread scanned the
/// line's INITIALs in since the last call.
#[cfg(test)]
pub(crate) fn take_initial_scans_for_test() -> u64 {
    INITIAL_SCANS.with(|scans| scans.replace(0))
}

#[cfg(test)]
thread_local! {
    /// Test-only: every derived rules value is also computed the old
    /// pairwise way and compared. On by default; the growth measurement
    /// turns it off.
    static RULE_MEMO_CROSS_CHECK: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// Test-only: how many as-of-layer reads took the one-chain path.
    static AS_OF_LAYER_CHAIN_HITS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Test-only: bucket reads that weigh only what their reader had not
    /// seen are recorded as such ([`Ctx::bucket_unseen`]). Off, every read is
    /// whole and every change re-judges every reader, as before round 9, so
    /// the property test and the measurements compare both from one build.
    static UNSEEN_READS: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// Test-only: every reader a change did not judge again for an
    /// unseen-only read is judged again at the end of the batch and must keep
    /// its verdict. On by default; the growth measurements turn it off.
    static CROSS_CHECK_UNSEEN_SKIPS: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// Test-only: the ownership chain is kept in the rules memo. Off, every
    /// reader walks it and reads what the walk read, as before round 9, so
    /// the measurement takes its before numbers from the same build.
    static OWNERSHIP_CHAIN_MEMO: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// Test-only: the enders of an incarnation are kept in the rules memo.
    /// Off, every reader asks the recursive rule of every denial, as before
    /// round 10, so the measurement takes its before numbers from the same
    /// build.
    static ENDERS_MEMO: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// Test-only: a join reads its denials through the index by chain. Off,
    /// it weighs every denial of the account, as before round 10.
    static JOIN_DENIAL_INDEX: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// Test-only: a rejoin asks the indexes whether it had seen a live
    /// incarnation. Off, it walks every seen denial and incarnation, as
    /// before round 11.
    static LIVE_INCARNATION_INDEX: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// Test-only: a role's snapshot extends the last one with the versions
    /// that came since. Off, every snapshot folds the role whole, as before
    /// round 12.
    static ROLE_EXTENSION: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

#[cfg(test)]
thread_local! {
    /// Test-only: how many role snapshots were folded whole on this thread.
    static ROLE_FOLDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Test-only: how many role snapshots were folded whole on this thread.
#[cfg(test)]
pub(crate) fn role_folds() -> u64 {
    ROLE_FOLDS.with(std::cell::Cell::get)
}

/// Test-only guard that restores the role extension on drop.
#[cfg(test)]
pub(crate) struct RoleExtensionGuard(bool);

#[cfg(test)]
impl Drop for RoleExtensionGuard {
    fn drop(&mut self) {
        ROLE_EXTENSION.with(|flag| flag.set(self.0));
    }
}

/// Test-only: every role snapshot folds the role whole while the guard
/// lives.
#[cfg(test)]
pub(crate) fn without_role_extension() -> RoleExtensionGuard {
    ROLE_EXTENSION.with(|flag| RoleExtensionGuard(flag.replace(false)))
}

/// Test-only guard that restores the live-incarnation index on drop.
#[cfg(test)]
pub(crate) struct LiveIncarnationIndexGuard(bool);

#[cfg(test)]
impl Drop for LiveIncarnationIndexGuard {
    fn drop(&mut self) {
        LIVE_INCARNATION_INDEX.with(|flag| flag.set(self.0));
    }
}

/// Test-only: a rejoin walks every seen denial and incarnation while the
/// guard lives.
#[cfg(test)]
pub(crate) fn without_live_incarnation_index() -> LiveIncarnationIndexGuard {
    LIVE_INCARNATION_INDEX.with(|flag| LiveIncarnationIndexGuard(flag.replace(false)))
}

/// Test-only guard that restores the join denial index on drop.
#[cfg(test)]
pub(crate) struct JoinDenialIndexGuard(bool);

#[cfg(test)]
impl Drop for JoinDenialIndexGuard {
    fn drop(&mut self) {
        JOIN_DENIAL_INDEX.with(|flag| flag.set(self.0));
    }
}

/// Test-only: a join weighs every denial of its account while the guard
/// lives.
#[cfg(test)]
pub(crate) fn without_join_denial_index() -> JoinDenialIndexGuard {
    JOIN_DENIAL_INDEX.with(|flag| JoinDenialIndexGuard(flag.replace(false)))
}

/// Test-only guard that restores the enders memo on drop.
#[cfg(test)]
pub(crate) struct EndersMemoGuard(bool);

#[cfg(test)]
impl Drop for EndersMemoGuard {
    fn drop(&mut self) {
        ENDERS_MEMO.with(|flag| flag.set(self.0));
    }
}

/// Test-only: every reader asks the recursive rule while the guard lives.
#[cfg(test)]
pub(crate) fn without_enders_memo() -> EndersMemoGuard {
    ENDERS_MEMO.with(|flag| EndersMemoGuard(flag.replace(false)))
}

/// Test-only guard that restores the ownership chain memo on drop.
#[cfg(test)]
pub(crate) struct OwnershipChainMemoGuard(bool);

#[cfg(test)]
impl Drop for OwnershipChainMemoGuard {
    fn drop(&mut self) {
        OWNERSHIP_CHAIN_MEMO.with(|flag| flag.set(self.0));
    }
}

/// Test-only: every reader walks the ownership chain while the guard lives.
#[cfg(test)]
pub(crate) fn without_ownership_chain_memo() -> OwnershipChainMemoGuard {
    OWNERSHIP_CHAIN_MEMO.with(|flag| OwnershipChainMemoGuard(flag.replace(false)))
}

/// Whether the ownership chain is kept in the rules memo (always, outside
/// tests).
fn ownership_chain_memo() -> bool {
    #[cfg(test)]
    return OWNERSHIP_CHAIN_MEMO.with(std::cell::Cell::get);
    #[cfg(not(test))]
    true
}

/// Test-only guard that restores the unseen-skip cross-check on drop.
#[cfg(test)]
pub(crate) struct UnseenSkipCrossCheckGuard(bool);

#[cfg(test)]
impl Drop for UnseenSkipCrossCheckGuard {
    fn drop(&mut self) {
        CROSS_CHECK_UNSEEN_SKIPS.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the unseen-skip cross-check off while the guard lives.
#[cfg(test)]
pub(crate) fn without_unseen_skip_cross_check() -> UnseenSkipCrossCheckGuard {
    CROSS_CHECK_UNSEEN_SKIPS.with(|flag| UnseenSkipCrossCheckGuard(flag.replace(false)))
}

#[cfg(test)]
pub(super) fn cross_check_unseen_skips() -> bool {
    CROSS_CHECK_UNSEEN_SKIPS.with(std::cell::Cell::get)
}

/// Test-only guard that restores the unseen reads on drop.
#[cfg(test)]
pub(crate) struct UnseenReadsGuard(bool);

#[cfg(test)]
impl Drop for UnseenReadsGuard {
    fn drop(&mut self) {
        UNSEEN_READS.with(|flag| flag.set(self.0));
    }
}

/// Test-only: records every bucket read as whole while the guard lives.
#[cfg(test)]
pub(crate) fn without_unseen_reads() -> UnseenReadsGuard {
    UNSEEN_READS.with(|flag| UnseenReadsGuard(flag.replace(false)))
}

/// Whether bucket reads may be recorded as unseen-only (always, outside tests).
fn unseen_reads() -> bool {
    #[cfg(test)]
    return UNSEEN_READS.with(std::cell::Cell::get);
    #[cfg(not(test))]
    true
}

/// What a bucket read recorded through [`Ctx::bucket_unseen`] proves its
/// reader never weighs (round 9, OWN-7 and P1): a record of the bucket the
/// reader's rule ignores whatever its presence or verdict, so a change to it
/// cannot change the reader's verdict and [`super::GovernanceEvaluator`]
/// need not judge the reader again for it. Each variant is opted into by the
/// one read site whose code shows the property; every other read is whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Unseen {
    /// The read weighs only the bucket's denials whose frontier does not
    /// hold the reader: it ignores every record that is no denial, and every
    /// denial whose frontier holds the reader.
    DenialsOutsideFrontier,
    /// The read weighs only records the reader had seen on this subject
    /// ([`subject::dominates`]): it ignores every record that had seen the
    /// reader there, as `dominates` is antisymmetric.
    SeenOn(SubjectId),
}

impl Unseen {
    /// Whether the read ignores `changed`, a present record, for `reader`.
    pub(super) fn ignores(self, graph: &Graph, reader: NodeId, changed: NodeId) -> bool {
        let record = &graph.nodes[changed];
        match self {
            Self::DenialsOutsideFrontier => {
                !matches!(record.action, Action::Denial(_))
                    || record
                        .frontier
                        .as_ref()
                        .is_some_and(|frontier| graph.contains(frontier, reader))
            }
            Self::SeenOn(subject) => subject::dominates(graph, changed, subject, reader),
        }
    }
}

/// Test-only: counts one as-of-layer read taking the one-chain path.
#[cfg(test)]
fn note_as_of_layer_chain_hit() {
    AS_OF_LAYER_CHAIN_HITS.with(|hits| hits.set(hits.get() + 1));
}

/// Test-only: how many as-of-layer reads took the one-chain path.
#[cfg(test)]
pub(super) fn as_of_layer_chain_hits() -> u64 {
    AS_OF_LAYER_CHAIN_HITS.with(std::cell::Cell::get)
}

/// Test-only guard that restores the rules memo cross-check on drop.
#[cfg(test)]
pub(super) struct RuleMemoCrossCheckGuard(bool);

#[cfg(test)]
impl Drop for RuleMemoCrossCheckGuard {
    fn drop(&mut self) {
        RULE_MEMO_CROSS_CHECK.with(|flag| flag.set(self.0));
    }
}

/// Test-only: turns the rules memo cross-check off while the guard lives.
#[cfg(test)]
pub(super) fn without_rule_memo_cross_check() -> RuleMemoCrossCheckGuard {
    RULE_MEMO_CROSS_CHECK.with(|flag| RuleMemoCrossCheckGuard(flag.replace(false)))
}

#[cfg(test)]
pub(super) fn rule_memo_cross_check() -> bool {
    RULE_MEMO_CROSS_CHECK.with(std::cell::Cell::get)
}

/// Every bit stored channel content or a channel-scope record is judged by
/// (P-SPACE-AUTHZ slice AZ1): reading and writing a channel, reacting,
/// deleting others' messages and pinning, managing channels, and approving a
/// held message. Kicks, bans, unbans, invites and role and Space management
/// are judged in the Space scope, and voice against current standing, so a
/// loss of those bits alone reaches no channel ([`Ctx::loss_reaches_channels`]).
pub(super) const CHANNEL_JUDGED: RoomPermissions = RoomPermissions::VIEW_CHANNEL
    .union(RoomPermissions::SEND_MESSAGE)
    .union(RoomPermissions::ADD_REACTIONS)
    .union(RoomPermissions::DELETE_OTHERS_MESSAGES)
    .union(RoomPermissions::MANAGE_CHANNELS)
    .union(RoomPermissions::MANAGE_ROLES)
    .union(RoomPermissions::MODERATE_MESSAGES)
    .union(RoomPermissions::ATTACH_FILES)
    .union(RoomPermissions::PIN_MESSAGES)
    .union(RoomPermissions::STREAM);

fn reject(reason: ScopedRejectReason) -> GovernanceVerdict {
    GovernanceVerdict::Reject(GovernanceRejectReason::Rule(reason))
}

fn no_effect(reason: ScopedRejectReason) -> GovernanceVerdict {
    GovernanceVerdict::NoEffect(reason)
}

fn missing(operation_id: RoomOperationId) -> GovernanceVerdict {
    GovernanceVerdict::Pending(GovernanceWait::Missing(vec![operation_id]))
}

fn dependency() -> GovernanceVerdict {
    GovernanceVerdict::Pending(GovernanceWait::Dependency)
}

fn unresolved() -> GovernanceVerdict {
    GovernanceVerdict::Pending(GovernanceWait::Unresolved)
}

fn invalid_authority() -> GovernanceVerdict {
    GovernanceVerdict::Reject(GovernanceRejectReason::InvalidAuthority)
}

/// What one access grant's mode gives.
fn level_of(mode: RoomChannelAccessMode) -> AccessLevel {
    if mode == RoomChannelAccessMode::READ_WRITE {
        AccessLevel::Write
    } else {
        AccessLevel::Read
    }
}

/// The access level's mode, `None` for no access.
fn mode_of(level: AccessLevel) -> Option<RoomChannelAccessMode> {
    match level {
        AccessLevel::None => None,
        AccessLevel::Read => Some(RoomChannelAccessMode::READ_ONLY),
        AccessLevel::Write => Some(RoomChannelAccessMode::READ_WRITE),
    }
}

/// Two requirements' verdicts at once: the worse one, `first` on a tie.
fn both(first: GovernanceVerdict, second: GovernanceVerdict) -> GovernanceVerdict {
    let rank = |verdict: &GovernanceVerdict| match verdict {
        GovernanceVerdict::Reject(_) => 0,
        GovernanceVerdict::NoEffect(_) => 1,
        GovernanceVerdict::Pending(_) | GovernanceVerdict::Held => 2,
        GovernanceVerdict::Effective => 3,
    };
    if rank(&second) < rank(&first) {
        second
    } else {
        first
    }
}

/// The predecessor an epoch announcement names, as this device can still
/// judge it: its present announcement, or the checkpoint stub left when it
/// was pruned.
enum EpochPredecessor {
    Present(ChannelKeyEpochIdBody),
    Stub { id: ChannelKeyEpochId, number: u32 },
}

/// How a loss's records in one channel judge one record there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kept {
    Keeps,
    /// The channel holds no valid record of the loss for the account yet.
    Missing,
    Cuts,
}

/// Whether an ownership record a record names stands for its author there
/// (plan slice S38).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    /// No contender of a handover took it where the record lies.
    Holds,
    /// In a channel, only a contender whose record there is missing may.
    Awaiting,
    /// A contender of a handover took it.
    Lost,
    /// It never made the author owner: an acceptance without effect.
    Never,
}

/// The access to a channel an author holds at a record (as the content
/// judge's `ChannelAccess`): `kept` for sure, `reach` should every missing
/// record keep it, `had` before any loss took it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Access {
    pub(super) kept: AccessLevel,
    pub(super) reach: AccessLevel,
    pub(super) had: AccessLevel,
}

impl Access {
    const NONE: Self = Self {
        kept: AccessLevel::None,
        reach: AccessLevel::None,
        had: AccessLevel::None,
    };

    const OWNER: Self = Self {
        kept: AccessLevel::Write,
        reach: AccessLevel::Write,
        had: AccessLevel::Write,
    };

    /// Counts one source at `level` whose losses' records judge the record
    /// as `verdicts` say.
    fn source(&mut self, level: AccessLevel, verdicts: impl IntoIterator<Item = Kept>) {
        self.had = self.had.max(level);
        let mut missing = false;
        for verdict in verdicts {
            match verdict {
                Kept::Keeps => {}
                Kept::Missing => missing = true,
                Kept::Cuts => return,
            }
        }
        self.reach = self.reach.max(level);
        if !missing {
            self.kept = self.kept.max(level);
        }
    }

    /// `Effective` when it reaches `needed` for sure, `Held` when only
    /// should every missing record keep it, `NoEffect` when a loss took it,
    /// else `Reject(denied)`.
    fn verdict(&self, needed: AccessLevel, denied: ScopedRejectReason) -> GovernanceVerdict {
        if self.kept >= needed {
            GovernanceVerdict::Effective
        } else if self.reach >= needed {
            GovernanceVerdict::Held
        } else if self.had >= needed {
            no_effect(ScopedRejectReason::ChannelAccessRevoked)
        } else {
            reject(denied)
        }
    }
}

/// Where an author stands at one record (as the content judge's
/// `Standing`).
pub(super) struct Standing {
    kept: Option<RoomPermissions>,
    reach: Option<RoomPermissions>,
    had: Option<RoomPermissions>,
    lost: ScopedRejectReason,
    access: Access,
    /// Whether the Space's ownership stands for the author here (plan slice
    /// S38).
    owner: bool,
    /// A kept Admin appointment, independent of the permission mask.
    admin: bool,
}

impl Standing {
    const NONE: Self = Self {
        kept: None,
        reach: None,
        had: None,
        lost: ScopedRejectReason::AfterDenialCutoff,
        access: Access::NONE,
        owner: false,
        admin: false,
    };

    const OWNER: Self = Self {
        kept: Some(RoomPermissions::ALL_ASSIGNABLE),
        reach: Some(RoomPermissions::ALL_ASSIGNABLE),
        had: Some(RoomPermissions::ALL_ASSIGNABLE),
        lost: ScopedRejectReason::AfterDenialCutoff,
        access: Access::OWNER,
        owner: true,
        admin: false,
    };

    fn settled(
        kept: Option<RoomPermissions>,
        had: Option<RoomPermissions>,
        lost: ScopedRejectReason,
    ) -> Self {
        Self {
            kept,
            reach: kept,
            had,
            lost,
            access: Access::NONE,
            owner: false,
            admin: false,
        }
    }

    /// A member's standing, for an author whose ownership a handover took
    /// here (ADR 0063): it held every bit and wrote every channel
    /// until then, so what it lacks now it lost.
    fn after_ownership(mut self) -> Self {
        self.had = Some(RoomPermissions::ALL_ASSIGNABLE);
        self.access.had = AccessLevel::Write;
        self
    }

    /// A member's standing, for an author in a channel whose ownership a
    /// handover takes there only once a record of it arrives that does not
    /// keep this record: until then it holds everything within reach.
    fn awaiting_ownership(mut self) -> Self {
        self.reach = Some(RoomPermissions::ALL_ASSIGNABLE);
        self.access.reach = AccessLevel::Write;
        self.after_ownership()
    }

    /// An author whose named incarnation has no effect: what rests on it
    /// has none either, whatever it needs.
    fn joined_without_effect(default: RoomPermissions, channel: bool) -> Self {
        let access = if channel {
            Access {
                had: AccessLevel::Write,
                ..Access::NONE
            }
        } else {
            Access::NONE
        };
        Self {
            access,
            ..Self::settled(
                None,
                Some(default),
                ScopedRejectReason::IneffectiveReference,
            )
        }
    }

    fn holds(&self, needed: RoomPermissions) -> bool {
        self.kept.is_some_and(|kept| kept.contains(needed))
    }

    fn verdict(&self, needed: RoomPermissions, denied: ScopedRejectReason) -> GovernanceVerdict {
        if self.holds(needed) {
            GovernanceVerdict::Effective
        } else if self.reach.is_some_and(|reach| reach.contains(needed)) {
            GovernanceVerdict::Held
        } else if self.had.is_some_and(|had| had.contains(needed)) {
            no_effect(self.lost)
        } else {
            reject(denied)
        }
    }

    /// Plan slice S1: `install_app`, which `manage_space` implies. A mask
    /// holding either grants the pin.
    fn verdict_install_app(&self, denied: ScopedRejectReason) -> GovernanceVerdict {
        let grants = |mask: RoomPermissions| {
            mask.contains(RoomPermissions::INSTALL_APP)
                || mask.contains(RoomPermissions::MANAGE_SPACE)
        };
        if self.kept.is_some_and(grants) {
            GovernanceVerdict::Effective
        } else if self.reach.is_some_and(grants) {
            GovernanceVerdict::Held
        } else if self.had.is_some_and(grants) {
            no_effect(self.lost)
        } else {
            reject(denied)
        }
    }
}

/// The records a record's header names as its author's rights beyond its
/// incarnation.
struct Named {
    everyone: Vec<NodeId>,
    overrides: Vec<NodeId>,
    grants: Vec<NamedGrant>,
    /// Access grants of the record's own channel.
    access: Vec<NodeId>,
}

/// Whether `checkpoint` is of an older `GOVERNANCE_RULES_VERSION` than this
/// build writes: after a raise it is no link of the chain of checkpoints this
/// build continues. One of a newer version stays a link. An account's chain
/// that a newer build already moved on does not start again here: a build of
/// the older version, 0.0.2 included, stores such a checkpoint without effect
/// before it reads its roots, and what its device signs next may rest on it.
fn older_version(checkpoint: &RoomGovernanceCheckpointAction) -> bool {
    checkpoint.rules < checkpoint::rules_version()
}

/// What a checkpoint's own past says about it: whether it named an older or
/// repeated previous, the greatest coverage among the checkpoints its author
/// wrote, and the greatest coverage among the effective ones it had seen.
struct SeenCheckpoints {
    not_latest: bool,
    own_base: (u64, u64),
}

/// A named role assignment (with the named versions of its role) or Admin
/// appointment (`role` is `None`).
struct NamedGrant {
    node: NodeId,
    role: Option<RoomOperationId>,
    versions: Vec<NodeId>,
}

/// The derived values of one subject's versions, kept between judgments so
/// `V` versions cost one fold per write, not one per reader (rules lane R1).
#[derive(Debug, Default)]
pub(super) struct RuleMemo {
    inner: RefCell<MemoInner>,
}

#[derive(Debug, Default)]
struct MemoInner {
    /// The graph shape the entries were derived from: a removal or a
    /// renumbering drops them all, an addition does not -- a record stored,
    /// made present or judged to another verdict invalidates the entries
    /// that read it by id or read a subject it writes.
    epoch: Option<u64>,
    entries: BTreeMap<MemoKey, MemoEntry>,
    /// Each watch an entry read, to the entries that read it.
    deps: BTreeMap<Watch, BTreeSet<MemoKey>>,
    /// Whether the ownership chain entry was dropped since the evaluator last
    /// asked ([`RuleMemo::take_chain_dropped`]): its readers, which read it
    /// through [`Watch::OwnershipChain`] alone, must be judged again.
    chain_dropped: bool,
    /// Each account's effective denials ending each of its incarnations
    /// that a reader asked for, in record order (round 10, see
    /// [`Ctx::ended_by`]): a function of the account's effective denials
    /// alone, kept as they change ([`RuleMemo::denial_effect_changed`]).
    enders: BTreeMap<AccountId, BTreeMap<NodeId, KeptEnders>>,
    /// Test-only: the kept enders the oracle compared with the recursive rule
    /// since they last changed ([`Ctx::ended_by`]).
    #[cfg(test)]
    enders_checked: BTreeSet<(AccountId, NodeId)>,
    /// Each role's last snapshot, kept after its entry is dropped so the
    /// next one extends it with the versions that came since (round 12,
    /// [`Ctx::extend_role`]); dropped once a version it read changes.
    roles: BTreeMap<RoomOperationId, KeptRole>,
}

/// A role's last snapshot and what it was folded from (round 12): the
/// bucket's length then, every record of the bucket then, and the deepest.
#[derive(Debug)]
struct KeptRole {
    snapshot: Arc<RoleSnapshot>,
    scanned: usize,
    nodes: BTreeSet<NodeId>,
    deepest: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MemoKey {
    Everyone,
    Role(RoomOperationId),
    Override(SubjectId),
    OwnershipChain,
}

#[derive(Clone, Debug)]
struct MemoEntry {
    deps: Vec<Watch>,
    value: MemoValue,
}

#[derive(Clone, Debug)]
enum MemoValue {
    Everyone(Arc<EveryoneSnapshot>),
    Role(Arc<RoleSnapshot>),
    Override(Arc<OverrideSnapshot>),
    OwnershipChain(Arc<[NodeId]>),
}

/// Whether a present loss's frontier holds `node`.
fn frontier_holds(graph: &Graph, loss: NodeId, node: NodeId) -> bool {
    graph.nodes[loss]
        .frontier
        .as_ref()
        .is_some_and(|frontier| graph.contains(frontier, node))
}

/// Whether another effective denial of `account` holds `denial` in its
/// frontier: then a change to `denial`'s effect may change that denial's
/// decisions too (round 10).
pub(super) fn held_by_another_denial(graph: &Graph, account: AccountId, denial: NodeId) -> bool {
    effective_denials(graph, account)
        .any(|other| other != denial && frontier_holds(graph, other, denial))
}

/// Whose ending denials a denial's verdict change may have changed
/// ([`RuleMemo::denial_effect_changed`], round 11).
#[derive(Debug)]
pub(super) enum EndersChange {
    /// No one's: the record is no denial, or its effect is as it was.
    Unchanged,
    /// These incarnations' only.
    Incarnations(Vec<NodeId>),
    /// Any incarnation of this account's.
    Account(AccountId),
}

/// Every stored record founding an incarnation of `account`, with effect or
/// without (round 11): its present Space acceptances, and the genesis for
/// the founder.
pub(super) fn incarnation_records_of(graph: &Graph, account: AccountId) -> Vec<NodeId> {
    let mut records: Vec<NodeId> = graph.acceptances_by_depth(account, ..).collect();
    records.extend(
        graph
            .incarnation_records
            .range((account, 0)..=(account, usize::MAX))
            .flat_map(|(_, nodes)| nodes.iter().copied())
            .filter(|node| {
                graph.nodes[*node].is_present()
                    && matches!(&graph.nodes[*node].action, Action::SpaceCreated(_))
            }),
    );
    records
}

/// Every stored denial of `account` an acceptance `acceptance` of it may not
/// have seen on the member subject (round 11): on a chain no fork touches,
/// those above its clock's entry; on a forked chain, or with no clock, all.
/// A superset of the denials it had not seen ([`subject::dominates`]).
pub(super) fn denials_maybe_unseen_by(
    graph: &Graph,
    account: AccountId,
    acceptance: NodeId,
) -> Vec<NodeId> {
    let clock = subject::derived_clock(graph, acceptance, SubjectId::Member(account));
    let linear = !graph.chains[graph.nodes[acceptance].chain].forked;
    let mut unseen = Vec::new();
    for (chain, denials) in graph.denials_by_chain(account) {
        let held = match clock {
            Some(clock) if linear && !graph.chains[chain].forked => {
                clock.get(&graph.chains[chain].chain_ref)
            }
            _ => None,
        };
        let from = held.map_or(0, |held| {
            denials.partition_point(|denial| graph.nodes[*denial].seq() <= held)
        });
        unseen.extend(denials[from..].iter().copied());
    }
    unseen
}

/// `account`'s effective denials, in bucket order.
fn effective_denials(graph: &Graph, account: AccountId) -> impl Iterator<Item = NodeId> + '_ {
    graph
        .bucket(Watch::Subject(SubjectId::Member(account)))
        .iter()
        .copied()
        .filter(move |node| {
            let record = &graph.nodes[*node];
            record.verdict.is_effective() && matches!(record.action, Action::Denial(_))
        })
}

/// One incarnation's enders (round 10): in record order, and by the device
/// chain each stands on.
#[derive(Clone, Debug, Default)]
struct KeptEnders {
    list: Vec<NodeId>,
    by_chain: BTreeMap<usize, Vec<NodeId>>,
}

impl KeptEnders {
    fn add(&mut self, graph: &Graph, denial: NodeId) {
        let at = self.list.partition_point(|other| *other < denial);
        self.list.insert(at, denial);
        self.by_chain
            .entry(graph.nodes[denial].chain)
            .or_default()
            .push(denial);
    }

    /// Whether an ender other than `denial` lies in `denial`'s frontier.
    /// Without stubs a loss's whole past frontier holds a maximum on every
    /// chain its causal past touches, so an ender on another chain is not
    /// in it and is not asked; otherwise every ender is.
    fn any_in_frontier(&self, graph: &Graph, denial: NodeId) -> bool {
        let inside = |other: &NodeId| *other != denial && frontier_holds(graph, denial, *other);
        match graph.nodes[denial].whole_past_frontier.as_deref() {
            Some(whole) if graph.stubs.is_empty() && !whole.incomplete => whole
                .maxima
                .keys()
                .filter_map(|chain| self.by_chain.get(chain))
                .flatten()
                .any(inside),
            _ => self.list.iter().any(inside),
        }
    }
}

/// Whether the denial `denial` ends `incarnation`, given `enders`, the
/// effective denials of its subject decided before it that end it (round
/// 10): it names the incarnation, is concurrent with it, or holds it in its
/// frontier while no ender lies there. This is [`Ctx::ends`]'s rule with its
/// recursion answered by `enders`: a denial in a frontier lies deeper in the
/// past, so a walk in depth order decided it first.
fn ends_given(graph: &Graph, denial: NodeId, incarnation: NodeId, enders: &KeptEnders) -> bool {
    let Action::Denial(action) = &graph.nodes[denial].action else {
        return false;
    };
    let holds = frontier_holds(graph, denial, incarnation);
    let concurrent = !holds
        && !subject::dominates(
            graph,
            incarnation,
            SubjectId::Member(action.subject_account_id),
            denial,
        );
    action.grant_operation_id == Some(graph.nodes[incarnation].id())
        || concurrent
        || (holds && !enders.any_in_frontier(graph, denial))
}

impl RuleMemo {
    fn inner(&self, graph: &Graph) -> std::cell::RefMut<'_, MemoInner> {
        let mut inner = self.inner.borrow_mut();
        let epoch = graph.shape;
        if inner.epoch != Some(epoch) {
            inner.epoch = Some(epoch);
            // A new shape names records by other numbers. A removal wakes
            // the ownership chain's readers itself (`GovernanceEvaluator::remove`);
            // a compaction changes no record.
            inner.entries.clear();
            inner.deps.clear();
            inner.enders.clear();
            inner.roles.clear();
            #[cfg(test)]
            inner.enders_checked.clear();
        }
        inner
    }

    /// Test-only: whether the kept enders of `incarnation` still need the
    /// oracle's comparison; marks them compared.
    #[cfg(test)]
    fn enders_unchecked(&self, graph: &Graph, account: AccountId, incarnation: NodeId) -> bool {
        self.inner(graph)
            .enders_checked
            .insert((account, incarnation))
    }

    /// The kept enders of `incarnation` of `account`, if any.
    fn enders(
        &self,
        graph: &Graph,
        account: AccountId,
        incarnation: NodeId,
    ) -> Option<Vec<NodeId>> {
        self.inner(graph)
            .enders
            .get(&account)
            .and_then(|kept| kept.get(&incarnation))
            .map(|kept| kept.list.clone())
    }

    /// Takes `role`'s kept snapshot out, if any (round 12).
    fn take_role(&self, graph: &Graph, role: RoomOperationId) -> Option<KeptRole> {
        self.inner(graph).roles.remove(&role)
    }

    /// Keeps `role`'s snapshot for the next one to extend (round 12).
    fn keep_role(&self, graph: &Graph, role: RoomOperationId, kept: KeptRole) {
        self.inner(graph).roles.insert(role, kept);
    }

    /// Follows a change to `node`, stored, made present or judged to another
    /// verdict (round 12): a kept role snapshot that read it is dropped, so
    /// the next one folds the role whole. A record new to a role's bucket is
    /// left to the next snapshot, which extends the kept one with it.
    pub(super) fn record_changed(&self, graph: &Graph, node: NodeId) {
        let mut inner = self.inner(graph);
        if inner.roles.is_empty() {
            return;
        }
        for watch in graph.touched(node) {
            if let Watch::Subject(SubjectId::Role(role)) = watch
                && inner
                    .roles
                    .get(&role)
                    .is_some_and(|kept| kept.nodes.contains(&node))
            {
                inner.roles.remove(&role);
            }
        }
    }

    fn put_enders(
        &self,
        graph: &Graph,
        account: AccountId,
        incarnation: NodeId,
        enders: KeptEnders,
    ) {
        let mut inner = self.inner(graph);
        #[cfg(test)]
        inner.enders_checked.remove(&(account, incarnation));
        inner
            .enders
            .entry(account)
            .or_default()
            .insert(incarnation, enders);
    }

    /// Follows `denial`'s verdict change from `was_effective` (round 10).
    /// The kept enders are a function of the subject's effective denials
    /// alone, so a change that leaves the denial's effect as it was changes
    /// nothing. One that takes its effect drops the subject's entries. One
    /// that gives it effect while no other effective denial of the subject
    /// holds it in its frontier is added where it ends the incarnation, by
    /// the rule [`Ctx::walk_enders`] applies: no other denial's decision read
    /// it, since a denial decides from the enders in its own frontier.
    /// Otherwise the entries are dropped.
    ///
    /// Returns whose enders the change may have changed (round 11): the
    /// incarnations it was added to, and every incarnation of the account
    /// whose enders are not kept; every incarnation of the account when the
    /// entries were dropped or none were kept.
    pub(super) fn denial_effect_changed(
        &self,
        graph: &Graph,
        denial: NodeId,
        was_effective: bool,
    ) -> EndersChange {
        let record = &graph.nodes[denial];
        let Action::Denial(action) = &record.action else {
            return EndersChange::Unchanged;
        };
        let account = action.subject_account_id;
        let effective = record.verdict.is_effective();
        let mut inner = self.inner(graph);
        // The oracle compares the account's kept enders again after any
        // verdict change of its denials, kept or not.
        #[cfg(test)]
        inner
            .enders_checked
            .retain(|(checked, _)| *checked != account);
        if effective == was_effective {
            return EndersChange::Unchanged;
        }
        if !effective || held_by_another_denial(graph, account, denial) {
            inner.enders.remove(&account);
            return EndersChange::Account(account);
        }
        let Some(kept) = inner.enders.get_mut(&account) else {
            return EndersChange::Account(account);
        };
        let mut changed = Vec::new();
        for (incarnation, enders) in kept.iter_mut() {
            if ends_given(graph, denial, *incarnation, enders) {
                enders.add(graph, denial);
                changed.push(*incarnation);
            }
        }
        changed.extend(
            incarnation_records_of(graph, account)
                .into_iter()
                .filter(|incarnation| !kept.contains_key(incarnation)),
        );
        EndersChange::Incarnations(changed)
    }

    /// Whether the ownership chain entry was dropped since the last call.
    pub(super) fn take_chain_dropped(&self) -> bool {
        std::mem::take(&mut self.inner.borrow_mut().chain_dropped)
    }

    /// Drops the ownership chain entry, as a change to what it read does,
    /// and asks for its readers to be judged again even when no entry is
    /// kept: a new shape drops every entry before this is asked.
    pub(super) fn drop_chain(&self, graph: &Graph) {
        self.remove_entry(graph, &MemoKey::OwnershipChain);
        self.inner(graph).chain_dropped = true;
    }

    /// Drops one entry and its deps.
    fn remove_entry(&self, graph: &Graph, key: &MemoKey) {
        let mut inner = self.inner(graph);
        if let Some(entry) = inner.entries.remove(key) {
            if *key == MemoKey::OwnershipChain {
                inner.chain_dropped = true;
            }
            for dep in entry.deps {
                if let Some(keys) = inner.deps.get_mut(&dep) {
                    keys.remove(key);
                    if keys.is_empty() {
                        inner.deps.remove(&dep);
                    }
                }
            }
        }
    }

    /// Test-only: how many derived values the memo holds for `graph`'s shape.
    #[cfg(test)]
    pub(super) fn entries(&self, graph: &Graph) -> usize {
        self.inner(graph).entries.len()
    }

    /// The entry `key` read, once it is known to be current.
    fn get(&self, graph: &Graph, key: &MemoKey) -> Option<MemoValue> {
        self.inner(graph)
            .entries
            .get(key)
            .map(|entry| entry.value.clone())
    }

    fn put(&self, graph: &Graph, key: MemoKey, deps: Vec<Watch>, value: MemoValue) {
        let mut inner = self.inner(graph);
        if let Some(old) = inner.entries.remove(&key) {
            for dep in old.deps {
                if let Some(keys) = inner.deps.get_mut(&dep) {
                    keys.remove(&key);
                    if keys.is_empty() {
                        inner.deps.remove(&dep);
                    }
                }
            }
        }
        for dep in &deps {
            inner.deps.entry(*dep).or_default().insert(key.clone());
        }
        inner.entries.insert(key, MemoEntry { deps, value });
    }

    pub(super) fn invalidate(&self, graph: &Graph, watch: &Watch) {
        let Some(keys) = self.inner(graph).deps.remove(watch) else {
            return;
        };
        for key in keys {
            self.remove_entry(graph, &key);
        }
    }
}

/// One effective subject's versions as a chain when every version superseded
/// only the one before it: the sequential authoring every honest writer does,
/// where the unseen losses after a cut are a suffix.
fn chain_positions(
    graph: &Graph,
    subject: SubjectId,
    versions: &[NodeId],
) -> Option<BTreeMap<NodeId, usize>> {
    let mut positions = BTreeMap::new();
    for (index, version) in versions.iter().enumerate() {
        positions.insert(*version, index);
    }
    for (index, version) in versions.iter().enumerate() {
        let supersedes = &graph.nodes[*version]
            .header
            .writes
            .as_slice()
            .iter()
            .find(|write| SubjectId::of(&write.subject) == subject)?
            .supersedes;
        let superseded: Vec<NodeId> = supersedes
            .as_slice()
            .iter()
            .filter_map(|id| graph.get(*id))
            .filter(|node| positions.contains_key(node))
            .collect();
        let expected: Vec<NodeId> = index
            .checked_sub(1)
            .and_then(|previous| versions.get(previous))
            .copied()
            .into_iter()
            .collect();
        if superseded != expected {
            return None;
        }
    }
    Some(positions)
}

/// The first index of a single supersedes chain after every version `seen`
/// had seen: the suffix a chain fast path may take as unseen. `None` when any
/// seen version is not one of the chain's versions -- an absent, replaced or
/// pruned version may have superseded losses this chain never lists.
fn chain_suffix_start(positions: &BTreeMap<NodeId, usize>, seen: &[NodeId]) -> Option<usize> {
    let mut cut = None;
    for version in seen {
        let at = *positions.get(version)?;
        cut = Some(cut.map_or(at, |current: usize| current.max(at)));
    }
    Some(cut.map_or(0, |cut| cut + 1))
}

/// The maximum versions of `versions` under `subject`: each one no other
/// version dominates (rules lane R1, C2). A version inserted into the kept
/// maxima set can only change it by dominating or being dominated, and
/// dominance is transitive along one chain, so one pass over the versions
/// keeps most of the maximum set without comparing every pair. Two forks of
/// one chain break transitivity: a version the pass kept may still be
/// dominated by one that came after it, so every survivor is checked against
/// the whole set.
fn maxima_of(graph: &Graph, subject: SubjectId, versions: &[NodeId]) -> Vec<NodeId> {
    let mut maxima: Vec<NodeId> = Vec::new();
    for version in versions {
        let mut dominated = false;
        maxima.retain(|kept| {
            if subject::dominates(graph, *version, subject, *kept) {
                return false;
            }
            if subject::dominates(graph, *kept, subject, *version) {
                dominated = true;
            }
            true
        });
        if !dominated {
            maxima.push(*version);
        }
    }
    maxima.retain(|kept| {
        !versions
            .iter()
            .any(|version| subject::dominates(graph, *version, subject, *kept))
    });
    maxima
}

/// Test-only: the pre-R1 pairwise maxima, for the order test.
#[cfg(test)]
pub(super) fn maxima_pairwise(
    graph: &Graph,
    subject: SubjectId,
    versions: &[NodeId],
) -> Vec<NodeId> {
    versions
        .iter()
        .copied()
        .filter(|node| {
            !versions
                .iter()
                .any(|other| other != node && subject::dominates(graph, *other, subject, *node))
        })
        .collect()
}

/// Test-only: the incremental maxima, for the order test.
#[cfg(test)]
pub(super) fn maxima_for_test(
    graph: &Graph,
    subject: SubjectId,
    versions: &[NodeId],
) -> Vec<NodeId> {
    maxima_of(graph, subject, versions)
}

/// One reduction a reader is judged against: the update, the bits it took,
/// and the write that gave them back, if any (ADR 0066).
type ReductionLoss = (NodeId, RoomPermissions, Option<NodeId>);

/// ADR 0066: for versions in chain order, as (version, removed bits, bits it
/// gives), the bits each version removed that a later one gives back, by the
/// first later version to give each, as (version, restorer, bits), sorted.
fn chain_regiven(
    items: &[(NodeId, RoomPermissions, RoomPermissions)],
) -> Vec<(NodeId, NodeId, RoomPermissions)> {
    let mut first: [Option<NodeId>; 64] = [None; 64];
    let mut regiven = Vec::new();
    for (node, removed, gives) in items.iter().rev() {
        let mut by: BTreeMap<NodeId, u64> = BTreeMap::new();
        for (bit, giver) in first.iter().enumerate() {
            if removed.bits() & (1 << bit) != 0
                && let Some(giver) = giver
            {
                *by.entry(*giver).or_default() |= 1 << bit;
            }
        }
        regiven.extend(
            by.into_iter()
                .map(|(giver, bits)| (*node, giver, RoomPermissions::from_bits(bits))),
        );
        for (bit, giver) in first.iter_mut().enumerate() {
            if gives.bits() & (1 << bit) != 0 {
                *giver = Some(*node);
            }
        }
    }
    regiven.sort_unstable();
    regiven
}

/// The Everyone subject's effective versions and what a reader derives from
/// them: the mask now, every bit ever given, each update's dropped bits and
/// the losses they make, in bucket order.
#[derive(Debug)]
struct EveryoneSnapshot {
    versions: Vec<NodeId>,
    mask: RoomPermissions,
    had: RoomPermissions,
    dropped: BTreeMap<NodeId, RoomPermissions>,
    /// ADR 0066: the bits a version dropped that a later one gave back, as
    /// (version, restorer, bits).
    regiven: Vec<(NodeId, NodeId, RoomPermissions)>,
    losses: Vec<crate::GrantLoss>,
    chain: Option<BTreeMap<NodeId, usize>>,
}

/// One role's effective versions and their derived values.
#[derive(Clone, Debug)]
struct RoleSnapshot {
    /// The versions and dropped bits feed the test-only pairwise oracle.
    #[cfg(test)]
    versions: Vec<NodeId>,
    writes: Vec<NodeId>,
    deletions: Vec<NodeId>,
    maxima: Vec<NodeId>,
    mask: RoomPermissions,
    had: RoomPermissions,
    #[cfg(test)]
    dropped: BTreeMap<NodeId, RoomPermissions>,
    reductions: Vec<(NodeId, RoomPermissions)>,
    /// ADR 0066: the bits an update dropped that a later write gave back,
    /// as (update, restorer, bits), sorted.
    regiven: Vec<(NodeId, NodeId, RoomPermissions)>,
    chain: Option<BTreeMap<NodeId, usize>>,
    /// The last effective version, in bucket order (round 12).
    last: Option<NodeId>,
}

/// One override subject's effective versions and their derived values.
#[derive(Debug)]
struct OverrideSnapshot {
    versions: Vec<NodeId>,
    allow: RoomPermissions,
    deny: RoomPermissions,
    had_allow: RoomPermissions,
    dropped: BTreeMap<NodeId, (RoomPermissions, RoomPermissions)>,
    /// ADR 0066: the allow bits a version dropped and the deny bits it added
    /// that a later version undid, as (version, restorer, allow, deny).
    regiven: Vec<(NodeId, NodeId, RoomPermissions, RoomPermissions)>,
    losses: Vec<crate::PermissionOverrideLoss>,
    chain: Option<BTreeMap<NodeId, usize>>,
    /// The one device chain every version was written on, when they share
    /// one: a version's own later sequence number then proves it had seen
    /// every earlier version.
    single_chain: Option<ChainRef>,
    /// The union of the dropped allow bits from `index` on, and the union of
    /// the added deny bits from `index` on. A chain version's later versions
    /// are losses it keeps.
    suffix_dropped_allow: Vec<RoomPermissions>,
    suffix_added_deny: Vec<RoomPermissions>,
}

/// One judgment's view of the store: every read of another record, by id or
/// through a bucket, is logged, so a change to it re-judges the record.
pub(super) struct Ctx<'a> {
    graph: &'a Graph,
    cuts: &'a Cuts,
    now_ms: u64,
    reads: RefCell<BTreeSet<Watch>>,
    /// Bucket reads that weigh only what the judged record had not seen, by
    /// what each read ignores ([`Ctx::bucket_unseen`]).
    unseen: RefCell<BTreeMap<Watch, Vec<Unseen>>>,
    /// The record [`Ctx::judge`] judges: only its own rule's reads may be
    /// recorded as unseen-only.
    judged: Cell<Option<NodeId>>,
    link_groups: RefCell<BTreeMap<NodeId, Rc<[NodeId]>>>,
}

/// What a judgment read: every watch, and those read only through
/// [`Ctx::bucket_unseen`] with what each such read ignores.
pub(super) struct JudgedReads {
    pub(super) watches: Vec<Watch>,
    pub(super) unseen: Vec<(Watch, Box<[Unseen]>)>,
}

impl<'a> Ctx<'a> {
    pub(super) fn new(graph: &'a Graph, cuts: &'a Cuts, now_ms: u64) -> Self {
        Self {
            graph,
            cuts,
            now_ms,
            reads: RefCell::new(BTreeSet::new()),
            unseen: RefCell::new(BTreeMap::new()),
            judged: Cell::new(None),
            link_groups: RefCell::new(BTreeMap::new()),
        }
    }

    /// Everything the judgments made through this context read.
    pub(super) fn into_reads(self) -> Vec<Watch> {
        self.into_judged_reads().watches
    }

    /// Everything the judgment made through this context read, with the
    /// watches it read only through [`Ctx::bucket_unseen`]: a watch any read
    /// took whole is whole.
    pub(super) fn into_judged_reads(self) -> JudgedReads {
        let mut watches = self.reads.into_inner();
        let unseen: Vec<(Watch, Box<[Unseen]>)> = self
            .unseen
            .into_inner()
            .into_iter()
            .filter(|(watch, _)| !watches.contains(watch))
            .map(|(watch, tests)| (watch, tests.into_boxed_slice()))
            .collect();
        watches.extend(unseen.iter().map(|(watch, _)| *watch));
        JudgedReads {
            watches: watches.into_iter().collect(),
            unseen,
        }
    }

    /// A bucket's present records, read by a site that weighs only what
    /// `test` lets through, on behalf of `anchor`'s rule. Recorded as
    /// unseen-only while `anchor` is the record being judged, so a change to
    /// a record the read ignores judges the reader no more; otherwise, or
    /// when the same judgment reads the watch whole anywhere, the read is
    /// whole.
    fn bucket_unseen(&self, watch: Watch, anchor: NodeId, test: Unseen) -> &'a [NodeId] {
        self.read_unseen(watch, anchor, test);
        self.graph.bucket(watch)
    }

    /// Records a read of `watch` as [`Ctx::bucket_unseen`] does, for an
    /// index read beside the bucket.
    fn read_unseen(&self, watch: Watch, anchor: NodeId, test: Unseen) {
        if unseen_reads() && self.judged.get() == Some(anchor) {
            let mut unseen = self.unseen.borrow_mut();
            let tests = unseen.entry(watch).or_default();
            if !tests.contains(&test) {
                tests.push(test);
            }
        } else {
            self.read(watch);
        }
    }

    pub(super) fn graph(&self) -> &'a Graph {
        self.graph
    }

    fn read(&self, watch: Watch) {
        self.reads.borrow_mut().insert(watch);
    }

    pub(super) fn lookup(&self, operation_id: RoomOperationId) -> Option<NodeId> {
        self.read(Watch::Id(operation_id));
        self.graph.get(operation_id)
    }

    pub(super) fn record(&self, node: NodeId) -> &'a Node {
        &self.graph.nodes[node]
    }

    /// A record's verdict, read by id.
    fn verdict(&self, node: NodeId) -> &'a GovernanceVerdict {
        let record = self.record(node);
        self.read(Watch::Id(record.id()));
        &record.verdict
    }

    /// A bucket's present records; a change to any of them re-judges the
    /// reader.
    pub(super) fn bucket(&self, watch: Watch) -> &'a [NodeId] {
        self.read(watch);
        self.graph.bucket(watch)
    }

    pub(super) fn subject(&self, subject: SubjectId) -> &'a [NodeId] {
        self.bucket(Watch::Subject(subject))
    }

    /// The effective records of a bucket.
    fn effective_in(&self, watch: Watch) -> impl Iterator<Item = NodeId> + use<'a> {
        let graph = self.graph;
        self.bucket(watch)
            .iter()
            .copied()
            .filter(move |node| graph.nodes[*node].verdict.is_effective())
    }

    fn effective_of(&self, subject: SubjectId) -> impl Iterator<Item = NodeId> + use<'a> {
        self.effective_in(Watch::Subject(subject))
    }

    /// Whether a present loss's frontier holds `node`.
    pub(super) fn frontier_contains(&self, loss: NodeId, node: NodeId) -> bool {
        self.record(loss)
            .frontier
            .as_ref()
            .is_some_and(|frontier| self.graph.contains(frontier, node))
    }

    /// Whether `node` had seen `other` (see [`subject::dominates`]).
    pub(super) fn dominates(&self, node: NodeId, subject: SubjectId, other: NodeId) -> bool {
        subject::dominates(self.graph, node, subject, other)
    }

    /// Whether the loss `loss` takes what `node` relies on at `node`'s own
    /// position: it is another record, outside `node`'s component of the cut
    /// graph, whose frontier does not hold `node`.
    fn takes(&self, node: NodeId, loss: NodeId) -> bool {
        loss != node && !self.cuts.same_component(node, loss) && !self.frontier_contains(loss, node)
    }

    /// Whether the loss `loss` takes what `node` relies on, judged at `at`:
    /// `node` itself (see [`Ctx::takes`]), or an acceptance of the invite
    /// `node` is (plan slice S39), where only a loss in the acceptance's
    /// causal past counts (ADR 0055 decision 92 as amended 2026-11-12;
    /// adversarial review G2, deep audit M3). No signed time is read: a loss
    /// concurrent with the acceptance never voids it, however either is
    /// dated, so a lagging or backdated loss stops at the first hop and a
    /// backdated acceptance gains nothing over an honest concurrent one.
    fn takes_at(&self, node: NodeId, at: NodeId, loss: NodeId) -> bool {
        self.takes(at, loss) && (at == node || self.graph.reaches(at, loss))
    }

    // ---- The Space ----------------------------------------------------

    /// The Space's effective genesis.
    fn genesis(&self) -> Option<NodeId> {
        self.effective_of(SubjectId::Space).next()
    }

    pub(super) fn is_group(&self) -> bool {
        self.genesis().is_some_and(|node| matches!(&self.record(node).action,
            Action::SpaceCreated(created) if created.genesis.space_kind == hub_core::room_scoped_control::SpaceKind::GROUP))
    }

    /// The Space's genesis, founder and default member mask.
    fn space(&self) -> Judged<(NodeId, AccountId, RoomPermissions)> {
        let genesis = self.genesis().ok_or_else(unresolved)?;
        match &self.record(genesis).action {
            Action::SpaceCreated(created) => Ok((
                genesis,
                created.genesis.creator_account_id,
                created.default_member_permissions,
            )),
            _ => Err(unresolved()),
        }
    }

    pub(super) fn default_mask(&self) -> RoomPermissions {
        self.everyone_mask()
    }

    /// The Everyone subject's effective versions, in bucket order.
    pub(super) fn everyone_versions(&self) -> Vec<NodeId> {
        self.everyone_snapshot().versions.clone()
    }

    fn everyone_mask_of(&self, node: NodeId) -> RoomPermissions {
        match &self.record(node).action {
            Action::SpaceEveryonePermissionsSet(action) => action.permissions,
            _ => RoomPermissions::NONE,
        }
    }

    /// The Everyone subject's derived values, folded once per write and kept
    /// until a record of it changes (rules lane R1, C1a/C2).
    fn everyone_snapshot(&self) -> Arc<EveryoneSnapshot> {
        self.read(Watch::Subject(SubjectId::Everyone));
        self.read(Watch::Subject(SubjectId::Space));
        if let Some(MemoValue::Everyone(snapshot)) =
            self.cuts.memo.get(self.graph, &MemoKey::Everyone)
        {
            #[cfg(test)]
            if rule_memo_cross_check() {
                self.cross_check_everyone(&snapshot);
            }
            return snapshot;
        }
        let versions: Vec<NodeId> = self
            .effective_of(SubjectId::Everyone)
            .filter(|node| {
                matches!(
                    self.record(*node).action,
                    Action::SpaceEveryonePermissionsSet(_)
                )
            })
            .collect();
        let genesis = self
            .space()
            .map_or(RoomPermissions::NONE, |(_, _, mask)| mask);
        let maxima = maxima_of(self.graph, SubjectId::Everyone, &versions);
        let mask = maxima
            .iter()
            .map(|node| self.everyone_mask_of(*node))
            .reduce(RoomPermissions::intersection)
            .unwrap_or(genesis);
        let had = versions.iter().fold(genesis, |mask, node| {
            mask.union(self.everyone_mask_of(*node))
        });
        let chain = chain_positions(self.graph, SubjectId::Everyone, &versions);
        let mut dropped = BTreeMap::new();
        if chain.is_some() {
            let mut suffix = vec![RoomPermissions::NONE; versions.len() + 1];
            for (index, node) in versions.iter().enumerate().rev() {
                suffix[index] = suffix[index + 1].union(self.everyone_mask_of(*node));
            }
            for (index, node) in versions.iter().enumerate() {
                let given_again = suffix[index + 1];
                let bits = self.everyone_removed_bits(*node).difference(given_again);
                if bits != RoomPermissions::NONE {
                    dropped.insert(*node, bits);
                }
            }
        } else {
            for node in &versions {
                let given_again = versions.iter().fold(RoomPermissions::NONE, |mask, other| {
                    if other != node && self.dominates(*other, SubjectId::Everyone, *node) {
                        mask.union(self.everyone_mask_of(*other))
                    } else {
                        mask
                    }
                });
                let bits = self.everyone_removed_bits(*node).difference(given_again);
                if bits != RoomPermissions::NONE {
                    dropped.insert(*node, bits);
                }
            }
        }
        let regiven = match &chain {
            Some(_) => chain_regiven(
                &versions
                    .iter()
                    .map(|node| {
                        (
                            *node,
                            self.everyone_removed_bits(*node),
                            self.everyone_mask_of(*node),
                        )
                    })
                    .collect::<Vec<_>>(),
            ),
            None => versions
                .iter()
                .flat_map(|node| {
                    self.concurrent_regiven(
                        SubjectId::Everyone,
                        *node,
                        self.everyone_removed_bits(*node),
                        &versions,
                        |other| self.everyone_mask_of(other),
                    )
                })
                .collect(),
        };
        let regiven = self.canonical_regiven(regiven);
        let mut losses = versions
            .iter()
            .filter_map(|node| {
                dropped.get(node).map(|bits| crate::GrantLoss {
                    revocation_id: self.record(*node).id(),
                    bits: *bits,
                    reduction: true,
                    restored_by: None,
                })
            })
            .collect::<Vec<_>>();
        losses.extend(regiven.iter().map(|(node, giver, bits)| crate::GrantLoss {
            revocation_id: self.record(*node).id(),
            bits: *bits,
            reduction: true,
            restored_by: Some(self.record(*giver).id()),
        }));
        let snapshot = Arc::new(EveryoneSnapshot {
            versions,
            mask,
            had,
            dropped,
            regiven,
            losses,
            chain,
        });
        #[cfg(test)]
        if rule_memo_cross_check() {
            self.cross_check_everyone(&snapshot);
        }
        self.cuts.memo.put(
            self.graph,
            MemoKey::Everyone,
            vec![
                Watch::Subject(SubjectId::Everyone),
                Watch::Subject(SubjectId::Space),
            ],
            MemoValue::Everyone(Arc::clone(&snapshot)),
        );
        snapshot
    }

    /// Test-only: the pre-R1 folds, for the equality check.
    #[cfg(test)]
    fn cross_check_everyone(&self, snapshot: &EveryoneSnapshot) {
        let versions = self.everyone_versions_raw();
        assert_eq!(snapshot.versions, versions, "Everyone versions");
        let genesis = self
            .space()
            .map_or(RoomPermissions::NONE, |(_, _, mask)| mask);
        assert_eq!(
            snapshot.mask,
            self.everyone_mask_pairwise(&versions, genesis),
            "Everyone mask"
        );
        assert_eq!(
            snapshot.had,
            self.everyone_had_pairwise(&versions, genesis),
            "Everyone had"
        );
        for node in &versions {
            assert_eq!(
                snapshot
                    .dropped
                    .get(node)
                    .copied()
                    .unwrap_or(RoomPermissions::NONE),
                self.everyone_dropped_pairwise(*node, &versions),
                "Everyone dropped bits at {node:?}"
            );
        }
    }

    #[cfg(test)]
    fn everyone_versions_raw(&self) -> Vec<NodeId> {
        self.effective_of(SubjectId::Everyone)
            .filter(|node| {
                matches!(
                    self.record(*node).action,
                    Action::SpaceEveryonePermissionsSet(_)
                )
            })
            .collect()
    }

    #[cfg(test)]
    fn everyone_mask_pairwise(
        &self,
        versions: &[NodeId],
        genesis: RoomPermissions,
    ) -> RoomPermissions {
        versions
            .iter()
            .filter(|node| {
                !versions.iter().any(|other| {
                    other != *node && self.dominates(*other, SubjectId::Everyone, **node)
                })
            })
            .map(|node| match &self.record(*node).action {
                Action::SpaceEveryonePermissionsSet(action) => action.permissions,
                _ => RoomPermissions::NONE,
            })
            .reduce(RoomPermissions::intersection)
            .unwrap_or(genesis)
    }

    #[cfg(test)]
    fn everyone_had_pairwise(
        &self,
        versions: &[NodeId],
        genesis: RoomPermissions,
    ) -> RoomPermissions {
        versions
            .iter()
            .fold(genesis, |mask, node| match &self.record(*node).action {
                Action::SpaceEveryonePermissionsSet(action) => mask.union(action.permissions),
                _ => mask,
            })
    }

    #[cfg(test)]
    fn everyone_dropped_pairwise(&self, update: NodeId, versions: &[NodeId]) -> RoomPermissions {
        let given_again = versions.iter().fold(RoomPermissions::NONE, |mask, node| {
            if *node != update && self.dominates(*node, SubjectId::Everyone, update) {
                match &self.record(*node).action {
                    Action::SpaceEveryonePermissionsSet(action) => mask.union(action.permissions),
                    _ => mask,
                }
            } else {
                mask
            }
        });
        self.everyone_removed_bits(update).difference(given_again)
    }

    pub(super) fn everyone_mask(&self) -> RoomPermissions {
        self.everyone_snapshot().mask
    }

    pub(super) fn everyone_had(&self) -> RoomPermissions {
        self.everyone_snapshot().had
    }

    fn everyone_removed_bits(&self, update: NodeId) -> RoomPermissions {
        let Action::SpaceEveryonePermissionsSet(action) = &self.record(update).action else {
            return RoomPermissions::NONE;
        };
        let seen = self
            .record(update)
            .header
            .writes
            .as_slice()
            .iter()
            .filter(|write| SubjectId::of(&write.subject) == SubjectId::Everyone)
            .flat_map(|write| write.supersedes.as_slice())
            .filter_map(|id| self.lookup(*id))
            .filter(|node| self.verdict(*node).is_effective())
            .filter_map(|node| match &self.record(node).action {
                Action::SpaceEveryonePermissionsSet(action) => Some(action.permissions),
                _ => None,
            })
            .reduce(RoomPermissions::intersection)
            .unwrap_or_else(|| {
                self.space()
                    .map_or(RoomPermissions::NONE, |(_, _, mask)| mask)
            });
        seen.difference(action.permissions)
    }

    pub(super) fn everyone_losses(&self) -> Vec<crate::GrantLoss> {
        self.everyone_snapshot().losses.clone()
    }

    /// ADR 0066: the bits `node` removed that a later version of `subject`
    /// among `versions` -- one that had seen it -- gives back, by the
    /// earliest giver ([`crate::scoped_space::judge::split_restored`]), as
    /// (version, restorer, bits). For a history that is no one chain.
    fn concurrent_regiven(
        &self,
        subject: SubjectId,
        node: NodeId,
        removed: RoomPermissions,
        versions: &[NodeId],
        gives: impl Fn(NodeId) -> RoomPermissions,
    ) -> Vec<(NodeId, NodeId, RoomPermissions)> {
        if removed == RoomPermissions::NONE {
            return Vec::new();
        }
        let later: Vec<(NodeId, u64, RoomOperationId, RoomPermissions)> = versions
            .iter()
            .copied()
            .filter(|other| *other != node && self.dominates(*other, subject, node))
            .map(|other| {
                let record = self.record(other);
                (
                    other,
                    record.body().created_at_ms,
                    record.id(),
                    gives(other),
                )
            })
            .collect();
        crate::scoped_space::judge::split_restored(removed, &later, |a, b| {
            self.dominates(a, subject, b)
        })
        .into_iter()
        .filter_map(|(giver, bits)| Some((node, giver?, bits)))
        .collect()
    }

    /// ADR 0066: the allow bits each override version dropped and the deny
    /// bits it added that a later version undid, by the earliest such
    /// version, as (version, restorer, allow, deny), sorted. `removed` lists
    /// each version's (version, dropped allow, added deny), in `versions`'
    /// order, which is chain order when `chained`.
    fn override_regiven(
        &self,
        subject: SubjectId,
        versions: &[NodeId],
        removed: &[(NodeId, RoomPermissions, RoomPermissions)],
        chained: bool,
    ) -> Vec<(NodeId, NodeId, RoomPermissions, RoomPermissions)> {
        let gives_allow = |node: NodeId| {
            override_pair(&self.record(node).action)
                .map_or(RoomPermissions::NONE, |(_, allow, _)| allow)
        };
        let lifts_deny = |node: NodeId| {
            override_pair(&self.record(node).action)
                .map_or(RoomPermissions::NONE, |(_, _, deny)| {
                    RoomPermissions::ALL_ASSIGNABLE.difference(deny)
                })
        };
        let (allow, deny) = if chained {
            (
                chain_regiven(
                    &removed
                        .iter()
                        .map(|(node, allow, _)| (*node, *allow, gives_allow(*node)))
                        .collect::<Vec<_>>(),
                ),
                chain_regiven(
                    &removed
                        .iter()
                        .map(|(node, _, deny)| (*node, *deny, lifts_deny(*node)))
                        .collect::<Vec<_>>(),
                ),
            )
        } else {
            (
                removed
                    .iter()
                    .flat_map(|(node, allow, _)| {
                        self.concurrent_regiven(subject, *node, *allow, versions, gives_allow)
                    })
                    .collect(),
                removed
                    .iter()
                    .flat_map(|(node, _, deny)| {
                        self.concurrent_regiven(subject, *node, *deny, versions, lifts_deny)
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let mut merged: BTreeMap<(NodeId, NodeId), (RoomPermissions, RoomPermissions)> =
            BTreeMap::new();
        for (node, giver, bits) in allow {
            let entry = merged
                .entry((node, giver))
                .or_insert((RoomPermissions::NONE, RoomPermissions::NONE));
            entry.0 = entry.0.union(bits);
        }
        for (node, giver, bits) in deny {
            let entry = merged
                .entry((node, giver))
                .or_insert((RoomPermissions::NONE, RoomPermissions::NONE));
            entry.1 = entry.1.union(bits);
        }
        let mut regiven: Vec<_> = merged
            .into_iter()
            .map(|((node, giver), (allow, deny))| (node, giver, allow, deny))
            .collect();
        regiven
            .sort_by_key(|(node, giver, ..)| (self.record(*node).id(), self.record(*giver).id()));
        regiven
    }

    /// `regiven` in an order every arrival order shares: by the version's
    /// operation id, then the restorer's (node ids follow arrival).
    fn canonical_regiven(
        &self,
        mut regiven: Vec<(NodeId, NodeId, RoomPermissions)>,
    ) -> Vec<(NodeId, NodeId, RoomPermissions)> {
        regiven.sort_by_key(|(node, giver, _)| (self.record(*node).id(), self.record(*giver).id()));
        regiven
    }

    /// The losses `regiven` makes of the versions `keep` admits, each with
    /// the version that undid it.
    fn regiven_override_losses(
        &self,
        regiven: &[(NodeId, NodeId, RoomPermissions, RoomPermissions)],
        keep: impl Fn(NodeId) -> bool,
    ) -> Vec<crate::PermissionOverrideLoss> {
        regiven
            .iter()
            .filter(|(node, ..)| keep(*node))
            .map(|(node, giver, allow, deny)| crate::PermissionOverrideLoss {
                revocation_id: self.record(*node).id(),
                dropped_allow: *allow,
                added_deny: *deny,
                restored_by: Some(self.record(*giver).id()),
            })
            .collect()
    }

    /// ADR 0061: the effective override records of one override subject, a
    /// channel's or a category's.
    pub(super) fn override_versions_of(&self, subject: SubjectId) -> Vec<NodeId> {
        self.override_snapshot(subject).versions.clone()
    }

    /// One override subject's derived values, folded once per write and kept
    /// until a record of it changes (rules lane R1, the per-channel variant).
    fn override_snapshot(&self, subject: SubjectId) -> Arc<OverrideSnapshot> {
        self.read(Watch::Subject(subject));
        if let Some(MemoValue::Override(snapshot)) =
            self.cuts.memo.get(self.graph, &MemoKey::Override(subject))
        {
            #[cfg(test)]
            if rule_memo_cross_check() {
                self.cross_check_override(subject, &snapshot);
            }
            return snapshot;
        }
        let versions: Vec<NodeId> = self
            .effective_of(subject)
            .filter(|node| override_pair(&self.record(*node).action).is_some())
            .collect();
        let maxima = maxima_of(self.graph, subject, &versions);
        let mut allow = None;
        let mut deny = RoomPermissions::NONE;
        let mut had_allow = RoomPermissions::NONE;
        for node in &versions {
            if let Some((_, version_allow, version_deny)) =
                override_pair(&self.record(*node).action)
            {
                had_allow = had_allow.union(version_allow);
                if maxima.contains(node) {
                    allow = Some(allow.map_or(version_allow, |mask: RoomPermissions| {
                        mask.intersection(version_allow)
                    }));
                    deny = deny.union(version_deny);
                }
            }
        }
        let removed: Vec<(NodeId, RoomPermissions, RoomPermissions)> = versions
            .iter()
            .map(|node| {
                let (lost_allow, added_deny) = self.override_removed(*node);
                (*node, lost_allow, added_deny)
            })
            .collect();
        let chain = chain_positions(self.graph, subject, &versions);
        let mut dropped = BTreeMap::new();
        if chain.is_some() {
            let mut suffix_allow = vec![RoomPermissions::NONE; versions.len() + 1];
            let mut suffix_deny = vec![RoomPermissions::ALL_ASSIGNABLE; versions.len() + 1];
            for (index, node) in versions.iter().enumerate().rev() {
                if let Some((_, version_allow, version_deny)) =
                    override_pair(&self.record(*node).action)
                {
                    suffix_allow[index] = suffix_allow[index + 1].union(version_allow);
                    suffix_deny[index] = suffix_deny[index + 1].intersection(version_deny);
                } else {
                    suffix_allow[index] = suffix_allow[index + 1];
                    suffix_deny[index] = suffix_deny[index + 1];
                }
            }
            for (index, (node, removed_allow, removed_deny)) in removed.iter().enumerate() {
                let lost_allow = removed_allow.difference(suffix_allow[index + 1]);
                let added_deny = removed_deny.intersection(suffix_deny[index + 1]);
                if lost_allow != RoomPermissions::NONE || added_deny != RoomPermissions::NONE {
                    dropped.insert(*node, (lost_allow, added_deny));
                }
            }
        } else {
            for (node, removed_allow, removed_deny) in &removed {
                let (mut lost_allow, mut added_deny) = (*removed_allow, *removed_deny);
                for later in &versions {
                    if later != node
                        && self.dominates(*later, subject, *node)
                        && let Some((_, later_allow, later_deny)) =
                            override_pair(&self.record(*later).action)
                    {
                        lost_allow = lost_allow.difference(later_allow);
                        added_deny = added_deny.intersection(later_deny);
                    }
                }
                if lost_allow != RoomPermissions::NONE || added_deny != RoomPermissions::NONE {
                    dropped.insert(*node, (lost_allow, added_deny));
                }
            }
        }
        let regiven = self.override_regiven(subject, &versions, &removed, chain.is_some());
        let mut losses: Vec<crate::PermissionOverrideLoss> = versions
            .iter()
            .filter_map(|node| {
                dropped.get(node).map(
                    |(dropped_allow, added_deny)| crate::PermissionOverrideLoss {
                        revocation_id: self.record(*node).id(),
                        dropped_allow: *dropped_allow,
                        added_deny: *added_deny,
                        restored_by: None,
                    },
                )
            })
            .collect();
        losses.extend(self.regiven_override_losses(&regiven, |_| true));
        let chain_ref = |node: NodeId| self.graph.chains[self.graph.nodes[node].chain].chain_ref;
        let single_chain = versions
            .first()
            .map(|first| chain_ref(*first))
            .filter(|chain| versions.iter().all(|node| chain_ref(*node) == *chain));
        let mut suffix_dropped_allow = vec![RoomPermissions::NONE; versions.len() + 1];
        let mut suffix_added_deny = vec![RoomPermissions::NONE; versions.len() + 1];
        for (index, node) in versions.iter().enumerate().rev() {
            let (dropped_allow, added_deny) = dropped
                .get(node)
                .copied()
                .unwrap_or((RoomPermissions::NONE, RoomPermissions::NONE));
            suffix_dropped_allow[index] = suffix_dropped_allow[index + 1].union(dropped_allow);
            suffix_added_deny[index] = suffix_added_deny[index + 1].union(added_deny);
        }
        let snapshot = Arc::new(OverrideSnapshot {
            versions,
            allow: allow.unwrap_or(RoomPermissions::NONE),
            deny,
            had_allow,
            dropped,
            regiven,
            losses,
            chain,
            single_chain,
            suffix_dropped_allow,
            suffix_added_deny,
        });
        #[cfg(test)]
        if rule_memo_cross_check() {
            self.cross_check_override(subject, &snapshot);
        }
        self.cuts.memo.put(
            self.graph,
            MemoKey::Override(subject),
            vec![Watch::Subject(subject)],
            MemoValue::Override(Arc::clone(&snapshot)),
        );
        snapshot
    }

    /// Test-only: the pre-R1 folds, for the equality check.
    #[cfg(test)]
    fn cross_check_override(&self, subject: SubjectId, snapshot: &OverrideSnapshot) {
        let versions = self.override_versions_raw(subject);
        assert_eq!(snapshot.versions, versions, "override versions");
        let latest: Vec<NodeId> = versions
            .iter()
            .copied()
            .filter(|node| {
                !versions
                    .iter()
                    .any(|other| other != node && self.dominates(*other, subject, *node))
            })
            .collect();
        let mut allow = None;
        let mut deny = RoomPermissions::NONE;
        let mut had_allow = RoomPermissions::NONE;
        for node in &versions {
            if let Some((_, version_allow, version_deny)) =
                override_pair(&self.record(*node).action)
            {
                had_allow = had_allow.union(version_allow);
                if latest.contains(node) {
                    allow = Some(allow.map_or(version_allow, |mask: RoomPermissions| {
                        mask.intersection(version_allow)
                    }));
                    deny = deny.union(version_deny);
                }
            }
        }
        assert_eq!(
            snapshot.allow,
            allow.unwrap_or(RoomPermissions::NONE),
            "override allow"
        );
        assert_eq!(snapshot.deny, deny, "override deny");
        assert_eq!(snapshot.had_allow, had_allow, "override had");
        for node in &versions {
            assert_eq!(
                snapshot
                    .dropped
                    .get(node)
                    .copied()
                    .unwrap_or((RoomPermissions::NONE, RoomPermissions::NONE)),
                self.override_loss_pairwise(subject, *node, &versions),
                "override loss at {node:?}"
            );
        }
    }

    #[cfg(test)]
    fn override_versions_raw(&self, subject: SubjectId) -> Vec<NodeId> {
        self.effective_of(subject)
            .filter(|node| override_pair(&self.record(*node).action).is_some())
            .collect()
    }

    #[cfg(test)]
    fn override_loss_pairwise(
        &self,
        subject: SubjectId,
        update: NodeId,
        versions: &[NodeId],
    ) -> (RoomPermissions, RoomPermissions) {
        let (mut lost_allow, mut added_deny) = self.override_removed(update);
        for later in versions {
            if *later != update
                && self.dominates(*later, subject, update)
                && let Some((_, allow, deny)) = override_pair(&self.record(*later).action)
            {
                lost_allow = lost_allow.difference(allow);
                added_deny = added_deny.intersection(deny);
            }
        }
        (lost_allow, added_deny)
    }

    /// The override subject a channel's or a category's override record
    /// writes.
    fn override_subject(&self, node: NodeId) -> Option<SubjectId> {
        match &self.record(node).action {
            Action::ChannelPermissionOverrideSet(action) => Some(SubjectId::Override(
                self.record(node).channel()?,
                action.target,
            )),
            Action::CategoryPermissionOverrideSet(action) => Some(SubjectId::CategoryOverride(
                action.category_id,
                action.target,
            )),
            _ => None,
        }
    }

    pub(super) fn override_removed(&self, update: NodeId) -> (RoomPermissions, RoomPermissions) {
        let Some((_, allow, deny)) = override_pair(&self.record(update).action) else {
            return (RoomPermissions::NONE, RoomPermissions::NONE);
        };
        let seen = self
            .record(update)
            .header
            .writes
            .as_slice()
            .iter()
            .flat_map(|write| write.supersedes.as_slice())
            .filter_map(|id| self.lookup(*id))
            .filter(|node| self.verdict(*node).is_effective())
            .filter_map(|node| {
                override_pair(&self.record(node).action).map(|(_, allow, deny)| (allow, deny))
            })
            .collect::<Vec<_>>();
        let seen_allow = seen
            .iter()
            .map(|pair| pair.0)
            .reduce(RoomPermissions::intersection)
            .unwrap_or(RoomPermissions::NONE);
        let seen_deny = seen
            .iter()
            .fold(RoomPermissions::NONE, |mask, pair| mask.union(pair.1));
        (seen_allow.difference(allow), deny.difference(seen_deny))
    }
    pub(super) fn override_layer(
        &self,
        channel: RoomChannelId,
        target: hub_core::room_permission_controls::RoomPermissionOverrideTarget,
    ) -> Option<crate::PermissionOverrideLayer> {
        self.override_layer_of(SubjectId::Override(channel, target), target)
    }
    fn override_layer_of(
        &self,
        subject: SubjectId,
        target: hub_core::room_permission_controls::RoomPermissionOverrideTarget,
    ) -> Option<crate::PermissionOverrideLayer> {
        use hub_core::room_permission_controls::RoomPermissionOverrideTarget;
        let active = match target {
            RoomPermissionOverrideTarget::Role { role_id } => self.deletions(role_id).is_empty(),
            RoomPermissionOverrideTarget::Everyone => true,
            RoomPermissionOverrideTarget::Unknown { .. } => false,
        };
        let snapshot = self.override_snapshot(subject);
        if snapshot.versions.is_empty() {
            return None;
        }
        Some(crate::PermissionOverrideLayer {
            active,
            allow: snapshot.allow,
            deny: snapshot.deny,
            had_allow: snapshot.had_allow,
            losses: snapshot.losses.clone(),
        })
    }
    /// A channel's own overrides, whatever its sync with its category.
    pub(super) fn channel_overrides(
        &self,
        channel: RoomChannelId,
    ) -> BTreeMap<
        hub_core::room_permission_controls::RoomPermissionOverrideTarget,
        crate::PermissionOverrideLayer,
    > {
        let targets = self
            .bucket(Watch::OverridesOf(channel))
            .iter()
            .filter_map(|node| match &self.record(*node).action {
                Action::ChannelPermissionOverrideSet(action) => Some(action.target),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        targets
            .into_iter()
            .filter_map(|target| {
                self.override_layer(channel, target)
                    .map(|layer| (target, layer))
            })
            .collect()
    }

    /// ADR 0061: a category's overrides, which every channel synced with it
    /// reads by reference.
    pub(super) fn category_overrides(
        &self,
        category: RoomCategoryId,
    ) -> BTreeMap<
        hub_core::room_permission_controls::RoomPermissionOverrideTarget,
        crate::PermissionOverrideLayer,
    > {
        let targets = self
            .bucket(Watch::CategoryOverridesOf(category))
            .iter()
            .filter_map(|node| match &self.record(*node).action {
                Action::CategoryPermissionOverrideSet(action) => Some(action.target),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        targets
            .into_iter()
            .filter_map(|target| {
                self.override_layer_of(SubjectId::CategoryOverride(category, target), target)
                    .map(|layer| (target, layer))
            })
            .collect()
    }

    /// ADR 0061: the subject whose override records apply to `target` in
    /// `channel` now: its category's while its latest sync names one, else
    /// its own.
    pub(super) fn effective_override_subject(
        &self,
        channel: RoomChannelId,
        target: hub_core::room_permission_controls::RoomPermissionOverrideTarget,
    ) -> SubjectId {
        override_subject(
            channel,
            target,
            super::state::inherited_category(self, channel),
        )
    }

    /// ADR 0061 (review G1/G2): what `subject` -- a channel's own override
    /// subject or a category's -- allowed and denied for `node` as it stood:
    /// the effective versions in `node`'s past (its own scope's causal past
    /// for a channel's, its Space anchor for a category's), the ones none of
    /// them dominates intersected and joined; every effective version it had
    /// not seen that takes a bit is a loss, kept or cut for `node` exactly as
    /// it is for standing. Never what `node` names.
    fn as_of_layer(
        &self,
        node: NodeId,
        channel: RoomChannelId,
        subject: SubjectId,
    ) -> (RoomPermissions, RoomPermissions) {
        // A deleted role's target matches nobody (review H5).
        let target = match subject {
            SubjectId::Override(_, target) | SubjectId::CategoryOverride(_, target) => target,
            _ => return (RoomPermissions::NONE, RoomPermissions::NONE),
        };
        if !self.target_active(target) {
            return (RoomPermissions::NONE, RoomPermissions::NONE);
        }
        let snapshot = self.override_snapshot(subject);
        if matches!(subject, SubjectId::Override(..))
            && let Some(positions) = &snapshot.chain
            && let Some(chain) = snapshot.single_chain
            && let Some(&position) = positions.get(&node)
            && self.graph.chains[self.graph.nodes[node].chain].chain_ref == chain
        {
            #[cfg(test)]
            note_as_of_layer_chain_hit();
            let layer = self.as_of_layer_chain(&snapshot, position);
            #[cfg(test)]
            if rule_memo_cross_check() {
                assert_eq!(
                    layer,
                    self.as_of_layer_pairwise(node, channel, subject, &snapshot),
                    "as_of_layer chain at {node:?}"
                );
            }
            return layer;
        }
        self.as_of_layer_pairwise(node, channel, subject, &snapshot)
    }

    /// ADR 0061: one version on a single device chain reads the version before
    /// it and keeps every later version's dropped bits: it saw every earlier
    /// version, so the latest seen is the only maximum and every later version
    /// is a loss it keeps.
    fn as_of_layer_chain(
        &self,
        snapshot: &OverrideSnapshot,
        position: usize,
    ) -> (RoomPermissions, RoomPermissions) {
        let (allow, deny) = position
            .checked_sub(1)
            .and_then(|index| snapshot.versions.get(index))
            .and_then(|version| override_pair(&self.record(*version).action))
            .map_or(
                (RoomPermissions::NONE, RoomPermissions::NONE),
                |(_, allow, deny)| (allow, deny),
            );
        (
            allow.union(snapshot.suffix_dropped_allow[position + 1]),
            deny.difference(snapshot.suffix_added_deny[position + 1]),
        )
    }

    /// ADR 0061 (review G1/G2): the pairwise answer of [`Self::as_of_layer`],
    /// for a forked or multi-writer history.
    fn as_of_layer_pairwise(
        &self,
        node: NodeId,
        channel: RoomChannelId,
        subject: SubjectId,
        snapshot: &OverrideSnapshot,
    ) -> (RoomPermissions, RoomPermissions) {
        let versions: Vec<NodeId> = snapshot
            .versions
            .iter()
            .copied()
            .filter(|version| *version != node)
            .collect();
        let seen: Vec<NodeId> = versions
            .iter()
            .copied()
            .filter(|version| match subject {
                SubjectId::Override(..) => self
                    .graph
                    .contains(self.graph.past_frontier(node), *version),
                _ => self.anchor_head_holds(node, *version),
            })
            .collect();
        let mut allow = None;
        let mut deny = RoomPermissions::NONE;
        let mut had_allow = RoomPermissions::NONE;
        let latest = maxima_of(self.graph, subject, &seen);
        for version in &seen {
            let Some((_, version_allow, version_deny)) =
                override_pair(&self.record(*version).action)
            else {
                continue;
            };
            had_allow = had_allow.union(version_allow);
            if !latest.contains(version) {
                continue;
            }
            allow = Some(allow.map_or(version_allow, |mask: RoomPermissions| {
                mask.intersection(version_allow)
            }));
            deny = deny.union(version_deny);
        }
        let losses = versions
            .iter()
            .copied()
            .filter(|version| !seen.contains(version))
            .filter_map(|version| {
                snapshot
                    .dropped
                    .get(&version)
                    .map(
                        |(dropped_allow, added_deny)| crate::PermissionOverrideLoss {
                            revocation_id: self.record(version).id(),
                            dropped_allow: *dropped_allow,
                            added_deny: *added_deny,
                            restored_by: None,
                        },
                    )
            })
            .collect();
        let layer = crate::PermissionOverrideLayer {
            active: true,
            allow: allow.unwrap_or(RoomPermissions::NONE),
            deny,
            had_allow,
            losses,
        };
        let verdict = |id: RoomOperationId| {
            let kept = match self.lookup(id) {
                Some(loss) if self.cuts.same_component(node, loss) => Kept::Keeps,
                Some(loss) => self.record_kept(loss, channel, node),
                None => Kept::Missing,
            };
            match kept {
                Kept::Keeps => crate::scoped_space::judge::RecordVerdict::Keeps,
                Kept::Missing => crate::scoped_space::judge::RecordVerdict::Missing,
                Kept::Cuts => crate::scoped_space::judge::RecordVerdict::Cuts,
            }
        };
        // The as-of reading the suffix answer mirrors: dropped bits alone.
        let (allow_kept, _, deny_kept, _) = layer.at(&verdict, &|_| false);
        (allow_kept, deny_kept)
    }

    /// ADR 0061: every target any version of `bucket` names, a deleted
    /// role's aside (review H5).
    fn layer_targets(
        &self,
        bucket: Watch,
    ) -> BTreeSet<hub_core::room_permission_controls::RoomPermissionOverrideTarget> {
        self.bucket(bucket)
            .iter()
            .filter_map(|node| override_pair(&self.record(*node).action).map(|(target, ..)| target))
            .filter(|target| self.target_active(*target))
            .collect()
    }

    /// Whether an override target matches anyone: everyone, or a role no
    /// deletion ended, as [`Self::override_layer_of`] marks a layer active.
    fn target_active(
        &self,
        target: hub_core::room_permission_controls::RoomPermissionOverrideTarget,
    ) -> bool {
        use hub_core::room_permission_controls::RoomPermissionOverrideTarget;
        match target {
            RoomPermissionOverrideTarget::Role { role_id } => self.deletions(role_id).is_empty(),
            RoomPermissionOverrideTarget::Everyone => true,
            RoomPermissionOverrideTarget::Unknown { .. } => false,
        }
    }

    /// ADR 0061 (review H3): whether a Space record lies under the anchor of
    /// the channel record `node`: one of its anchor's heads is it or holds it
    /// in its causal past. Each head's past is derived once and kept, so the
    /// check per version is a sequence lookup, not a walk.
    fn anchor_head_holds(&self, node: NodeId, version: NodeId) -> bool {
        self.record(node)
            .anchor_heads()
            .any(|head| match self.lookup(head) {
                Some(head) => {
                    head == version || self.graph.contains(self.graph.past_frontier(head), version)
                }
                None => self
                    .graph
                    .stubs
                    .get(&head)
                    .is_some_and(|stub| self.graph.stub_holds(stub, version)),
            })
    }

    /// A channel's effective genesis.
    pub(super) fn channel_genesis(&self, channel: RoomChannelId) -> Option<NodeId> {
        self.effective_of(SubjectId::Channel(channel)).next()
    }

    fn channel_exists(&self, channel: RoomChannelId) -> Judged<()> {
        self.channel_genesis(channel)
            .map(|_| ())
            .ok_or_else(unresolved)
    }

    // ---- Ownership (ADR 0063) -----------------------------------------

    /// The offer the ownership acceptance or close `node` names, when that
    /// is a present offer.
    fn offer_named(&self, node: NodeId) -> Option<NodeId> {
        let offer_id = match &self.record(node).action {
            Action::OwnershipAccepted(acceptance) => acceptance.offer_operation_id,
            Action::OwnershipOfferClosed(close) => close.offer_operation_id,
            _ => return None,
        };
        self.lookup(offer_id)
            .filter(|offer| matches!(self.record(*offer).action, Action::OwnershipOffered(_)))
    }

    /// The link the offer `offer` hands on: the ownership record its
    /// authority names first.
    fn link_of(&self, offer: NodeId) -> Option<NodeId> {
        let first = self.record(offer).header.authority.as_slice().first()?;
        self.lookup(*first)
    }

    /// One account's acceptances of one logical link (ADR 0063 R1), built
    /// upward in a loop so a long handover chain never recurses, then
    /// resolved top down and memoized for this judgment.
    pub(super) fn link_group(&self, node: NodeId) -> Rc<[NodeId]> {
        if let Some(group) = self.link_groups.borrow().get(&node) {
            return Rc::clone(group);
        }
        let mut pending = Vec::new();
        let mut current = node;
        let mut base = loop {
            if let Some(group) = self.link_groups.borrow().get(&current) {
                break Rc::clone(group);
            }
            // A present acceptance's class is kept by the graph: one read of
            // the class, which a new member touches, stands for the whole walk
            // down to the genesis.
            if let Some(members) = self.graph.indexed_link_group(current) {
                if let Some(key) = self.graph.link_class_key(current) {
                    self.read(Watch::LinkClass(key));
                }
                let group: Rc<[NodeId]> = Rc::from(members);
                #[cfg(test)]
                if rule_memo_cross_check() {
                    assert_eq!(
                        &*group,
                        self.graph.link_group_oracle(current).as_slice(),
                        "the kept link class of {current}"
                    );
                }
                self.link_groups
                    .borrow_mut()
                    .insert(current, Rc::clone(&group));
                break group;
            }
            if !matches!(self.record(current).action, Action::OwnershipAccepted(_)) {
                let group: Rc<[NodeId]> = Rc::from([current]);
                self.link_groups
                    .borrow_mut()
                    .insert(current, Rc::clone(&group));
                break group;
            }
            let Some((offer, _)) = accepted_offer(self.graph, current) else {
                return self.single_link_group(node, &pending);
            };
            if !self.record(offer).is_present() {
                return self.single_link_group(node, &pending);
            }
            let Some(link) = self.graph.offer_link(offer) else {
                return self.single_link_group(node, &pending);
            };
            pending.push(current);
            current = link;
        };
        for acceptance in pending.into_iter().rev() {
            let author = self.record(acceptance).author();
            let mut members = BTreeSet::from([acceptance]);
            for link in base.iter().copied() {
                self.read(Watch::OwnershipLink(self.record(link).id()));
                let Some(offers) = self.graph.offers_by_link.get(&self.record(link).id()) else {
                    continue;
                };
                for offer in offers {
                    if !self.record(*offer).is_present() {
                        continue;
                    }
                    self.read(Watch::OwnershipOffer(self.record(*offer).id()));
                    let Some(acceptances) = self
                        .graph
                        .acceptances_by_offer
                        .get(&self.record(*offer).id())
                    else {
                        continue;
                    };
                    for other in acceptances {
                        if self.record(*other).is_present()
                            && self.record(*other).author() == author
                        {
                            members.insert(*other);
                        }
                    }
                }
            }
            base = Rc::from(members.into_iter().collect::<Vec<_>>());
            self.link_groups
                .borrow_mut()
                .insert(acceptance, Rc::clone(&base));
        }
        base
    }

    /// A missing offer or raw link makes each pending acceptance its own
    /// one-member group (ADR 0063 R1).
    fn single_link_group(&self, node: NodeId, pending: &[NodeId]) -> Rc<[NodeId]> {
        for acceptance in pending {
            let group: Rc<[NodeId]> = Rc::from([*acceptance]);
            self.link_groups.borrow_mut().insert(*acceptance, group);
        }
        let group: Rc<[NodeId]> = Rc::from([node]);
        self.link_groups
            .borrow_mut()
            .insert(node, Rc::clone(&group));
        group
    }

    /// Every present acceptance of an offer handing on any member of
    /// `link`'s logical link (ADR 0063 R1).
    fn acceptances_of(&self, link: NodeId) -> Vec<NodeId> {
        let mut acceptances = BTreeSet::new();
        for member in self.link_group(link).iter().copied() {
            let member_id = self.record(member).id();
            self.read(Watch::OwnershipLink(member_id));
            let Some(offers) = self.graph.offers_by_link.get(&member_id) else {
                continue;
            };
            for offer in offers {
                if !self.record(*offer).is_present() {
                    continue;
                }
                let offer_id = self.record(*offer).id();
                self.read(Watch::OwnershipOffer(offer_id));
                acceptances.extend(
                    self.graph
                        .acceptances_by_offer
                        .get(&offer_id)
                        .into_iter()
                        .flatten()
                        .copied()
                        .filter(|acceptance| self.record(*acceptance).is_present()),
                );
            }
        }
        acceptances.into_iter().collect()
    }

    /// Every effective close of `offer` that binds to it: authored by the
    /// offering account or the heir. A close whose verdict is not effective
    /// -- refused, pending or held -- closes nothing.
    fn closes_of(&self, offer: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let offer_record = self.record(offer);
        let offer_id = offer_record.id();
        self.read(Watch::OwnershipOffer(offer_id));
        self.graph
            .closes_by_offer
            .get(&offer_id)
            .into_iter()
            .flatten()
            .copied()
            .filter(move |close| {
                let record = self.record(*close);
                record.is_present()
                    && validate_ownership_offer_closed_context(
                        &offer_record.operation,
                        &record.operation,
                    )
                    .is_ok()
                    && self.verdict(*close).is_effective()
            })
    }

    /// Whether the offer `offer` binds to the link it names: its author is
    /// the heir of none of itself, the link makes its author owner, the named
    /// incarnation founds one of the heir, and it is due. Reads no verdict
    /// but through [`Ctx::gate`].
    fn offer_binds(&self, offer: NodeId) -> bool {
        let record = self.record(offer);
        let Action::OwnershipOffered(offered) = &record.action else {
            return false;
        };
        validate_ownership_offer_context(&record.operation).is_ok()
            && self.claims_ownership(offer)
            && self
                .lookup(offered.new_owner_membership_operation_id)
                .is_some_and(|incarnation| {
                    self.founds_incarnation(incarnation, offered.new_owner_account_id)
                })
            && self.gate(offer).is_none()
    }

    /// The offer the acceptance `acceptance` binds to: it names a present
    /// offer of its own room whose heir is its author, and it names the
    /// incarnation that offer names first.
    fn acceptance_binds(&self, acceptance: NodeId) -> Option<NodeId> {
        let offer = self.offer_named(acceptance)?;
        let Action::OwnershipOffered(offered) = &self.record(offer).action else {
            return None;
        };
        let record = self.record(acceptance);
        let bound =
            validate_ownership_acceptance_context(&self.record(offer).operation, &record.operation)
                .is_ok()
                && record.header.authority.as_slice().first()
                    == Some(&offered.new_owner_membership_operation_id);
        bound.then_some(offer)
    }

    /// Whether the acceptance `acceptance` stands (ADR 0063 F3): it and its
    /// offer bind, both are due, and it had seen no close of the offer. Reads
    /// no verdict of a membership, a denial or a permission, so the race over
    /// one link is a fixed point in every arrival order.
    fn stands(&self, acceptance: NodeId) -> bool {
        let Some(offer) = self.acceptance_binds(acceptance) else {
            return false;
        };
        self.offer_binds(offer)
            && self.gate(acceptance).is_none()
            && !self
                .closes_of(offer)
                .any(|close| self.frontier_contains(acceptance, close))
    }

    /// The standing acceptances of `link` that had seen no other standing
    /// one (ADR 0063 F3): one that had, a late one, came from an heir that
    /// knew the Space was handed over.
    pub(super) fn open_acceptance_list(&self, link: NodeId) -> Vec<NodeId> {
        let standing: Vec<NodeId> = self
            .acceptances_of(link)
            .into_iter()
            .filter(|acceptance| self.stands(*acceptance))
            .collect();
        standing
            .iter()
            .copied()
            .filter(|acceptance| {
                !standing
                    .iter()
                    .any(|other| other != acceptance && self.frontier_contains(*acceptance, *other))
            })
            .collect()
    }

    /// The open acceptances of `link` grouped by heir (ADR 0063 OWN-2): one
    /// account's acceptances, from several devices or of several offers of
    /// one link, are one contender, the least id. Every such acceptance's
    /// frontier still counts for [`Ctx::ownership_at`].
    fn open_acceptances(&self, link: NodeId) -> Vec<NodeId> {
        let mut by_heir: BTreeMap<AccountId, (RoomOperationId, NodeId)> = BTreeMap::new();
        for acceptance in self.open_acceptance_list(link) {
            let id = self.record(acceptance).id();
            by_heir
                .entry(self.record(acceptance).author())
                .and_modify(|(least, node)| {
                    if id < *least {
                        *least = id;
                        *node = acceptance;
                    }
                })
                .or_insert((id, acceptance));
        }
        by_heir.into_values().map(|(_, node)| node).collect()
    }

    /// Every open acceptance whose heir still contends for `link`: the
    /// collapsed contenders' heirs, each with all its own frontiers.
    fn contender_frontiers(&self, link: NodeId) -> Vec<NodeId> {
        let heirs: BTreeSet<AccountId> = self
            .contenders(link)
            .into_iter()
            .map(|acceptance| self.record(acceptance).author())
            .collect();
        self.open_acceptance_list(link)
            .into_iter()
            .filter(|acceptance| heirs.contains(&self.record(*acceptance).author()))
            .collect()
    }

    /// The contenders for `link` (ADR 0063 F3, F4): its open acceptances,
    /// one per heir, less those whose heir stepped back from a dispute --
    /// unless that leaves none. One contender is the handover; several are a
    /// dispute, and the Space has no owner.
    fn contenders(&self, link: NodeId) -> Vec<NodeId> {
        let open = self.open_acceptances(link);
        if open.len() < 2 {
            return open;
        }
        let staying: Vec<NodeId> = open
            .iter()
            .copied()
            .filter(|acceptance| !self.stepped_back(link, *acceptance, &open))
            .collect();
        if staying.is_empty() { open } else { staying }
    }

    /// Whether the heir of the contender `acceptance` stepped back (ADR 0063
    /// F4): its own close of one of its offers had seen one of its
    /// acceptances and a rival contender. A close outside a dispute it had
    /// seen counts for nothing.
    fn stepped_back(&self, link: NodeId, acceptance: NodeId, contenders: &[NodeId]) -> bool {
        let heir = self.record(acceptance).author();
        let own: Vec<NodeId> = self
            .open_acceptance_list(link)
            .into_iter()
            .filter(|own| self.record(*own).author() == heir)
            .collect();
        let offers: BTreeSet<NodeId> = own
            .iter()
            .filter_map(|acceptance| self.offer_named(*acceptance))
            .collect();
        offers.iter().any(|offer| {
            self.closes_of(*offer).any(|close| {
                self.record(close).author() == heir
                    && own.iter().any(|own| self.graph.reaches(close, *own))
                    && contenders
                        .iter()
                        .any(|other| *other != acceptance && self.graph.reaches(close, *other))
            })
        })
    }

    /// The Space's ownership records in order (see [`Ctx::walk_ownership_chain`]),
    /// kept in the rules memo between judgments (round 9): a reader records
    /// the one notification [`Watch::OwnershipChain`], and the entry keeps
    /// what its walk read, the `OWNER` and Space subjects with it, so a
    /// change to any of them drops it and the evaluator judges every reader
    /// again. Denials, purges and role changes read it in O(1) amortised.
    pub(super) fn ownership_chain(&self) -> Arc<[NodeId]> {
        self.read(Watch::OwnershipChain);
        if ownership_chain_memo()
            && let Some(MemoValue::OwnershipChain(chain)) =
                self.cuts.memo.get(self.graph, &MemoKey::OwnershipChain)
        {
            #[cfg(test)]
            if rule_memo_cross_check() {
                let walked = Ctx::new(self.graph, self.cuts, self.now_ms).walk_ownership_chain();
                assert_eq!(&*chain, walked.as_slice(), "kept ownership chain");
            }
            return chain;
        }
        let walker = Ctx::new(self.graph, self.cuts, self.now_ms);
        let chain: Arc<[NodeId]> = walker.walk_ownership_chain().into();
        #[cfg(test)]
        self.graph
            .ownership_chain_walks
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut deps = walker.into_reads();
        deps.extend([Watch::Subject(OWNER), Watch::Subject(SubjectId::Space)]);
        deps.sort_unstable();
        deps.dedup();
        if ownership_chain_memo() {
            self.cuts.memo.put(
                self.graph,
                MemoKey::OwnershipChain,
                deps,
                MemoValue::OwnershipChain(Arc::clone(&chain)),
            );
        } else {
            for dep in deps {
                self.read(dep);
            }
        }
        chain
    }

    /// The Space's ownership records in order: its genesis, then each
    /// logical link whose one contending heir has at least one effective
    /// acceptance of the previous link. The link's name is the least
    /// operation id among that heir's open acceptances (ADR 0063 R1).
    fn walk_ownership_chain(&self) -> Vec<NodeId> {
        let mut chain: Vec<NodeId> = self.genesis().into_iter().collect();
        loop {
            let Some(last) = chain.last().copied() else {
                break;
            };
            let contenders = self.contenders(last);
            let [contender] = contenders.as_slice() else {
                break;
            };
            let heir = self.record(*contender).author();
            let open: Vec<NodeId> = self
                .open_acceptance_list(last)
                .into_iter()
                .filter(|acceptance| self.record(*acceptance).author() == heir)
                .collect();
            if !open
                .iter()
                .any(|acceptance| self.verdict(*acceptance).is_effective())
            {
                break;
            }
            let Some(next) = open
                .into_iter()
                .min_by_key(|acceptance| self.record(*acceptance).id())
            else {
                break;
            };
            if chain.contains(&next) {
                break;
            }
            chain.push(next);
        }
        chain
    }

    /// The link the Space's owner owns it through now: the chain's last,
    /// unless it is spent (ADR 0063 F4) -- some acceptance of it stands and
    /// had seen no other, with no effective handover: then nobody owns the
    /// Space, and ownership never flows back to the link's old owner.
    pub(super) fn owned_link(&self) -> Option<NodeId> {
        let last = *self.ownership_chain().last()?;
        self.contenders(last).is_empty().then_some(last)
    }

    /// The open ownership offers (ADR 0063): the effective offers of the
    /// link the Space's owner owns it through that no close binds. An
    /// acceptance of one that stood would have spent the link.
    pub(super) fn open_offers(&self) -> Vec<NodeId> {
        let Some(link) = self.owned_link() else {
            return Vec::new();
        };
        let group = self.link_group(link);
        self.subject(OWNER)
            .iter()
            .copied()
            .filter(|offer| {
                matches!(self.record(*offer).action, Action::OwnershipOffered(_))
                    && self.link_of(*offer).is_some_and(|raw| group.contains(&raw))
                    && self.verdict(*offer).is_effective()
                    && self.closes_of(*offer).next().is_none()
            })
            .collect()
    }

    /// The contenders of a disputed handover (ADR 0063 F4): the chain's last
    /// link's, when it has two or more; else none.
    pub(super) fn disputed(&self) -> Vec<NodeId> {
        let Some(last) = self.ownership_chain().last().copied() else {
            return Vec::new();
        };
        let contenders = self.contenders(last);
        if contenders.len() < 2 {
            return Vec::new();
        }
        contenders
    }

    /// The contenders that spent the chain's last link without an effective
    /// handover -- a dispute, or one whose heir was out -- each taking the
    /// link's owner's ownership.
    pub(super) fn spent_by(&self) -> Vec<NodeId> {
        let Some(last) = self.ownership_chain().last().copied() else {
            return Vec::new();
        };
        self.contenders(last)
    }

    /// The Space's owner now: the one its latest unspent ownership record
    /// makes owner. `None` before genesis and while ownership is disputed.
    pub(super) fn owner(&self) -> Option<AccountId> {
        ownership_of(self.graph, self.owned_link()?).map(|(owner, _)| owner)
    }

    /// The membership incarnation the owner owns the Space under now: the
    /// genesis for the founder, else the one named by the least-id effective
    /// acceptance of the owning logical link (ADR 0063 R1).
    pub(super) fn owner_incarnation(&self) -> Option<NodeId> {
        let group = self.link_group(self.owned_link()?);
        let owning = group
            .iter()
            .copied()
            .filter(|member| self.verdict(*member).is_effective())
            .min_by_key(|member| self.record(*member).id())?;
        let (_, membership) = ownership_of(self.graph, owning)?;
        self.lookup(membership)
    }

    /// Whether `node` had seen `other` (ADR 0063 F2): inside its frontier
    /// for a loss, else in its causal past. No clock a record states decides
    /// who owned the Space when it was signed.
    fn seen_by(&self, node: NodeId, other: NodeId) -> bool {
        self.link_group(other).iter().copied().any(|member| {
            if self.record(node).frontier.is_some() {
                self.frontier_contains(node, member)
            } else {
                self.graph.reaches(node, member)
            }
        })
    }

    /// Whether every open member of `link`'s logical group holds `denial`; a
    /// member another one had seen is superseded, and one open member that
    /// did not see the denial lets it face the owner.
    fn link_kept(&self, link: NodeId, denial: NodeId) -> bool {
        let group = self.link_group(link);
        group
            .iter()
            .copied()
            .filter(|member| {
                !group
                    .iter()
                    .any(|other| other != member && self.frontier_contains(*other, *member))
            })
            .all(|member| self.frontier_contains(member, denial))
    }

    /// Whether `node`, a denial, faces `account` as the Space's owner (ADR
    /// 0055 owner decision 91 as amended by ADR 0063), judged against the
    /// ownership chain: `account` owns the latest link the denial had seen,
    /// or a later one whose frontier does not hold the denial -- a denial
    /// from a chain that never saw a handover to its subject meets the new
    /// owner all the same, a leave of the heir's own lagging device
    /// included, while one a later acceptance had seen was judged by that
    /// acceptance. No denial races a handover: the acceptance keeps the
    /// incarnation it rests on from every denial it had not seen (see
    /// [`Ctx::handover_shields`]).
    fn owner_facing(&self, node: NodeId, account: AccountId) -> bool {
        let chain = self.ownership_chain();
        let seen = chain
            .iter()
            .rposition(|link| {
                matches!(self.record(*link).action, Action::SpaceCreated(_))
                    || self.seen_by(node, *link)
            })
            .unwrap_or(0);
        chain
            .iter()
            .enumerate()
            .skip(seen)
            .take_while(|(index, link)| *index == seen || !self.link_kept(**link, node))
            .any(|(_, link)| {
                ownership_of(self.graph, *link).is_some_and(|(owner, _)| owner == account)
            })
    }

    /// Whether `node`'s author claims the Space's ownership: its authority
    /// names first an ownership record making it owner.
    fn claims_ownership(&self, node: NodeId) -> bool {
        let record = self.record(node);
        record
            .header
            .authority
            .as_slice()
            .first()
            .and_then(|first| self.lookup(*first))
            .and_then(|first| ownership_of(self.graph, first))
            .is_some_and(|(owner, _)| owner == record.author())
    }

    /// The verdict of an owner-only record whose author the ownership does
    /// not stand for here: without effect when it claims an ownership, which
    /// a handover took or never gave, else refused.
    fn not_owner(&self, node: NodeId, reason: ScopedRejectReason) -> GovernanceVerdict {
        if self.claims_ownership(node) {
            no_effect(reason)
        } else {
            reject(reason)
        }
    }

    /// Whether the ownership record `ownership` stands for `node` at `at`
    /// (see [`Held`] and [`Ctx::takes_at`]): it has effect, and every
    /// contender of its handover (ADR 0063 F5) keeps `at` -- inside its
    /// frontier in the Space scope, inside the frontiers of its records in
    /// `channel` -- a contender never judging itself. In a dispute the old
    /// owner thus holds only what every contender had seen.
    fn ownership_at(
        &self,
        ownership: NodeId,
        node: NodeId,
        at: NodeId,
        channel: Option<RoomChannelId>,
    ) -> Judged<Held> {
        if !self.link_effect(ownership)? {
            return Ok(Held::Never);
        }
        let contenders = self.contenders(ownership);
        if contenders.contains(&at) {
            return Ok(Held::Holds);
        }
        let mut held = Held::Holds;
        for taker in self.contender_frontiers(ownership) {
            let kept = match channel {
                None if self.takes_at(node, at, taker) => Held::Lost,
                None => Held::Holds,
                Some(_) if self.cuts.same_component(at, taker) => Held::Holds,
                Some(channel) => match self.record_kept(taker, channel, at) {
                    Kept::Keeps => Held::Holds,
                    Kept::Missing => Held::Awaiting,
                    Kept::Cuts => Held::Lost,
                },
            };
            match kept {
                Held::Lost => return Ok(Held::Lost),
                Held::Awaiting => held = Held::Awaiting,
                _ => {}
            }
        }
        Ok(held)
    }

    // ---- Incarnations and denials -------------------------------------

    fn is_acceptance_of(&self, node: NodeId, account: AccountId) -> bool {
        matches!(
            &self.record(node).action,
            Action::TargetInviteAccepted(acceptance) if acceptance.target_account_id == account
        )
    }

    /// Whether `node` founds an incarnation of `account`, with effect or
    /// without: the genesis for the founder, an acceptance of its own for
    /// anyone else.
    fn founds_incarnation(&self, node: NodeId, account: AccountId) -> bool {
        match &self.record(node).action {
            Action::SpaceCreated(created) => created.genesis.creator_account_id == account,
            _ => self.is_acceptance_of(node, account),
        }
    }

    /// `account`'s effective incarnations, the genesis for the founder.
    pub(super) fn incarnations(&self, account: AccountId) -> Vec<NodeId> {
        let mut incarnations: Vec<NodeId> = self
            .effective_of(SubjectId::Member(account))
            .filter(|node| self.is_acceptance_of(*node, account))
            .collect();
        if let Ok((genesis, founder, _)) = self.space()
            && founder == account
        {
            incarnations.push(genesis);
        }
        incarnations
    }

    fn denials_of(&self, account: AccountId) -> Vec<NodeId> {
        self.effective_of(SubjectId::Member(account))
            .filter(|node| matches!(self.record(*node).action, Action::Denial(_)))
            .collect()
    }

    /// The effective denials of `account` a join through `invite` weighs
    /// ([`Ctx::join_standing`], round 10): every ban, and every denial the
    /// invite had not seen. A denial the invite had seen that is no ban
    /// changes nothing there, so it is not read.
    ///
    /// They are read through the index of the account's denials by chain
    /// and sequence. On a chain where the invite's member clock holds a
    /// denial's sequence, the invite had seen the denial unless the denial's
    /// own clock holds the invite back ([`subject::dominates`]). Each entry
    /// of a clock is a record of the clock holder's causal past, so when
    /// neither the invite's chain nor the denial's chain is forked (no two
    /// records or stubs at one sequence), both holding the other means each
    /// lies in the other's past, which cannot be: such denials are left out.
    /// A forked chain, or an invite with no member clock, reads them all.
    fn denials_a_join_weighs(&self, account: AccountId, invite: NodeId) -> Vec<NodeId> {
        #[cfg(test)]
        if !JOIN_DENIAL_INDEX.with(std::cell::Cell::get) {
            return effective_denials(self.graph, account).collect();
        }
        let graph = self.graph;
        let clock = subject::derived_clock(graph, invite, SubjectId::Member(account));
        let invite_linear = !graph.chains[graph.nodes[invite].chain].forked;
        let mut weighed: BTreeSet<NodeId> = graph.bans_of(account).iter().copied().collect();
        for (chain, denials) in graph.denials_by_chain(account) {
            let held = match clock {
                Some(clock) if invite_linear && !graph.chains[chain].forked => {
                    clock.get(&graph.chains[chain].chain_ref)
                }
                _ => None,
            };
            let from = held.map_or(0, |held| {
                denials.partition_point(|denial| graph.nodes[*denial].seq() <= held)
            });
            weighed.extend(denials[from..].iter().copied());
        }
        weighed
            .into_iter()
            .filter(|denial| {
                let record = &graph.nodes[*denial];
                record.is_present()
                    && record.verdict.is_effective()
                    && matches!(record.action, Action::Denial(_))
            })
            .collect()
    }

    /// [`Ctx::incarnations`] for a site of `node`'s rule that weighs only
    /// incarnations `node` had seen on the member subject
    /// ([`Unseen::SeenOn`]); the genesis, which writes no member subject,
    /// every record has seen.
    fn incarnations_seen_by(&self, node: NodeId, account: AccountId) -> Vec<NodeId> {
        let subject = SubjectId::Member(account);
        let mut incarnations: Vec<NodeId> = self
            .bucket_unseen(Watch::Subject(subject), node, Unseen::SeenOn(subject))
            .iter()
            .copied()
            .filter(|incarnation| {
                self.record(*incarnation).verdict.is_effective()
                    && self.is_acceptance_of(*incarnation, account)
            })
            .collect();
        if let Ok((genesis, founder, _)) = self.space()
            && founder == account
        {
            incarnations.push(genesis);
        }
        incarnations
    }

    /// Whether the valid denial `denial` ends `incarnation`: a kick or leave
    /// naming it, any denial concurrent with it (see
    /// [`Ctx::concurrent_join`]), or any denial whose causal past holds it
    /// while no denial there ended it (today's `held_incarnations`). A kick
    /// or leave so ends every live incarnation of its subject it had seen,
    /// not only the one it names, as a ban does (deep audit 2026-11-12, H1):
    /// no second incarnation outlives it. A ban ends a concurrent join as a
    /// kick does, so an unban, which restores no membership, never revives
    /// it (ADR 0055 owner decision 28; deep audit 2026-11-12, L3).
    #[cfg(test)]
    pub(super) fn ends(&self, denial: NodeId, incarnation: NodeId) -> bool {
        let Action::Denial(action) = &self.record(denial).action else {
            return false;
        };
        if action.grant_operation_id == Some(self.record(incarnation).id())
            || self.concurrent_join(denial, action.subject_account_id, incarnation)
        {
            return true;
        }
        if !self.frontier_contains(denial, incarnation) {
            return false;
        }
        !self
            .denials_of(action.subject_account_id)
            .into_iter()
            .any(|other| {
                other != denial
                    && self.frontier_contains(denial, other)
                    && self.ends(other, incarnation)
            })
    }

    /// Whether `denial` of `account` and `incarnation` of it had seen neither
    /// the other: the denial's frontier does not hold the incarnation, nor
    /// the incarnation's clock the denial. Any denial ends such an
    /// incarnation from then on (security hunt 2026-11-12, #2; deep audit
    /// 2026-11-12, L3): a concurrent rejoin never outlives a kick, nor a
    /// concurrent join an unbanned ban, and the join itself keeps its effect
    /// (see [`Ctx::join_standing`]).
    fn concurrent_join(&self, denial: NodeId, account: AccountId, incarnation: NodeId) -> bool {
        !self.frontier_contains(denial, incarnation)
            && !self.dominates(incarnation, SubjectId::Member(account), denial)
    }

    /// Whether a valid unban lifts the ban `ban` of `account`.
    fn lifted(&self, account: AccountId, ban: NodeId) -> bool {
        let ban_id = self.record(ban).id();
        self.effective_of(SubjectId::Member(account)).any(|node| {
            matches!(
                &self.record(node).action,
                Action::ObservedUnban(unban) if unban.observed_ban_ids.as_slice().contains(&ban_id)
            )
        })
    }

    fn is_ban(&self, node: NodeId) -> bool {
        matches!(
            &self.record(node).action,
            Action::Denial(denial) if denial.kind == RoomScopedDenialKind::ACCOUNT_BANNED
        )
    }

    /// Every valid denial ending `incarnation` of `account` (see
    /// [`Ctx::ends`]), in record order. Kept in the rules memo per
    /// incarnation and brought up to date as the account's denials gain or
    /// lose effect (round 10), so a reader costs no walk of the account's
    /// denials. It is read through one notification,
    /// [`Watch::IncarnationEnds`], which the evaluator touches whenever the
    /// answer may change (round 11, [`RuleMemo::denial_effect_changed`]), so
    /// a join or a leave ending another incarnation wakes no reader of this
    /// one. The walk without the memo reads the member subject whole.
    pub(super) fn ended_by(&self, account: AccountId, incarnation: NodeId) -> Vec<NodeId> {
        self.read(Watch::IncarnationEnds(self.record(incarnation).id()));
        self.enders_of(account, incarnation)
    }

    /// A context reading the same graph, cuts and time, with reads of its
    /// own (round 11): what a state part computing another part inline
    /// logs that part's reads through.
    pub(super) fn sibling(&self) -> Ctx<'a> {
        Ctx::new(self.graph, self.cuts, self.now_ms)
    }

    /// The incarnations of its subject the effective denial `denial` ends
    /// (see [`Ctx::ends`]), for the state's denial row (round 11). Read
    /// through one notification, [`Watch::DenialEnds`], which the evaluator
    /// touches whenever the answer may change: another denial of the subject
    /// changing effect while it is not a new frontier-free one, an
    /// incarnation of the subject changing effect that may not have seen
    /// this denial, or a removal. So a new incarnation or leave of the
    /// subject that had seen every earlier denial computes no earlier
    /// denial's row again.
    pub(super) fn denial_ended_incarnations(&self, denial: NodeId) -> Vec<NodeId> {
        let Action::Denial(action) = &self.record(denial).action else {
            return Vec::new();
        };
        let account = action.subject_account_id;
        self.read(Watch::DenialEnds(self.record(denial).id()));
        #[cfg(test)]
        if !ENDERS_MEMO.with(std::cell::Cell::get) {
            return self
                .incarnations(account)
                .into_iter()
                .filter(|incarnation| self.ends(denial, *incarnation))
                .collect();
        }
        let graph = self.graph;
        let mut incarnations: Vec<NodeId> = graph
            .acceptances_by_depth(account, ..)
            .filter(|incarnation| graph.nodes[*incarnation].verdict.is_effective())
            .collect();
        if let Some(genesis) = self.genesis()
            && matches!(&graph.nodes[genesis].action,
                Action::SpaceCreated(created) if created.genesis.creator_account_id == account)
        {
            incarnations.push(genesis);
        }
        let ended: Vec<NodeId> = incarnations
            .into_iter()
            .filter(|incarnation| self.enders_of(account, *incarnation).contains(&denial))
            .collect();
        #[cfg(test)]
        if rule_memo_cross_check() {
            let fresh = Ctx::new(self.graph, self.cuts, self.now_ms);
            let oracle: BTreeSet<NodeId> = fresh
                .incarnations(account)
                .into_iter()
                .filter(|incarnation| fresh.ends(denial, *incarnation))
                .collect();
            assert_eq!(
                ended.iter().copied().collect::<BTreeSet<_>>(),
                oracle,
                "the incarnations denial {denial} ends"
            );
        }
        ended
    }

    /// [`Ctx::ended_by`] without its read: kept in the rules memo (round 10).
    fn enders_of(&self, account: AccountId, incarnation: NodeId) -> Vec<NodeId> {
        #[cfg(test)]
        if !ENDERS_MEMO.with(std::cell::Cell::get) {
            return self
                .denials_of(account)
                .into_iter()
                .filter(|denial| self.ends(*denial, incarnation))
                .collect();
        }
        let enders = match self.cuts.memo.enders(self.graph, account, incarnation) {
            Some(enders) => enders,
            None => {
                let kept = self.walk_enders(account, incarnation);
                let enders = kept.list.clone();
                self.cuts
                    .memo
                    .put_enders(self.graph, account, incarnation, kept);
                enders
            }
        };
        // The oracle compares every value it returns with the recursive rule,
        // once per value: kept enders change only through a put or a denial
        // gaining effect, which mark them unchecked again. It reads through
        // a context of its own, so the reader's reads stay as they are
        // without it (round 11).
        #[cfg(test)]
        if rule_memo_cross_check()
            && self
                .cuts
                .memo
                .enders_unchecked(self.graph, account, incarnation)
        {
            let fresh = self.sibling();
            let mut oracle: Vec<NodeId> = fresh
                .denials_of(account)
                .into_iter()
                .filter(|denial| fresh.ends(*denial, incarnation))
                .collect();
            oracle.sort_unstable();
            assert_eq!(enders, oracle, "kept enders of {incarnation}");
        }
        enders
    }

    /// Whether `denial`, an effective denial, ends `incarnation` of its
    /// subject ([`Ctx::ends`]), read off the kept enders (round 10).
    pub(super) fn ends_effective(&self, denial: NodeId, incarnation: NodeId) -> bool {
        #[cfg(test)]
        if !ENDERS_MEMO.with(std::cell::Cell::get) {
            return self.ends(denial, incarnation);
        }
        let Action::Denial(action) = &self.record(denial).action else {
            return false;
        };
        self.ended_by(action.subject_account_id, incarnation)
            .contains(&denial)
    }

    /// The denials ending `incarnation` of `account`, decided in depth
    /// order so every denial a frontier holds is decided first
    /// ([`ends_given`]), in record order.
    fn walk_enders(&self, account: AccountId, incarnation: NodeId) -> KeptEnders {
        let graph = self.graph;
        let mut denials: Vec<NodeId> = effective_denials(graph, account).collect();
        denials.sort_by_key(|denial| graph.nodes[*denial].depth);
        let mut enders = KeptEnders::default();
        for denial in denials {
            if ends_given(graph, denial, incarnation, &enders) {
                enders.add(graph, denial);
            }
        }
        enders
    }

    /// Every valid denial taking `incarnation` of `account`, as judgments
    /// read it: a kick or leave naming it, holding it in its frontier or
    /// concurrent with it (see [`Ctx::concurrent_join`]), and a ban the
    /// incarnation was not founded after (today's `membership_at`: a join
    /// after a ban stands only as a later incarnation, which that ban then
    /// does not take).
    ///
    /// This depends on no denial's verdict but each taker's own. Taking a
    /// ban only while no kick ended the incarnation, or only while no unban
    /// lifted it, would make a record kept by a kick depend on that kick's
    /// validity through the ban, while the record may itself cut the kick's
    /// author: a cycle whose verdicts flip on every pass.
    pub(super) fn takers(&self, account: AccountId, incarnation: NodeId) -> Vec<NodeId> {
        self.denials_of(account)
            .into_iter()
            .filter(|denial| self.denial_takes_incarnation(*denial, account, incarnation))
            .collect()
    }

    /// Whether the valid denial `denial` takes `incarnation` of `account`, as
    /// [`Ctx::takers`] reads it.
    fn denial_takes_incarnation(
        &self,
        denial: NodeId,
        account: AccountId,
        incarnation: NodeId,
    ) -> bool {
        let incarnation_id = self.record(incarnation).id();
        let member = SubjectId::Member(account);
        match &self.record(denial).action {
            Action::Denial(action) => match action.grant_operation_id {
                Some(membership) => {
                    membership == incarnation_id
                        || self.frontier_contains(denial, incarnation)
                        || self.concurrent_join(denial, account, incarnation)
                }
                None => !self.dominates(incarnation, member, denial),
            },
            _ => false,
        }
    }

    /// Every valid denial taking `incarnation` of `account` as the content
    /// judge reads it (today's `ScopedLossIndex`): each that ended it and,
    /// while none did, each ban of the account in force. It reads settled
    /// verdicts only, when a snapshot is built.
    pub(super) fn lane_takers(&self, account: AccountId, incarnation: NodeId) -> Vec<NodeId> {
        let ended = self.ended_by(account, incarnation);
        if !ended.is_empty() {
            return ended;
        }
        self.denials_of(account)
            .into_iter()
            .filter(|denial| self.is_ban(*denial) && !self.lifted(account, *denial))
            .collect()
    }

    // ---- Roles and grants ---------------------------------------------

    /// A role write's mask.
    fn mask_of(&self, write: NodeId) -> RoomPermissions {
        match &self.record(write).action {
            Action::RoleDefined(definition) => definition.permissions,
            Action::RoleUpdated(update) => update.permissions,
            _ => RoomPermissions::NONE,
        }
    }

    /// One role's derived values, folded once per write and kept until a
    /// record of it changes (rules lane R1, C1a/C2).
    fn role_snapshot(&self, role: RoomOperationId) -> Arc<RoleSnapshot> {
        self.read(Watch::Subject(SubjectId::Role(role)));
        if let Some(MemoValue::Role(snapshot)) =
            self.cuts.memo.get(self.graph, &MemoKey::Role(role))
        {
            #[cfg(test)]
            if rule_memo_cross_check() {
                self.cross_check_role(role, &snapshot);
            }
            return snapshot;
        }
        let subject = SubjectId::Role(role);
        let bucket = self.graph.bucket(Watch::Subject(subject));
        #[cfg(test)]
        let extend = ROLE_EXTENSION.with(std::cell::Cell::get);
        #[cfg(not(test))]
        let extend = true;
        let (snapshot, kept) = match self.cuts.memo.take_role(self.graph, role) {
            Some(kept) if extend => match self.extend_role(subject, kept, bucket) {
                Some(extended) => extended,
                None => self.fold_role(subject, bucket),
            },
            _ => self.fold_role(subject, bucket),
        };
        #[cfg(test)]
        if rule_memo_cross_check() {
            self.cross_check_role(role, &snapshot);
            let (folded, _) = self.sibling().fold_role(subject, bucket);
            assert_eq!(snapshot.maxima, folded.maxima, "role maxima");
            assert_eq!(snapshot.chain, folded.chain, "role chain");
            assert_eq!(snapshot.last, folded.last, "role last version");
            assert_eq!(snapshot.regiven, folded.regiven, "role regiven");
        }
        self.cuts.memo.keep_role(self.graph, role, kept);
        self.cuts.memo.put(
            self.graph,
            MemoKey::Role(role),
            vec![Watch::Subject(subject)],
            MemoValue::Role(Arc::clone(&snapshot)),
        );
        snapshot
    }

    /// One role's snapshot folded from every version in `bucket`, its
    /// subject's bucket, with what the next snapshot extends it from.
    fn fold_role(&self, subject: SubjectId, bucket: &[NodeId]) -> (Arc<RoleSnapshot>, KeptRole) {
        #[cfg(test)]
        ROLE_FOLDS.with(|folds| folds.set(folds.get() + 1));
        let versions: Vec<NodeId> = bucket
            .iter()
            .copied()
            .filter(|node| self.record(*node).verdict.is_effective())
            .collect();
        let writes: Vec<NodeId> = versions
            .iter()
            .copied()
            .filter(|node| {
                matches!(
                    self.record(*node).action,
                    Action::RoleDefined(_) | Action::RoleUpdated(_)
                )
            })
            .collect();
        let deletions: Vec<NodeId> = versions
            .iter()
            .copied()
            .filter(|node| matches!(self.record(*node).action, Action::RoleDeleted(_)))
            .collect();
        let maxima = maxima_of(self.graph, subject, &writes);
        let mask = maxima
            .iter()
            .map(|node| self.mask_of(*node))
            .reduce(RoomPermissions::intersection)
            .unwrap_or(RoomPermissions::NONE);
        let had = writes.iter().fold(RoomPermissions::NONE, |mask, node| {
            mask.union(self.mask_of(*node))
        });
        let chain = chain_positions(self.graph, subject, &versions);
        let mut dropped = BTreeMap::new();
        if chain.is_some() {
            let mut suffix = vec![RoomPermissions::NONE; versions.len() + 1];
            for (index, node) in versions.iter().enumerate().rev() {
                if matches!(
                    self.record(*node).action,
                    Action::RoleDefined(_) | Action::RoleUpdated(_)
                ) {
                    suffix[index] = suffix[index + 1].union(self.mask_of(*node));
                } else {
                    suffix[index] = suffix[index + 1];
                }
            }
            for (index, node) in versions.iter().enumerate() {
                if !matches!(self.record(*node).action, Action::RoleUpdated(_)) {
                    continue;
                }
                let given_again = suffix[index + 1];
                let bits = self.removed_bits(*node).difference(given_again);
                if bits != RoomPermissions::NONE {
                    dropped.insert(*node, bits);
                }
            }
        } else {
            for node in &writes {
                let given_again = writes.iter().fold(RoomPermissions::NONE, |mask, other| {
                    if other != node && self.dominates(*other, subject, *node) {
                        mask.union(self.mask_of(*other))
                    } else {
                        mask
                    }
                });
                let bits = self.removed_bits(*node).difference(given_again);
                if bits != RoomPermissions::NONE {
                    dropped.insert(*node, bits);
                }
            }
        }
        let reductions = writes
            .iter()
            .filter(|node| matches!(self.record(**node).action, Action::RoleUpdated(_)))
            .filter_map(|node| dropped.get(node).map(|bits| (*node, *bits)))
            .collect();
        let gives = |node: NodeId| {
            if matches!(
                self.record(node).action,
                Action::RoleDefined(_) | Action::RoleUpdated(_)
            ) {
                self.mask_of(node)
            } else {
                RoomPermissions::NONE
            }
        };
        let regiven = match &chain {
            Some(_) => chain_regiven(
                &versions
                    .iter()
                    .map(|node| (*node, self.removed_bits(*node), gives(*node)))
                    .collect::<Vec<_>>(),
            ),
            None => {
                let mut regiven: Vec<_> = writes
                    .iter()
                    .flat_map(|node| {
                        self.concurrent_regiven(
                            subject,
                            *node,
                            self.removed_bits(*node),
                            &writes,
                            gives,
                        )
                    })
                    .collect();
                regiven.sort_unstable();
                regiven
            }
        };
        let regiven = self.canonical_regiven(regiven);
        let last = versions.last().copied();
        let snapshot = Arc::new(RoleSnapshot {
            #[cfg(test)]
            versions,
            writes,
            deletions,
            maxima,
            mask,
            had,
            #[cfg(test)]
            dropped,
            reductions,
            regiven,
            chain,
            last,
        });
        let kept = KeptRole {
            snapshot: Arc::clone(&snapshot),
            scanned: bucket.len(),
            nodes: bucket.iter().copied().collect(),
            deepest: bucket
                .iter()
                .map(|node| self.record(*node).depth)
                .max()
                .unwrap_or(0),
        };
        (snapshot, kept)
    }

    /// `kept`, a role's last snapshot, extended with the versions `bucket`
    /// gained since (round 12): `None` when that is not exact, and the role
    /// is folded whole. It is exact when the kept versions form one
    /// supersedes chain and stay one with the new ones appended: every new
    /// version supersedes, of the versions, exactly the one before it; it lies
    /// deeper than every record the kept snapshot read, so none of those had
    /// seen it; and none of those names it. Then, as the whole fold computes
    /// them:
    /// - the maxima are the kept ones no new write had seen, then the new
    ///   writes no other new write had seen;
    /// - each kept reduction loses the bits a new write gives again (the
    ///   chain's suffix union grows by exactly those), and each new update
    ///   drops what it removed less what a later new write gives again.
    fn extend_role(
        &self,
        subject: SubjectId,
        kept: KeptRole,
        bucket: &[NodeId],
    ) -> Option<(Arc<RoleSnapshot>, KeptRole)> {
        let KeptRole {
            snapshot: mut extended,
            scanned,
            mut nodes,
            mut deepest,
        } = kept;
        let tail = bucket.get(scanned..)?;
        let chain = extended.chain.as_ref()?;
        let fresh: Vec<NodeId> = tail
            .iter()
            .copied()
            .filter(|node| self.record(*node).verdict.is_effective())
            .collect();
        let is_write = |node: NodeId| {
            matches!(
                self.record(node).action,
                Action::RoleDefined(_) | Action::RoleUpdated(_)
            )
        };
        let positions_after = |node: NodeId| chain.contains_key(&node) || fresh.contains(&node);
        let mut previous = extended.last;
        for version in &fresh {
            let record = self.record(*version);
            if record.depth <= deepest {
                return None;
            }
            let named_by_kept = self
                .graph
                .namers
                .get(&record.id())
                .into_iter()
                .flatten()
                .any(|namer| chain.contains_key(namer));
            if named_by_kept {
                return None;
            }
            let supersedes = &record
                .header
                .writes
                .as_slice()
                .iter()
                .find(|write| SubjectId::of(&write.subject) == subject)?
                .supersedes;
            let superseded: Vec<NodeId> = supersedes
                .as_slice()
                .iter()
                .filter_map(|id| self.graph.get(*id))
                .filter(|node| positions_after(*node))
                .collect();
            if superseded != previous.into_iter().collect::<Vec<_>>() {
                return None;
            }
            previous = Some(*version);
        }
        let new_writes: Vec<NodeId> = fresh
            .iter()
            .copied()
            .filter(|node| is_write(*node))
            .collect();
        let given_again = new_writes.iter().fold(RoomPermissions::NONE, |mask, node| {
            mask.union(self.mask_of(*node))
        });
        let snapshot = Arc::make_mut(&mut extended);
        let start = snapshot.chain.as_ref().map_or(0, BTreeMap::len);
        let positions = snapshot.chain.as_mut()?;
        for (offset, version) in fresh.iter().enumerate() {
            positions.insert(*version, start + offset);
        }
        #[cfg(test)]
        snapshot.versions.extend(fresh.iter().copied());
        snapshot.deletions.extend(
            fresh
                .iter()
                .copied()
                .filter(|node| matches!(self.record(*node).action, Action::RoleDeleted(_))),
        );
        let mut maxima: Vec<NodeId> = snapshot
            .maxima
            .iter()
            .copied()
            .filter(|kept| {
                !new_writes
                    .iter()
                    .any(|write| self.dominates(*write, subject, *kept))
            })
            .collect();
        maxima.extend(new_writes.iter().copied().filter(|write| {
            !new_writes
                .iter()
                .any(|other| other != write && self.dominates(*other, subject, *write))
        }));
        snapshot.mask = maxima
            .iter()
            .map(|node| self.mask_of(*node))
            .reduce(RoomPermissions::intersection)
            .unwrap_or(RoomPermissions::NONE);
        snapshot.maxima = maxima;
        snapshot.had = snapshot.had.union(given_again);
        // ADR 0066: a kept reduction's bits a new write gives back, and a
        // new update's a later new write does, are given back by the first
        // new write to give each; bits given back before keep their giver.
        let mut items: Vec<(NodeId, RoomPermissions, RoomPermissions)> = snapshot
            .reductions
            .iter()
            .map(|(update, bits)| (*update, *bits, RoomPermissions::NONE))
            .collect();
        items.extend(fresh.iter().map(|node| {
            let gives = if is_write(*node) {
                self.mask_of(*node)
            } else {
                RoomPermissions::NONE
            };
            (*node, self.removed_bits(*node), gives)
        }));
        snapshot.regiven.extend(chain_regiven(&items));
        snapshot.regiven = self.canonical_regiven(std::mem::take(&mut snapshot.regiven));
        if snapshot
            .reductions
            .iter()
            .any(|(_, bits)| bits.intersection(given_again) != RoomPermissions::NONE)
        {
            snapshot.reductions = snapshot
                .reductions
                .iter()
                .map(|(update, bits)| (*update, bits.difference(given_again)))
                .filter(|(_, bits)| *bits != RoomPermissions::NONE)
                .collect();
        }
        #[cfg(test)]
        {
            snapshot.dropped = snapshot
                .dropped
                .iter()
                .map(|(update, bits)| (*update, bits.difference(given_again)))
                .filter(|(_, bits)| *bits != RoomPermissions::NONE)
                .collect();
        }
        for (index, write) in new_writes.iter().enumerate() {
            if !matches!(self.record(*write).action, Action::RoleUpdated(_)) {
                continue;
            }
            let later = new_writes[index + 1..]
                .iter()
                .fold(RoomPermissions::NONE, |mask, node| {
                    mask.union(self.mask_of(*node))
                });
            let bits = self.removed_bits(*write).difference(later);
            if bits != RoomPermissions::NONE {
                snapshot.reductions.push((*write, bits));
                #[cfg(test)]
                snapshot.dropped.insert(*write, bits);
            }
        }
        snapshot.writes.extend(new_writes);
        snapshot.last = previous;
        nodes.extend(tail.iter().copied());
        deepest = tail
            .iter()
            .map(|node| self.record(*node).depth)
            .fold(deepest, u32::max);
        let kept = KeptRole {
            snapshot: Arc::clone(&extended),
            scanned: bucket.len(),
            nodes,
            deepest,
        };
        Some((extended, kept))
    }

    pub(super) fn deletions(&self, role: RoomOperationId) -> Vec<NodeId> {
        self.role_snapshot(role).deletions.clone()
    }

    /// The role's effective writes no other one had seen, in bucket order.
    pub(super) fn role_maxima(&self, role: RoomOperationId) -> Vec<NodeId> {
        self.role_snapshot(role).maxima.clone()
    }

    /// Whether an effective deletion of `role` stands.
    pub(super) fn role_deleted(&self, role: RoomOperationId) -> bool {
        !self.role_snapshot(role).deletions.is_empty()
    }

    /// The role's mask now: its effective writes no other one had seen,
    /// intersected.
    pub(super) fn role_mask(&self, role: RoomOperationId) -> RoomPermissions {
        self.role_snapshot(role).mask
    }

    /// Test-only: the pre-R1 folds, for the equality check.
    #[cfg(test)]
    fn cross_check_role(&self, role: RoomOperationId, snapshot: &RoleSnapshot) {
        let versions = self.role_versions_raw(role);
        assert_eq!(snapshot.versions, versions, "role versions");
        let writes = self.role_writes_raw(role);
        assert_eq!(snapshot.writes, writes, "role writes");
        let deletions = self.deletions_raw(role);
        assert_eq!(snapshot.deletions, deletions, "role deletions");
        assert_eq!(
            snapshot.mask,
            self.role_mask_pairwise(role, &writes),
            "role mask"
        );
        assert_eq!(
            snapshot.had,
            writes.iter().fold(RoomPermissions::NONE, |mask, write| {
                mask.union(self.mask_of(*write))
            }),
            "role had"
        );
        for write in &writes {
            assert_eq!(
                snapshot
                    .dropped
                    .get(write)
                    .copied()
                    .unwrap_or(RoomPermissions::NONE),
                self.dropped_bits_pairwise(*write, role, &writes),
                "role dropped bits at {write:?}"
            );
        }
        let reductions = self.reductions_pairwise(&writes, role);
        assert_eq!(snapshot.reductions, reductions, "role reductions");
    }

    #[cfg(test)]
    fn role_versions_raw(&self, role: RoomOperationId) -> Vec<NodeId> {
        self.effective_of(SubjectId::Role(role)).collect()
    }

    #[cfg(test)]
    fn role_writes_raw(&self, role: RoomOperationId) -> Vec<NodeId> {
        self.role_versions_raw(role)
            .into_iter()
            .filter(|node| {
                matches!(
                    self.record(*node).action,
                    Action::RoleDefined(_) | Action::RoleUpdated(_)
                )
            })
            .collect()
    }

    #[cfg(test)]
    fn deletions_raw(&self, role: RoomOperationId) -> Vec<NodeId> {
        self.role_versions_raw(role)
            .into_iter()
            .filter(|node| matches!(self.record(*node).action, Action::RoleDeleted(_)))
            .collect()
    }

    #[cfg(test)]
    fn role_mask_pairwise(&self, role: RoomOperationId, writes: &[NodeId]) -> RoomPermissions {
        writes
            .iter()
            .filter(|write| {
                !writes
                    .iter()
                    .any(|other| self.dominates(*other, SubjectId::Role(role), **write))
            })
            .map(|write| self.mask_of(*write))
            .reduce(RoomPermissions::intersection)
            .unwrap_or(RoomPermissions::NONE)
    }

    #[cfg(test)]
    fn dropped_bits_pairwise(
        &self,
        update: NodeId,
        role: RoomOperationId,
        writes: &[NodeId],
    ) -> RoomPermissions {
        let given_again = writes
            .iter()
            .filter(|write| {
                **write != update && self.dominates(**write, SubjectId::Role(role), update)
            })
            .fold(RoomPermissions::NONE, |mask, write| {
                mask.union(self.mask_of(*write))
            });
        self.removed_bits(update).difference(given_again)
    }

    #[cfg(test)]
    fn reductions_pairwise(
        &self,
        writes: &[NodeId],
        role: RoomOperationId,
    ) -> Vec<(NodeId, RoomPermissions)> {
        writes
            .iter()
            .copied()
            .filter(|write| matches!(self.record(*write).action, Action::RoleUpdated(_)))
            .map(|write| (write, self.dropped_bits_pairwise(write, role, writes)))
            .filter(|(_, bits)| *bits != RoomPermissions::NONE)
            .collect()
    }

    /// Whether a role or Admin loss taking `bits` from a grant of `role` --
    /// `None` for an Admin appointment -- can change how anything in a
    /// channel stands (P-SPACE-AUTHZ slice AZ1): an Admin loss always, a role
    /// loss when `access_named` says an access grant names the role, or when
    /// it takes a bit of [`CHANNEL_JUDGED`] the role ever gave.
    /// Any other role loss is judged in the Space scope alone, and no channel
    /// waits on a record of it.
    pub(super) fn loss_reaches_channels(
        &self,
        role: Option<RoomOperationId>,
        bits: RoomPermissions,
        access_named: impl FnOnce(RoomOperationId) -> bool,
    ) -> bool {
        let Some(role) = role else {
            return true;
        };
        access_named(role)
            || bits
                .intersection(self.role_had(role))
                .intersection(CHANNEL_JUDGED)
                != RoomPermissions::NONE
    }

    /// Every bit the role's effective writes ever gave.
    pub(super) fn role_had(&self, role: RoomOperationId) -> RoomPermissions {
        self.role_snapshot(role).had
    }

    /// The bits an update drops from the mask it had seen: its superseded
    /// effective writes, intersected.
    fn removed_bits(&self, update: NodeId) -> RoomPermissions {
        let record = self.record(update);
        let Action::RoleUpdated(action) = &record.action else {
            return RoomPermissions::NONE;
        };
        let seen = record
            .header
            .writes
            .as_slice()
            .iter()
            .flat_map(|write| write.supersedes.as_slice().iter().copied())
            .filter_map(|id| self.lookup(id))
            .filter(|write| {
                self.verdict(*write).is_effective()
                    && matches!(
                        self.record(*write).action,
                        Action::RoleDefined(_) | Action::RoleUpdated(_)
                    )
            })
            .map(|write| self.mask_of(write))
            .reduce(RoomPermissions::intersection)
            .unwrap_or(RoomPermissions::NONE);
        seen.difference(action.permissions)
    }

    /// Every reduction of `role` with bits to take, as (update, bits,
    /// restorer): `None` for bits no later write gave back, else the write
    /// that did (ADR 0066).
    pub(super) fn reductions(&self, role: RoomOperationId) -> Vec<ReductionLoss> {
        let snapshot = self.role_snapshot(role);
        snapshot
            .reductions
            .iter()
            .map(|(update, bits)| (*update, *bits, None))
            .chain(
                snapshot
                    .regiven
                    .iter()
                    .map(|(update, giver, bits)| (*update, *bits, Some(*giver))),
            )
            .collect()
    }

    /// The named versions' masks: intersected, and united.
    fn version_mask(&self, versions: &[NodeId]) -> (RoomPermissions, RoomPermissions) {
        let masks: Vec<RoomPermissions> = versions
            .iter()
            .filter(|version| self.verdict(**version).is_effective())
            .map(|version| self.mask_of(*version))
            .collect();
        let mask = masks
            .iter()
            .copied()
            .reduce(RoomPermissions::intersection)
            .unwrap_or(RoomPermissions::NONE);
        let ever = masks
            .iter()
            .fold(RoomPermissions::NONE, |mask, bits| mask.union(*bits));
        (mask, ever)
    }

    /// The reductions of `role` none of `versions` had seen, as
    /// [`Self::reductions`] lists them.
    fn unseen_reductions(&self, role: RoomOperationId, versions: &[NodeId]) -> Vec<ReductionLoss> {
        let snapshot = self.role_snapshot(role);
        let reductions = self.reductions(role);
        let unseen: Vec<ReductionLoss> = snapshot
            .chain
            .as_ref()
            .and_then(|positions| {
                let start = chain_suffix_start(positions, versions)?;
                Some(
                    reductions
                        .iter()
                        .filter(|(update, ..)| positions.get(update).is_some_and(|at| *at >= start))
                        .copied()
                        .collect::<Vec<_>>(),
                )
            })
            .unwrap_or_else(|| {
                reductions
                    .iter()
                    .filter(|(update, ..)| {
                        !versions.iter().any(|version| {
                            version == update
                                || self.dominates(*version, SubjectId::Role(role), *update)
                        })
                    })
                    .copied()
                    .collect()
            });
        #[cfg(test)]
        if rule_memo_cross_check() {
            let oracle: Vec<ReductionLoss> = reductions
                .iter()
                .filter(|(update, ..)| {
                    !versions.iter().any(|version| {
                        version == update
                            || self.dominates(*version, SubjectId::Role(role), *update)
                    })
                })
                .copied()
                .collect();
            assert_eq!(unseen, oracle, "role unseen reductions");
        }
        unseen
    }

    /// The bits of the reductions of `role` none of `versions` had seen that
    /// take what `node` relies on at `at`.
    fn unseen_reduction_bits(
        &self,
        node: NodeId,
        at: NodeId,
        role: RoomOperationId,
        versions: &[NodeId],
    ) -> RoomPermissions {
        self.unseen_reductions(role, versions)
            .into_iter()
            .filter(|(update, _, giver)| giver.is_none() && self.takes_at(node, at, *update))
            .fold(RoomPermissions::NONE, |bits, (_, taken, _)| {
                bits.union(taken)
            })
    }

    /// The subject a role assignment or Admin appointment writes.
    fn grant_subject(&self, grant: NodeId) -> Option<SubjectId> {
        self.record(grant)
            .header
            .writes
            .as_slice()
            .first()
            .map(|write| SubjectId::of(&write.subject))
    }

    /// Every valid unassignment or Admin removal ending `grant`: of its
    /// subject, and not one it had seen.
    pub(super) fn removals(&self, grant: NodeId) -> Vec<NodeId> {
        let Some(subject) = self.grant_subject(grant) else {
            return Vec::new();
        };
        self.effective_of(subject)
            .filter(|removal| {
                matches!(
                    self.record(*removal).action,
                    Action::RoleUnassigned(_) | Action::AdminRemoved(_)
                ) && !self.dominates(grant, subject, *removal)
            })
            .collect()
    }

    /// Whether `grant` had seen the role loss `loss`: through the subject
    /// they share, or its read of the role.
    pub(super) fn grant_saw(
        &self,
        grant: NodeId,
        loss: NodeId,
        role: Option<RoomOperationId>,
    ) -> bool {
        let shared = self
            .grant_subject(grant)
            .is_some_and(|subject| self.dominates(grant, subject, loss));
        shared || role.is_some_and(|role| self.dominates(grant, SubjectId::Role(role), loss))
    }

    /// Whether the loss `loss` had seen a denial taking `incarnation` of
    /// `account`, which ended the grants it would take.
    pub(super) fn saw_ending(&self, loss: NodeId, account: AccountId, incarnation: NodeId) -> bool {
        self.takers(account, incarnation)
            .into_iter()
            .any(|denial| self.frontier_contains(loss, denial))
    }

    /// Every loss of a role assignment or Admin appointment that stands at
    /// it, as (loss, bits, reduction, restorer): its removals, its role's
    /// deletions, and `reductions` (with the write that gave their bits back,
    /// ADR 0066), each unless the grant had seen it or it had seen a denial
    /// ending the grant's incarnation (today's `ScopedLossIndex`).
    pub(super) fn grant_losses(
        &self,
        grant: NodeId,
        role: Option<RoomOperationId>,
        account: AccountId,
        incarnation: NodeId,
        reductions: Vec<ReductionLoss>,
    ) -> Vec<(NodeId, RoomPermissions, bool, Option<NodeId>)> {
        let mut losses: Vec<(NodeId, RoomPermissions, bool, Option<NodeId>)> = self
            .removals(grant)
            .into_iter()
            .map(|removal| (removal, RoomPermissions::ALL_ASSIGNABLE, false, None))
            .collect();
        if let Some(role) = role {
            losses.extend(
                self.deletions(role)
                    .into_iter()
                    .map(|deletion| (deletion, RoomPermissions::ALL_ASSIGNABLE, false, None)),
            );
            losses.extend(
                reductions
                    .into_iter()
                    .map(|(update, bits, giver)| (update, bits, true, giver)),
            );
        }
        losses.retain(|(loss, ..)| {
            !self.grant_saw(grant, *loss, role) && !self.saw_ending(*loss, account, incarnation)
        });
        losses
    }

    // ---- Standing -----------------------------------------------------

    /// The records a record's header names beyond its incarnation, each
    /// checked to be its author's: assignments and appointments of that
    /// incarnation, role versions, and in a channel access grants of it.
    fn named_authority(&self, node: NodeId, incarnation: NodeId) -> Judged<Named> {
        let record = self.record(node);
        let author = record.author();
        let incarnation_id = self.record(incarnation).id();
        let ours = |account: AccountId, membership: RoomOperationId| {
            account == author && membership == incarnation_id
        };
        let mut grants = Vec::new();
        let mut everyone = Vec::new();
        let mut overrides = Vec::new();
        let mut versions: Vec<(RoomOperationId, NodeId)> = Vec::new();
        let mut access = Vec::new();
        let mut missing = Vec::new();
        for named_id in record.header.authority.as_slice().iter().skip(1) {
            let Some(named) = self.lookup(*named_id) else {
                // A role version pruned below a final checkpoint is settled:
                // what it gave is in the versions kept above it.
                if !self.graph.stubs.contains_key(named_id) {
                    missing.push(*named_id);
                }
                continue;
            };
            let named_record = self.record(named);
            match &named_record.action {
                Action::RoleAssigned(assignment)
                    if ours(
                        assignment.subject_account_id,
                        assignment.subject_membership_operation_id,
                    ) =>
                {
                    grants.push(NamedGrant {
                        node: named,
                        role: Some(assignment.role_id),
                        versions: Vec::new(),
                    });
                }
                Action::AdminAppointed(appointment)
                    if ours(
                        appointment.subject_account_id,
                        appointment.subject_membership_operation_id,
                    ) =>
                {
                    grants.push(NamedGrant {
                        node: named,
                        role: None,
                        versions: Vec::new(),
                    });
                }
                Action::SpaceEveryonePermissionsSet(_) => everyone.push(named),
                Action::ChannelPermissionOverrideSet(_)
                    if record.channel().is_some() && record.channel() == named_record.channel() =>
                {
                    overrides.push(named)
                }
                // ADR 0061: a channel synced with its category stands on the
                // category's overrides.
                Action::CategoryPermissionOverrideSet(_) if record.channel().is_some() => {
                    overrides.push(named)
                }
                // ADR 0061: the channel's latest sync, named as a hint so
                // finding it in the record's past is one step.
                Action::ChannelPermissionSyncSet(_)
                    if record.channel().is_some() && record.channel() == named_record.channel() => {
                }
                Action::RoleDefined(_) => versions.push((*named_id, named)),
                Action::RoleUpdated(update) => versions.push((update.role_id, named)),
                Action::ChannelAccessGranted(_)
                    if record.channel().is_some() && named_record.channel() == record.channel() =>
                {
                    access.push(named);
                }
                _ => return Err(invalid_authority()),
            }
        }
        if !missing.is_empty() {
            return Err(GovernanceVerdict::Pending(GovernanceWait::Missing(missing)));
        }
        for grant in &mut grants {
            if let Some(role) = grant.role {
                grant.versions = versions
                    .iter()
                    .filter(|(role_id, _)| *role_id == role)
                    .map(|(_, version)| *version)
                    .collect();
            }
        }
        Ok(Named {
            everyone,
            overrides,
            grants,
            access,
        })
    }

    fn named_everyone(
        &self,
        named: &Named,
        genesis: RoomPermissions,
    ) -> (RoomPermissions, RoomPermissions, Vec<ReductionLoss>) {
        let masks = named
            .everyone
            .iter()
            .filter(|node| self.verdict(**node).is_effective())
            .filter_map(|node| match &self.record(*node).action {
                Action::SpaceEveryonePermissionsSet(action) => Some(action.permissions),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mask = masks
            .iter()
            .copied()
            .reduce(RoomPermissions::intersection)
            .unwrap_or(genesis);
        let had = masks.iter().fold(genesis, |mask, next| mask.union(*next));
        (mask, had, self.everyone_unseen(named))
    }

    /// The Everyone losses `named` had not seen, with their bits, in bucket
    /// order. A chain's unseen versions are its suffix after the newest named
    /// one, so a reader past that cut costs one lookup (rules lane R1).
    fn everyone_unseen(&self, named: &Named) -> Vec<ReductionLoss> {
        let snapshot = self.everyone_snapshot();
        let unseen: Vec<NodeId> = snapshot
            .chain
            .as_ref()
            .and_then(|positions| {
                let start = chain_suffix_start(positions, &named.everyone)?;
                Some(
                    snapshot
                        .versions
                        .iter()
                        .copied()
                        .filter(|version| positions.get(version).is_some_and(|at| *at >= start))
                        .collect::<Vec<_>>(),
                )
            })
            .unwrap_or_else(|| {
                snapshot
                    .versions
                    .iter()
                    .copied()
                    .filter(|loss| {
                        !named.everyone.iter().any(|version| {
                            version == loss || self.dominates(*version, SubjectId::Everyone, *loss)
                        })
                    })
                    .collect()
            });
        let entries = |loss: NodeId| {
            snapshot
                .dropped
                .get(&loss)
                .map(|dropped| (loss, *dropped, None))
                .into_iter()
                .chain(
                    snapshot
                        .regiven
                        .iter()
                        .filter(move |(version, ..)| *version == loss)
                        .map(|(version, giver, bits)| (*version, *bits, Some(*giver))),
                )
        };
        let losses: Vec<ReductionLoss> = unseen.into_iter().flat_map(entries).collect();
        #[cfg(test)]
        if rule_memo_cross_check() {
            let oracle: Vec<ReductionLoss> = snapshot
                .versions
                .iter()
                .copied()
                .filter(|loss| {
                    !named.everyone.iter().any(|version| {
                        version == loss || self.dominates(*version, SubjectId::Everyone, *loss)
                    })
                })
                .flat_map(entries)
                .collect();
            assert_eq!(losses, oracle, "Everyone unseen losses");
        }
        losses
    }

    /// The bits of the Everyone losses `named` had not seen that take what
    /// `node` relies on at `at`.
    fn everyone_taken_bits(&self, node: NodeId, at: NodeId, named: &Named) -> RoomPermissions {
        self.everyone_unseen(named)
            .into_iter()
            .filter(|(loss, _, restorer)| restorer.is_none() && self.takes_at(node, at, *loss))
            .fold(RoomPermissions::NONE, |bits, (_, dropped, _)| {
                bits.union(dropped)
            })
    }

    /// `source` is the category the channel followed as of the record
    /// ([`super::state::inherited_category_at`]), `None` for its own.
    fn named_override_layer(
        &self,
        channel: RoomChannelId,
        target: hub_core::room_permission_controls::RoomPermissionOverrideTarget,
        named: &Named,
        source: Option<RoomCategoryId>,
    ) -> crate::PermissionOverrideLayer {
        let subject = override_subject(channel, target, source);
        let versions = named
            .overrides
            .iter()
            .copied()
            .filter(|node| {
                self.verdict(*node).is_effective() && self.override_subject(*node) == Some(subject)
            })
            .collect::<Vec<_>>();
        let mut allow = None;
        let mut deny = RoomPermissions::NONE;
        let mut had_allow = RoomPermissions::NONE;
        for node in &versions {
            if let Some((_, version_allow, version_deny)) =
                override_pair(&self.record(*node).action)
            {
                allow = Some(allow.map_or(version_allow, |mask: RoomPermissions| {
                    mask.intersection(version_allow)
                }));
                had_allow = had_allow.union(version_allow);
                deny = deny.union(version_deny);
            }
        }
        let snapshot = self.override_snapshot(subject);
        let unseen: Vec<NodeId> = snapshot
            .chain
            .as_ref()
            .and_then(|positions| {
                let start = chain_suffix_start(positions, &versions)?;
                Some(
                    snapshot
                        .versions
                        .iter()
                        .copied()
                        .filter(|version| positions.get(version).is_some_and(|at| *at >= start))
                        .collect::<Vec<_>>(),
                )
            })
            .unwrap_or_else(|| {
                snapshot
                    .versions
                    .iter()
                    .copied()
                    .filter(|loss| {
                        !versions.iter().any(|version| {
                            version == loss || self.dominates(*version, subject, *loss)
                        })
                    })
                    .collect()
            });
        let mut losses: Vec<crate::PermissionOverrideLoss> = unseen
            .iter()
            .filter_map(|loss| {
                snapshot
                    .dropped
                    .get(loss)
                    .map(
                        |(dropped_allow, added_deny)| crate::PermissionOverrideLoss {
                            revocation_id: self.record(*loss).id(),
                            dropped_allow: *dropped_allow,
                            added_deny: *added_deny,
                            restored_by: None,
                        },
                    )
            })
            .collect();
        losses.extend(
            self.regiven_override_losses(&snapshot.regiven, |version| unseen.contains(&version)),
        );
        crate::PermissionOverrideLayer {
            active: true,
            allow: allow.unwrap_or(RoomPermissions::NONE),
            deny,
            had_allow,
            losses,
        }
    }

    /// Where a record's author stands at the record (today's
    /// `governance_standing`): through its named ownership, or its named
    /// incarnation and named sources, each kept against the frontiers of the
    /// losses that take it.
    fn standing(&self, node: NodeId) -> Judged<Standing> {
        self.standing_at(node, node)
    }

    /// Where `node`'s author stands through the sources `node` names, each
    /// kept unless a loss taking it takes it at `at` (see
    /// [`Ctx::takes_at`]): `node` itself, or an acceptance of the invite
    /// `node` is (plan slice S39). A founder naming the genesis, or an owner the
    /// acceptance that made it owner, names its ownership and, under it, its
    /// incarnation; once a handover takes the ownership, the author stands
    /// as a member of that incarnation that had held everything.
    fn standing_at(&self, node: NodeId, at: NodeId) -> Judged<Standing> {
        let record = self.record(node);
        let author = record.author();
        let (genesis, founder, default) = self.space()?;
        let genesis_id = self.record(genesis).id();
        let first = *record
            .header
            .authority
            .as_slice()
            .first()
            .ok_or_else(invalid_authority)?;
        let (incarnation, ownership) = if first == genesis_id {
            if author != founder {
                return Ok(Standing::NONE);
            }
            (genesis, Some(genesis))
        } else {
            let named = self.lookup(first).ok_or_else(|| missing(first))?;
            match ownership_of(self.graph, named) {
                Some((owner, membership)) if owner == author => {
                    let incarnation = self.lookup(membership).ok_or_else(|| missing(membership))?;
                    if !self.founds_incarnation(incarnation, author) {
                        return Err(invalid_authority());
                    }
                    (incarnation, Some(named))
                }
                _ if self.is_acceptance_of(named, author) => (named, None),
                _ => return Err(invalid_authority()),
            }
        };
        let held = match ownership {
            Some(ownership) => self.ownership_at(ownership, node, at, record.channel())?,
            None => Held::Never,
        };
        if held == Held::Holds {
            return Ok(Standing::OWNER);
        }
        let standing = match self.verdict(incarnation) {
            GovernanceVerdict::Effective => {
                let named = self.named_authority(node, incarnation)?;
                match record.channel() {
                    None => self.space_standing(node, at, incarnation, &named, default),
                    Some(channel) => {
                        self.channel_standing(node, incarnation, &named, default, channel)
                    }
                }
            }
            GovernanceVerdict::NoEffect(_) => {
                Standing::joined_without_effect(default, record.channel().is_some())
            }
            _ => return Err(dependency()),
        };
        Ok(match held {
            Held::Lost => standing.after_ownership(),
            Held::Awaiting => standing.awaiting_ownership(),
            Held::Holds | Held::Never => standing,
        })
    }

    /// A Space-scope record's standing, its sources judged at `at` (see
    /// [`Ctx::standing_at`]): its incarnation is lost when a valid denial
    /// taking it takes it at `at`, and each named source gives its bits
    /// unless a loss of it takes it at `at` (see [`Ctx::takes_at`]).
    fn space_standing(
        &self,
        node: NodeId,
        at: NodeId,
        incarnation: NodeId,
        named: &Named,
        default: RoomPermissions,
    ) -> Standing {
        let author = self.record(node).author();
        let self_leave = self.graph.self_loss_key(node).is_some_and(|key| key.0 == 0);
        let lost = if self_leave {
            // A self-leave reads only its own past self-leaves, by their
            // per-record watches, and denials by other accounts through the
            // narrow foreign-denial index. It never scans the subject bucket
            // (ADR 0063 F1).
            let own_past = self
                .record(node)
                .self_leaves_seen
                .iter()
                .copied()
                .filter(|denial| {
                    *denial != node
                        && self
                            .graph
                            .self_loss_key(*denial)
                            .is_some_and(|key| key.0 == 0 && key.1 == author)
                        && self.record(*denial).author() == author
                        && self.verdict(*denial).is_effective()
                        && self.denial_takes_incarnation(*denial, author, incarnation)
                })
                .any(|denial| self.takes_at(node, at, denial));
            self.read(Watch::ForeignDenial(author));
            let foreign = self
                .graph
                .foreign_denials(author)
                .iter()
                .copied()
                .filter(|denial| {
                    self.record(*denial).is_present()
                        && self.verdict(*denial).is_effective()
                        && self.denial_takes_incarnation(*denial, author, incarnation)
                })
                .any(|denial| self.takes_at(node, at, denial));
            own_past || foreign
        } else {
            self.takers(author, incarnation)
                .into_iter()
                .any(|denial| self.takes_at(node, at, denial))
        };
        let (default, everyone_had, _) = self.named_everyone(named, default);
        let mut kept = default.difference(self.everyone_taken_bits(node, at, named));
        let mut had = everyone_had;
        let mut admin = false;
        for grant in &named.grants {
            if !self.verdict(grant.node).is_effective() {
                continue;
            }
            let removed = self
                .removals(grant.node)
                .into_iter()
                .any(|removal| self.takes_at(node, at, removal));
            let Some(role) = grant.role else {
                had = RoomPermissions::ALL_ASSIGNABLE;
                if !removed {
                    kept = RoomPermissions::ALL_ASSIGNABLE;
                    admin = true;
                }
                continue;
            };
            let (mask, ever) = self.version_mask(&grant.versions);
            had = had.union(ever);
            let deleted = self
                .deletions(role)
                .into_iter()
                .any(|deletion| self.takes_at(node, at, deletion));
            if removed || deleted {
                continue;
            }
            let reduced = self.unseen_reduction_bits(node, at, role, &grant.versions);
            kept = kept.union(mask.difference(reduced));
        }
        if lost {
            Standing::settled(None, Some(had), ScopedRejectReason::AfterDenialCutoff)
        } else {
            Standing {
                admin,
                ..Standing::settled(Some(kept), Some(had), ScopedRejectReason::PermissionRevoked)
            }
        }
    }

    /// How the valid records of the loss `loss` in `channel` for `account`
    /// judge `node` (ADR 0055 owner decision 33): it keeps what the loss
    /// takes only inside every record's frontier, and the channel holding
    /// none, it waits. A record of the loss authored by its own subject is
    /// judged against the loss's other records, or only itself where there
    /// is none (erratum E4); no record judges itself (E9).
    pub(super) fn record_kept(&self, loss: NodeId, channel: RoomChannelId, node: NodeId) -> Kept {
        // A loss in the channel's own scope -- an access revocation -- keeps
        // what its own causal past there holds, as today's fold keeps what an
        // access revocation had seen (plan slice S46m): a record the loss
        // rests on, a parent included, is never one it takes, so no verdict
        // waits on a record whose own verdict waits on it.
        if self.record(loss).channel() == Some(channel) && self.frontier_contains(loss, node) {
            return Kept::Keeps;
        }
        // Nor does an ownership acceptance take the channel's creation there
        // (ADR 0063): its record is admitted only once the channel exists,
        // and its author had admitted the creation, so the creation never
        // waits on one -- the old owner's channel stays, as in today's fold.
        let judged = self.record(node);
        let creation =
            judged.channel() == Some(channel) && matches!(judged.action, Action::ChannelCreated(_));
        if creation && matches!(self.record(loss).action, Action::OwnershipAccepted(_)) {
            return Kept::Keeps;
        }
        // ADR 0066 section 5 for channel records (review G1(d)): a record
        // whose anchor already holds the loss had seen it, whatever time it
        // claims.
        if judged.channel() == Some(channel) && self.anchor_head_holds(node, loss) {
            return Kept::Cuts;
        }
        // Latest-state (owner decision 2026-11-25): a record signed more
        // than the shared clock skew past the loss is refused; a record at or
        // inside the window keeps what the loss does not take by normal
        // permission arithmetic.
        let loss_at = self.record(loss).body().created_at_ms;
        let record_at = self.record(node).body().created_at_ms;
        if crate::scoped_space::judge::loss_refuses(loss_at, record_at) {
            Kept::Cuts
        } else {
            Kept::Keeps
        }
    }

    /// Every valid revocation of the access grant `grant`.
    pub(super) fn access_revocations(&self, channel: RoomChannelId, grant: NodeId) -> Vec<NodeId> {
        let Action::ChannelAccessGranted(action) = &self.record(grant).action else {
            return Vec::new();
        };
        let grant_id = self.record(grant).id();
        let subject = SubjectId::Access(channel, GranteeId::of(action.grantee));
        self.effective_of(subject)
            .filter(|revocation| {
                matches!(
                    &self.record(*revocation).action,
                    Action::ChannelAccessRevoked(revoked) if revoked.grant_operation_id == grant_id
                )
            })
            .collect()
    }

    /// A channel-scope record's standing (today's `channel_standing`) through
    /// its one named incarnation: a denial taking it cuts the record where a
    /// record of it there does not keep it, and waits where there is none;
    /// the named grants and access sources give what their losses' records
    /// there keep.
    fn channel_standing(
        &self,
        node: NodeId,
        incarnation: NodeId,
        named: &Named,
        default: RoomPermissions,
        channel: RoomChannelId,
    ) -> Standing {
        let author = self.record(node).author();
        let kept_by = |loss: NodeId| {
            if self.cuts.same_component(node, loss) {
                Kept::Keeps
            } else {
                self.record_kept(loss, channel, node)
            }
        };
        // ADR 0066: a write that gave back what a reduction took is a new
        // grant of those bits, reaching the record as a grant would.
        let record_at = self.record(node).body().created_at_ms;
        let restore_reaches = |giver: NodeId| {
            crate::scoped_space::judge::grant_before_ms(self.record(giver).body().created_at_ms)
                .is_none_or(|before| record_at > before)
        };
        let restored = |kept: Kept, giver: Option<NodeId>| match kept {
            Kept::Cuts if giver.is_some_and(restore_reaches) => Kept::Keeps,
            kept => kept,
        };
        let reaches = |id: RoomOperationId| self.lookup(id).is_some_and(restore_reaches);
        let (default, everyone_had, everyone_losses) = self.named_everyone(named, default);
        let mut had = everyone_had;
        for grant in &named.grants {
            if self.verdict(grant.node).is_effective() {
                had = had.union(match grant.role {
                    None => RoomPermissions::ALL_ASSIGNABLE,
                    Some(_) => self.version_mask(&grant.versions).1,
                });
            }
        }
        let mut access = Access::NONE;
        for (level, losses) in self.access_sources(node, incarnation, named, channel) {
            access.source(level, losses.into_iter().map(kept_by));
        }
        let lost = |access: Access| Standing {
            access: Access {
                had: access.had,
                ..Access::NONE
            },
            ..Standing::settled(None, Some(had), ScopedRejectReason::AfterDenialCutoff)
        };
        let mut sure = true;
        for denial in self.takers(author, incarnation) {
            match kept_by(denial) {
                Kept::Keeps => {}
                Kept::Missing => sure = false,
                Kept::Cuts => return lost(access),
            }
        }
        let mut kept_admin = false;
        let mut reach_admin = false;
        let (mut kept, mut reach) = (default, default);
        for (loss, bits, giver) in everyone_losses {
            match restored(kept_by(loss), giver) {
                Kept::Keeps => {}
                Kept::Missing => kept = kept.difference(bits),
                Kept::Cuts => {
                    kept = kept.difference(bits);
                    reach = reach.difference(bits);
                }
            }
        }
        for grant in &named.grants {
            if !self.verdict(grant.node).is_effective() {
                continue;
            }
            let (base, reductions) = match grant.role {
                None => (RoomPermissions::ALL_ASSIGNABLE, Vec::new()),
                Some(role) => (
                    self.version_mask(&grant.versions).0,
                    self.unseen_reductions(role, &grant.versions),
                ),
            };
            let (mut cut, mut missing) = (RoomPermissions::NONE, RoomPermissions::NONE);
            for (loss, bits, _, giver) in
                self.grant_losses(grant.node, grant.role, author, incarnation, reductions)
            {
                match restored(kept_by(loss), giver) {
                    Kept::Keeps => {}
                    Kept::Missing => missing = missing.union(bits),
                    Kept::Cuts => cut = cut.union(bits),
                }
            }
            if sure {
                kept = kept.union(base.difference(cut).difference(missing));
            }
            reach = reach.union(base.difference(cut));
            if grant.role.is_none() {
                kept_admin |=
                    sure && cut == RoomPermissions::NONE && missing == RoomPermissions::NONE;
                reach_admin |= cut == RoomPermissions::NONE;
            }
        }
        use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
        let verdict = |id| match self.lookup(id).map(kept_by).unwrap_or(Kept::Missing) {
            Kept::Keeps => crate::scoped_space::judge::RecordVerdict::Keeps,
            Kept::Missing => crate::scoped_space::judge::RecordVerdict::Missing,
            Kept::Cuts => crate::scoped_space::judge::RecordVerdict::Cuts,
        };
        // ADR 0061: as of the record, once per standing.
        let source = super::state::inherited_category_at(self, node, channel);
        let everyone = self.named_override_layer(channel, Target::Everyone, named, source);
        let (ak, ar, dk, dr) = everyone.at(&verdict, &reaches);
        if !kept_admin {
            kept = kept.difference(dk).union(ak);
        }
        if !reach_admin {
            reach = reach.difference(dr).union(ar);
        }
        had = had.union(everyone.had_allow);
        let (mut role_ak, mut role_ar, mut role_dk, mut role_dr) = (
            RoomPermissions::NONE,
            RoomPermissions::NONE,
            RoomPermissions::NONE,
            RoomPermissions::NONE,
        );
        for grant in &named.grants {
            let Some(role_id) = grant.role else { continue };
            let layer = self.named_override_layer(channel, Target::Role { role_id }, named, source);
            let (ak, ar, dk, dr) = layer.at(&verdict, &reaches);
            had = had.union(layer.had_allow);
            let losses = self.grant_losses(grant.node, grant.role, author, incarnation, Vec::new());
            let role_kept = losses
                .iter()
                .filter(|(_, _, reduction, _)| !*reduction)
                .all(|(loss, ..)| matches!(kept_by(*loss), Kept::Keeps));
            let role_reach = losses
                .iter()
                .filter(|(_, _, reduction, _)| !*reduction)
                .all(|(loss, ..)| !matches!(kept_by(*loss), Kept::Cuts));
            if role_kept {
                role_ak = role_ak.union(ak);
                role_dr = role_dr.union(dr);
            }
            if role_reach {
                role_ar = role_ar.union(ar);
                role_dk = role_dk.union(dk);
            }
        }
        if !kept_admin {
            kept = kept.difference(role_dk).union(role_ak);
        }
        if !reach_admin {
            reach = reach.difference(role_dr).union(role_ar);
        }
        let held = if sure {
            access
        } else {
            Access {
                kept: AccessLevel::None,
                ..access
            }
        };
        Standing {
            kept: sure.then_some(kept),
            reach: Some(reach),
            had: Some(had),
            lost: ScopedRejectReason::PermissionRevoked,
            access: held,
            owner: false,
            admin: false,
        }
    }

    /// A channel record's named sources of access, as (level, losses): an
    /// Admin appointment, a member grant naming its incarnation, a role grant
    /// for each named assignment of that role, and a grant to everyone.
    fn access_sources(
        &self,
        node: NodeId,
        incarnation: NodeId,
        named: &Named,
        channel: RoomChannelId,
    ) -> Vec<(AccessLevel, Vec<NodeId>)> {
        let author = self.record(node).author();
        let incarnation_id = self.record(incarnation).id();
        let mut sources = Vec::new();
        let losses_of = |grant: &NamedGrant| -> Vec<NodeId> {
            self.grant_losses(grant.node, grant.role, author, incarnation, Vec::new())
                .into_iter()
                .map(|(loss, ..)| loss)
                .collect()
        };
        for grant in &named.grants {
            if grant.role.is_none() && self.verdict(grant.node).is_effective() {
                sources.push((AccessLevel::Write, losses_of(grant)));
            }
        }
        for access in &named.access {
            if !self.verdict(*access).is_effective() {
                continue;
            }
            let Action::ChannelAccessGranted(action) = &self.record(*access).action else {
                continue;
            };
            let level = level_of(action.mode);
            let revocations = self.access_revocations(channel, *access);
            match action.grantee {
                RoomChannelAccessGrantee::Member {
                    account_id,
                    membership_operation_id,
                } => {
                    if account_id == author && membership_operation_id == incarnation_id {
                        sources.push((level, revocations));
                    }
                }
                RoomChannelAccessGrantee::Role { role_id } => {
                    for grant in &named.grants {
                        if grant.role != Some(role_id) || !self.verdict(grant.node).is_effective() {
                            continue;
                        }
                        let mut losses = revocations.clone();
                        losses.extend(losses_of(grant));
                        sources.push((level, losses));
                    }
                }
                RoomChannelAccessGrantee::Everyone => sources.push((level, revocations)),
            }
        }
        sources
    }

    fn require(
        &self,
        node: NodeId,
        needed: RoomPermissions,
        denied: ScopedRejectReason,
    ) -> Judged<GovernanceVerdict> {
        Ok(self.standing(node)?.verdict(needed, denied))
    }

    fn require_info(&self, node: NodeId, denied: ScopedRejectReason) -> Judged<GovernanceVerdict> {
        let standing = self.standing(node)?;
        let manage = standing.verdict(RoomPermissions::MANAGE_SPACE, denied);
        let info = standing.verdict(RoomPermissions::EDIT_INFO, denied);
        Ok(match (manage, info) {
            (GovernanceVerdict::Effective, _) | (_, GovernanceVerdict::Effective) => {
                GovernanceVerdict::Effective
            }
            (GovernanceVerdict::Held, _) | (_, GovernanceVerdict::Held) => GovernanceVerdict::Held,
            (effect @ GovernanceVerdict::NoEffect(_), _)
            | (_, effect @ GovernanceVerdict::NoEffect(_)) => effect,
            (denied, _) => denied,
        })
    }

    /// [`Ctx::require`] for a channel record, which needs access too.
    fn require_channel(
        &self,
        node: NodeId,
        needed: RoomPermissions,
        denied: ScopedRejectReason,
    ) -> Judged<GovernanceVerdict> {
        let standing = self.standing(node)?;
        Ok(both(
            standing.verdict(needed, denied),
            standing
                .access
                .verdict(AccessLevel::Read, ScopedRejectReason::ChannelAccessDenied),
        ))
    }

    /// [`Ctx::require_channel`] for an app pin: `install_app`, or
    /// `manage_space` implying it (plan slice S1).
    fn require_channel_install_app(
        &self,
        node: NodeId,
        denied: ScopedRejectReason,
    ) -> Judged<GovernanceVerdict> {
        let standing = self.standing(node)?;
        Ok(both(
            standing.verdict_install_app(denied),
            standing
                .access
                .verdict(AccessLevel::Read, ScopedRejectReason::ChannelAccessDenied),
        ))
    }

    /// `manage_roles`, then every bit of `bits` at the record.
    fn require_grant(&self, node: NodeId, bits: RoomPermissions) -> Judged<GovernanceVerdict> {
        let standing = self.standing(node)?;
        let verdict = standing.verdict(
            RoomPermissions::MANAGE_ROLES,
            ScopedRejectReason::RolePermissionDenied,
        );
        if verdict.is_effective() && !standing.holds(bits) {
            return Ok(no_effect(ScopedRejectReason::RoleGrantExceedsAuthor));
        }
        Ok(verdict)
    }

    /// How a named record's verdict carries over to a record resting on it.
    fn rests_on(&self, named: NodeId) -> Judged<()> {
        match self.verdict(named) {
            GovernanceVerdict::Effective => Ok(()),
            GovernanceVerdict::NoEffect(_) => {
                Err(no_effect(ScopedRejectReason::IneffectiveReference))
            }
            _ => Err(dependency()),
        }
    }

    /// Whether any member of `link`'s logical group has effect (ADR 0063 F3).
    fn link_effect(&self, link: NodeId) -> Judged<bool> {
        let mut pending = false;
        for member in self.link_group(link).iter().copied() {
            match self.verdict(member) {
                GovernanceVerdict::Effective => return Ok(true),
                GovernanceVerdict::NoEffect(_) => {}
                _ => pending = true,
            }
        }
        if pending {
            Err(dependency())
        } else {
            Ok(false)
        }
    }

    /// A record resting on the link `link` needs some member of its logical
    /// group to have effect.
    fn rests_on_link(&self, link: NodeId) -> Judged<()> {
        if self.link_effect(link)? {
            Ok(())
        } else {
            Err(no_effect(ScopedRejectReason::IneffectiveReference))
        }
    }

    // ---- Judgment -----------------------------------------------------

    /// What keeps a stored record from its kind's rule, if anything: it is
    /// not present, it is dated more than [`FUTURE_DATED_MS`] ahead of the
    /// clock, or a parent is neither admitted nor held.
    fn gate(&self, node: NodeId) -> Option<GovernanceVerdict> {
        let record = self.record(node);
        match &record.presence {
            Presence::Waiting(missing) => {
                return Some(GovernanceVerdict::Pending(GovernanceWait::Missing(
                    missing.clone(),
                )));
            }
            Presence::Refused(reason) => return Some(GovernanceVerdict::Reject(*reason)),
            Presence::Present => {}
        }
        if record.body().created_at_ms > self.now_ms.saturating_add(FUTURE_DATED_MS) {
            return Some(GovernanceVerdict::Pending(GovernanceWait::FutureDated));
        }
        // ADR 0062 R4: a record is never dated before a parent it names, beyond
        // the future-dated slack: a backdated record cannot name what came
        // after its claimed time.
        // The author's own previous operation is exempt (H4): a clock that
        // stepped back never wedges its own chain. A pruned parent's stub
        // keeps its time, so a device that pruned it judges alike.
        let floor = record.body().created_at_ms.saturating_add(FUTURE_DATED_MS);
        if record
            .body()
            .causal_parents
            .as_slice()
            .iter()
            .copied()
            .any(|parent| {
                let signed_at = match self.lookup(parent) {
                    Some(parent) => Some(self.record(parent).body().created_at_ms),
                    None => self.graph.stubs.get(&parent).map(|stub| stub.created_at_ms),
                };
                signed_at.is_some_and(|signed_at| signed_at > floor)
            })
        {
            return Some(reject(ScopedRejectReason::ClockBeforeParent));
        }
        // ADR 0066 section 7: a loss is never dated before its author's own
        // previous record on its chain, so it cannot reach back past what
        // that chain already signed. Honest authoring never does
        // (`governance_step` in hub-app).
        if subject::is_clock_bounded(&record.action)
            && let Some(previous) = record.body().previous_operation_id
            && let Some(signed_at) = match self.lookup(previous) {
                Some(previous) => Some(self.record(previous).body().created_at_ms),
                None => self
                    .graph
                    .stubs
                    .get(&previous)
                    .map(|stub| stub.created_at_ms),
            }
            && signed_at > record.body().created_at_ms
        {
            return Some(reject(ScopedRejectReason::ClockBeforeParent));
        }
        // ADR 0066 section 7 (review G2): nor before, beyond the slack, any
        // record it names -- the authority it relies on, the versions it
        // supersedes, what it read -- or the grant it removes, so a loss
        // reaches back at most to its author's appointment and to its
        // subject's grant. Never-brick SP-1: so is a channel creation, so it
        // reaches back at most to the authority it names and cannot be dated
        // out of the creation rate's window.
        if (subject::is_clock_bounded(&record.action)
            || matches!(record.action, Action::ChannelCreated(_)))
            && record
                .named()
                .into_iter()
                .chain(subject::action_references(&record.action))
                .any(|named| {
                    let signed_at = match self.lookup(named) {
                        Some(named) => Some(self.record(named).body().created_at_ms),
                        None => self.graph.stubs.get(&named).map(|stub| stub.created_at_ms),
                    };
                    signed_at.is_some_and(|signed_at| signed_at > floor)
                })
        {
            return Some(reject(ScopedRejectReason::ClockBeforeParent));
        }
        // Hostile audit of land/c2: nor is a channel creation dated, beyond
        // the slack, before the newest record of its author device's own Space
        // chain that its anchor holds -- as a loss is never dated before its
        // chain's previous record -- so a device whose chain stepped its clock
        // back cannot date a creation burst out of the rate's window while
        // standing on its current Space view.
        if matches!(record.action, Action::ChannelCreated(_))
            && self
                .graph
                .creation_floor
                .get(&node)
                .map(|(_, signed)| *signed)
                .or_else(|| self.graph.own_space_held(node).map(|(_, _, signed)| signed))
                .is_some_and(|signed_at| signed_at > floor)
        {
            return Some(reject(ScopedRejectReason::ClockBeforeParent));
        }
        // A held parent is stored, and its record in a channel may itself
        // be the one keeping it (erratum E4), so only a parent never admitted
        // makes a record wait.
        for parent in record.parents() {
            let settled = self.graph.stubs.contains_key(&parent);
            let admitted = settled
                || self.lookup(parent).is_some_and(|parent| {
                    let verdict = self.verdict(parent);
                    verdict.is_admitted() || *verdict == GovernanceVerdict::Held
                });
            if !admitted {
                return Some(dependency());
            }
        }
        None
    }

    /// Whether `rival`, a record racing another for one subject -- an
    /// acceptance or cancellation of the same invite --, takes part in that race: nothing judged before or
    /// after its kind's rule keeps it from effect ([`Ctx::gate`]). A rival
    /// that has no effect yet -- future dated, or waiting for a parent --
    /// decides no other record's verdict;
    /// once it may, the change to its own verdict judges the race again.
    /// None of this reads a verdict the race decides.
    fn races(&self, rival: NodeId) -> bool {
        self.gate(rival).is_none() && self.device_past(rival).is_none()
    }

    /// A stored record's verdict (see the parent module's documentation).
    pub(super) fn judge(&self, node: NodeId) -> GovernanceVerdict {
        self.judged.set(Some(node));
        let before = self.graph.nodes[node].verdict.clone();
        let verdict = self.judge_rule(node);
        // The caller writes this verdict next only when it differs: every
        // memo that read a subject this record writes may then be stale.
        if verdict != before {
            self.cuts.memo.record_changed(self.graph, node);
            self.cuts
                .memo
                .invalidate(self.graph, &Watch::Id(self.record(node).id()));
            for watch in self.graph.touched(node) {
                self.cuts.memo.invalidate(self.graph, &watch);
            }
        }
        verdict
    }

    fn judge_rule(&self, node: NodeId) -> GovernanceVerdict {
        if let Some(verdict) = self.gate(node) {
            return verdict;
        }
        let verdict = match self.rule(node) {
            Ok(verdict) | Err(verdict) => verdict,
        };
        let verdict = if verdict.is_effective() {
            self.device_past(node).unwrap_or(verdict)
        } else {
            verdict
        };
        // ADR 0066 section 7: a loss the owner voided takes nothing, and a purge or prune it
        // voided removes nothing (hostile audit GV-1); a voided guard, onboarding version or
        // device past fix holds and cuts nothing (GOV-01, GOV-02, GOV-10).
        let verdict = if verdict.is_effective()
            && subject::is_voidable(&self.record(node).action)
            && self.voided(node)
        {
            no_effect(ScopedRejectReason::LossVoided)
        } else {
            verdict
        };
        match self.cuts.suppressed(node) {
            Some(reason) if verdict.is_effective() => no_effect(reason),
            _ => verdict,
        }
    }

    /// Whether an effective void names the loss `node` (ADR 0066 section 7).
    fn voided(&self, node: NodeId) -> bool {
        self.bucket(Watch::LossVoids(self.record(node).id()))
            .iter()
            .any(|void| self.verdict(*void).is_effective())
    }

    /// ADR 0066 section 7: the owner's void of `loss`, a loss it may void.
    fn loss_voided(&self, node: NodeId, loss: RoomOperationId) -> Judged<GovernanceVerdict> {
        let Some(target) = self.lookup(loss) else {
            return Err(unresolved());
        };
        // Hostile audit GV-1: a void lives in its loss's own scope.
        if !subject::is_voidable(&self.record(target).action)
            || self.record(target).channel() != self.record(node).channel()
        {
            return Ok(reject(ScopedRejectReason::LossNotVoidable));
        }
        if !self.standing(node)?.owner {
            return Ok(self.not_owner(node, ScopedRejectReason::LossVoidNotOwner));
        }
        Ok(GovernanceVerdict::Effective)
    }

    /// ADR 0062 R3: a sibling's fix of a removed device's past. It needs no
    /// standing; one by the removed device itself is invalid.
    fn device_past_fixed(&self, node: NodeId) -> Judged<GovernanceVerdict> {
        if validate_device_past_fixed_context(&self.record(node).operation).is_err() {
            return Ok(reject(ScopedRejectReason::InvalidDevicePastFix));
        }
        // Space red team #2: a fix that already has `ROOM_DEVICE_PAST_FIXES_PER_DEVICE` fixes of
        // the same device in its causal past has no effect. An author device's own records are
        // causally ordered, so each author device adds at most that many, and a removed device
        // never authors: no member grows the state without bound. The fold applies the same
        // rule; the causal past of a present record never changes, so no arrival re-judges it.
        let Action::DevicePastFixed(fix) = &self.record(node).action else {
            return Ok(reject(ScopedRejectReason::InvalidDevicePastFix));
        };
        let subject =
            SubjectId::DevicePast(fix.subject_account_id, fix.device_id, fix.device_generation);
        let earlier = self
            .graph
            .bucket(Watch::Subject(subject))
            .iter()
            .filter(|other| {
                **other != node
                    && matches!(self.record(**other).action, Action::DevicePastFixed(_))
                    && validate_device_past_fixed_context(&self.record(**other).operation).is_ok()
                    && self.graph.reaches(node, **other)
            })
            .count();
        if earlier >= hub_core::limits::ROOM_DEVICE_PAST_FIXES_PER_DEVICE {
            return Ok(no_effect(ScopedRejectReason::DevicePastFixesFull));
        }
        Ok(GovernanceVerdict::Effective)
    }

    /// How the fixes of a removed author device's past judge a record that
    /// would otherwise be effective (ADR 0062 R3): `None` while no fix of its
    /// device has effect, or one keeps it. A fix keeps, in each scope, the
    /// top it names there and that top's predecessors on the device's own
    /// chain; a scope it names no top for keeps nothing (fail-closed). Only a
    /// device's first fixes count: one that had seen a fix of the same device
    /// by another author device keeps nothing new (C1), while one author's
    /// several fixes all count, so it can name more chains than one record
    /// holds (N1). A fix whose own author device is the subject of any validly
    /// bound fix -- a removed device -- has no effect (H1, N3). Never held.
    fn device_past(&self, node: NodeId) -> Option<GovernanceVerdict> {
        let record = self.record(node);
        let body = record.body();
        let cut = no_effect(ScopedRejectReason::DeviceRevoked);
        // A fix by a removed device never has effect, whatever it fixes; the
        // check stays first so a title record below it cannot shield it.
        if matches!(record.action, Action::DevicePastFixed(_)) {
            let author = SubjectId::DevicePast(
                body.author_account_id,
                body.author_device_id,
                body.author_device_generation,
            );
            let author_removed = self.subject(author).iter().any(|other| {
                *other != node
                    && validate_device_past_fixed_context(&self.record(*other).operation).is_ok()
            });
            return author_removed.then_some(cut);
        }
        let subject = SubjectId::DevicePast(
            body.author_account_id,
            body.author_device_id,
            body.author_device_generation,
        );
        let fixes: Vec<NodeId> = self
            .effective_of(subject)
            .filter(|fix| *fix != node && !self.cuts.same_component(node, *fix))
            .collect();
        if fixes.is_empty() {
            return None;
        }
        // ADR 0063 F7: a title record is its account's, root-signed
        // (admission refuses one without a valid signature), and it vouches
        // for its device chain below it: no removal takes either.
        if self.under_title_record(node) {
            return None;
        }
        let Ok(scope_id) = derive_room_scope_id(&body.scope) else {
            return Some(cut);
        };
        let author_of = |fix: NodeId| {
            let body = self.record(fix).body();
            (body.author_device_id, body.author_device_generation)
        };
        let kept = fixes
            .iter()
            .filter(|fix| {
                !fixes.iter().any(|other| {
                    other != *fix
                        && author_of(*other) != author_of(**fix)
                        && self.graph.reaches(**fix, *other)
                })
            })
            .any(|fix| {
                let Action::DevicePastFixed(action) = &self.record(*fix).action else {
                    return false;
                };
                action.top(scope_id).is_some_and(|top| {
                    top.operation_id == record.id() || self.on_chain_below(top.operation_id, node)
                })
            });
        (!kept).then_some(cut)
    }

    /// Whether `node` is a title record (ADR 0063 F7), or lies on its device
    /// chain below one in its own scope.
    fn under_title_record(&self, node: NodeId) -> bool {
        let is_title = |candidate: NodeId| {
            matches!(
                self.record(candidate).action,
                Action::OwnershipOffered(_)
                    | Action::OwnershipAccepted(_)
                    | Action::OwnershipOfferClosed(_)
            )
        };
        if is_title(node) {
            return true;
        }
        // Only its own device chain's title records (opus-governance M2):
        // an ownership record on another chain re-judges none of the
        // removed device's records.
        let record = self.record(node);
        let chain = self.graph.chains[record.chain].chain_ref;
        self.bucket(Watch::ChainTitles(chain))
            .iter()
            .any(|title| self.record(*title).seq() > record.seq() && self.below(*title, node))
    }

    /// Whether `node` lies on the device chain below the record `top`.
    fn on_chain_below(&self, top: RoomOperationId, node: NodeId) -> bool {
        self.lookup(top).is_some_and(|top| self.below(top, node))
    }

    /// Whether `node` is `top` or its ancestor on `top`'s own branch of
    /// their device chain, found by the jump table in O(log n) steps rather
    /// than a walk down every previous operation.
    fn below(&self, top: NodeId, node: NodeId) -> bool {
        let (top_record, record) = (self.record(top), self.record(node));
        top_record.chain == record.chain
            && top_record.seq() >= record.seq()
            && self.graph.ancestor(top, top_record.seq() - record.seq()) == Some(node)
    }

    /// Moderation pack: why `node`, a join (an invite, or an acceptance of
    /// one) through an invite (and link) minted under `generations`, has no
    /// effect, if it has none. The guard versions in force for it are those
    /// signed no later than its signed time plus the skew and those in its
    /// causal past ([`Ctx::guard_in_force`]): the latest of them has the
    /// Space in lockdown, or any of them names a later invite generation than
    /// one of `generations` (the generation never falls back: a version from
    /// a view that had not seen a raise keeps it). For an acceptance (a
    /// `joiner`), any other version -- signed
    /// after `node`'s claimed time and not seen by it -- that had not seen
    /// `node` either and refuses it by its own values (a lockdown, or a later
    /// generation) refuses it, so a join backdated under a lockdown gains
    /// nothing (as a lagging kick of an issuer voids a join it had not seen,
    /// owner decision 2026-11-20). Read from the guard's subject, so a guard
    /// arriving later judges the reader again; a causal walk only for a
    /// version signed after `node`'s claimed time.
    ///
    /// GOV-01: such an unseen refusal is taken back by a later effective
    /// version that had seen both the refusing version and `node` and does
    /// not refuse `node` by its own values ([`Ctx::guard_taken_back`]: the
    /// guard subject is latest-state, so a lift that saw the join ends a
    /// lagging lockdown's hold on it), and it never takes the join an open
    /// handover rests on (`joiner`, the accepting account; see
    /// [`Ctx::handover_shields`]). The owner may also void a guard.
    fn join_refused(
        &self,
        node: NodeId,
        joiner: Option<AccountId>,
        generations: &[u32],
    ) -> Option<ScopedRejectReason> {
        let subject =
            SubjectId::SpaceField(hub_core::room_scoped_governance::SpaceField::JoinGuard.code());
        let oldest = generations.iter().copied().min();
        let mut latest: Option<((u64, RoomOperationId), bool)> = None;
        let mut generation = 0_u32;
        let (mut unseen_lockdown, mut unseen_generation) = (false, false);
        for guard in self.effective_of(subject) {
            let record = self.record(guard);
            let Action::SpaceJoinGuardSet(set) = &record.action else {
                continue;
            };
            let created_at_ms = record.body().created_at_ms;
            if self.guard_in_force(node, guard) {
                generation = generation.max(set.invite_generation);
                let key = (created_at_ms, record.id());
                if latest.is_none_or(|(latest, _)| key > latest) {
                    latest = Some((key, set.lockdown));
                }
                continue;
            }
            let raises = oldest.is_some_and(|minted| minted < set.invite_generation);
            // GOV-01a: only a join (an acceptance) is refused by a guard it
            // had not seen; an invite is judged by the guards in force for
            // it, and its acceptance by both.
            let Some(account) = joiner else {
                continue;
            };
            if (set.lockdown && !unseen_lockdown || raises && !unseen_generation)
                && !self.graph.contains(self.graph.past_frontier(guard), node)
                && !self.guard_taken_back(node, guard, oldest)
                && !self.handover_shields(node, account, guard)
            {
                unseen_lockdown |= set.lockdown;
                unseen_generation |= raises;
            }
        }
        if latest.is_some_and(|(_, lockdown)| lockdown) {
            return Some(ScopedRejectReason::SpaceLockedDown);
        }
        if oldest.is_some_and(|minted| minted < generation) {
            return Some(ScopedRejectReason::InviteFromBeforeLockdown);
        }
        if unseen_lockdown {
            return Some(ScopedRejectReason::SpaceLockedDown);
        }
        unseen_generation.then_some(ScopedRejectReason::InviteFromBeforeLockdown)
    }

    /// GOV-06: the highest invite generation of the effective join guard
    /// versions in `node`'s causal past, 0 for none. A version may name at
    /// most one above it (the `app_pin_refusal` step rule), so no single
    /// record spends the generation and every later lockdown keeps a raise.
    /// It reads only guards in its own causal past, whose verdicts never
    /// depend on it, so the verdicts settle in causal order.
    fn guard_ceiling(&self, node: NodeId) -> u32 {
        let subject =
            SubjectId::SpaceField(hub_core::room_scoped_governance::SpaceField::JoinGuard.code());
        self.effective_of(subject)
            .filter(|guard| *guard != node && self.graph.reaches_memo(node, *guard))
            .filter_map(|guard| match &self.record(guard).action {
                Action::SpaceJoinGuardSet(set) => Some(set.invite_generation),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    /// GOV-01: whether a later effective join guard version had seen both
    /// `guard` -- one that had not seen `node` -- and `node`, and admits
    /// `node` by its own values (no lockdown, no generation above `oldest`,
    /// the lowest generation `node` was minted under). Such a version
    /// replaced `guard` for `node`: a guard that had seen a join never
    /// refuses it.
    fn guard_taken_back(&self, node: NodeId, guard: NodeId, oldest: Option<u32>) -> bool {
        let subject =
            SubjectId::SpaceField(hub_core::room_scoped_governance::SpaceField::JoinGuard.code());
        self.effective_of(subject).any(|later| {
            let Action::SpaceJoinGuardSet(set) = &self.record(later).action else {
                return false;
            };
            later != guard
                && !set.lockdown
                && oldest.is_none_or(|minted| minted >= set.invite_generation)
                && self.graph.contains(self.graph.past_frontier(later), guard)
                && self.graph.contains(self.graph.past_frontier(later), node)
        })
    }

    /// The invite generations a join through `invite`, a
    /// `TARGET_INVITE_CREATED`, rests on: the invite's own and, for an
    /// invite minted through a join link, the link's. Each claim stands up to
    /// the generation in force for its record ([`Ctx::generation_for`]): a
    /// claim beyond what any guard it could have seen had raised to does not
    /// survive a later raise.
    fn invite_generations(&self, invite: NodeId) -> Vec<u32> {
        let record = self.record(invite);
        let Action::TargetInviteCreated(action) = &record.action else {
            return Vec::new();
        };
        let mut generations = vec![self.claimed_generation(invite, action.ext.generation)];
        if let Some(link) = action.ext.link
            && let Some(node) = self.lookup(link)
            && let Action::JoinLinkCreated(created) = &self.record(node).action
        {
            generations.push(self.claimed_generation(node, created.ext.generation));
        }
        generations
    }

    /// `claimed`, the invite generation record `node` names, as far as it
    /// stands: no higher than [`Ctx::generation_for`] it. The causal walk is
    /// paid only for a claim above the generation in force by time alone.
    fn claimed_generation(&self, node: NodeId, claimed: Option<u32>) -> u32 {
        let claimed = claimed.unwrap_or(0);
        if claimed == 0 {
            return 0;
        }
        claimed.min(self.generation_for(node))
    }

    /// The invite generation in force for record `node`: the highest of every
    /// effective join guard in force for it ([`Ctx::guard_in_force`]), 0 for
    /// none. Read from the guard's subject, so a guard arriving later judges
    /// the reader again.
    pub(super) fn generation_for(&self, node: NodeId) -> u32 {
        let subject =
            SubjectId::SpaceField(hub_core::room_scoped_governance::SpaceField::JoinGuard.code());
        self.effective_of(subject)
            .filter_map(|guard| match &self.record(guard).action {
                Action::SpaceJoinGuardSet(set) if self.guard_in_force(node, guard) => {
                    Some(set.invite_generation)
                }
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    /// Whether the join guard version `guard` is in force for record `node`:
    /// signed no later than `node`'s signed time plus the skew, or in
    /// `node`'s causal past (graph structure, the same on every peer: an
    /// author whose clock runs behind the moderator's still saw the guard,
    /// and a record backdated under a guard cannot name what came after it).
    /// The walk runs only for a guard signed after `node`'s claimed time, and
    /// is memoised per guard ([`Graph::reaches_memo`]): a chain of backdated
    /// records walks each record above the guard once, never once per record.
    ///
    /// GOV-06: a version that had seen `node` is never in force for it,
    /// whatever its date: it came after `node`. Otherwise a guard raising the
    /// generation within the skew after an invite voided that invite, and
    /// with it the join its own author's standing rests on, and the two
    /// verdicts flipped each other without end.
    pub(super) fn guard_in_force(&self, node: NodeId, guard: NodeId) -> bool {
        let bound = self
            .record(node)
            .body()
            .created_at_ms
            .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
        if self.graph.reaches_memo(node, guard) {
            return true;
        }
        self.record(guard).body().created_at_ms <= bound
            && !self.graph.contains(self.graph.past_frontier(guard), node)
    }

    fn group_approval_required(&self, at: NodeId) -> bool {
        let Some(genesis) = self.genesis() else {
            return false;
        };
        let Action::SpaceCreated(created) = &self.record(genesis).action else {
            return false;
        };
        if created.genesis.space_kind != hub_core::room_scoped_control::SpaceKind::GROUP {
            return false;
        }
        let subject =
            SubjectId::SpaceField(hub_core::room_scoped_governance::SpaceField::JoinPolicy.code());
        let policies: Vec<_> = self
            .effective_of(subject)
            // Issuers do not write the policy subject. The cached causal
            // frontier selects their past; policy clocks order its writes.
            .filter(|node| {
                self.graph
                    .contains(self.graph.checkpoint_frontier(at), *node)
            })
            .filter_map(|node| match &self.record(node).action {
                Action::SpaceJoinPolicySet(set) => Some((node, set.policy)),
                _ => None,
            })
            .collect();
        let latest = |nodes: Vec<(NodeId, hub_core::room_scoped_control::RoomScopedJoinPolicy)>| {
            nodes
                .iter()
                .filter(|(node, _)| {
                    !nodes
                        .iter()
                        .any(|(other, _)| self.dominates(*other, subject, *node))
                })
                .max_by_key(|(node, _)| self.conflict_key(*node))
                .copied()
        };
        latest(policies).is_some_and(|(_, policy)| {
            policy == hub_core::room_scoped_control::RoomScopedJoinPolicy::APPROVAL
        })
    }
    fn require_group_approver(&self, node: NodeId, at: NodeId) -> Judged<GovernanceVerdict> {
        if !self.group_approval_required(node) {
            return Ok(GovernanceVerdict::Effective);
        }
        let standing = self.standing_at(node, at)?;
        Ok(if standing.owner || standing.admin {
            GovernanceVerdict::Effective
        } else {
            no_effect(ScopedRejectReason::GroupApprovalRequired)
        })
    }

    /// The kind's rule.
    fn rule(&self, node: NodeId) -> Judged<GovernanceVerdict> {
        let verdict = self.kind_rule(node)?;
        if verdict.is_effective() && self.widens_a_self_role(node) {
            return Ok(no_effect(ScopedRejectReason::OnboardingSelfRoleTooWide));
        }
        Ok(verdict)
    }

    /// Review M1 (land/c2): whether `node` is a channel or category override of a role the
    /// latest onboarding in its causal past offers, allowing more than
    /// [`hub_core::room_onboarding::ONBOARDING_SELF_ROLE_PERMISSIONS`]: such an override has no
    /// effect, so a self-assigned role never gains more than taking part. One check per
    /// override; an override within taking part reads nothing. Review MAJOR 2: only versions in
    /// the override's causal past count, never a concurrent one by its signed time, as
    /// [`Ctx::onboarding_set`] reads only the overrides in its own past: either arrival order
    /// gives one answer.
    fn widens_a_self_role(&self, node: NodeId) -> bool {
        let Some((
            hub_core::room_permission_controls::RoomPermissionOverrideTarget::Role { role_id },
            allow,
            _,
        )) = override_pair(&self.record(node).action)
        else {
            return false;
        };
        if hub_core::room_onboarding::ONBOARDING_SELF_ROLE_PERMISSIONS.contains(allow) {
            return false;
        }
        let subject =
            SubjectId::SpaceField(hub_core::room_scoped_governance::SpaceField::Onboarding.code());
        self.effective_of(subject)
            .filter(|version| {
                matches!(self.record(*version).action, Action::OnboardingSet(_))
                    && self.graph.reaches_memo(node, *version)
            })
            .max_by_key(|version| {
                let record = self.record(*version);
                (record.body().created_at_ms, record.id())
            })
            .is_some_and(|version| match &self.record(version).action {
                Action::OnboardingSet(set) => set.enabled && set.self_assignable(role_id),
                _ => false,
            })
    }

    fn kind_rule(&self, node: NodeId) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let record = self.record(node);
        // A GROUP Space's genesis restricts some kinds (`group_restriction`):
        // such a record by an author with standing has no effect.
        if !matches!(record.action, Action::SpaceCreated(_)) {
            let (genesis, _, _) = self.space()?;
            if let Action::SpaceCreated(created) = &self.record(genesis).action
                && let Some(restriction) = created
                    .genesis
                    .group_restriction(&record.operation, &record.action)
            {
                let authority =
                    self.require(node, RoomPermissions::NONE, Reason::RolePermissionDenied)?;
                return Ok(if authority.is_effective() {
                    no_effect(restriction.into())
                } else {
                    authority
                });
            }
        }
        match &record.action {
            Action::SpaceCreated(_) => self.space_created(node),
            Action::ChannelCreated(_) => self.channel_created(node),
            Action::TargetInviteCreated(invite) => {
                let verdict = self.require(
                    node,
                    RoomPermissions::INVITE,
                    Reason::InvitePermissionDenied,
                )?;
                if verdict.is_effective() {
                    let approval = self.require_group_approver(node, node)?;
                    if !approval.is_effective() {
                        return Ok(approval);
                    }
                }
                // Moderation pack: no invite works in a lockdown, nor one
                // minted under an older invite generation.
                if verdict.is_effective()
                    && let Some(reason) =
                        self.join_refused(node, None, &self.invite_generations(node))
                {
                    return Ok(no_effect(reason));
                }
                // Space onboarding: a held member invites nobody, as it
                // posts nothing.
                if verdict.is_effective() && self.onboarding_holds(node)? {
                    return Ok(no_effect(Reason::OnboardingPending));
                }
                match invite.ext.link {
                    Some(link) if verdict.is_effective() => self.link_admits(node, link),
                    _ => Ok(verdict),
                }
            }
            Action::JoinLinkCreated(_) => {
                let permission = self.require(
                    node,
                    RoomPermissions::INVITE,
                    Reason::InvitePermissionDenied,
                )?;
                if !permission.is_effective() {
                    return Ok(permission);
                }
                if self.onboarding_holds(node)? {
                    return Ok(no_effect(Reason::OnboardingPending));
                }
                self.require_group_approver(node, node)
            }
            Action::JoinLinkRevoked(revocation) => {
                self.link_revoked(node, revocation.link_operation_id)
            }
            Action::SpaceSoundAdded(_) => self.require(
                node,
                RoomPermissions::MANAGE_SOUNDS,
                Reason::SoundPermissionDenied,
            ),
            Action::SpaceSoundUpdated(update) => self.sound_changed(node, update.sound_id),
            Action::SpaceSoundRemoved(removal) => self.sound_changed(node, removal.sound_id),
            // "My sounds": who may change the pack decides whether members'
            // own sounds play beside it. 0.0.2 stores one by any member, so
            // a missing right takes its effect and never refuses it (see
            // "Records this build cannot apply" in the parent module).
            Action::SpacePersonalSoundsSet(_) => {
                let denied = Reason::SoundPermissionDenied;
                let verdict = self.require(node, RoomPermissions::MANAGE_SOUNDS, denied)?;
                if !matches!(verdict, GovernanceVerdict::Reject(_)) {
                    return Ok(verdict);
                }
                let member = self.require(node, RoomPermissions::NONE, denied)?;
                Ok(if member.is_effective() {
                    no_effect(denied)
                } else {
                    member
                })
            }
            Action::TargetInviteAccepted(acceptance) => {
                let verdict = self.invite_response(node, acceptance.invite_operation_id)?;
                if !verdict.is_effective() {
                    return Ok(verdict);
                }
                // Moderation pack: a join in a lockdown, or through an invite
                // minted before the latest one, has no effect.
                let generations = self
                    .lookup(acceptance.invite_operation_id)
                    .map(|invite| self.invite_generations(invite))
                    .unwrap_or_default();
                Ok(
                    match self.join_refused(node, Some(acceptance.target_account_id), &generations)
                    {
                        Some(reason) => no_effect(reason),
                        None => verdict,
                    },
                )
            }
            Action::TargetInviteCancelled(cancellation) => {
                self.invite_response(node, cancellation.invite_operation_id)
            }
            Action::ChannelAccessGranted(grant) => self.access_granted(node, grant.grantee),
            Action::ChannelAccessRevoked(revocation) => {
                self.access_revoked(node, revocation.grant_operation_id)
            }
            Action::ChannelKeyEpoch(announcement) => {
                self.audience_binding(node, announcement)?;
                self.epoch_announced(
                    node,
                    &announcement.epoch,
                    announcement.epoch.previous_epoch_id,
                )
            }
            Action::CategoryCreated(creation) => {
                self.category_created(node, derive_room_category_id(&creation.category).ok())
            }
            Action::CategoryUpdated(update) => {
                self.category_changed(node, SubjectId::Category(update.category_id), false)
            }
            Action::CategoryArchived(archive) => {
                self.category_changed(node, SubjectId::Category(archive.category_id), true)
            }
            Action::ChannelPlacementSet(_) => {
                self.channel_setting(node, Reason::ChannelPlacementPermissionDenied)
            }
            Action::SpaceAvatarSet(_) => {
                self.require_info(node, Reason::SpaceAvatarPermissionDenied)
            }
            Action::SpaceJoinPolicySet(_) => self.require(
                node,
                RoomPermissions::MANAGE_SPACE,
                Reason::SpaceJoinPolicyPermissionDenied,
            ),
            Action::SpaceInfrastructureSet(_) => self.require(
                node,
                RoomPermissions::MANAGE_SPACE,
                Reason::SpaceInfrastructurePermissionDenied,
            ),
            Action::SpaceHistoryPolicySet(_) => self.require(
                node,
                RoomPermissions::MANAGE_SPACE,
                Reason::SpaceHistoryPolicyPermissionDenied,
            ),
            Action::SpaceUpdated(update) => {
                // Shape lets an empty name through: it unnames a group. A Space keeps one.
                let genesis = self.genesis().ok_or_else(unresolved)?;
                let group = matches!(&self.record(genesis).action,
                    Action::SpaceCreated(created) if created.genesis.space_kind == hub_core::room_scoped_control::SpaceKind::GROUP);
                if !group
                    && update
                        .name
                        .as_ref()
                        .is_some_and(|name| name.as_str().is_empty())
                {
                    return Ok(reject(Reason::InvalidPayload));
                }
                if update.ext.giphy_rating.is_some() {
                    return self.require(
                        node,
                        RoomPermissions::MANAGE_SPACE,
                        Reason::SpaceUpdatePermissionDenied,
                    );
                }
                self.require_info(node, Reason::SpaceUpdatePermissionDenied)
            }
            Action::SpaceArchived(_) => {
                if !self.standing(node)?.owner {
                    return Ok(self.not_owner(node, Reason::SpaceArchiveNotOwner));
                }
                Ok(GovernanceVerdict::Effective)
            }
            Action::ChannelUpdated(_) => {
                self.channel_setting(node, Reason::ChannelUpdatePermissionDenied)
            }
            Action::ChannelArchived(_) => {
                self.channel_setting(node, Reason::ChannelArchivePermissionDenied)
            }
            Action::MessagePinned(pin) => self.pinned(node, pin.message_create_operation_id),
            Action::MessageUnpinned(unpin) => self.unpinned(node, unpin.pin_operation_id),
            Action::LossVoided(void) => self.loss_voided(node, void.loss_operation_id),
            // B1.3: a step of its author's own Space chain, which needs what a creation does.
            Action::CreationBucketOpened(_) => self.require(
                node,
                RoomPermissions::MANAGE_CHANNELS,
                ScopedRejectReason::ChannelCreatePermissionDenied,
            ),
            Action::Denial(denial) => self.denial(
                node,
                denial.kind,
                denial.subject_account_id,
                denial.grant_operation_id,
            ),
            Action::ObservedUnban(unban) => self.unban(
                node,
                unban.subject_account_id,
                unban.observed_ban_ids.as_slice(),
            ),
            Action::SpaceEveryonePermissionsSet(action) => {
                self.require_grant(node, action.permissions)
            }
            Action::ChannelPermissionOverrideSet(action) => {
                // A channel record names a Space role as an access grant to
                // a role does: a definition of this room it rests on. Its
                // causal past is the channel's, so it never dominates the
                // Space-scope definition; a deleted role matches nobody.
                if let hub_core::room_permission_controls::RoomPermissionOverrideTarget::Role {
                    role_id,
                } = action.target
                {
                    let definition = self.named_role(node, role_id)?;
                    self.rests_on(definition)?;
                }
                let standing = self.standing(node)?;
                let verdict = self.require_channel(
                    node,
                    RoomPermissions::MANAGE_ROLES,
                    Reason::RolePermissionDenied,
                )?;
                if !verdict.is_effective() {
                    return Ok(verdict);
                }
                // ADR 0061 (review G2): the author holds every bit it adds to
                // what applied for the target as the record stood -- read off
                // the versions in its past, never the ones it names -- so a
                // copy of that layer needs nothing.
                let channel = self.record(node).channel();
                let applying =
                    channel.map_or((RoomPermissions::NONE, RoomPermissions::NONE), |channel| {
                        let source = super::state::inherited_category_at(self, node, channel);
                        self.as_of_layer(
                            node,
                            channel,
                            override_subject(channel, action.target, source),
                        )
                    });
                let added = action
                    .allow
                    .difference(applying.0)
                    .union(action.deny.difference(applying.1));
                if !standing.holds(added) {
                    return Ok(no_effect(Reason::RoleGrantExceedsAuthor));
                }
                Ok(GovernanceVerdict::Effective)
            }
            Action::CategoryPermissionOverrideSet(action) => {
                // ADR 0061: Space-wide, so the author's Space standing must
                // hold every bit it names, as for a role.
                if let hub_core::room_permission_controls::RoomPermissionOverrideTarget::Role {
                    role_id,
                } = action.target
                {
                    self.role_standing(node, role_id)?;
                }
                let created = self
                    .effective_of(SubjectId::Category(action.category_id))
                    .any(|other| matches!(self.record(other).action, Action::CategoryCreated(_)));
                if !created {
                    return Err(unresolved());
                }
                let standing = self.standing(node)?;
                let verdict =
                    standing.verdict(RoomPermissions::MANAGE_ROLES, Reason::RolePermissionDenied);
                if !verdict.is_effective() {
                    return Ok(verdict);
                }
                if !standing.holds(action.allow.union(action.deny)) {
                    return Ok(no_effect(Reason::RoleGrantExceedsAuthor));
                }
                Ok(GovernanceVerdict::Effective)
            }
            Action::ChannelPermissionSyncSet(sync) => {
                let Some(channel) = self.record(node).channel() else {
                    return Ok(reject(Reason::InvalidPayload));
                };
                self.channel_exists(channel)?;
                // ADR 0061: a sync names a category that was created; a
                // bogus one waits and never applies.
                if let Some(category) = sync.category_id
                    && !self
                        .effective_of(SubjectId::Category(category))
                        .any(|other| {
                            matches!(self.record(other).action, Action::CategoryCreated(_))
                        })
                {
                    return Err(unresolved());
                }
                let standing = self.standing(node)?;
                let verdict = self.require_channel(
                    node,
                    RoomPermissions::MANAGE_ROLES,
                    Reason::RolePermissionDenied,
                )?;
                if !verdict.is_effective() {
                    return Ok(verdict);
                }
                // ADR 0061 (review G1/G2/H1): the author holds every bit the
                // switch newly allows, over every target either layer has a
                // version for (read from the buckets, never from names),
                // both layers taken as the sync stood: the versions in its
                // past and under its anchor, newer ones it had not seen as
                // losses.
                let current = super::state::inherited_category_at(self, node, channel);
                let bucket = |source: Option<RoomCategoryId>| match source {
                    Some(category) => Watch::CategoryOverridesOf(category),
                    None => Watch::OverridesOf(channel),
                };
                let mut targets = self.layer_targets(bucket(sync.category_id));
                targets.extend(self.layer_targets(bucket(current)));
                targets.extend(self.layer_targets(Watch::OverridesOf(channel)));
                let added = targets
                    .into_iter()
                    .fold(RoomPermissions::NONE, |bits, target| {
                        let before = self
                            .as_of_layer(node, channel, override_subject(channel, target, current))
                            .0;
                        // Review H1: the layer it switches to as the sync
                        // stood too, so a later edit never voids it.
                        let after = self
                            .as_of_layer(
                                node,
                                channel,
                                override_subject(channel, target, sync.category_id),
                            )
                            .0;
                        bits.union(after.difference(before))
                    });
                if !standing.holds(added) {
                    return Ok(no_effect(Reason::RoleGrantExceedsAuthor));
                }
                Ok(GovernanceVerdict::Effective)
            }
            Action::RoleDefined(definition) => self.require_grant(node, definition.permissions),
            Action::RoleUpdated(update) => {
                self.role_updated(node, update.role_id, update.permissions)
            }
            // Hostile audit GV-2: removing a role needs every bit it carries, as granting it does.
            Action::RoleDeleted(deletion) => {
                self.role_standing(node, deletion.role_id)?;
                self.require_grant(node, self.mask_at(node, deletion.role_id))
            }
            Action::RoleAssigned(assignment) => self.role_assigned(
                node,
                assignment.role_id,
                assignment.subject_account_id,
                assignment.subject_membership_operation_id,
            ),
            Action::RoleUnassigned(unassignment) => {
                self.role_unassigned(node, unassignment.assignment_operation_id)
            }
            Action::AdminAppointed(appointment) => self.admin_appointed(
                node,
                appointment.subject_account_id,
                appointment.subject_membership_operation_id,
            ),
            Action::AdminRemoved(removal) => {
                self.admin_removed(node, removal.appointment_operation_id)
            }
            Action::OwnershipOffered(_) => self.ownership_offered(node),
            Action::OwnershipAccepted(_) => self.ownership_accepted(node),
            Action::OwnershipOfferClosed(_) => Ok(self.ownership_offer_closed(node)),
            Action::WordFilterSet(_)
            | Action::WordFilterEntriesSet(_)
            | Action::AutoModSet(_)
            | Action::AutoModLinkDomainsSet(_) => self.require(
                node,
                RoomPermissions::MODERATE_MESSAGES,
                Reason::WordFilterPermissionDenied,
            ),
            Action::MessageApproved(_) => self.message_approved(node),
            Action::MemberPurged(purge) => self.purged(node, purge.subject_account_id),
            Action::DevicePastFixed(_) => self.device_past_fixed(node),
            Action::ContentPruned(_) => self.pruned(node),
            Action::ChannelSlowModeSet(_) => {
                self.channel_setting(node, Reason::SlowModePermissionDenied)
            }
            Action::ChannelAppSet(_) => self.channel_install_app(node),
            Action::ThreadCreated(_) => {
                let verdict = self.channel_action(
                    node,
                    RoomPermissions::CREATE_THREADS,
                    Reason::ThreadPermissionDenied,
                )?;
                Ok(self.unless_timed_out(node, verdict))
            }
            Action::ThreadUpdated(update) => self.thread_updated(node, update),
            Action::ForumTagsSet(_) => self.forum_tags_set(node),
            Action::NewMemberWaitSet(_) => self.require(
                node,
                RoomPermissions::MANAGE_SPACE,
                Reason::NewMemberWaitPermissionDenied,
            ),
            Action::MemberTimedOut(timeout) => self.timed_out(node, timeout),
            Action::SpaceJoinGuardSet(set) => {
                let verdict = self.require(
                    node,
                    RoomPermissions::MANAGE_SPACE,
                    Reason::JoinGuardPermissionDenied,
                )?;
                if verdict.is_effective()
                    && set.invite_generation > self.guard_ceiling(node).saturating_add(1)
                {
                    return Ok(no_effect(Reason::JoinGuardGenerationJump));
                }
                Ok(verdict)
            }
            Action::OnboardingSet(set) => self.onboarding_set(node, set),
            Action::OnboardingAccepted(accepted) => self.onboarding_accepted(
                node,
                accepted.membership_operation_id,
                accepted.accepted_version,
            ),
            Action::GovernanceCheckpoint(checkpoint) => {
                self.governance_checkpoint(node, checkpoint)
            }
            Action::Unknown(_) => {
                // Owner decision 2026-11-29 (never-brick SP-3): a record this
                // build cannot apply, critical or not, only lacks effect
                // itself. It changes no other record's verdict and never
                // stops a device from signing.
                let verdict =
                    self.require(node, RoomPermissions::NONE, Reason::UnknownToThisBuild)?;
                Ok(if verdict.is_effective() {
                    no_effect(Reason::UnknownToThisBuild)
                } else {
                    verdict
                })
            }
        }
    }

    // ---- Kinds --------------------------------------------------------

    fn space_created(&self, node: NodeId) -> Judged<GovernanceVerdict> {
        let record = self.record(node);
        if validate_space_created_context(&record.operation).is_err() {
            return Ok(reject(ScopedRejectReason::InvalidSpaceCreatedContext));
        }
        let earlier = self.subject(SubjectId::Space).iter().any(|other| {
            let other = self.record(*other);
            other.id() < record.id() && validate_space_created_context(&other.operation).is_ok()
        });
        if earlier {
            return Ok(reject(ScopedRejectReason::DuplicateSpaceGenesis));
        }
        Ok(GovernanceVerdict::Effective)
    }

    /// Whether a record creating what `node` creates -- a channel, a
    /// category, a key epoch, named by an id any member may copy -- comes
    /// first and stands: one of `rivals` that `creates`, with a lower id,
    /// effective or held. A rival that cannot have effect -- dated ahead,
    /// waiting, signed without the right to create, or by a lost device --
    /// never displaces a creation; once it may, the change to its verdict
    /// judges `node` again. Only lower ids are read, so no two creations
    /// read each other's verdicts and every device reaches the same one.
    fn created_before(
        &self,
        node: NodeId,
        rivals: &[NodeId],
        creates: impl Fn(&Action) -> bool,
    ) -> bool {
        let id = self.record(node).id();
        rivals.iter().any(|rival| {
            let record = self.record(*rival);
            record.id() < id
                && creates(&record.action)
                && matches!(
                    self.verdict(*rival),
                    GovernanceVerdict::Effective | GovernanceVerdict::Held
                )
        })
    }

    fn channel_created(&self, node: NodeId) -> Judged<GovernanceVerdict> {
        let record = self.record(node);
        let body = record.body();
        let first = body.author_seq == 1
            && body.previous_operation_id.is_none()
            && body.causal_parents.is_empty();
        if validate_channel_created_context(&record.operation).is_err() || !first {
            return Ok(reject(ScopedRejectReason::InvalidChannelCreatedContext));
        }
        let Some(channel) = record.channel() else {
            return Ok(reject(ScopedRejectReason::InvalidChannelCreatedContext));
        };
        let earlier =
            self.created_before(node, self.subject(SubjectId::Channel(channel)), |action| {
                matches!(action, Action::ChannelCreated(_))
            });
        if earlier {
            return Ok(reject(ScopedRejectReason::ChannelAlreadyExists));
        }
        let created = self.require(
            node,
            RoomPermissions::MANAGE_CHANNELS,
            ScopedRejectReason::ChannelCreatePermissionDenied,
        )?;
        // Never-brick SP-1: a creation whose author device signed
        // `ROOM_CHANNEL_CREATION_BURST` other creations, earlier by (signed time, id), less than
        // `ROOM_CHANNEL_CREATION_WINDOW_MS` before it has no effect: a rate on signed time,
        // never a lifetime count, so time frees it. A channel is the first record of its own
        // scope, so no chain orders a device's creations; only that same device dating new
        // creations back could reach an earlier one of its own, which its `manage_channels`
        // could archive anyway. Every creation present counts, whatever its verdict, so a rank
        // reads at most a burst of entries, and only the next burst's worth is woken when one
        // arrives or leaves (`Watch::CreationRank`). The fold counts the same set.
        if created == GovernanceVerdict::Effective {
            let chain = &self.graph.chains[record.chain];
            self.read(Watch::CreationRank(record.id()));
            let burst_start = self
                .graph
                .channel_creations
                .get(&(chain.account, chain.device, chain.generation))
                .and_then(|creations| {
                    creations
                        .range(..(record.body().created_at_ms, record.id()))
                        .rev()
                        .nth(hub_core::limits::ROOM_CHANNEL_CREATION_BURST - 1)
                        .map(|(signed, _)| *signed)
                });
            if burst_start.is_some_and(|signed| {
                record.body().created_at_ms.saturating_sub(signed)
                    < hub_core::limits::ROOM_CHANNEL_CREATION_WINDOW_MS
            }) {
                return Ok(no_effect(ScopedRejectReason::ChannelCreationRate));
            }
            // Hostile audit review of land/c2 (B1.3): at most a burst of creations of one
            // bucket -- the device and the highest record of its own Space chain its anchor
            // holds that has effect -- by (signed time, id) have effect, so a spread dated back
            // over one old anchor gains no more than a burst; an honest device opens a new
            // bucket with an effective `CREATION_BUCKET_OPENED` record first, while one a loss
            // stripped opens none (re-review). The Space's owner is never bucketed. Read under
            // the same rank watch and each own record's verdict; the fold has no anchors and
            // counts the signed-time rate only.
            if self.owner() != Some(chain.account)
                && let Some((account, device, generation, held)) =
                    self.graph.creation_bucket.get(&node).copied()
            {
                let range = match self.graph.creation_floor.get(&node) {
                    Some((own_chain, _)) => self
                        .graph
                        .effective_bucket(*own_chain, held, |own| self.verdict(own).is_effective()),
                    None => (0, u64::MAX),
                };
                let own = (record.body().created_at_ms, record.id());
                let mut earlier = 0;
                for creations in self
                    .graph
                    .creations_in((account, device, generation), range)
                {
                    earlier += creations
                        .range(..own)
                        .take(hub_core::limits::ROOM_CHANNEL_CREATION_BURST - earlier)
                        .count();
                    if earlier >= hub_core::limits::ROOM_CHANNEL_CREATION_BURST {
                        return Ok(no_effect(ScopedRejectReason::ChannelCreationRate));
                    }
                }
            }
        }
        let marks_expressions = matches!(
            &record.action,
            Action::ChannelCreated(action) if crate::scoped_space::marks_expressions_channel(action)
        );
        if !marks_expressions || created != GovernanceVerdict::Effective {
            return Ok(created);
        }
        // Review M2: the expressions channel also takes manage_expressions.
        // Which marked channel holds the pack is the reader's choice over the
        // live state (a live text channel every member reads, the lowest
        // channel id), since later grants and archives decide that.
        self.require(
            node,
            RoomPermissions::MANAGE_EXPRESSIONS,
            ScopedRejectReason::ExpressionsChannelCreatePermissionDenied,
        )
    }

    /// The shape checks of
    /// [`hub_core::room_scoped_control::validate_target_invite_acceptance_context`]
    /// read from the decoded records already in the graph, rather than decoding
    /// both bodies on every re-judgment (the A3 measurement's
    /// `TargetInviteAccepted` cost).
    pub(super) fn acceptance_context(&self, node: NodeId, invite: NodeId) -> bool {
        let acceptance = self.record(node);
        let Action::TargetInviteAccepted(accepted) = &acceptance.action else {
            return false;
        };
        let invitation = self.record(invite);
        let Action::TargetInviteCreated(created) = &invitation.action else {
            return false;
        };
        let request = &accepted.request.unsigned;
        let accepted_body = &acceptance.operation.unsigned.id_body;
        let invitation_body = &invitation.operation.unsigned.id_body;
        invitation_body.scope.room_id == request.room_id
            && accepted_body.scope.room_id == request.room_id
            && invitation.id() == request.invite_operation_id
            && accepted.invite_operation_id == invitation.id()
            && accepted.target_account_id == created.target_account_id
            && accepted.target_account_id == request.requester_account_id
            && accepted_body.created_at_ms >= invitation_body.created_at_ms
            && accepted_body.created_at_ms < created.expires_at_ms
    }

    /// An acceptance on its own (today's `authorize_target_invite_accepted`
    /// and `join_standing`), weighing no other record of its invite: its
    /// author is the invite's target, the invite has effect, the join
    /// request binds to it, the join stands against its account's denials,
    /// and (plan slice S39) the invite's issuer still holds `invite` through
    /// what the invite names, judged at the acceptance: a loss that took it
    /// in the acceptance's causal past (see [`Ctx::takes_at`]) leaves the
    /// acceptance without effect.
    fn acceptance_alone(&self, node: NodeId, invite: NodeId) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let record = self.record(node);
        let Action::TargetInviteAccepted(action) = &record.action else {
            return Ok(reject(Reason::InvalidTargetInviteContext));
        };
        if record.author() != action.target_account_id {
            return Ok(reject(Reason::InvalidTargetInviteContext));
        }
        let context = self.acceptance_context(node, invite);
        #[cfg(test)]
        if rule_memo_cross_check() {
            let oracle = validate_target_invite_acceptance_context(
                &self.record(invite).operation,
                &record.operation,
            )
            .is_ok();
            assert_eq!(context, oracle, "acceptance context reading");
        }
        match self.verdict(invite) {
            GovernanceVerdict::Effective => {}
            // An invite a loss of its issuer took is judged at the acceptance
            // below, where that loss counts only in the acceptance's causal
            // past: a lagging loss voids the invite and no join past it (ADR
            // 0055 decision 92 as amended 2026-11-12, adversarial review G2).
            GovernanceVerdict::NoEffect(Reason::AfterDenialCutoff | Reason::PermissionRevoked)
                if context => {}
            GovernanceVerdict::NoEffect(_) if context => {
                return Ok(no_effect(Reason::IneffectiveReference));
            }
            GovernanceVerdict::NoEffect(_) => {
                return Ok(reject(Reason::InvalidTargetInviteContext));
            }
            _ => return Err(dependency()),
        }
        if !context {
            return Ok(reject(Reason::InvalidTargetInviteContext));
        }
        self.join_standing(node, action.target_account_id, invite)?;
        if self.live_incarnation_in_past(node, action.target_account_id) {
            return Ok(no_effect(Reason::TargetAlreadyMember));
        }
        let approval = self.require_group_approver(invite, node)?;
        if !approval.is_effective() {
            return Ok(approval);
        }
        if self.issuer_removed_unseen(invite, node)
            || !self
                .standing_at(invite, node)?
                .holds(RoomPermissions::INVITE)
        {
            return Ok(no_effect(Reason::InviteIssuerLostRight));
        }
        Ok(GovernanceVerdict::Effective)
    }

    /// The incarnation `invite`'s author issued it under (a join link's
    /// creator, the link): the one its
    /// authority names first, or the membership under the ownership it names
    /// there (the genesis for a founder). `None` when it names neither.
    fn issued_under(&self, invite: NodeId) -> Option<NodeId> {
        let record = self.record(invite);
        let author = record.author();
        let named = self.lookup(*record.header.authority.as_slice().first()?)?;
        match ownership_of(self.graph, named) {
            Some((owner, membership)) if owner == author => self.lookup(membership),
            _ if self.is_acceptance_of(named, author) => Some(named),
            _ => None,
        }
    }

    /// Whether a kick or ban of `invite`'s issuer that ends the incarnation
    /// the invite was issued under had not seen the acceptance `acceptance`
    /// (owner decision 2026-11-20); for a join link, its creator and an
    /// invite minted through it: a removed member's earlier invites stop
    /// working, whatever the acceptance names or however it is dated, so an
    /// accomplice account never joins through them after the removal. A join
    /// the removal had seen keeps its effect, and a leave ends no invite.
    /// Read from the present records alone, so every peer holding them gives
    /// the same answer.
    fn issuer_removed_unseen(&self, invite: NodeId, acceptance: NodeId) -> bool {
        let issuer = self.record(invite).author();
        let denials = self.denials_of(issuer);
        if denials.is_empty() {
            return false;
        }
        let Some(incarnation) = self.issued_under(invite) else {
            return false;
        };
        denials.into_iter().any(|denial| {
            matches!(
                &self.record(denial).action,
                Action::Denial(removal)
                    if removal.kind == RoomScopedDenialKind::GRANT_REVOKED
                        || removal.kind == RoomScopedDenialKind::ACCOUNT_BANNED
            ) && !self.frontier_contains(denial, acceptance)
                && self.ends_effective(denial, incarnation)
        })
    }

    /// The join link `link_id` a link invite names (6e E1): a link of this
    /// room its record had seen, with effect. `Err` carries the verdict when
    /// it is none.
    fn named_link(&self, node: NodeId, link_id: RoomOperationId) -> Judged<NodeId> {
        let link = self.lookup(link_id).ok_or_else(|| missing(link_id))?;
        if !matches!(self.record(link).action, Action::JoinLinkCreated(_))
            || !self.dominates(node, SubjectId::JoinLink(link_id), link)
        {
            return Err(reject(ScopedRejectReason::InvalidJoinLinkContext));
        }
        self.rests_on(link)?;
        Ok(link)
    }

    /// Whether the join link `link_id` admits the invite `node` minted
    /// through it (6e E1), judged by the invite's own signed time and what it
    /// had seen, never a clock: the link is effective and the invite had seen
    /// it, signed before its expiry, had seen no revocation of it with effect
    /// and fewer than its use limit of other invites through it with effect,
    /// and the link's creator still held `invite` through what the link names
    /// at the invite (see [`Ctx::takes_at`]). A revocation or use the invite
    /// had not seen -- a concurrent one -- never takes its effect, so an
    /// admitted member is never demoted and concurrent mints may overshoot a
    /// limit by as many as there are devices minting.
    fn link_admits(&self, node: NodeId, link_id: RoomOperationId) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let link = self.named_link(node, link_id)?;
        let Action::JoinLinkCreated(created) = &self.record(link).action else {
            return Ok(reject(Reason::InvalidJoinLinkContext));
        };
        if created.ext.mirror_role.is_some() {
            return Ok(no_effect(Reason::MirrorRoleUnsupported));
        }
        let signed_at = self.record(node).body().created_at_ms;
        if created
            .expires_at_ms
            .is_some_and(|expires_at_ms| signed_at >= expires_at_ms)
        {
            return Ok(no_effect(Reason::JoinLinkExpired));
        }
        let subject = SubjectId::JoinLink(link_id);
        // Once the uses reach the limit only a revocation can change the
        // reason, so no further invite is asked whether this one had seen it
        // (deep audit 2026-11-12, H2).
        let max_uses = created.max_uses.map(usize::from);
        let mut uses = 0_usize;
        for other in self.subject(subject).iter().copied() {
            let revocation = match &self.record(other).action {
                Action::JoinLinkRevoked(_) => true,
                Action::TargetInviteCreated(_) => false,
                _ => continue,
            };
            let used_up = max_uses.is_some_and(|max_uses| uses >= max_uses);
            if other == node || (used_up && !revocation) || !self.dominates(node, subject, other) {
                continue;
            }
            match self.verdict(other) {
                GovernanceVerdict::Effective => {}
                verdict if verdict.is_admitted() => continue,
                _ => return Err(dependency()),
            }
            if revocation {
                return Ok(no_effect(Reason::JoinLinkRevoked));
            }
            uses += 1;
        }
        if max_uses.is_some_and(|max_uses| uses >= max_uses) {
            return Ok(no_effect(Reason::JoinLinkUsedUp));
        }
        if self.issuer_removed_unseen(link, node)
            || !self.standing_at(link, node)?.holds(RoomPermissions::INVITE)
        {
            return Ok(no_effect(Reason::JoinLinkCreatorLostRight));
        }
        Ok(GovernanceVerdict::Effective)
    }

    /// A join link's revocation (6e E1): it had seen the link, which has
    /// effect, and its author is the link's creator, as a member, or holds
    /// `invite`.
    fn link_revoked(&self, node: NodeId, link_id: RoomOperationId) -> Judged<GovernanceVerdict> {
        let link = self.lookup(link_id).ok_or_else(|| missing(link_id))?;
        if !matches!(self.record(link).action, Action::JoinLinkCreated(_))
            || !self.dominates(node, SubjectId::JoinLink(link_id), link)
        {
            return Ok(reject(ScopedRejectReason::InvalidJoinLinkContext));
        }
        if *self.verdict(link)
            != GovernanceVerdict::NoEffect(ScopedRejectReason::GroupApprovalRequired)
        {
            self.rests_on(link)?;
        }
        let group = self.genesis().is_some_and(|genesis| {
            matches!(&self.record(genesis).action,Action::SpaceCreated(created)
                if created.genesis.space_kind==hub_core::room_scoped_control::SpaceKind::GROUP)
        });
        let withdrawing_own_pending = self.record(link).author() == self.record(node).author()
            && *self.verdict(link)
                == GovernanceVerdict::NoEffect(ScopedRejectReason::GroupApprovalRequired);
        if group && !withdrawing_own_pending {
            let standing = self.standing_at(node, node)?;
            if !standing.owner && !standing.admin {
                return Ok(no_effect(ScopedRejectReason::InvitePermissionDenied));
            }
        }
        let needed = if self.record(link).author() == self.record(node).author() {
            RoomPermissions::NONE
        } else {
            RoomPermissions::INVITE
        };
        self.require(node, needed, ScopedRejectReason::InvitePermissionDenied)
    }

    /// A sound's update or removal (soundboard design 2.3): it had seen the
    /// sound's add, which has effect, its author holds `manage_sounds`, and
    /// it had seen no removal of the sound, which is terminal. A removal
    /// concurrent with it leaves it standing; the sound is gone either way,
    /// as a role is after a concurrent deletion.
    fn sound_changed(&self, node: NodeId, sound_id: RoomOperationId) -> Judged<GovernanceVerdict> {
        let add = self.lookup(sound_id).ok_or_else(|| missing(sound_id))?;
        let subject = SubjectId::Sound(sound_id);
        if !matches!(self.record(add).action, Action::SpaceSoundAdded(_))
            || !self.dominates(node, subject, add)
        {
            return Ok(reject(ScopedRejectReason::UnknownSound));
        }
        self.rests_on(add)?;
        let verdict = self.require(
            node,
            RoomPermissions::MANAGE_SOUNDS,
            ScopedRejectReason::SoundPermissionDenied,
        )?;
        if !verdict.is_effective() {
            return Ok(verdict);
        }
        // Only removals `node` had seen weigh, so a record that had seen
        // `node` never judges it again (round 9).
        let follows_removal = self
            .bucket_unseen(Watch::Subject(subject), node, Unseen::SeenOn(subject))
            .iter()
            .copied()
            .filter(|removal| {
                let record = self.record(*removal);
                record.verdict.is_effective()
                    && matches!(record.action, Action::SpaceSoundRemoved(_))
            })
            .any(|removal| self.dominates(node, subject, removal));
        if follows_removal {
            return Ok(no_effect(ScopedRejectReason::SoundRemoved));
        }
        Ok(GovernanceVerdict::Effective)
    }

    /// Whether a join stands against the denials of its account (today's
    /// `join_standing`): one a denial's frontier holds stands and the denial
    /// ends it. One that had seen a denial stands only through an invite
    /// whose read of the account's membership had seen it too, and for a ban
    /// an unban of it, so no invite from before a kick, ban or leave revives.
    /// One concurrent with a denial -- neither had seen the other -- stands,
    /// and the denial takes it from then on (see [`Ctx::takers`]): a denial
    /// never voids a join after the fact, nor what rests on it (security
    /// hunt 2026-11-12, #2).
    fn join_standing(&self, node: NodeId, account: AccountId, invite: NodeId) -> Judged<()> {
        let subject = SubjectId::Member(account);
        let (mut stale, mut banned) = (false, false);
        // Round 9: the first test skips every denial whose frontier holds
        // `node` before anything else reads it, so a change to one never
        // judges `node` again.
        self.read_unseen(
            Watch::Subject(subject),
            node,
            Unseen::DenialsOutsideFrontier,
        );
        let weighed = self.denials_a_join_weighs(account, invite);
        // The oracle reads the denials off the graph, not through this
        // context: a whole read here would void the unseen-only read above.
        #[cfg(test)]
        if rule_memo_cross_check() {
            for denial in effective_denials(self.graph, account) {
                assert!(
                    weighed.contains(&denial)
                        || (!self.is_ban(denial) && self.dominates(invite, subject, denial)),
                    "a join left out a denial it weighs: {denial}"
                );
            }
        }
        for denial in weighed {
            if self.frontier_contains(denial, node) || self.handover_shields(node, account, denial)
            {
                continue;
            }
            if !self.dominates(invite, subject, denial) {
                stale |= self.dominates(node, subject, denial);
                continue;
            }
            if self.is_ban(denial) {
                let denial_id = self.record(denial).id();
                let unbanned = self.effective_of(subject).any(|unban| {
                    matches!(
                        &self.record(unban).action,
                        Action::ObservedUnban(action)
                            if action.observed_ban_ids.as_slice().contains(&denial_id)
                    ) && self.dominates(invite, subject, unban)
                });
                banned |= !unbanned;
            }
        }
        // Every denial is weighed before a reason is chosen, the ban first,
        // so the reason never depends on the order denials are read in.
        if banned {
            return Err(no_effect(ScopedRejectReason::BannedAccountJoin));
        }
        if stale {
            return Err(no_effect(ScopedRejectReason::StaleInviteAfterDenial));
        }
        Ok(())
    }

    /// Whether `node`, an acceptance by `account`, had seen an effective
    /// incarnation of `account` that no denial it had seen took (ADR 0054
    /// `TargetAlreadyMember`, deep audit 2026-11-12, H1): a member joins
    /// again only once it is no member, so one account holds one live
    /// incarnation, or more only while their acceptances are concurrent.
    ///
    /// A denial counts by what it is, not by its effect: one the acceptance
    /// had seen, admitted with effect or without, takes an incarnation it
    /// names or that was not founded after it, as [`Ctx::takers`] reads it.
    /// Reading the denials' effect instead would let a kick cutting a leave
    /// decide a rejoin after that leave, and through it a handover under the
    /// rejoin that decides the kick: a cycle whose verdicts flip with the
    /// order records arrive in. A denial without effect that the acceptance
    /// counts leaves at worst a second live incarnation, which the next kick
    /// or leave ends with the first (see [`Ctx::ends`]).
    fn live_incarnation_in_past(&self, node: NodeId, account: AccountId) -> bool {
        assert_eq!(
            self.record(node).author(),
            account,
            "a record's self-denials are its own author's"
        );
        let subject = SubjectId::Member(account);
        // Round 9: every denial, incarnation and own self-denial below is
        // first asked whether `node` had seen it on the member subject, so a
        // record that had seen `node` there never weighs here. A denial's
        // verdict is read off the graph: a change to it touches the member
        // subject (and the foreign-denial index), which wakes `node`.
        self.read_unseen(Watch::ForeignDenial(account), node, Unseen::SeenOn(subject));
        self.read_unseen(Watch::Subject(subject), node, Unseen::SeenOn(subject));
        let genesis = self.genesis();
        #[cfg(test)]
        if !LIVE_INCARNATION_INDEX.with(std::cell::Cell::get) {
            return self.live_incarnation_scan(node, account, genesis);
        }
        let Some(indexed) = self.live_incarnation_by_index(node, account, genesis) else {
            return self.live_incarnation_scan(node, account, genesis);
        };
        #[cfg(test)]
        if rule_memo_cross_check() {
            assert_eq!(
                indexed,
                self.live_incarnation_scan(node, account, genesis),
                "the indexed live-incarnation test differs at {node}"
            );
        }
        indexed
    }

    /// [`Ctx::live_incarnation_in_past`] by the walk over every seen denial
    /// and every incarnation: the fallback on a forked chain or a stub
    /// graph, and the oracle. An incarnation one of the seen denials names is
    /// taken whatever the others are, so it is asked of the set of named
    /// incarnations first (round 10). The answer is a boolean over the whole
    /// set, so it reads no order.
    fn live_incarnation_scan(
        &self,
        node: NodeId,
        account: AccountId,
        genesis: Option<NodeId>,
    ) -> bool {
        let graph = self.graph;
        let subject = SubjectId::Member(account);
        let denials: Vec<(NodeId, Option<RoomOperationId>)> = graph
            .foreign_denials(account)
            .iter()
            .copied()
            .chain(self.record(node).self_denials_seen.iter().copied())
            .filter(|denial| self.record(*denial).is_present())
            .filter_map(|denial| match &self.record(denial).action {
                Action::Denial(action) if action.subject_account_id == account => {
                    Some((denial, action.grant_operation_id))
                }
                _ => None,
            })
            .filter(|(denial, _)| {
                self.dominates(node, subject, *denial) && self.record(*denial).verdict.is_admitted()
            })
            .collect();
        let named: BTreeSet<RoomOperationId> =
            denials.iter().filter_map(|(_, named)| *named).collect();
        // Every record descends from the genesis, the founder's first
        // incarnation, which writes no member subject.
        self.incarnations_seen_by(node, account)
            .into_iter()
            .any(|incarnation| {
                incarnation != node
                    && (Some(incarnation) == genesis || self.dominates(node, subject, incarnation))
                    && !named.contains(&self.record(incarnation).id())
                    && denials
                        .iter()
                        .all(|(denial, _)| self.dominates(incarnation, subject, *denial))
            })
    }

    /// [`Ctx::live_incarnation_in_past`] read off the indexes (round 11):
    /// `None` on a stub graph, on a forked chain of `node` or of a record
    /// founding or denying one of the account's incarnations, or when
    /// `node` has no member clock.
    ///
    /// Each entry of a clock is a record of the holder's causal past, so on
    /// chains no fork touches "had seen" (`dominates`) is "the clock holds
    /// the sequence", and a record holding another's dot is never held back
    /// by it. Then:
    /// - the seen admitted denials of the account are, per chain, those at
    ///   or below `node`'s clock entry; with no stub they are exactly the
    ///   foreign ones and `node`'s own past self-denials the scan reads;
    /// - an incarnation that had seen all of them lies deeper than the
    ///   deepest, and one `node` had seen lies shallower than `node`: only
    ///   the acceptances between those depths are asked, by depth;
    /// - it had seen all of them when its clock holds each chain's top;
    /// - one of them names it when a denial naming it is one of them.
    ///
    /// The genesis has no member clock, so it lives only while no denial
    /// was seen.
    fn live_incarnation_by_index(
        &self,
        node: NodeId,
        account: AccountId,
        genesis: Option<NodeId>,
    ) -> Option<bool> {
        let graph = self.graph;
        if !graph.stubs.is_empty() || graph.chains[graph.nodes[node].chain].forked {
            return None;
        }
        // A record the clock holds lies in the holder's past only on a chain
        // no fork touches: every chain founding or denying one of the
        // account's incarnations must be linear, the candidates' among them.
        if graph
            .incarnation_records
            .range((account, 0)..=(account, usize::MAX))
            .any(|((_, chain), _)| graph.chains[*chain].forked)
        {
            return None;
        }
        let subject = SubjectId::Member(account);
        let clock = subject::derived_clock(graph, node, subject)?;
        let admitted = |denial: NodeId| {
            let record = &graph.nodes[denial];
            record.is_present() && record.verdict.is_admitted()
        };
        let seen_denial = |denial: NodeId| {
            let record = &graph.nodes[denial];
            matches!(&record.action,
                Action::Denial(action) if action.subject_account_id == account)
                && !graph.chains[record.chain].forked
                && clock
                    .get(&graph.chains[record.chain].chain_ref)
                    .is_some_and(|held| record.seq() <= held)
                && admitted(denial)
        };
        // Each chain's deepest seen admitted denial: (chain, sequence, depth).
        let mut tops: Vec<(ChainRef, u64, u32)> = Vec::new();
        for (chain, denials) in graph.denials_by_chain(account) {
            if graph.chains[chain].forked {
                return None;
            }
            let chain_ref = graph.chains[chain].chain_ref;
            let Some(held) = clock.get(&chain_ref) else {
                continue;
            };
            let upto = denials.partition_point(|denial| graph.nodes[*denial].seq() <= held);
            if let Some(top) = denials[..upto].iter().rev().copied().find(|d| admitted(*d)) {
                let record = &graph.nodes[top];
                tops.push((chain_ref, record.seq(), record.depth));
            }
        }
        let founder_genesis = genesis.filter(|genesis| {
            *genesis != node
                && matches!(&graph.nodes[*genesis].action,
                    Action::SpaceCreated(created) if created.genesis.creator_account_id == account)
        });
        let depth = graph.nodes[node].depth;
        let floor = tops.iter().map(|(_, _, depth)| *depth).max();
        if floor.is_none() && founder_genesis.is_some() {
            return Some(true);
        }
        let live = graph
            .acceptances_by_depth(
                account,
                (
                    floor.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded),
                    std::ops::Bound::Excluded(depth),
                ),
            )
            .filter(|incarnation| {
                *incarnation != node && graph.nodes[*incarnation].verdict.is_effective()
            })
            .any(|incarnation| {
                let record = &graph.nodes[incarnation];
                self.dominates(node, subject, incarnation)
                    && !graph
                        .denials_naming(record.id())
                        .iter()
                        .any(|denial| seen_denial(*denial))
                    && tops.iter().all(|(chain, seq, _)| {
                        subject::derived_clock(graph, incarnation, subject)
                            .and_then(|own| own.get(chain))
                            .is_some_and(|held| held >= *seq)
                    })
            });
        Some(live)
    }

    /// Whether a handover to `account` under `node`, its join, keeps
    /// `denial` from judging `node` (ADR 0063 F6): an open acceptance of an
    /// offer naming `node` -- one that stands and had seen no other -- whose
    /// frontier does not hold the denial. Such a denial meets the new owner
    /// instead (see [`Ctx::owner_facing`]), so it never voids the incarnation
    /// the handover rests on -- the two judged apart would let either keep
    /// the other alive. A late acceptance, whose heir knew the Space was
    /// handed over, shields nothing (adversarial review 2026-11-12, G5). It
    /// reads no verdict, so no cycle forms through it.
    ///
    /// Such an acceptance stands, so it binds and names `node` first: only
    /// the records naming `node` are asked, not the whole `OWNER` subject,
    /// which grows with every handover (round 9). The subject is still read,
    /// so a new acceptance judges `node` again as before.
    fn handover_shields(&self, node: NodeId, account: AccountId, denial: NodeId) -> bool {
        let node_id = self.record(node).id();
        self.read(Watch::Subject(OWNER));
        let shields = self
            .graph
            .namers
            .get(&node_id)
            .into_iter()
            .flatten()
            .copied()
            .filter(|namer| {
                let record = self.record(*namer);
                record.is_present() && matches!(record.action, Action::OwnershipAccepted(_))
            })
            .any(|acceptance| self.shields(node_id, account, denial, acceptance));
        #[cfg(test)]
        if rule_memo_cross_check() {
            let whole = self
                .subject(OWNER)
                .iter()
                .any(|acceptance| self.shields(node_id, account, denial, *acceptance));
            assert_eq!(shields, whole, "handover shield read through the namers");
        }
        shields
    }

    /// Whether `acceptance` is an open acceptance of an offer naming
    /// `node_id`, the join of `account`, whose frontier does not hold
    /// `denial` (see [`Ctx::handover_shields`]).
    fn shields(
        &self,
        node_id: RoomOperationId,
        account: AccountId,
        denial: NodeId,
        acceptance: NodeId,
    ) -> bool {
        let Some(offer) = self.offer_named(acceptance) else {
            return false;
        };
        let names_join = match &self.record(offer).action {
            Action::OwnershipOffered(offered) => {
                offered.new_owner_account_id == account
                    && offered.new_owner_membership_operation_id == node_id
            }
            _ => false,
        };
        names_join
            && !self.frontier_contains(acceptance, denial)
            && self
                .link_of(offer)
                .is_some_and(|link| self.open_acceptance_list(link).contains(&acceptance))
    }

    /// A record's place in the conflict order (ADR 0055 design section 3.1.4):
    /// class, named precedence, time, then id.
    fn conflict_key(&self, node: NodeId) -> (u8, Precedence, u64, RoomOperationId) {
        let record = self.record(node);
        // The precedence reads the verdicts of the records the authority
        // names (see [`named_precedence`]).
        for named in record.header.authority.as_slice() {
            self.read(Watch::Id(*named));
        }
        (
            conflict_class(&record.action),
            named_precedence(self.graph, node),
            record.body().created_at_ms,
            record.id(),
        )
    }

    /// A cancellation on its own (today's
    /// `authorize_target_invite_cancelled`), weighing no other record of its
    /// invite: the invite has effect, the cancellation binds to it, and its
    /// author holds `invite`.
    fn cancellation_alone(&self, node: NodeId, invite: NodeId) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let context = validate_target_invite_cancellation_context(
            &self.record(invite).operation,
            &self.record(node).operation,
        );
        match self.verdict(invite) {
            GovernanceVerdict::Effective => {}
            GovernanceVerdict::NoEffect(Reason::GroupApprovalRequired) if context.is_ok() => {
                let standing = self.standing_at(node, node)?;
                if !standing.owner
                    && !standing.admin
                    && self.record(node).author() != self.record(invite).author()
                {
                    return Ok(no_effect(Reason::InvitePermissionDenied));
                }
            }
            GovernanceVerdict::NoEffect(_) if context.is_ok() => {
                return Ok(no_effect(Reason::IneffectiveReference));
            }
            GovernanceVerdict::NoEffect(_) => {
                return Ok(reject(Reason::InvalidTargetInviteContext));
            }
            _ => return Err(dependency()),
        }
        if context.is_err() {
            return Ok(reject(Reason::InvalidTargetInviteContext));
        }
        self.require(
            node,
            RoomPermissions::INVITE,
            Reason::InvitePermissionDenied,
        )
    }

    /// An acceptance or cancellation of the invite `invite_id`: refused when
    /// it had seen one of that invite by its own account (deep audit
    /// 2026-11-12, H2) -- an author answers an invite once, so a repeat is
    /// never stored and costs its sender's rejection budget instead of
    /// joining the race -- else judged by [`Ctx::invite_race`]. The one
    /// exception is an acceptance after its own that found the Space full:
    /// a retry, which stands once its own past holds room for it.
    fn invite_response(
        &self,
        node: NodeId,
        invite_id: RoomOperationId,
    ) -> Judged<GovernanceVerdict> {
        let author = self.record(node).author();
        let subject = SubjectId::Invite(invite_id);
        let repeated = self.subject(subject).iter().copied().find_map(|other| {
            let reason = match self.record(other).action {
                Action::TargetInviteAccepted(_) => ScopedRejectReason::TargetInviteAlreadyAccepted,
                Action::TargetInviteCancelled(_) => {
                    ScopedRejectReason::TargetInviteAlreadyCancelled
                }
                _ => return None,
            };
            let verdict = self.verdict(other);
            (other != node
                && self.record(other).author() == author
                && self.dominates(node, subject, other)
                && verdict.is_admitted())
            .then_some(reason)
        });
        match repeated {
            Some(reason) => Ok(reject(reason)),
            None => self.invite_race(node, invite_id),
        }
    }

    /// How one acceptance or cancellation of an invite stands against the
    /// others (the `INVITE` subject, erratum E8), as a pure function of the
    /// set of them: it never reads another's verdict, only whether each
    /// takes part ([`Ctx::races`]) and stands on its own
    /// ([`Ctx::acceptance_alone`], [`Ctx::cancellation_alone`]) and which had
    /// seen which.
    ///
    /// Walking them causally, an acceptance is blocked by a cancellation it
    /// had seen, and a cancellation by an acceptance or a cancellation it had
    /// seen. Of the acceptances left, the one the conflict order ranks
    /// highest among those that had seen none of the others stands, and
    /// every other has no effect; a cancellation any of them had not seen
    /// has no effect either, an acceptance outside its causal past beating
    /// it.
    fn invite_race(&self, node: NodeId, invite_id: RoomOperationId) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let invite = self.lookup(invite_id).ok_or_else(|| missing(invite_id))?;
        let subject = SubjectId::Invite(invite_id);
        let acceptance =
            |member: NodeId| matches!(self.record(member).action, Action::TargetInviteAccepted(_));
        let author = self.record(node).author();
        let mut members: Vec<NodeId> = self
            .subject(subject)
            .iter()
            .copied()
            .filter(|member| {
                // The author's own other answers, each one this had seen or
                // that had seen this, take no part: one this had seen found
                // the Space full and stands for nothing (else this was refused
                // as a repeat, see [`Ctx::invite_response`]), and one that had
                // seen this cannot beat it. Asked of the clocks first, so
                // retries never cost a walk of the causal past (deep audit
                // 2026-11-12, H2).
                if *member != node
                    && self.record(*member).author() == author
                    && ((self.dominates(node, subject, *member)
                        && self.verdict(*member).is_admitted())
                        || self.dominates(*member, subject, node))
                {
                    return false;
                }
                // A descendant has seen this standing node and cannot beat it. If this
                // node does not stand alone, the early return decides it before the race.
                // Excluding descendants also prevents their cap read from reading this
                // node's own verdict, while ancestors and concurrent rivals remain unchanged.
                (acceptance(*member)
                    || matches!(
                        self.record(*member).action,
                        Action::TargetInviteCancelled(_)
                    ))
                    && (*member == node
                        // Presence assigns one plus the maximum dependency depth,
                        // including named records and stubs (Graph::make_present).
                        // A record no deeper than this node cannot descend from it.
                        || self.record(*member).depth <= self.record(node).depth
                        || !self.graph.in_past(*member, node))
                    && (*member == node || self.races(*member))
            })
            .collect();
        members.sort_unstable_by_key(|member| self.record(*member).id());
        let mut stands = BTreeSet::new();
        for member in &members {
            let alone = if acceptance(*member) {
                self.acceptance_alone(*member, invite)
            } else {
                self.cancellation_alone(*member, invite)
            };
            match alone {
                Ok(GovernanceVerdict::Effective) => {
                    stands.insert(*member);
                }
                verdict if *member == node => return verdict,
                _ => {}
            }
        }
        if !stands.contains(&node) {
            return Err(dependency());
        }
        // Only the records standing on their own take part from here on, so
        // which had seen which is asked of those alone (deep audit
        // 2026-11-12, H2).
        let seen: BTreeMap<NodeId, Vec<NodeId>> = stands
            .iter()
            .map(|member| {
                let seen = stands
                    .iter()
                    .copied()
                    .filter(|other| self.dominates(*member, subject, *other))
                    .collect();
                (*member, seen)
            })
            .collect();
        // Causal order: a record had seen more of the others than any record
        // it had seen.
        let mut order: Vec<NodeId> = stands.iter().copied().collect();
        order.sort_by_key(|member| (seen[member].len(), self.record(*member).id()));
        let (mut accepted, mut cancelled) = (BTreeSet::new(), BTreeSet::new());
        for member in order {
            let earlier = &seen[&member];
            if acceptance(member) {
                if !earlier.iter().any(|other| cancelled.contains(other)) {
                    accepted.insert(member);
                }
            } else if !earlier
                .iter()
                .any(|other| accepted.contains(other) || cancelled.contains(other))
            {
                cancelled.insert(member);
            }
        }
        let earlier = &seen[&node];
        if acceptance(node) {
            if !accepted.contains(&node) {
                return Ok(no_effect(Reason::TargetInviteAlreadyCancelled));
            }
            let winner = accepted
                .iter()
                .copied()
                .filter(|member| !seen[member].iter().any(|other| accepted.contains(other)))
                .max_by_key(|member| self.conflict_key(*member));
            return Ok(if winner == Some(node) {
                GovernanceVerdict::Effective
            } else {
                no_effect(Reason::TargetInviteAlreadyAccepted)
            });
        }
        if earlier.iter().any(|other| accepted.contains(other)) {
            return Ok(no_effect(Reason::TargetInviteAlreadyAccepted));
        }
        if !cancelled.contains(&node) {
            return Ok(no_effect(Reason::TargetInviteAlreadyCancelled));
        }
        if !accepted.is_empty() {
            return Ok(no_effect(Reason::TargetInviteAlreadyAccepted));
        }
        Ok(GovernanceVerdict::Effective)
    }

    /// Whether `membership` founds an incarnation of `account` a grant may
    /// name (today's `grant_membership`).
    fn grant_membership(&self, account: AccountId, membership: RoomOperationId) -> Judged<()> {
        let founding = self.lookup(membership).ok_or_else(|| missing(membership))?;
        if !self.founds_incarnation(founding, account) {
            return Err(reject(ScopedRejectReason::MembershipMismatch));
        }
        self.rests_on(founding)
    }

    /// How a role a record names stands for it (today's `role_standing` and
    /// `granted_role_standing`): a role definition of this room.
    fn named_role(&self, node: NodeId, role_id: RoomOperationId) -> Judged<NodeId> {
        let definition = self.lookup(role_id).ok_or_else(|| missing(role_id))?;
        let context = validate_role_reference_context(
            &self.record(definition).operation,
            &self.record(node).operation,
        );
        if context.is_err() {
            return Err(reject(ScopedRejectReason::InvalidRoleContext));
        }
        Ok(definition)
    }

    /// A role update, deletion or assignment's role (today's
    /// `role_standing`): it had seen the definition, which has effect, and
    /// no deletion of it (erratum E12: a deletion is final).
    fn role_standing(&self, node: NodeId, role_id: RoomOperationId) -> Judged<NodeId> {
        let definition = self.named_role(node, role_id)?;
        let subject = SubjectId::Role(role_id);
        if !self.dominates(node, subject, definition) {
            return Err(reject(ScopedRejectReason::RoleReferenceNotCovered));
        }
        self.rests_on(definition)?;
        // Round 9: only deletions `node` had seen weigh, so a version that
        // had seen `node` never judges it again.
        let follows_deletion = self
            .bucket_unseen(Watch::Subject(subject), node, Unseen::SeenOn(subject))
            .iter()
            .copied()
            .filter(|deletion| {
                let record = self.record(*deletion);
                record.verdict.is_effective() && matches!(record.action, Action::RoleDeleted(_))
            })
            .any(|deletion| self.dominates(node, subject, deletion));
        if follows_deletion {
            return Err(no_effect(ScopedRejectReason::RoleDeleted));
        }
        Ok(definition)
    }

    /// An access grant (today's `authorize_channel_access_granted`).
    fn access_granted(
        &self,
        node: NodeId,
        grantee: RoomChannelAccessGrantee,
    ) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let record = self.record(node);
        let Some(channel) = record.channel() else {
            return Ok(reject(Reason::InvalidPayload));
        };
        match grantee {
            RoomChannelAccessGrantee::Member {
                account_id,
                membership_operation_id,
            } => self.grant_membership(account_id, membership_operation_id)?,
            RoomChannelAccessGrantee::Role { role_id } => {
                let definition = self.named_role(node, role_id)?;
                self.rests_on(definition)?;
            }
            RoomChannelAccessGrantee::Everyone => {}
        }
        self.channel_exists(channel)?;
        let subject = SubjectId::Access(channel, GranteeId::of(grantee));
        let grants: Vec<NodeId> = self
            .effective_of(subject)
            .filter(|other| {
                *other != node
                    && matches!(self.record(*other).action, Action::ChannelAccessGranted(_))
            })
            .collect();
        for earlier in grants {
            if !self.dominates(node, subject, earlier) {
                continue;
            }
            let revoked_seen = self
                .access_revocations(channel, earlier)
                .into_iter()
                .any(|revocation| self.dominates(node, subject, revocation));
            if !revoked_seen {
                return Ok(no_effect(Reason::ChannelAccessAlreadyGranted));
            }
        }
        let verdict = if self.is_founding_self_grant(node, channel, grantee) {
            self.require(
                node,
                RoomPermissions::MANAGE_CHANNELS,
                Reason::ChannelAccessGrantPermissionDenied,
            )?
        } else {
            self.require_channel(
                node,
                RoomPermissions::MANAGE_CHANNELS,
                Reason::ChannelAccessGrantPermissionDenied,
            )?
        };
        if !verdict.is_effective() {
            return Ok(verdict);
        }
        let revoked_concurrently = self.effective_of(subject).any(|revocation| {
            matches!(
                self.record(revocation).action,
                Action::ChannelAccessRevoked(_)
            ) && !self.dominates(revocation, subject, node)
                && !self.dominates(node, subject, revocation)
        });
        if revoked_concurrently {
            return Ok(no_effect(Reason::ConcurrentRemoval));
        }
        Ok(GovernanceVerdict::Effective)
    }

    /// Whether an access grant is the channel creator's own first grant to
    /// itself, right after the creation (today's `is_founding_self_grant`).
    fn is_founding_self_grant(
        &self,
        node: NodeId,
        channel: RoomChannelId,
        grantee: RoomChannelAccessGrantee,
    ) -> bool {
        let record = self.record(node);
        let body = record.body();
        let RoomChannelAccessGrantee::Member { account_id, .. } = grantee else {
            return false;
        };
        let Some(genesis) = self.channel_genesis(channel) else {
            return false;
        };
        let creation = self.record(genesis);
        account_id == record.author()
            && body.author_seq == 2
            && body.previous_operation_id == Some(creation.id())
            && creation.chain == record.chain
    }

    /// An access revocation (today's `authorize_channel_access_revoked`): it
    /// had seen the grant it names.
    fn access_revoked(&self, node: NodeId, grant_id: RoomOperationId) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let record = self.record(node);
        let Some(channel) = record.channel() else {
            return Ok(reject(Reason::InvalidPayload));
        };
        self.channel_exists(channel)?;
        let grant = self.lookup(grant_id).ok_or_else(|| missing(grant_id))?;
        let grant_record = self.record(grant);
        if validate_channel_access_revocation_context(&grant_record.operation, &record.operation)
            .is_err()
        {
            return Ok(reject(Reason::InvalidChannelAccessRevocationContext));
        }
        let Action::ChannelAccessGranted(action) = &grant_record.action else {
            return Ok(reject(Reason::InvalidChannelAccessRevocationContext));
        };
        let subject = SubjectId::Access(channel, GranteeId::of(action.grantee));
        if !self.dominates(node, subject, grant) {
            return Ok(reject(Reason::ChannelAccessGrantNotCovered));
        }
        self.rests_on(grant)?;
        self.require_channel(
            node,
            RoomPermissions::MANAGE_CHANNELS,
            Reason::ChannelAccessRevokePermissionDenied,
        )
    }

    /// How an epoch a record names stands for a record of `channel` (today's
    /// `channel_key_epoch_standing`).
    fn epoch_standing(
        &self,
        channel: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    ) -> Judged<ChannelKeyEpochIdBody> {
        let mut without_effect = None;
        let mut held = false;
        for announcement in self.bucket(Watch::EpochId(epoch_id)) {
            let record = self.record(*announcement);
            let Action::ChannelKeyEpoch(action) = &record.action else {
                continue;
            };
            match &record.verdict {
                GovernanceVerdict::Effective if action.epoch.channel_id == channel => {
                    return Ok(action.epoch);
                }
                GovernanceVerdict::Effective => {
                    return Err(no_effect(ScopedRejectReason::ChannelKeyEpochMismatch));
                }
                GovernanceVerdict::NoEffect(_) => without_effect = Some(action.epoch.channel_id),
                GovernanceVerdict::Held => held |= action.epoch.channel_id == channel,
                _ => {}
            }
        }
        // An announcement held for a channel record of a loss (plan slice
        // S38: the old owner's own, of the acceptance taking its ownership) holds what rests on it
        // too, rather than leaving it waiting: that record chains after
        // those very operations, and a held parent does not keep it waiting.
        if held {
            return Err(GovernanceVerdict::Held);
        }
        Err(match without_effect {
            Some(other) if other != channel => {
                no_effect(ScopedRejectReason::ChannelKeyEpochMismatch)
            }
            Some(_) => no_effect(ScopedRejectReason::IneffectiveReference),
            None => unresolved(),
        })
    }

    /// An epoch announcement (today's `authorize_channel_key_epoch`); a second
    /// initial one is its own subject and stands (see the parent module's
    /// differences). Since P-KEY-BUNDLE an epoch names its line: a channel's,
    /// announced in the channel's scope, or the Space's, announced in the
    /// Space scope. A reader holding `manage_channels` announces one for any
    /// reason (D5). A non-manager cannot announce one: the deep red-team round
    /// removed the reader-authored successor because no fold-verifiable seal
    /// set exists. A line's previous epoch is of the same line.
    fn audience_policy_at(&self, node: NodeId) -> Judged<([u8; 32], [u8; 32])> {
        let record = self.record(node);
        let room = record.body().scope.room_id;
        let audience = hub_core::audience_key::space_audience_id(room)
            .map_err(|_| reject(ScopedRejectReason::InvalidPayload))?;
        let Some(channel) = record.channel() else {
            return Ok((audience, [0; 32]));
        };
        let past = checkpoint::covered(self.graph, &[node], false);
        let revoked: BTreeSet<_> = past
            .iter()
            .filter_map(|id| {
                let r = self.record(*id);
                match &r.action {
                    Action::ChannelAccessRevoked(action)
                        if r.channel() == Some(channel) && self.verdict(*id).is_effective() =>
                    {
                        Some(action.grant_operation_id)
                    }
                    _ => None,
                }
            })
            .collect();
        let grants: Vec<_> = past
            .iter()
            .filter_map(|id| {
                let r = self.record(*id);
                match &r.action {
                    Action::ChannelAccessGranted(grant)
                        if r.channel() == Some(channel)
                            && !revoked.contains(&r.id())
                            && self.verdict(*id).is_effective() =>
                    {
                        Some((grant.grantee, grant.history, r.id()))
                    }
                    _ => None,
                }
            })
            .collect();
        let open = grants.iter().any(|(grantee, history, _)| {
            *grantee == RoomChannelAccessGrantee::Everyone
                && *history == hub_core::room_permissions::RoomHistoryEntitlement::ALL_RETAINED
        });
        let grants: Vec<_> = grants
            .into_iter()
            .filter(|(grantee, _, _)| {
                let RoomChannelAccessGrantee::Member {
                    membership_operation_id,
                    ..
                } = grantee
                else {
                    return true;
                };
                if !open {
                    return true;
                }
                let whole = self
                    .lookup(*membership_operation_id)
                    .is_some_and(|member| match &self.record(member).action {
                        Action::SpaceCreated(_) => true,
                        Action::TargetInviteAccepted(acceptance) => {
                            super::state::invite_history(self, acceptance.invite_operation_id)
                                == hub_core::room_permissions::RoomHistoryEntitlement::ALL_RETAINED
                        }
                        _ => false,
                    });
                !whole
            })
            .collect();
        let stamp = hub_core::audience_key::audience_policy_stamp(
            record.body().scope.room_id,
            channel,
            grants.iter().map(|g| g.2),
        );
        if !grants
            .iter()
            .any(|(grantee, _, _)| *grantee == RoomChannelAccessGrantee::Everyone)
        {
            return Err(reject(ScopedRejectReason::InvalidChannelKeyEpochContext));
        }
        Ok((audience, stamp))
    }

    fn audience_binding(
        &self,
        node: NodeId,
        announcement: &hub_core::room_scoped_control::ChannelKeyEpochAnnouncementAction,
    ) -> Judged<()> {
        let Some(binding) = announcement.ext.audience else {
            return Ok(());
        };
        let bad = || reject(ScopedRejectReason::InvalidChannelKeyEpochContext);
        if self.audience_policy_at(node)? != (binding.audience_id, binding.policy_stamp) {
            return Err(bad());
        }
        let carrier = match binding.operation {
            Some(id) => {
                let carrier = self.lookup(id).ok_or_else(|| missing(id))?;
                self.rests_on(carrier)?;
                carrier
            }
            None => node,
        };
        let Action::ChannelKeyEpoch(root_announcement) = &self.record(carrier).action else {
            return Err(bad());
        };
        let root = root_announcement
            .ext
            .audience_root
            .as_ref()
            .ok_or_else(bad)?;
        let root_binding = root_announcement.ext.audience.ok_or_else(bad)?;
        let body = self.record(carrier).body();
        if self.record(carrier).channel().is_some()
            || root_binding.operation.is_some()
            || root.root_id != binding.root_id
            || root.epoch.audience_id != binding.audience_id
            || root_announcement.epoch.channel_id != binding.channel
            || derive_channel_key_epoch_id(&root_announcement.epoch).ok() != Some(binding.epoch)
            || root.epoch.room_id != body.scope.room_id
            || root.epoch.issuer_account_id != body.author_account_id
            || root.epoch.issuer_device_id != body.author_device_id
            || root.epoch.issuer_device_generation != body.author_device_generation
            || self.record(carrier).anchor.as_ref() != Some(&root.anchor)
        {
            return Err(bad());
        }
        if carrier == node {
            let previous = announcement.epoch.previous_epoch_id.and_then(|id| {
                self.bucket(Watch::EpochId(id))
                    .iter()
                    .copied()
                    .find(|node| self.verdict(*node).is_effective())
            });
            let previous_root = previous
                .and_then(|previous| {
                    let Action::ChannelKeyEpoch(action) = &self.record(previous).action else {
                        return None;
                    };
                    let binding = action.ext.audience?;
                    let carrier = binding
                        .operation
                        .and_then(|id| self.lookup(id))
                        .unwrap_or(previous);
                    match &self.record(carrier).action {
                        Action::ChannelKeyEpoch(root) => root
                            .ext
                            .audience_root
                            .as_ref()
                            .map(|root| (root.root_id, root.epoch.epoch)),
                        _ => None,
                    }
                })
                .or_else(|| {
                    // ROOM-D01 final round: the previous root carrier may be a
                    // checkpoint stub; its optional region keeps the root id
                    // and root epoch the successor needs.
                    self.graph.stub_epoch_root(
                        announcement.epoch.channel_id,
                        announcement.epoch.previous_epoch_id?,
                    )
                });
            if root.previous_root_id != previous_root.map(|(root_id, _)| root_id)
                || Some(root.epoch.epoch)
                    != previous_root.map_or(Some(1), |(_, epoch)| epoch.checked_add(1))
            {
                return Err(bad());
            }
        }
        Ok(())
    }

    fn epoch_announced(
        &self,
        node: NodeId,
        epoch: &ChannelKeyEpochIdBody,
        previous: Option<ChannelKeyEpochId>,
    ) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let record = self.record(node);
        let line = epoch.channel_id;
        let channel = record.channel();
        if let Some(channel) = channel {
            self.channel_exists(channel)?;
        }
        let predecessor = match previous {
            Some(previous) => match self.epoch_standing(line, previous) {
                Ok(body) => Some(EpochPredecessor::Present(body)),
                Err(verdict @ GovernanceVerdict::Pending(_)) => {
                    let Some((_, number)) = self.graph.stub_epoch(line, previous) else {
                        return Err(verdict);
                    };
                    Some(EpochPredecessor::Stub {
                        id: previous,
                        number,
                    })
                }
                Err(verdict) => return Err(verdict),
            },
            None => None,
        };
        let context = match &predecessor {
            Some(EpochPredecessor::Present(body)) => {
                validate_channel_key_epoch_context(&record.operation, Some(body))
            }
            Some(EpochPredecessor::Stub { id, number }) => {
                validate_channel_key_epoch_context_after_stub(&record.operation, *id, *number)
            }
            None => validate_channel_key_epoch_context(&record.operation, None),
        };
        if context.is_err() {
            return Ok(reject(Reason::InvalidChannelKeyEpochContext));
        }
        // Review G1(c): a rotation is never dated before its predecessor's
        // announcement, beyond the future-dated slack, so a removed
        // manager's stale device cannot slip a successor in under an epoch
        // signed after its removal.
        if let (Some(EpochPredecessor::Present(_)), Some(previous)) = (&predecessor, previous) {
            let floor = record.body().created_at_ms.saturating_add(FUTURE_DATED_MS);
            let predecessor_at = self
                .bucket(Watch::EpochId(previous))
                .iter()
                .filter(|other| self.record(**other).verdict == GovernanceVerdict::Effective)
                .map(|other| self.record(*other).body().created_at_ms)
                .min();
            if predecessor_at.is_some_and(|signed_at| signed_at > floor) {
                return Ok(reject(Reason::ClockBeforeParent));
            }
        }
        let Ok(epoch_id) = derive_channel_key_epoch_id(epoch) else {
            return Ok(reject(Reason::InvalidPayload));
        };
        let repeated = self.created_before(node, self.bucket(Watch::EpochId(epoch_id)), |action| {
            matches!(action, Action::ChannelKeyEpoch(_))
        });
        if repeated {
            return Ok(reject(Reason::ChannelKeyEpochAlreadyInitialized));
        }
        // Review R1 and R3: who may rotate is asked first, so a refused
        // record pays no line scan (holders review finding 5). Concurrent
        // INITIALs both stand, and the line's current epoch is the highest
        // number, then the lowest operation id, as the state keeps it: a late
        // lower-id INITIAL never rejects an established line. An INITIAL
        // that already had an effective (or held) INITIAL of the line in its
        // causal past re-initialises nothing and has no effect. Only the
        // line's INITIALs are read, as a watched read of their verdicts, so
        // an ineffective INITIAL blocks nothing and a re-judged one moves
        // every peer alike.
        let allowed = self.may_rotate_epoch(node, channel)?;
        if allowed != GovernanceVerdict::Effective || epoch.previous_epoch_id.is_some() {
            return Ok(allowed);
        }
        #[cfg(test)]
        INITIAL_SCANS.with(|scans| scans.set(scans.get() + 1));
        let in_past = self
            .bucket(Watch::EpochLineInitial(line))
            .iter()
            .any(|other| {
                *other != node
                    && self.graph.reaches(node, *other)
                    && matches!(
                        self.verdict(*other),
                        GovernanceVerdict::Effective | GovernanceVerdict::Held
                    )
            });
        if in_past {
            return Ok(no_effect(Reason::ChannelKeyEpochAlreadyInitialized));
        }
        Ok(allowed)
    }

    /// The single place that decides whether the author of the epoch
    /// announcement `node` may rotate (announce a new key epoch for) its
    /// line: `MANAGE_CHANNELS` in the channel for a channel-scope record, in
    /// the Space for the Space line. A channel record's standing is ADR
    /// 0066's latest-state judge (`require_channel` -> `channel_standing` ->
    /// `record_kept`), so a demoted manager's stale device cannot rotate once
    /// its signed time is past the window or its anchor holds the loss; the
    /// Space line keeps the causal Space rule. Every other check of the rule
    /// (context, repeat, dating, second INITIAL) is about the record. The
    /// app's mirror is `hub_app::scoped_room::epoch_rotation::may_rotate`.
    fn may_rotate_epoch(
        &self,
        node: NodeId,
        channel: Option<RoomChannelId>,
    ) -> Judged<GovernanceVerdict> {
        let denied = ScopedRejectReason::ChannelKeyEpochPermissionDenied;
        match channel {
            Some(_) => self.require_channel(node, RoomPermissions::MANAGE_CHANNELS, denied),
            None => self.require(node, RoomPermissions::MANAGE_CHANNELS, denied),
        }
    }

    fn category_created(
        &self,
        node: NodeId,
        category_id: Option<RoomCategoryId>,
    ) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let record = self.record(node);
        if validate_category_created_context(&record.operation).is_err() {
            return Ok(reject(Reason::InvalidCategoryCreatedContext));
        }
        let Some(category_id) = category_id else {
            return Ok(reject(Reason::InvalidPayload));
        };
        let repeated = self.created_before(
            node,
            self.subject(SubjectId::Category(category_id)),
            |action| matches!(action, Action::CategoryCreated(_)),
        );
        if repeated {
            return Ok(reject(Reason::CategoryAlreadyExists));
        }
        self.require(
            node,
            RoomPermissions::MANAGE_CHANNELS,
            Reason::CategoryCreatePermissionDenied,
        )
    }

    /// A category update or archive: of an effective category, and an archive
    /// that had seen another valid archive is refused.
    fn category_changed(
        &self,
        node: NodeId,
        subject: SubjectId,
        archive: bool,
    ) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let created = self
            .effective_of(subject)
            .any(|other| matches!(self.record(other).action, Action::CategoryCreated(_)));
        if !created {
            return Err(unresolved());
        }
        if !archive {
            return self.require(
                node,
                RoomPermissions::MANAGE_CHANNELS,
                Reason::CategoryUpdatePermissionDenied,
            );
        }
        let archived_seen = self.effective_of(subject).any(|other| {
            matches!(self.record(other).action, Action::CategoryArchived(_))
                && self.dominates(node, subject, other)
        });
        if archived_seen {
            return Ok(no_effect(Reason::CategoryAlreadyArchived));
        }
        self.require(
            node,
            RoomPermissions::MANAGE_CHANNELS,
            Reason::CategoryArchivePermissionDenied,
        )
    }

    fn channel_setting(
        &self,
        node: NodeId,
        denied: ScopedRejectReason,
    ) -> Judged<GovernanceVerdict> {
        self.channel_action(node, RoomPermissions::MANAGE_CHANNELS, denied)
    }

    /// A thread's settings change (docs/design/threads.md): it had seen the
    /// thread's `THREAD_CREATED` in its own channel. Locking or hiding,
    /// changing a thread its author did not start, or changing one that is
    /// locked or hidden as the record had seen it, needs `manage_threads`;
    /// the creator's own title, archive, auto-archive and tags of an open
    /// thread need only access to the channel. A record its author signed in
    /// timeout has no effect.
    fn thread_updated(
        &self,
        node: NodeId,
        update: &hub_core::room_scoped_control::RoomThreadUpdatedAction,
    ) -> Judged<GovernanceVerdict> {
        let created = self
            .lookup(update.thread_id)
            .ok_or_else(|| missing(update.thread_id))?;
        let subject = SubjectId::Thread(update.thread_id);
        let creation = self.record(created);
        if !matches!(creation.action, Action::ThreadCreated(_))
            || creation.channel() != self.record(node).channel()
            || !self.dominates(node, subject, created)
        {
            return Ok(reject(ScopedRejectReason::UnknownThread));
        }
        self.rests_on(created)?;
        let needed = if update.moderates()
            || self.record(node).author() != creation.author()
            || self.thread_flag_seen(node, subject, |update| update.locked)
            || self.thread_flag_seen(node, subject, |update| update.hidden)
        {
            RoomPermissions::MANAGE_THREADS
        } else {
            RoomPermissions::NONE
        };
        let verdict =
            self.channel_action(node, needed, ScopedRejectReason::ThreadPermissionDenied)?;
        Ok(self.unless_timed_out(node, verdict))
    }

    /// A thread's `locked` or `hidden` (`field`) as `node` had seen it: of
    /// the effective `THREAD_UPDATED`s in its causal past that set it, those
    /// no other such update had seen, the greatest by the conflict order --
    /// what `super::state`'s thread view reads, at the record's own
    /// position. False when none set it. Read from the thread's lock and
    /// hide bucket alone, so an ordinary update costs nothing per other
    /// update of the thread.
    fn thread_flag_seen(
        &self,
        node: NodeId,
        subject: SubjectId,
        field: fn(&hub_core::room_scoped_control::RoomThreadUpdatedAction) -> Option<bool>,
    ) -> bool {
        let value = |update: NodeId| match &self.record(update).action {
            Action::ThreadUpdated(action) => field(action),
            _ => None,
        };
        let SubjectId::Thread(thread) = subject else {
            return false;
        };
        let seen: Vec<NodeId> = self
            .effective_in(Watch::ThreadFlags(thread))
            .filter(|update| {
                *update != node
                    && value(*update).is_some()
                    && self.dominates(node, subject, *update)
            })
            .collect();
        let seen_set: BTreeSet<NodeId> = seen.iter().copied().collect();
        // An update its direct namer (a later update's header) dominates needs
        // no pairwise scan: a sequential history stays linear.
        let dominated = |update: NodeId| {
            let named_by_a_dominant = self
                .graph
                .namers
                .get(&self.record(update).id())
                .is_some_and(|namers| {
                    namers.iter().any(|namer| {
                        seen_set.contains(namer) && self.dominates(*namer, subject, update)
                    })
                });
            named_by_a_dominant
                || seen
                    .iter()
                    .any(|other| *other != update && self.dominates(*other, subject, update))
        };
        seen.iter()
            .copied()
            .filter(|update| !dominated(*update))
            .max_by_key(|update| self.conflict_key(*update))
            .and_then(value)
            .unwrap_or(false)
    }

    /// Moderation pack: `verdict`, unless `node`'s author was in timeout when
    /// it signed it -- by the timeout version in force for it, the latest
    /// effective one signed no later than it or in its causal past, as
    /// [`crate::content_moderation::SpaceModeration::timeout_covering`] reads
    /// a message create -- when it has no effect. No skew reaches back before
    /// a version's signed time: a record signed before a timeout it had not
    /// seen stays. Read from the author's timeout bucket, so a timeout
    /// arriving later judges the record again; one compare per version, and
    /// the bounded causal walk only for a version signed after the record.
    fn unless_timed_out(&self, node: NodeId, verdict: GovernanceVerdict) -> GovernanceVerdict {
        if !verdict.is_effective() {
            return verdict;
        }
        let record = self.record(node);
        let at_ms = record.body().created_at_ms;
        let in_force = self
            .effective_in(Watch::TimeoutsOf(record.author()))
            .filter_map(|timeout_node| {
                let timeout = self.record(timeout_node);
                let created_at_ms = timeout.body().created_at_ms;
                match &timeout.action {
                    Action::MemberTimedOut(action)
                        if created_at_ms <= at_ms || self.graph.in_past(node, timeout_node) =>
                    {
                        Some(crate::content_moderation::ModerationTimeout {
                            operation_id: timeout.id(),
                            created_at_ms,
                            until_ms: action.until_ms,
                        })
                    }
                    _ => None,
                }
            })
            .max_by_key(|timeout| (timeout.created_at_ms, timeout.operation_id));
        if in_force.is_some_and(|timeout| timeout.covers(at_ms)) {
            no_effect(ScopedRejectReason::AuthorTimedOut)
        } else {
            verdict
        }
    }

    /// A forum's tag list: `manage_channels` in a forum channel.
    fn forum_tags_set(&self, node: NodeId) -> Judged<GovernanceVerdict> {
        let Some(channel) = self.record(node).channel() else {
            return Ok(reject(ScopedRejectReason::InvalidPayload));
        };
        self.channel_exists(channel)?;
        let forum = self.channel_genesis(channel).is_some_and(|genesis| {
            matches!(
                &self.record(genesis).action,
                Action::ChannelCreated(created) if created.channel_type == RoomChannelType::FORUM
            )
        });
        if !forum {
            return Ok(reject(ScopedRejectReason::ForumTagsPermissionDenied));
        }
        self.channel_setting(node, ScopedRejectReason::ForumTagsPermissionDenied)
    }

    /// A record about one channel: the channel exists, its author reads it,
    /// and the author holds `needed` there.
    fn channel_action(
        &self,
        node: NodeId,
        needed: RoomPermissions,
        denied: ScopedRejectReason,
    ) -> Judged<GovernanceVerdict> {
        let Some(channel) = self.record(node).channel() else {
            return Ok(reject(ScopedRejectReason::InvalidPayload));
        };
        self.channel_exists(channel)?;
        self.require_channel(node, needed, denied)
    }

    /// [`Ctx::channel_action`] for an app pin, whose permission
    /// `manage_space` also gives, plus the pin rules: the state epoch never
    /// moves back, and a pin of the current epoch keeps its mode
    /// (`scoped_space::app_pin_refusal`).
    fn channel_install_app(&self, node: NodeId) -> Judged<GovernanceVerdict> {
        let Some(channel) = self.record(node).channel() else {
            return Ok(reject(ScopedRejectReason::InvalidPayload));
        };
        self.channel_exists(channel)?;
        let Some(genesis) = self.channel_genesis(channel) else {
            return Ok(reject(ScopedRejectReason::UnknownChannel));
        };
        let Action::ChannelCreated(created) = &self.record(genesis).action else {
            return Ok(reject(ScopedRejectReason::UnknownChannel));
        };
        if created.channel_type != RoomChannelType::APP {
            return Ok(reject(ScopedRejectReason::NotAnAppChannel));
        }
        let verdict =
            self.require_channel_install_app(node, ScopedRejectReason::InstallAppPermissionDenied)?;
        if !verdict.is_effective() {
            return Ok(verdict);
        }
        let Action::ChannelAppSet(pin) = &self.record(node).action else {
            return Ok(reject(ScopedRejectReason::InvalidPayload));
        };
        let current = self.current_channel_app(node, channel);
        if let Some(reason) =
            crate::scoped_space::app_pin_refusal(current.map(|(_, current)| current), pin)
        {
            return Ok(reject(reason));
        }
        Ok(verdict)
    }

    /// The channel's current app pin as `node` had seen it: of the effective
    /// `CHANNEL_APP_SET`s in its causal past that no other such pin had seen,
    /// the one of the highest state epoch, then the greatest by the conflict
    /// order (HUNT-apps-7, as `super::state::current_app` reads it).
    fn current_channel_app(
        &self,
        node: NodeId,
        channel: RoomChannelId,
    ) -> Option<(NodeId, &'a RoomChannelAppSetAction)> {
        use hub_core::room_scoped_governance::ChannelField;
        let subject = SubjectId::ChannelField(channel, ChannelField::App.code());
        let seen: Vec<NodeId> = self
            .effective_of(subject)
            .filter(|pin| self.dominates(node, subject, *pin))
            .collect();
        let seen_set: BTreeSet<NodeId> = seen.iter().copied().collect();
        // A pin its direct namer (the next pin's header) dominates needs no
        // pairwise scan: a sequential history of upgrades stays linear.
        let dominated = |pin: NodeId| {
            let named_by_a_dominant =
                self.graph
                    .namers
                    .get(&self.record(pin).id())
                    .is_some_and(|namers| {
                        namers.iter().any(|namer| {
                            seen_set.contains(namer) && self.dominates(*namer, subject, pin)
                        })
                    });
            named_by_a_dominant
                || seen
                    .iter()
                    .any(|other| *other != pin && self.dominates(*other, subject, pin))
        };
        seen.iter()
            .copied()
            .filter(|pin| !dominated(*pin))
            .max_by_key(|pin| (self.app_pin_epoch(*pin), self.conflict_key(*pin)))
            .and_then(|pin| match &self.record(pin).action {
                Action::ChannelAppSet(app) => Some((pin, app)),
                _ => None,
            })
    }

    /// A `CHANNEL_APP_SET`'s state epoch, 0 for any other record.
    fn app_pin_epoch(&self, pin: NodeId) -> u32 {
        match &self.record(pin).action {
            Action::ChannelAppSet(app) => app.state_epoch,
            _ => 0,
        }
    }

    /// A pin (today's `authorize_message_pinned`): one that had seen a live
    /// pin of the same message -- one no unpin it had seen ended -- is
    /// refused.
    fn pinned(&self, node: NodeId, message: RoomOperationId) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let Some(channel) = self.record(node).channel() else {
            return Ok(reject(Reason::InvalidPayload));
        };
        self.channel_exists(channel)?;
        let subject = SubjectId::Pin(channel, message);
        let follows_live_pin = self.effective_of(subject).any(|pin| {
            if !matches!(self.record(pin).action, Action::MessagePinned(_))
                || !self.dominates(node, subject, pin)
            {
                return false;
            }
            let pin_id = self.record(pin).id();
            !self.effective_of(subject).any(|unpin| {
                matches!(
                    &self.record(unpin).action,
                    Action::MessageUnpinned(action) if action.pin_operation_id == pin_id
                ) && self.dominates(node, subject, unpin)
            })
        });
        if follows_live_pin {
            return Ok(no_effect(Reason::PinAlreadyLive));
        }
        self.require_channel(
            node,
            RoomPermissions::PIN_MESSAGES,
            Reason::PinPermissionDenied,
        )
    }

    /// An unpin (today's `authorize_message_unpinned`): of a pin it had seen.
    fn unpinned(&self, node: NodeId, pin_id: RoomOperationId) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let record = self.record(node);
        let Some(channel) = record.channel() else {
            return Ok(reject(Reason::InvalidPayload));
        };
        self.channel_exists(channel)?;
        let pin = self.lookup(pin_id).ok_or_else(|| missing(pin_id))?;
        let pin_record = self.record(pin);
        let Action::MessagePinned(action) = &pin_record.action else {
            return Ok(reject(Reason::UnknownPin));
        };
        let subject = SubjectId::Pin(channel, action.message_create_operation_id);
        if validate_message_unpin_context(&pin_record.operation, &record.operation).is_err()
            || !self.dominates(node, subject, pin)
        {
            return Ok(reject(Reason::UnknownPin));
        }
        self.rests_on(pin)?;
        self.require_channel(
            node,
            RoomPermissions::PIN_MESSAGES,
            Reason::PinPermissionDenied,
        )
    }

    /// A governance checkpoint (P-SPACE-CHECKPOINTS sections 2 and 3, a
    /// channel's since slice SC5; ADR 0068): its author stands as a member at
    /// it, and reads the channel for a channel's -- a checkpoint is no new
    /// authority, so it needs no bit --, the previous checkpoint it names is
    /// one of its scope in its causal past and has effect, it is due -- at
    /// least `GOVERNANCE_CHECKPOINT_DUE_RECORDS` records or
    /// `GOVERNANCE_CHECKPOINT_DUE_BYTES` of them lie above its author's
    /// account's own checkpoints in its causal past, or it is refused --, it
    /// does not skip or repeat one of its own account's, and its covered
    /// chains and root equal its causal past's. Its state and stub roots are
    /// not judged: each device that uses a checkpoint recomputes them first
    /// ([`checkpoint::verify`]), so judging costs no replay, and another
    /// member's checkpoint, whatever its roots, can neither refuse this one
    /// nor take its effect. Every device holding its past reaches the same
    /// verdict, and one lacking part of it keeps it waiting, as any record.
    fn governance_checkpoint(
        &self,
        node: NodeId,
        checkpoint: &RoomGovernanceCheckpointAction,
    ) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let record = self.record(node);
        let previous = match checkpoint.previous {
            Some(previous) => {
                let previous = self.lookup(previous).ok_or_else(|| missing(previous))?;
                let earlier = self.record(previous);
                let follows = matches!(earlier.action, Action::GovernanceCheckpoint(_))
                    && earlier.body().scope == record.body().scope
                    && self.graph.in_past(node, previous);
                if !follows {
                    return Ok(reject(Reason::InvalidCheckpoint));
                }
                Some(previous)
            }
            None => None,
        };
        // A channel's checkpoint (slice SC5) needs its author to read the
        // channel too.
        let standing = if record.channel().is_some() {
            self.require_channel(node, RoomPermissions::NONE, Reason::InvalidCheckpoint)?
        } else {
            self.require(node, RoomPermissions::NONE, Reason::InvalidCheckpoint)?
        };
        if !standing.is_effective() {
            return Ok(standing);
        }
        // A checkpoint stored without effect still costs every device a
        // measurement of its past: it must lie a due number of records above
        // its account's own checkpoints it had seen, so only real activity
        // can buy one.
        let covered = checkpoint::coverage_of(self.graph, node, checkpoint);
        let seen = self.checkpoints_seen(node, checkpoint.previous, previous);
        if !checkpoint::due(&covered, seen.own_base) {
            return Ok(reject(Reason::CheckpointNotDue));
        }
        if checkpoint.rules != checkpoint::rules_version() {
            return Ok(no_effect(Reason::CheckpointRulesVersion));
        }
        if let Some(previous) = previous {
            match self.verdict(previous) {
                GovernanceVerdict::Effective => {}
                GovernanceVerdict::NoEffect(_) => {
                    return Ok(no_effect(Reason::IneffectiveReference));
                }
                _ => return Err(dependency()),
            }
        }
        if seen.not_latest {
            return Ok(no_effect(Reason::CheckpointNotLatest));
        }
        if self.graph.nested {
            return Ok(GovernanceVerdict::Effective);
        }
        // A stub omits ORIGINAL parent/header links. It cannot prove exact
        // checkpoint coverage, even when its depth/size are authenticated.
        // Keep this record waiting; never expand authority by numerical seq.
        if let Some(id) = checkpoint::unresolved_stub(self.graph, node)
            && !checkpoint::restored_boundary_matches(self.graph, node, checkpoint)
        {
            return Err(missing(id));
        }
        if let Some(reason) = checkpoint::precheck(&covered, checkpoint) {
            return Ok(reject(reason));
        }
        Ok(GovernanceVerdict::Effective)
    }

    /// What the checkpoints in `node`'s own causal past say about it (ADR
    /// 0068): whether it repeats a checkpoint of its own account naming the
    /// same previous (security review 2026-11-12, verified-6 H3), or names a
    /// `previous` older than an effective checkpoint of its own account it
    /// had seen -- `None` while it had seen one --, and the greatest coverage
    /// among the checkpoints its account wrote, whatever their verdict, which
    /// it must be due above. Another member's checkpoints say nothing: their
    /// effect does not say their roots are right, so they can neither stop
    /// nor delay an honest one. Nor does a checkpoint of an older
    /// `GOVERNANCE_RULES_VERSION` repeat or precede one of this build's
    /// ([`older_version`]): after a raise the account's first checkpoint of
    /// the new version names no previous one, as its first of the old one
    /// did. Such a one still counts toward what this one must be due above,
    /// so a raise buys nobody a checkpoint out of turn. This reads the
    /// verdicts of checkpoints in its own past only.
    fn checkpoints_seen(
        &self,
        node: NodeId,
        previous_id: Option<RoomOperationId>,
        previous: Option<NodeId>,
    ) -> SeenCheckpoints {
        #[cfg(test)]
        let started = std::time::Instant::now();
        let subject = SubjectId::of(&subject::checkpoint_subject(self.record(node).channel()));
        let author = self.record(node).author();
        let mut seen = SeenCheckpoints {
            not_latest: false,
            own_base: (0, 0),
        };
        let mut past = Vec::new();
        // The checkpoints its own past holds, read by id from its kept
        // coverage: a concurrent or later checkpoint of the scope then wakes
        // no earlier one (opus-governance M1). Only a coverage that met a
        // stub or came from a restored boundary lists none, and reads the
        // scope's whole checkpoint bucket instead.
        let kept = self.graph.nodes[node]
            .coverage
            .get()
            .and_then(|coverage| coverage.seen.as_deref());
        let checkpoints: Vec<NodeId> = match kept {
            Some(ids) => ids.iter().filter_map(|id| self.lookup(*id)).collect(),
            None => self.subject(subject).to_vec(),
        };
        #[cfg(test)]
        self.graph.checkpoint_subject_scans.fetch_add(
            checkpoints.len() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        for other in checkpoints {
            let Action::GovernanceCheckpoint(earlier) = &self.record(other).action else {
                continue;
            };
            if other == node
                || self.record(other).author() != author
                || !self.checkpoint_had_seen(node, other)
            {
                continue;
            }
            past.push(other);
            let verdict = self.verdict(other);
            if !verdict.is_admitted() || Some(other) == previous || older_version(earlier) {
                continue;
            }
            let repeated = earlier.previous == previous_id;
            let newer = verdict.is_effective()
                && previous.is_none_or(|previous| self.checkpoint_had_seen(other, previous));
            seen.not_latest |= repeated || newer;
        }
        seen.own_base = checkpoint::own_base(self.graph, past, author);
        #[cfg(test)]
        self.graph.checkpoints_seen_nanos.fetch_add(
            started.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        seen
    }

    /// Whether `node` had seen `other`, a checkpoint of its scope: from its
    /// kept coverage's checkpoint ids when it has them, else the pairwise
    /// walk.
    fn checkpoint_had_seen(&self, node: NodeId, other: NodeId) -> bool {
        let kept = self.graph.nodes[node]
            .coverage
            .get()
            .and_then(|coverage| coverage.seen.as_deref());
        let Some(kept) = kept else {
            let subject = SubjectId::of(&subject::checkpoint_subject(self.record(node).channel()));
            #[cfg(test)]
            let visits_before = self
                .graph
                .ancestry_walk_visits
                .load(std::sync::atomic::Ordering::Relaxed);
            let seen = self.dominates(node, subject, other);
            #[cfg(test)]
            self.graph.checkpoint_reaches_visits.fetch_add(
                self.graph
                    .ancestry_walk_visits
                    .load(std::sync::atomic::Ordering::Relaxed)
                    .saturating_sub(visits_before),
                std::sync::atomic::Ordering::Relaxed,
            );
            return seen;
        };
        let record = self.record(node);
        let earlier = self.record(other);
        if earlier.depth >= record.depth
            || (earlier.chain == record.chain && earlier.seq() >= record.seq())
        {
            return false;
        }
        kept.binary_search(&earlier.id()).is_ok()
    }

    /// Test oracle: [`Self::checkpoints_seen`] before it kept each
    /// checkpoint's coverage, walking every pair.
    #[cfg(test)]
    fn checkpoints_seen_pairwise(
        &self,
        node: NodeId,
        previous_id: Option<RoomOperationId>,
        previous: Option<NodeId>,
    ) -> SeenCheckpoints {
        let subject = SubjectId::of(&subject::checkpoint_subject(self.record(node).channel()));
        let author = self.record(node).author();
        let mut seen = SeenCheckpoints {
            not_latest: false,
            own_base: (0, 0),
        };
        let mut past = Vec::new();
        for other in self.subject(subject).iter().copied() {
            let Action::GovernanceCheckpoint(earlier) = &self.record(other).action else {
                continue;
            };
            if other == node
                || self.record(other).author() != author
                || !self.dominates(node, subject, other)
            {
                continue;
            }
            past.push(other);
            let verdict = self.verdict(other);
            if !verdict.is_admitted() || Some(other) == previous || older_version(earlier) {
                continue;
            }
            let repeated = earlier.previous == previous_id;
            let newer = verdict.is_effective()
                && previous.is_none_or(|previous| self.dominates(other, subject, previous));
            seen.not_latest |= repeated || newer;
        }
        seen.own_base = checkpoint::own_base(self.graph, past, author);
        seen
    }

    /// An approval of a held message (test round 1, T34): `moderate_messages`
    /// and access to its channel, which must exist. What it names is content
    /// governance never reads; a second approval of one revision changes
    /// nothing.
    fn message_approved(&self, node: NodeId) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let Some(channel) = self.record(node).channel() else {
            return Ok(reject(Reason::InvalidPayload));
        };
        self.channel_exists(channel)?;
        self.require_channel(
            node,
            RoomPermissions::MODERATE_MESSAGES,
            Reason::MessageApprovalPermissionDenied,
        )
    }

    /// A purge of `subject`'s messages (P-MODERATION-SCALE section 2):
    /// `delete_others_messages`, within the role order a denial follows --
    /// never the owner it faces, and an Admin it had seen only by the owner.
    fn purged(&self, node: NodeId, subject: AccountId) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let standing = self.standing(node)?;
        let verdict = standing.verdict(
            RoomPermissions::DELETE_OTHERS_MESSAGES,
            Reason::PurgePermissionDenied,
        );
        if !verdict.is_admitted() {
            return Ok(verdict);
        }
        if self.owner_facing(node, subject) {
            return Ok(no_effect(Reason::OwnerCannotBePurged));
        }
        if !verdict.is_effective() || standing.owner {
            return Ok(verdict);
        }
        if self.subject_is_admin(node, subject) || self.admin_racing(node, subject) {
            return Ok(no_effect(Reason::PrivilegedSubject));
        }
        Ok(verdict)
    }

    /// A member's timeout (moderation pack, 2026-11-27): its author needs
    /// `moderate_members`, it may end no later than a week after it was
    /// signed, and it follows the role order a purge follows -- one facing
    /// the owner has no effect, nor has one of an Admin by anyone but the
    /// owner.
    fn timed_out(
        &self,
        node: NodeId,
        timeout: &hub_core::room_moderation_controls::RoomMemberTimedOutAction,
    ) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        if !crate::content_moderation::timeout_until_allowed(
            timeout.until_ms,
            self.record(node).body().created_at_ms,
        ) {
            return Ok(reject(Reason::TimeoutTooLong));
        }
        let subject = timeout.subject_account_id;
        let standing = self.standing(node)?;
        let verdict = standing.verdict(
            RoomPermissions::MODERATE_MEMBERS,
            Reason::TimeoutPermissionDenied,
        );
        if !verdict.is_admitted() {
            return Ok(verdict);
        }
        if self.owner_facing(node, subject) {
            return Ok(no_effect(Reason::OwnerCannotBeTimedOut));
        }
        if !verdict.is_effective() || standing.owner {
            return Ok(verdict);
        }
        if self.subject_is_admin(node, subject) || self.admin_racing(node, subject) {
            return Ok(no_effect(Reason::PrivilegedSubject));
        }
        Ok(verdict)
    }

    /// A prune of a channel's content (P-MODERATION-SCALE section 3): the
    /// channel must exist, and its author needs `manage_channels` and
    /// `delete_others_messages` and access there, as for the channel's
    /// other settings.
    fn pruned(&self, node: NodeId) -> Judged<GovernanceVerdict> {
        let Some(channel) = self.record(node).channel() else {
            return Ok(reject(ScopedRejectReason::InvalidPayload));
        };
        // Space red team (data loss #2): a cutoff past the prune's own signed time and the
        // allowed skew would cover the channel's future; every member refuses it alike.
        if let Action::ContentPruned(action) = &self.record(node).action
            && !crate::content_moderation::prune_cutoff_allowed(
                action.before_ms,
                self.record(node).body().created_at_ms,
            )
        {
            return Ok(reject(ScopedRejectReason::PruneCutoffAfterSigning));
        }
        self.channel_exists(channel)?;
        self.require_channel(
            node,
            RoomPermissions::MANAGE_CHANNELS.union(RoomPermissions::DELETE_OTHERS_MESSAGES),
            ScopedRejectReason::PrunePermissionDenied,
        )
    }

    /// Hostile audit GV-1: the authors the effective prune `node` spares, ascending, by the role
    /// order a purge follows -- none for the owner's prune; otherwise the owner it faces and
    /// every Admin to it, an Admin's own prune sparing the other Admins too. Its author is never
    /// spared from its own prune. Read through the ownership chain and every Admin appointment,
    /// so a later record that changes the answer judges it again.
    pub(super) fn prune_spared(&self, node: NodeId) -> Vec<AccountId> {
        if matches!(self.standing(node), Ok(standing) if standing.owner) {
            return Vec::new();
        }
        let author = self.record(node).author();
        let mut candidates: std::collections::BTreeSet<AccountId> = self
            .ownership_chain()
            .iter()
            .filter_map(|link| ownership_of(self.graph, *link).map(|(owner, _)| owner))
            .collect();
        for appointment in self.bucket(Watch::AdminAppointments) {
            if let Action::AdminAppointed(action) = &self.record(*appointment).action {
                candidates.insert(action.subject_account_id);
            }
        }
        candidates
            .into_iter()
            .filter(|account| *account != author)
            .filter(|account| {
                self.owner_facing(node, *account)
                    || self.subject_is_admin(node, *account)
                    || self.admin_racing(node, *account)
            })
            .collect()
    }

    /// Whether `account` is an Admin to `node`, a denial or purge acting on
    /// it: one of its incarnations is, by [`Ctx::role_subject_is_admin`] --
    /// what the record's clock, frontier or causal past had seen, never an
    /// optional `ADMIN` read its author may leave out.
    fn subject_is_admin(&self, node: NodeId, account: AccountId) -> bool {
        self.incarnations(account).into_iter().any(|incarnation| {
            self.role_subject_is_admin(node, account, self.record(incarnation).id())
        })
    }

    /// Whether an effective Admin appointment of `account` races `node`, a
    /// denial or purge: neither had seen the other (adversarial review
    /// 2026-11-12, G1). Such an Admin is one to the record, as an owner it
    /// faces is (see [`Ctx::owner_facing`]): a moderator lagging its frontier
    /// on purpose cannot deny or purge an Admin by not seeing the
    /// appointment.
    fn admin_racing(&self, node: NodeId, account: AccountId) -> bool {
        self.incarnations(account).into_iter().any(|incarnation| {
            let subject = SubjectId::Admin(self.record(incarnation).id());
            self.effective_of(subject).any(|appointment| {
                matches!(
                    &self.record(appointment).action,
                    Action::AdminAppointed(action) if action.subject_account_id == account
                ) && !self.dominates(node, subject, appointment)
                    && !self.frontier_contains(node, appointment)
                    && !self.graph.in_past(node, appointment)
                    && !self.graph.in_past(appointment, node)
            })
        })
    }

    /// A role target's Admin class cannot be hidden by omitting its optional
    /// ADMIN read. Existing causal parents/frontiers prove its position too;
    /// no additional header subject is required from legacy records.
    fn role_subject_is_admin(
        &self,
        node: NodeId,
        account: AccountId,
        membership: RoomOperationId,
    ) -> bool {
        let subject = SubjectId::Admin(membership);
        let seen = |other| {
            self.dominates(node, subject, other)
                || self.frontier_contains(node, other)
                || self.graph.in_past(node, other)
        };
        if self
            .lookup(membership)
            .is_some_and(|incarnation| self.ended_by(account, incarnation).into_iter().any(seen))
        {
            return false;
        }
        self.effective_of(subject).any(|appointment| {
            matches!(
                &self.record(appointment).action,
                Action::AdminAppointed(action) if action.subject_account_id == account
            ) && seen(appointment)
                && !self.removals(appointment).into_iter().any(seen)
        })
    }

    /// A kick, ban or leave (today's `authorize_denial`). One of an owner it
    /// faces has no effect (plan slice S38; see [`Ctx::owner_facing`]).
    fn denial(
        &self,
        node: NodeId,
        kind: RoomScopedDenialKind,
        subject: AccountId,
        membership: Option<RoomOperationId>,
    ) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let record = self.record(node);
        if validate_scoped_denial_context(&record.operation).is_err() {
            return Ok(reject(Reason::InvalidDenialContext));
        }
        if let Some(membership) = membership {
            let founding = self.lookup(membership).ok_or_else(|| missing(membership))?;
            if !self.founds_incarnation(founding, subject) {
                return Ok(reject(Reason::DenialMembershipMismatch));
            }
        }
        let (needed, denied) = if kind == RoomScopedDenialKind::GRANT_REVOKED {
            (RoomPermissions::KICK, Reason::KickPermissionDenied)
        } else if kind == RoomScopedDenialKind::ACCOUNT_BANNED {
            (RoomPermissions::BAN, Reason::BanPermissionDenied)
        } else {
            (RoomPermissions::NONE, Reason::DenialMembershipMismatch)
        };
        let standing = self.standing(node)?;
        let verdict = standing.verdict(needed, denied);
        if !verdict.is_admitted() {
            return Ok(verdict);
        }
        // Every denial, a leave included, meets the owner it faces (ADR 0063
        // F6): a leave from the heir's lagging device that had not seen the
        // acceptance meets the new owner, so no leave hands the Space back
        // over the head of a later owner.
        let leave = kind == RoomScopedDenialKind::MEMBER_LEFT;
        if self.owner_facing(node, subject) {
            return Ok(no_effect(Reason::OwnerCannotBeDenied));
        }
        if !verdict.is_effective() || leave || standing.owner {
            return Ok(verdict);
        }
        if self.subject_is_admin(node, subject) || self.admin_racing(node, subject) {
            return Ok(no_effect(Reason::PrivilegedSubject));
        }
        Ok(verdict)
    }

    /// An unban (today's `authorize_observed_unban`): of bans of its subject
    /// it had seen.
    fn unban(
        &self,
        node: NodeId,
        account: AccountId,
        bans: &[RoomOperationId],
    ) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let subject = SubjectId::Member(account);
        let mut missing = Vec::new();
        let mut named = Vec::new();
        for ban_id in bans {
            match self.lookup(*ban_id) {
                None => missing.push(*ban_id),
                Some(ban) => named.push(ban),
            }
        }
        if !missing.is_empty() {
            return Err(GovernanceVerdict::Pending(GovernanceWait::Missing(missing)));
        }
        for ban in &named {
            let bans_subject = matches!(
                &self.record(*ban).action,
                Action::Denial(denial)
                    if denial.kind == RoomScopedDenialKind::ACCOUNT_BANNED
                        && denial.subject_account_id == account
            );
            if !bans_subject {
                return Ok(reject(Reason::InvalidUnbanContext));
            }
            if !self.verdict(*ban).is_admitted() {
                return Err(dependency());
            }
        }
        if named.iter().any(|ban| !self.dominates(node, subject, *ban)) {
            return Ok(reject(Reason::UnbanDoesNotCoverBan));
        }
        self.require(node, RoomPermissions::UNBAN, Reason::UnbanPermissionDenied)
    }

    /// The role's mask as a record reads it (today's `RoleView::role_mask`):
    /// its effective writes that had not seen the record, their heads
    /// intersected.
    fn mask_at(&self, node: NodeId, role: RoomOperationId) -> RoomPermissions {
        let subject = SubjectId::Role(role);
        let unseen: Vec<NodeId> = self
            .role_snapshot(role)
            .writes
            .iter()
            .copied()
            .filter(|write| {
                *write != node
                    && !self.dominates(*write, subject, node)
                    && !self.frontier_contains(*write, node)
            })
            .collect();
        maxima_of(self.graph, subject, &unseen)
            .iter()
            .map(|write| self.mask_of(*write))
            .reduce(RoomPermissions::intersection)
            .unwrap_or(RoomPermissions::NONE)
    }

    /// Whether `later` had seen `node`: `node` itself, in a loss's frontier,
    /// in `later`'s causal past in its own scope, or held by its anchor.
    fn had_seen(&self, later: NodeId, node: NodeId) -> bool {
        later == node
            || self.frontier_contains(later, node)
            || if self.record(later).body().scope == self.record(node).body().scope {
                self.graph.contains(self.graph.past_frontier(later), node)
            } else {
                self.anchor_head_holds(later, node)
            }
    }

    /// Hostile audit of land/c2 (onboarding): what `role` carries beyond its
    /// mask as `node` reads it, as [`Self::mask_at`] reads the mask -- from
    /// the records that had not seen `node`: the allow bits of the latest
    /// versions of every channel or category override targeting the role,
    /// joined, and whether an access grant names the role that no revocation
    /// of the same standing ended. A record signed after `node` that had seen
    /// it never changes its verdict. One read of the role's own targets
    /// ([`Watch::RoleTargets`]).
    fn role_extras_at(&self, node: NodeId, role: RoomOperationId) -> (RoomPermissions, bool) {
        let mut versions: BTreeMap<SubjectId, Vec<NodeId>> = BTreeMap::new();
        let mut grants = Vec::new();
        let mut revoked = BTreeSet::new();
        for target in self.effective_in(Watch::RoleTargets(role)) {
            if self.had_seen(target, node) {
                continue;
            }
            match &self.record(target).action {
                Action::ChannelAccessGranted(_) => grants.push(self.record(target).id()),
                Action::ChannelAccessRevoked(revocation) => {
                    revoked.insert(revocation.grant_operation_id);
                }
                _ => {
                    if let Some(subject) = self.override_subject(target) {
                        versions.entry(subject).or_default().push(target);
                    }
                }
            }
        }
        let allow = versions
            .into_iter()
            .flat_map(|(subject, versions)| maxima_of(self.graph, subject, &versions))
            .filter_map(|version| override_pair(&self.record(version).action))
            .fold(RoomPermissions::NONE, |allow, (_, bits, _)| {
                allow.union(bits)
            });
        let access = grants.iter().any(|grant| !revoked.contains(grant));
        (allow, access)
    }

    /// Space onboarding: setting it needs `manage_space`; offering a role is
    /// granting it (hostile audit of land/c2), so its author also passes
    /// [`Self::require_grant`] for every bit each offered role carries at the
    /// record -- its mask, its channel and category override allows -- and
    /// `manage_channels` for a role an access grant names.
    fn onboarding_set(
        &self,
        node: NodeId,
        set: &hub_core::room_onboarding::RoomOnboardingSetAction,
    ) -> Judged<GovernanceVerdict> {
        let verdict = self.require(
            node,
            RoomPermissions::MANAGE_SPACE,
            ScopedRejectReason::OnboardingPermissionDenied,
        )?;
        if !verdict.is_effective() || set.self_roles.as_slice().is_empty() {
            return Ok(verdict);
        }
        let mut bits = RoomPermissions::NONE;
        let mut wide = false;
        for role in set.self_roles.as_slice() {
            let (allow, access) = self.role_extras_at(node, *role);
            bits = bits.union(self.mask_at(node, *role)).union(allow);
            wide |= !hub_core::room_onboarding::ONBOARDING_SELF_ROLE_PERMISSIONS.contains(allow);
            if access {
                bits = bits.union(RoomPermissions::MANAGE_CHANNELS);
            }
        }
        let verdict = self.require_grant(node, bits)?;
        // Review M1: an offered role whose overrides allow more than taking part is never
        // self-assignable, so the offer has no effect rather than each assignment checking.
        if verdict.is_effective() && wide {
            return Ok(no_effect(ScopedRejectReason::OnboardingSelfRoleTooWide));
        }
        Ok(verdict)
    }

    fn role_updated(
        &self,
        node: NodeId,
        role: RoomOperationId,
        permissions: RoomPermissions,
    ) -> Judged<GovernanceVerdict> {
        self.role_standing(node, role)?;
        // Hostile audit GV-2: an update needs every bit of the new mask and every bit it drops
        // from the versions it supersedes (no walk of the role's history).
        self.require_grant(node, permissions.union(self.removed_bits(node)))
    }

    /// A role assignment (today's `authorize_role_assigned`).
    fn role_assigned(
        &self,
        node: NodeId,
        role: RoomOperationId,
        account: AccountId,
        membership: RoomOperationId,
    ) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        self.role_standing(node, role)?;
        self.grant_membership(account, membership)?;
        // A member's own assignment of a role that could be self-assignable
        // which the onboarding does not offer it (withdrawn concurrently, no
        // acceptance yet) has no effect rather than rejecting its chain.
        let self_shaped = self.record(node).author() == account
            && hub_core::room_onboarding::ONBOARDING_SELF_ROLE_PERMISSIONS
                .contains(self.mask_at(node, role));
        let verdict = if self.self_assigns(node, role, account, membership) {
            self.require(node, RoomPermissions::NONE, Reason::RolePermissionDenied)?
        } else {
            match self.require_grant(node, self.mask_at(node, role))? {
                GovernanceVerdict::Reject(_) if self_shaped => {
                    no_effect(Reason::RolePermissionDenied)
                }
                verdict => verdict,
            }
        };
        if !verdict.is_effective() {
            return Ok(verdict);
        }
        let deleted_concurrently = self
            .deletions(role)
            .into_iter()
            .any(|deletion| !self.frontier_contains(deletion, node));
        let subject = SubjectId::Assign(membership, role);
        let removed_concurrently = self.effective_of(subject).any(|removal| {
            matches!(self.record(removal).action, Action::RoleUnassigned(_))
                && !self.frontier_contains(removal, node)
                && !self.dominates(node, subject, removal)
        });
        if deleted_concurrently || removed_concurrently {
            return Ok(no_effect(Reason::ConcurrentRemoval));
        }
        let standing = self.standing(node)?;
        if !standing.owner && self.owner_facing(node, account) {
            return Ok(no_effect(Reason::PrivilegedSubject));
        }
        if !standing.owner
            && !standing.admin
            && self.role_subject_is_admin(node, account, membership)
        {
            return Ok(no_effect(Reason::PrivilegedSubject));
        }
        Ok(GovernanceVerdict::Effective)
    }

    /// Space onboarding: whether `node`, a role assignment, is its author
    /// giving its membership `membership` the self-assignable `role`, which
    /// then needs no permission. All of:
    ///
    /// - the role's permissions stay within [`ONBOARDING_SELF_ROLE_PERMISSIONS`]
    ///   (its overrides cannot widen it: [`Ctx::widens_a_self_role`] and
    ///   [`Ctx::onboarding_set`] refuse that, one check per override, never
    ///   one per assignment -- review M1);
    /// - an effective acceptance of `membership` lies in `node`'s causal past
    ///   (its batch or before): roles are chosen in the flow, never alone;
    /// - the onboarding in force for it -- the latest effective version
    ///   signed no later than it plus the skew or in its causal past
    ///   ([`Ctx::guard_in_force`]), never one that had seen it -- is on and
    ///   lists the role;
    /// - no other effective version that had not seen `node` withdraws the
    ///   role (is off or does not list it): a withdrawal concurrent with the
    ///   assignment refuses it, as a lagging kick voids a join it had not
    ///   seen, so an assignment backdated past a withdrawal gains nothing.
    ///   A version that had seen the assignment never judges it, so a later
    ///   withdrawal never revokes an assignment its author saw.
    ///
    /// Read from the onboarding's and the acceptance's subjects, so a record
    /// arriving later judges it again. The two never wait on each other: a
    /// version judging `node` has not seen it.
    ///
    /// [`ONBOARDING_SELF_ROLE_PERMISSIONS`]: hub_core::room_onboarding::ONBOARDING_SELF_ROLE_PERMISSIONS
    fn self_assigns(
        &self,
        node: NodeId,
        role: RoomOperationId,
        account: AccountId,
        membership: RoomOperationId,
    ) -> bool {
        if self.record(node).author() != account
            || !hub_core::room_onboarding::ONBOARDING_SELF_ROLE_PERMISSIONS
                .contains(self.mask_at(node, role))
        {
            return false;
        }
        let accepted = self
            .effective_of(SubjectId::Onboarded(membership))
            .any(|acceptance| {
                matches!(
                    self.record(acceptance).action,
                    Action::OnboardingAccepted(_)
                ) && self.graph.reaches_memo(node, acceptance)
            });
        if !accepted {
            return false;
        }
        let subject =
            SubjectId::SpaceField(hub_core::room_scoped_governance::SpaceField::Onboarding.code());
        let mut latest: Option<((u64, RoomOperationId), bool)> = None;
        for version in self.effective_of(subject) {
            let record = self.record(version);
            let Action::OnboardingSet(set) = &record.action else {
                continue;
            };
            let lists = set.enabled && set.self_assignable(role);
            // A version that had seen the assignment never judges it.
            if self.graph.contains(self.graph.past_frontier(version), node) {
                continue;
            }
            if !self.guard_in_force(node, version) {
                // Concurrent and signed after it: a withdrawal refuses it.
                if !lists {
                    return false;
                }
                continue;
            }
            let key = (record.body().created_at_ms, record.id());
            if latest.is_none_or(|(latest, _)| key > latest) {
                latest = Some((key, lists));
            }
        }
        latest.is_some_and(|(_, lists)| lists)
    }

    /// When the incarnation `incarnation` joined (P-MODERATION-SCALE section
    /// 6): the later of its acceptance's and its invite's signed times, the
    /// issuer signing the invite's so a joiner cannot move it; `None` for the
    /// founder's genesis. The one join time every gate reads: the state's
    /// (`GovernanceState::joined_at`, which the content gate and pacing use)
    /// and the onboarding hold on governance records ([`Ctx::onboarding_holds`]).
    pub(super) fn joined_at(&self, incarnation: NodeId) -> Option<u64> {
        let record = self.record(incarnation);
        let Action::TargetInviteAccepted(acceptance) = &record.action else {
            return None;
        };
        let invited_at = self
            .lookup(acceptance.invite_operation_id)
            .map_or(0, |invite| self.record(invite).body().created_at_ms);
        Some(record.body().created_at_ms.max(invited_at))
    }

    /// Space onboarding: whether the onboarding gate holds `node`'s author
    /// at `node`, as the content gate holds its posts: the version in force
    /// for `node` ([`Ctx::guard_in_force`]: signed by its time plus the skew,
    /// or in its causal past) is on and asks the author's incarnation -- its
    /// latest one `node` had seen, joined at the later of its acceptance's
    /// and its invite's signed times -- and no effective acceptance of that
    /// incarnation signed by `node`'s time plus the skew, or in its causal
    /// past, names its required version or a later one; and the author
    /// holds no `manage_space` there (the owner and Admins never are held).
    /// Read from the onboarding's and the acceptance's subjects.
    fn onboarding_holds(&self, node: NodeId) -> Judged<bool> {
        let Some(version) = self.onboarding_in_force(node) else {
            return Ok(false);
        };
        let Action::OnboardingSet(set) = &self.record(version).action else {
            return Ok(false);
        };
        if !set.enabled {
            return Ok(false);
        }
        let author = self.record(node).author();
        // GOV-09: only an incarnation `node` had seen is the one it was
        // signed under; a later rejoin never re-judges what an earlier
        // incarnation signed (the genesis every record has seen).
        let member = SubjectId::Member(author);
        let Some(incarnation) = self
            .incarnations_seen_by(node, author)
            .into_iter()
            .filter(|incarnation| {
                !self.is_acceptance_of(*incarnation, author)
                    || self.dominates(node, member, *incarnation)
            })
            .max_by_key(|incarnation| {
                let record = self.record(*incarnation);
                (record.body().created_at_ms, record.id())
            })
        else {
            return Ok(false);
        };
        let incarnation_record = self.record(incarnation);
        // The founder's genesis has no join time: the owner is never held.
        let Some(joined_at) = self.joined_at(incarnation) else {
            return Ok(false);
        };
        if joined_at < set.applies_from_ms {
            return Ok(false);
        }
        let bound = self
            .record(node)
            .body()
            .created_at_ms
            .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
        let accepted = self
            .effective_of(SubjectId::Onboarded(incarnation_record.id()))
            .any(|accepted| {
                let record = self.record(accepted);
                matches!(
                    &record.action,
                    Action::OnboardingAccepted(action)
                        if action.accepted_version >= set.required_version
                ) && (record.body().created_at_ms <= bound
                    || self.graph.reaches_memo(node, accepted))
            });
        if accepted {
            return Ok(false);
        }
        Ok(!self.standing(node)?.holds(RoomPermissions::MANAGE_SPACE))
    }

    /// Space onboarding: the version in force for `node` -- the latest
    /// effective one signed no later than it plus the skew or in its causal
    /// past ([`Ctx::guard_in_force`]).
    fn onboarding_in_force(&self, node: NodeId) -> Option<NodeId> {
        let subject =
            SubjectId::SpaceField(hub_core::room_scoped_governance::SpaceField::Onboarding.code());
        let mut latest: Option<((u64, RoomOperationId), NodeId)> = None;
        for version in self.effective_of(subject) {
            let record = self.record(version);
            if !matches!(record.action, Action::OnboardingSet(_))
                || !self.guard_in_force(node, version)
            {
                continue;
            }
            let key = (record.body().created_at_ms, record.id());
            if latest.is_none_or(|(latest, _)| key > latest) {
                latest = Some((key, version));
            }
        }
        latest.map(|(_, version)| version)
    }

    /// Space onboarding: a member's acceptance names one of its own
    /// membership incarnations, and its author is a member here. One that
    /// names no higher version than an effective acceptance of the same
    /// incarnation in its causal past is refused, so the kept acceptances
    /// grow with re-asks, never with repeats. Hostile audit of land/c2:
    /// acceptances are latest-state. One has effect only while an onboarding
    /// in force for it ([`Ctx::onboarding_in_force`]) is on and asks its
    /// version or a later one, and no effective acceptance of the same
    /// incarnation earlier by (signed time, id) names its version or a later
    /// one: an incarnation keeps at most one acceptance per required version
    /// the Space ever asked, however many a modified client signs.
    fn onboarding_accepted(
        &self,
        node: NodeId,
        membership: RoomOperationId,
        version: u32,
    ) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let author = self.record(node).author();
        let founding = self.lookup(membership).ok_or_else(|| missing(membership))?;
        if !self.founds_incarnation(founding, author) {
            return Ok(reject(Reason::OnboardingMembershipMismatch));
        }
        self.rests_on(founding)?;
        let repeats = self
            .effective_of(SubjectId::Onboarded(membership))
            .any(|earlier| {
                earlier != node
                    && matches!(
                        &self.record(earlier).action,
                        Action::OnboardingAccepted(action) if action.accepted_version >= version
                    )
                    && self.graph.reaches_memo(node, earlier)
            });
        if repeats {
            return Ok(reject(Reason::OnboardingAlreadyAccepted));
        }
        let verdict = self.require(
            node,
            RoomPermissions::NONE,
            Reason::OnboardingMembershipMismatch,
        )?;
        if !verdict.is_effective() {
            return Ok(verdict);
        }
        let asked = self.onboarding_in_force(node).is_some_and(|in_force| {
            match &self.record(in_force).action {
                Action::OnboardingSet(set) => set.enabled && version <= set.required_version,
                _ => false,
            }
        });
        if !asked {
            return Ok(no_effect(Reason::OnboardingNotAsked));
        }
        let key = (
            self.record(node).body().created_at_ms,
            self.record(node).id(),
        );
        let kept_earlier = self
            .effective_of(SubjectId::Onboarded(membership))
            .any(|earlier| {
                let record = self.record(earlier);
                (record.body().created_at_ms, record.id()) < key
                    && matches!(
                        &record.action,
                        Action::OnboardingAccepted(action) if action.accepted_version >= version
                    )
            });
        if kept_earlier {
            return Ok(no_effect(Reason::OnboardingAlreadyAccepted));
        }
        Ok(verdict)
    }

    /// A role or Admin removal's grant (today's `removal_standing`): one it
    /// had seen.
    fn removal_standing(
        &self,
        node: NodeId,
        grant_id: RoomOperationId,
        binds: impl Fn(&Node) -> bool,
    ) -> Judged<NodeId> {
        let grant = self.lookup(grant_id).ok_or_else(|| missing(grant_id))?;
        if !binds(self.record(grant)) {
            return Err(reject(ScopedRejectReason::InvalidRoleContext));
        }
        let subject = self
            .grant_subject(grant)
            .ok_or_else(|| reject(ScopedRejectReason::InvalidRoleContext))?;
        if !self.dominates(node, subject, grant) {
            return Err(reject(ScopedRejectReason::RoleReferenceNotCovered));
        }
        self.rests_on(grant)?;
        Ok(grant)
    }

    fn role_unassigned(
        &self,
        node: NodeId,
        assignment_id: RoomOperationId,
    ) -> Judged<GovernanceVerdict> {
        let record = self.record(node);
        let assignment = self.removal_standing(node, assignment_id, |assignment| {
            validate_role_unassignment_context(&assignment.operation, &record.operation).is_ok()
        })?;
        let Action::RoleAssigned(action) = &self.record(assignment).action else {
            return Ok(reject(ScopedRejectReason::InvalidRoleContext));
        };
        let standing = self.standing(node)?;
        // Hostile audit GV-2: unassigning a role needs every bit it carries, as assigning does.
        let verdict = self.require_grant(node, self.mask_at(node, action.role_id))?;
        if verdict.is_effective()
            && !standing.owner
            && (self.owner_facing(node, action.subject_account_id)
                || (!standing.admin
                    && self.role_subject_is_admin(
                        node,
                        action.subject_account_id,
                        action.subject_membership_operation_id,
                    )))
        {
            return Ok(no_effect(ScopedRejectReason::PrivilegedSubject));
        }
        Ok(verdict)
    }

    fn admin_appointed(
        &self,
        node: NodeId,
        account: AccountId,
        membership: RoomOperationId,
    ) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        if !self.standing(node)?.owner {
            return Ok(self.not_owner(node, Reason::AdminPermissionDenied));
        }
        self.grant_membership(account, membership)?;
        if account == self.record(node).author() {
            return Ok(no_effect(Reason::PrivilegedSubject));
        }
        let subject = SubjectId::Admin(membership);
        let removed_concurrently = self.effective_of(subject).any(|removal| {
            matches!(self.record(removal).action, Action::AdminRemoved(_))
                && !self.frontier_contains(removal, node)
                && !self.dominates(node, subject, removal)
        });
        if removed_concurrently {
            return Ok(no_effect(Reason::ConcurrentRemoval));
        }
        Ok(GovernanceVerdict::Effective)
    }

    fn admin_removed(
        &self,
        node: NodeId,
        appointment_id: RoomOperationId,
    ) -> Judged<GovernanceVerdict> {
        let record = self.record(node);
        if !self.standing(node)?.owner {
            return Ok(self.not_owner(node, ScopedRejectReason::AdminPermissionDenied));
        }
        self.removal_standing(node, appointment_id, |appointment| {
            validate_admin_removal_context(&appointment.operation, &record.operation).is_ok()
        })?;
        Ok(GovernanceVerdict::Effective)
    }

    /// An ownership offer (ADR 0063): it binds -- never to its own author,
    /// to an incarnation of the heir -- its authority names an ownership
    /// record making its author owner, and that ownership stands at the
    /// offer (see [`Ctx::ownership_at`]): an offer the old owner signs
    /// outside the frontier of a contender of its link has no effect. Only
    /// the heir's acceptance moves the Space; the race reads no offer's
    /// verdict.
    fn ownership_offered(&self, node: NodeId) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let record = self.record(node);
        let Action::OwnershipOffered(offered) = &record.action else {
            return Ok(reject(Reason::InvalidOwnershipOfferContext));
        };
        if validate_ownership_offer_context(&record.operation).is_err() {
            return Ok(reject(Reason::InvalidOwnershipOfferContext));
        }
        let first = *record
            .header
            .authority
            .as_slice()
            .first()
            .ok_or_else(invalid_authority)?;
        let link = self.lookup(first).ok_or_else(|| missing(first))?;
        if !self.claims_ownership(node) {
            return Ok(reject(Reason::OwnershipOfferNotOwner));
        }
        let membership = offered.new_owner_membership_operation_id;
        let incarnation = self.lookup(membership).ok_or_else(|| missing(membership))?;
        if !self.founds_incarnation(incarnation, offered.new_owner_account_id) {
            return Ok(reject(Reason::InvalidOwnershipOfferContext));
        }
        Ok(match self.ownership_at(link, node, node, None)? {
            Held::Holds => GovernanceVerdict::Effective,
            _ => no_effect(Reason::OwnershipOfferNotOwner),
        })
    }

    /// An ownership acceptance (ADR 0063 section 4.1), in order: it binds
    /// its offer; the link the offer hands on has effect; it had seen no
    /// close of the offer; it is not late; it is the one contender of the
    /// link; and no kick, ban or leave of the heir's named incarnation lies
    /// in its frontier -- one it had not seen meets the new owner instead.
    /// A late, disputed or removed heir's acceptance leaves the link spent:
    /// the old owner never gets it back.
    fn ownership_accepted(&self, node: NodeId) -> Judged<GovernanceVerdict> {
        use ScopedRejectReason as Reason;
        let record = self.record(node);
        let Action::OwnershipAccepted(acceptance) = &record.action else {
            return Ok(reject(Reason::InvalidOwnershipAcceptanceContext));
        };
        let offer_id = acceptance.offer_operation_id;
        if self.lookup(offer_id).is_none() {
            return Err(missing(offer_id));
        }
        let Some(offer) = self.acceptance_binds(node) else {
            return Ok(reject(Reason::InvalidOwnershipAcceptanceContext));
        };
        if self.gate(offer).is_some() {
            return Err(dependency());
        }
        if !self.offer_binds(offer) {
            return Ok(no_effect(Reason::IneffectiveReference));
        }
        let Some(link) = self.link_of(offer) else {
            return Err(dependency());
        };
        self.rests_on_link(link)?;
        if self
            .closes_of(offer)
            .any(|close| self.frontier_contains(node, close))
        {
            return Ok(no_effect(Reason::OwnershipOfferClosed));
        }
        if !self.open_acceptance_list(link).contains(&node) {
            return Ok(no_effect(Reason::OwnershipAlreadyHandedOver));
        }
        match self.contenders(link).as_slice() {
            [contender] if self.record(*contender).author() == record.author() => {}
            [_] => return Ok(no_effect(Reason::OwnershipOfferClosed)),
            _ => return Ok(no_effect(Reason::OwnershipDisputed)),
        }
        let Action::OwnershipOffered(offered) = &self.record(offer).action else {
            return Ok(reject(Reason::InvalidOwnershipAcceptanceContext));
        };
        let membership = offered.new_owner_membership_operation_id;
        let incarnation = self.lookup(membership).ok_or_else(|| missing(membership))?;
        let removed = self
            .takers(record.author(), incarnation)
            .into_iter()
            .any(|denial| self.frontier_contains(node, denial));
        Ok(if removed {
            no_effect(Reason::OwnershipTargetNotMember)
        } else {
            GovernanceVerdict::Effective
        })
    }

    /// A close of an ownership offer (ADR 0063): it binds when its author is
    /// the offering account or the heir. It needs no standing, as a leave
    /// needs none; its only effects are on the acceptances that had seen it
    /// and on a dispute its heir steps back from.
    fn ownership_offer_closed(&self, node: NodeId) -> GovernanceVerdict {
        let record = self.record(node);
        let Action::OwnershipOfferClosed(close) = &record.action else {
            return reject(ScopedRejectReason::InvalidOwnershipClosureContext);
        };
        let Some(offer) = self.lookup(close.offer_operation_id) else {
            return missing(close.offer_operation_id);
        };
        if validate_ownership_offer_closed_context(&self.record(offer).operation, &record.operation)
            .is_err()
        {
            return reject(ScopedRejectReason::InvalidOwnershipClosureContext);
        }
        GovernanceVerdict::Effective
    }

    // ---- Current state ------------------------------------------------

    /// `account`'s current membership incarnation (today's
    /// `ScopedSpaceState::membership`): the one the owner owns the Space
    /// under, else the latest of its effective ones no denial ended, by time
    /// then id, while no ban holds the account. Two live ones exist only
    /// when neither acceptance had seen the other (see
    /// [`Ctx::acceptance_alone`]), and the next kick or leave ends both.
    pub(super) fn current_membership(&self, account: AccountId) -> Option<NodeId> {
        if self.owner() == Some(account) {
            return self.owner_incarnation();
        }
        let banned = self
            .denials_of(account)
            .into_iter()
            .any(|denial| self.is_ban(denial) && !self.lifted(account, denial));
        if banned {
            return None;
        }
        self.incarnations(account)
            .into_iter()
            .filter(|incarnation| self.ended_by(account, *incarnation).is_empty())
            .max_by_key(|incarnation| {
                let record = self.record(*incarnation);
                (record.body().created_at_ms, record.id())
            })
    }

    /// Whether `grant` stands now: effective and no valid removal ended it.
    fn grant_stands(&self, grant: NodeId) -> bool {
        self.record(grant).verdict.is_effective() && self.removals(grant).is_empty()
    }

    pub(super) fn is_admin(&self, account: AccountId) -> bool {
        let Some(membership) = self.current_membership(account) else {
            return false;
        };
        let membership_id = self.record(membership).id();
        self.effective_of(SubjectId::Admin(membership_id))
            .any(|appointment| {
                matches!(self.record(appointment).action, Action::AdminAppointed(_))
                    && self.grant_stands(appointment)
            })
    }

    /// Every role `account` holds now.
    pub(super) fn member_roles(&self, account: AccountId) -> BTreeSet<RoomOperationId> {
        let Some(membership) = self.current_membership(account) else {
            return BTreeSet::new();
        };
        let membership_id = self.record(membership).id();
        self.effective_in(Watch::AssignOf(membership_id))
            .filter_map(|assignment| match &self.record(assignment).action {
                Action::RoleAssigned(action) if self.grant_stands(assignment) => {
                    Some(action.role_id)
                }
                _ => None,
            })
            .filter(|role| self.deletions(*role).is_empty())
            .collect()
    }

    pub(super) fn permission_of(&self, account: AccountId) -> Option<RoomPermissions> {
        self.space().ok()?;
        let default = self.everyone_mask();
        self.current_membership(account)?;
        if self.owner() == Some(account) || self.is_admin(account) {
            return Some(RoomPermissions::ALL_ASSIGNABLE);
        }
        Some(
            self.member_roles(account)
                .into_iter()
                .fold(default, |held, role| held.union(self.role_mask(role))),
        )
    }

    /// Whether an effective access grant is live: no valid revocation names
    /// it.
    pub(super) fn access_live(&self, channel: RoomChannelId, grant: NodeId) -> bool {
        self.access_revocations(channel, grant).is_empty()
    }

    /// How `account` may use `channel` now (today's
    /// `ScopedSpaceState::channel_access`).
    pub(super) fn current_channel_access(
        &self,
        account: AccountId,
        channel: RoomChannelId,
    ) -> Option<RoomChannelAccessMode> {
        self.channel_genesis(channel)?;
        let membership = self.current_membership(account)?;
        if self.owner() == Some(account) || self.is_admin(account) {
            return Some(RoomChannelAccessMode::READ_WRITE);
        }
        let membership_id = self.record(membership).id();
        let roles = self.member_roles(account);
        let mut level = AccessLevel::None;
        for grant in self.effective_in(Watch::AccessOf(channel)) {
            let Action::ChannelAccessGranted(action) = &self.record(grant).action else {
                continue;
            };
            let reaches = match action.grantee {
                RoomChannelAccessGrantee::Member {
                    account_id,
                    membership_operation_id,
                } => account_id == account && membership_operation_id == membership_id,
                RoomChannelAccessGrantee::Role { role_id } => roles.contains(&role_id),
                RoomChannelAccessGrantee::Everyone => true,
            };
            if reaches && self.access_live(channel, grant) {
                level = level.max(level_of(action.mode));
            }
        }
        mode_of(level)
    }

    /// The frontiers below which a chain's records do not count against the
    /// store bound: those of the valid denials taking its author's latest incarnation -- the one no
    /// other incarnation of the author had seen -- while every incarnation
    /// is taken (erratum E6: a later valid incarnation lifts it). A record
    /// inside any of them is below the floor. None for a chain of another
    /// scope, or an author no loss removed.
    pub(super) fn removal_floor(&self, chain: usize) -> Vec<&'a Derived> {
        let chain = &self.graph.chains[chain];
        if chain.scope.kind != RoomScopeKind::SPACE_GOVERNANCE {
            return Vec::new();
        }
        let frontier_of = |loss: NodeId| self.record(loss).frontier.as_ref();
        let incarnations = self.incarnations(chain.account);
        let mut taken = Vec::new();
        for incarnation in &incarnations {
            let takers = self.takers(chain.account, *incarnation);
            if takers.is_empty() {
                return Vec::new();
            }
            taken.push((*incarnation, takers));
        }
        let member = SubjectId::Member(chain.account);
        taken
            .into_iter()
            .filter(|(incarnation, _)| {
                !incarnations
                    .iter()
                    .any(|other| self.dominates(*other, member, *incarnation))
            })
            .flat_map(|(_, takers)| takers)
            .filter_map(frontier_of)
            .collect()
    }
}

/// ADR 0061: the target, allow and deny of a channel's or a category's
/// override record.
pub(super) fn override_pair(
    action: &Action,
) -> Option<(
    hub_core::room_permission_controls::RoomPermissionOverrideTarget,
    RoomPermissions,
    RoomPermissions,
)> {
    match action {
        Action::ChannelPermissionOverrideSet(action) => {
            Some((action.target, action.allow, action.deny))
        }
        Action::CategoryPermissionOverrideSet(action) => {
            Some((action.target, action.allow, action.deny))
        }
        _ => None,
    }
}

/// ADR 0061: a channel's own override subject for `target`, or its source
/// category's.
fn override_subject(
    channel: RoomChannelId,
    target: hub_core::room_permission_controls::RoomPermissionOverrideTarget,
    source: Option<RoomCategoryId>,
) -> SubjectId {
    match source {
        Some(category) => SubjectId::CategoryOverride(category, target),
        None => SubjectId::Override(channel, target),
    }
}

/// The comparable part of a checkpoint-past answer.
#[cfg(test)]
type CheckpointPast = Option<(bool, (u64, u64))>;

/// Test-only access to the two checkpoint-past answers, for the equality
/// test.
#[cfg(test)]
impl super::GovernanceEvaluator {
    /// The kept checkpoint-past answer for `operation_id`, as
    /// `(not_latest, own_base)`.
    pub(crate) fn checkpoint_seen_kept(&self, operation_id: RoomOperationId) -> CheckpointPast {
        self.checkpoint_seen_by(operation_id, false)
    }

    /// The pairwise checkpoint-past answer for `operation_id`, as
    /// `(not_latest, own_base)`.
    pub(crate) fn checkpoint_seen_pairwise(&self, operation_id: RoomOperationId) -> CheckpointPast {
        self.checkpoint_seen_by(operation_id, true)
    }

    fn checkpoint_seen_by(&self, operation_id: RoomOperationId, pairwise: bool) -> CheckpointPast {
        let node = self.graph.get(operation_id)?;
        let Action::GovernanceCheckpoint(checkpoint) = &self.graph.nodes[node].action else {
            return None;
        };
        let previous = checkpoint
            .previous
            .and_then(|previous| self.graph.get(previous));
        let ctx = Ctx::new(&self.graph, &self.cuts, self.now_ms);
        let seen = if pairwise {
            ctx.checkpoints_seen_pairwise(node, checkpoint.previous, previous)
        } else {
            ctx.checkpoints_seen(node, checkpoint.previous, previous)
        };
        Some((seen.not_latest, seen.own_base))
    }

    /// Test-only: the layer a rule reads for `operation_id` and the channel
    /// override `target`, for the chain-path test.
    pub(crate) fn as_of_layer_for_test(
        &self,
        operation_id: RoomOperationId,
        channel: RoomChannelId,
        target: hub_core::room_permission_controls::RoomPermissionOverrideTarget,
    ) -> (RoomPermissions, RoomPermissions) {
        let node = self.graph.get(operation_id).expect("the record is stored");
        Ctx::new(&self.graph, &self.cuts, self.now_ms).as_of_layer(
            node,
            channel,
            SubjectId::Override(channel, target),
        )
    }

    /// Test-only: how many as-of-layer reads took the one-chain path.
    pub(crate) fn as_of_layer_chain_hits_for_test(&self) -> u64 {
        as_of_layer_chain_hits()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plan slice S1's authority: `install_app` grants an app pin, and
    /// `manage_space` implies it.
    #[test]
    fn manage_space_implies_install_app() {
        let denied = ScopedRejectReason::InstallAppPermissionDenied;
        let standing = |mask| {
            Standing::settled(
                Some(mask),
                Some(mask),
                ScopedRejectReason::AfterDenialCutoff,
            )
        };
        for mask in [RoomPermissions::INSTALL_APP, RoomPermissions::MANAGE_SPACE] {
            assert_eq!(
                standing(mask).verdict_install_app(denied),
                GovernanceVerdict::Effective
            );
        }
        assert_eq!(
            standing(RoomPermissions::MANAGE_CHANNELS).verdict_install_app(denied),
            GovernanceVerdict::Reject(GovernanceRejectReason::Rule(denied))
        );
    }
}
