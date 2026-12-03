//! Keeping the [`GovernanceState`] one change at a time (P-SPACE-CHECKPOINTS
//! slice SC1, see the parent module).
//!
//! The state is split into parts, each computed alone through a judging
//! context that logs what it read:
//!
//! - the Space's own settings and its chain of ownership, computed whole on
//!   every change, since they read a handful of subjects;
//! - one part per record: what the record gives on its own -- its creation
//!   time, its standing, an invite, a denial, a role, an epoch, a grant --
//!   kept as the contributions it made, so it is taken back exactly when the
//!   record changes or leaves;
//! - one part per category and per channel: its current settings;
//! - one part per effective incarnation of an account: what every loss takes
//!   of it, and what the content judge reads of it (round 11);
//! - one part per account: its incarnations, membership, permissions, roles,
//!   bans, open invites and route, and its incarnations' rows gathered.
//!
//! The evaluator tells the tracker which records changed -- inserted,
//! present, judged again, ranked again or removed -- and the buckets they
//! write ([`StateTracker::touch`]); every part that read one is computed
//! again on the next [`StateTracker::apply`], records first, then
//! categories and channels, then incarnations, then accounts, which also
//! read what the record parts gave (founders, denials, invites, roles,
//! access grants). Nothing is computed for a record, incarnation or account
//! a change did not reach, so a join or a role change costs the parts of
//! its own subjects whatever the Space's size. A revocation of an access grant to everyone or to a role reaches
//! every member's part, since it takes from every one of them.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    channel_key_epoch::derive_channel_key_epoch_id,
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, RoomCategoryId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    limits::{ROOM_AUTOMOD_DOMAIN_PAGES, ROOM_WORD_FILTER_PAGES},
    room_category::derive_room_category_id,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scoped_control::{
        DecodedRoomScopedControlAction as Action, RoomChannelAccessGrantee, RoomChannelType,
        RoomScopedDenialKind,
    },
    room_scoped_governance::{ChannelField, SpaceField, SubjectKey},
};

use hub_core::governance_checkpoint::{CheckpointList, CheckpointSet};

use super::{
    GovernanceAutoModPart, GovernanceAutoModVersion, GovernanceDenial, GovernanceJoinLink,
    GovernanceOwnershipOffer, GovernanceState, GovernanceWordFilterPart,
    GovernanceWordFilterVersion, KeptRowsCommitment, LiveGrant, Member, SpaceRowKey, conflict_key,
    current, current_app, effective_of,
};
use crate::{
    GrantLoss, GrantLosses, JoinGuardVersion, ModerationPrune, ModerationPurge, ModerationRecord,
    ModerationSetting, ModerationTimeout, OnboardingAcceptance, OnboardingVersion,
    ScopedChannelKeyEpoch, ScopedCoverState, ScopedForumTags, ScopedRejectReason,
    ScopedSpaceAvatarState, ScopedSpaceChannel, ScopedSpaceGenesis, ScopedSpaceInvite,
    ScopedSpaceRole, ScopedSpaceSound, ScopedSpaceThread, SpaceModeration,
    governance::{
        GovernanceVerdict,
        cuts::{Cuts, ownership_of},
        graph::{Graph, NodeId, Watch},
        rules::Ctx,
        sharded::{ShardKey, Sharded},
        subject::SubjectId,
        view::{AccessGrant, access_level},
    },
    scoped_space::{ScopedChannelPlacement, ScopedSpaceCategory},
};

/// One part of the state computed as a unit (see the module documentation),
/// in the order [`StateTracker::apply`] computes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Record(RoomOperationId),
    Everyone,
    Category(RoomCategoryId),
    Channel(RoomChannelId),
    /// One role's shared losses: which reductions and deletions reach a
    /// channel, and whether a removal of it does (rules lane R2, D2).
    RoleLosses(RoomOperationId),
    /// One effective incarnation of an account (round 11): what every loss
    /// takes of it and what the content judge reads of it, before its
    /// account's part, which gathers them.
    Incarnation(AccountId, RoomOperationId),
    Account(AccountId),
    /// Every word-filter record's place among its part's (R5-D-02): last,
    /// once the records it ranks are in, and only when one of them came,
    /// went or changed, or a record its ranking read did.
    WordFilter,
    /// AutoMod's records ranked the same way (2026-11-27).
    AutoMod,
}

/// What a part read: the evaluator's records and buckets, or what the
/// record parts gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Dep {
    Graph(Watch),
    /// Whether a role stands, and whether an access grant names it.
    Role(RoomOperationId),
}

/// The Space's current-state rows the tracker keeps one key at a time
/// (round 11): each key's rows, and the set they all make.
struct SpaceRows {
    set: CheckpointSet,
    by_key: BTreeMap<SpaceRowKey, Vec<Vec<u8>>>,
}

impl SpaceRows {
    /// Puts `rows` in place of the rows `key` gave before.
    fn replace(&mut self, key: SpaceRowKey, rows: Vec<Vec<u8>>) {
        let old = if rows.is_empty() {
            self.by_key.remove(&key)
        } else {
            self.by_key.insert(key, rows.clone())
        };
        let old = old.unwrap_or_default();
        if old == rows {
            return;
        }
        for row in &old {
            self.set.remove(row);
        }
        for row in &rows {
            self.set.add(row);
        }
    }
}

/// One incarnation's share of its account's part (round 11): what every
/// loss takes of it, the denials taking it and its grants as the content
/// judge reads them. Computed again only when something it read changed, so
/// an account's part costs the incarnations a change reached.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct IncarnationRow {
    takes: Vec<Take>,
    takers: Vec<RoomOperationId>,
    grants: Vec<GrantLosses>,
}

/// What one loss takes of one account: the loss, the account, the
/// incarnation, and for an access revocation its channel.
type Take = (
    RoomOperationId,
    AccountId,
    RoomOperationId,
    Option<RoomChannelId>,
);

/// An effective access grant of a channel that exists, revoked by valid
/// revocations: what it took, every member it reached gives up.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Revoked {
    channel: RoomChannelId,
    grantee: RoomChannelAccessGrantee,
    revocations: Vec<RoomOperationId>,
}

/// One thing a record gives the state on its own, taken back exactly when
/// the record changes or leaves.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Contribution {
    GroupPendingClosed(RoomOperationId),
    GroupPending(Arc<hub_core::room_scoped_operation::SignedRoomScopedOperation>),
    Created(u64),
    ChannelAuthor(RoomChannelId, AccountId),
    Admitted(Option<ScopedRejectReason>),
    Founder(AccountId),
    IneffectiveEpoch(ChannelKeyEpochId, RoomChannelId),
    Invite(ScopedSpaceInvite),
    JoinHistory(RoomHistoryEntitlement),
    Accepted(AccountId),
    Epoch(RoomChannelId, Box<ScopedChannelKeyEpoch>),
    Denial(GovernanceDenial),
    /// ADR 0062 R3: a fix of a removed device's past.
    DeviceFix(AccountId, DeviceId, u32, super::DeviceFixRecord),
    Role(ScopedSpaceRole),
    WordFilter(GovernanceWordFilterVersion),
    AutoMod(GovernanceAutoModVersion),
    Moderation(ModerationRecord),
    JoinedAt(u64),
    /// 6e E1: a join link's creation, a revocation of the link it names, and
    /// an invite minted through the link it names.
    JoinLink(GovernanceJoinLink),
    JoinLinkRevoked(RoomOperationId),
    JoinLinkUse(RoomOperationId),
    /// Soundboard design 2.3: a live sound, given by its add.
    Sound(ScopedSpaceSound),
    /// docs/design/threads.md: a thread, given by its `THREAD_CREATED`.
    Thread(ScopedSpaceThread),
    Approval(RoomChannelId, RoomOperationId),
    Pin(RoomChannelId, RoomOperationId),
    Category(RoomCategoryId),
    ChannelCreated(RoomChannelId, RoomChannelType),
    MemberGrant(RoomChannelId, AccountId, RoomOperationId),
    LiveGrant(RoomChannelId, LiveGrant),
    AccessRole(RoomOperationId),
    Revoked(Revoked),
    Access(RoomChannelId, AccessGrant),
    IneffectiveGrant(RoomChannelId, AccountId, RoomOperationId),
}

/// The state, and what keeping it needs (see the module documentation).
pub(crate) struct StateTracker {
    state: Arc<GovernanceState>,
    /// Whether a change reached the state since the last apply.
    stale: bool,
    book: Book,
}

/// Everything the tracker keeps besides the state itself: only the latest
/// version needs it.
#[derive(Default)]
struct Book {
    #[cfg(test)]
    permission_work: [usize; 5],
    /// Test-only: the nanoseconds and computations of every part, by the
    /// `permission_work` slot plus the Space part, since the tracker was built.
    #[cfg(test)]
    part_nanos: [(u64, u64); 6],
    /// Test-only: the record parts' nanoseconds and computations by kind.
    #[cfg(test)]
    record_nanos: BTreeMap<&'static str, (u64, u64)>,
    /// Test-only: how many incarnation rows were computed (round 11).
    #[cfg(test)]
    incarnation_rows_computed: u64,
    /// The parts to compute again.
    dirty: BTreeSet<Part>,
    /// The Space's current-state rows by key, and their set (round 11):
    /// `None` until the first apply builds them whole.
    space_rows: Option<SpaceRows>,
    /// The row keys the parts computed since the last apply may have
    /// changed, and whether every member's row may have: the Everyone mask
    /// changed.
    row_keys: BTreeSet<SpaceRowKey>,
    all_members: bool,
    /// Each thing a part read, to the parts that read it.
    readers: BTreeMap<Dep, BTreeSet<Part>>,
    /// What each part read last.
    reads: BTreeMap<Part, Vec<Dep>>,
    /// What each record gave.
    contributed: BTreeMap<RoomOperationId, Vec<Contribution>>,
    /// ADR 0061: each override loss to the channels whose applying
    /// overrides hold it.
    loss_holders: BTreeMap<RoomOperationId, usize>,
    /// Each account to the admitted records founding its incarnations.
    founders_of: BTreeMap<AccountId, BTreeSet<RoomOperationId>>,
    /// Each account to the effective acceptances naming it.
    accepted: BTreeMap<AccountId, BTreeSet<RoomOperationId>>,
    /// Each account to the effective invites to it.
    invites_to: BTreeMap<AccountId, BTreeSet<RoomOperationId>>,
    /// Each channel and category to its effective creations.
    channel_creations: BTreeMap<RoomChannelId, BTreeSet<RoomOperationId>>,
    category_creations: BTreeMap<RoomCategoryId, BTreeSet<RoomOperationId>>,
    /// Each role an effective access grant of an existing channel names,
    /// revoked or not, to those grants.
    access_roles: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>,
    /// Each role to the shared losses `Part::RoleLosses` published for it.
    role_losses: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>,
    /// Test-only: every revoked access grant, for the takes oracle.
    #[cfg(test)]
    revoked: BTreeMap<RoomOperationId, Revoked>,
    /// Every effective word-filter record, by (creation time, id).
    word_filter: BTreeMap<(u64, RoomOperationId), GovernanceWordFilterVersion>,
    word_filter_changed: bool,
    /// Every effective AutoMod record, by (creation time, id).
    automod: BTreeMap<(u64, RoomOperationId), GovernanceAutoModVersion>,
    automod_changed: bool,
    /// Every effective moderation record, by id (P-MODERATION-SCALE).
    moderation: BTreeMap<RoomOperationId, ModerationRecord>,
    moderation_changed: bool,
    /// Each effective incarnation's row, by account (round 11).
    incarnation_rows: BTreeMap<(AccountId, RoomOperationId), IncarnationRow>,
    /// What the chain of ownership takes, and every owner along it.
    chain_takes: Vec<Take>,
    chain_owners: BTreeSet<AccountId>,
}

impl StateTracker {
    /// A tracker of `room_id` whose next [`Self::apply`] builds the state of
    /// every record `graph` holds.
    pub(in crate::governance) fn new(room_id: RoomId, graph: &Graph) -> Self {
        let mut book = Book::default();
        book.dirty.insert(Part::Everyone);
        book.dirty.extend(
            graph
                .by_id
                .keys()
                .map(|operation_id| Part::Record(*operation_id)),
        );
        Self {
            state: Arc::new(GovernanceState::empty(room_id)),
            stale: true,
            book,
        }
    }

    /// Records that `watch`, a record by id or a bucket, changed: every
    /// part that read it is computed again.
    pub(in crate::governance) fn touch(&mut self, watch: Watch) {
        self.stale = true;
        if let Watch::Subject(SubjectId::Role(role)) = watch {
            self.book.dirty.insert(Part::RoleLosses(role));
        }
        self.book.mark(Dep::Graph(watch));
    }

    /// Records that the record `operation_id` changed or left: its own part
    /// is computed again.
    pub(in crate::governance) fn touch_record(&mut self, operation_id: RoomOperationId) {
        self.stale = true;
        self.book.dirty.insert(Part::Record(operation_id));
    }

    /// Brings the state up to `graph`'s verdicts: a copy of it when a reader
    /// still holds the version before, sharing what did not change.
    pub(in crate::governance) fn apply(&mut self, graph: &Graph, cuts: &Cuts, now_ms: u64) {
        if !self.stale {
            return;
        }
        self.stale = false;
        let state = Arc::make_mut(&mut self.state);
        self.book.apply(state, graph, cuts, now_ms);
    }

    /// The state as of the last [`Self::apply`].
    pub(in crate::governance) fn state(&self) -> Arc<GovernanceState> {
        Arc::clone(&self.state)
    }

    #[cfg(test)]
    pub(crate) fn permission_work(&self) -> [usize; 5] {
        self.book.permission_work
    }

    /// Test-only: every part's nanoseconds and computations since the
    /// tracker was built: records, Everyone, channels and categories, role
    /// losses and accounts, the word filter, the Space.
    #[cfg(test)]
    pub(crate) fn part_nanos(&self) -> [(u64, u64); 6] {
        self.book.part_nanos
    }

    /// Test-only: the record parts' nanoseconds and computations by kind.
    #[cfg(test)]
    pub(crate) fn record_nanos(&self) -> BTreeMap<&'static str, (u64, u64)> {
        self.book.record_nanos.clone()
    }

    /// Test-only: how many incarnation rows were computed (round 11).
    #[cfg(test)]
    pub(crate) fn incarnation_rows_computed(&self) -> u64 {
        self.book.incarnation_rows_computed
    }

    pub(in crate::governance) fn into_state(self) -> GovernanceState {
        Arc::unwrap_or_clone(self.state)
    }
}

/// `id` added to or taken from `key`'s set in `index`.
fn index<K: Ord>(
    index: &mut BTreeMap<K, BTreeSet<RoomOperationId>>,
    key: K,
    id: RoomOperationId,
    add: bool,
) {
    if add {
        index.entry(key).or_default().insert(id);
    } else if let Some(ids) = index.get_mut(&key) {
        ids.remove(&id);
        if ids.is_empty() {
            index.remove(&key);
        }
    }
}

/// `value` under `key` in `map`, or taken out.
fn keep<K: Ord, V>(map: &mut BTreeMap<K, V>, key: K, value: V, add: bool) {
    if add {
        map.insert(key, value);
    } else {
        map.remove(&key);
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only: an account's part keeps its incarnations' rows and
    /// computes again only those something they read changed (round 11).
    /// Off, it computes every row each time and a denial's row reads its
    /// subject whole, as before round 11, so the measurement takes its
    /// before numbers from the same build.
    static INCARNATION_PARTS: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// Test-only: the Space's rows are kept one key at a time (round 11).
    /// Off, a Space checkpoint's digest commits every row afresh.
    static KEPT_SPACE_ROWS: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Test-only guard that restores a tracker flag on drop.
#[cfg(test)]
pub(crate) struct TrackerFlagGuard(&'static std::thread::LocalKey<std::cell::Cell<bool>>, bool);

#[cfg(test)]
impl Drop for TrackerFlagGuard {
    fn drop(&mut self) {
        self.0.with(|flag| flag.set(self.1));
    }
}

/// Test-only: every account's part computes all its incarnations' rows
/// while the guard lives.
#[cfg(test)]
pub(crate) fn without_incarnation_parts() -> TrackerFlagGuard {
    TrackerFlagGuard(
        &INCARNATION_PARTS,
        INCARNATION_PARTS.with(|flag| flag.replace(false)),
    )
}

/// Test-only: Space digests commit every row afresh while the guard lives.
#[cfg(test)]
pub(crate) fn without_kept_space_rows() -> TrackerFlagGuard {
    TrackerFlagGuard(
        &KEPT_SPACE_ROWS,
        KEPT_SPACE_ROWS.with(|flag| flag.replace(false)),
    )
}

/// Replaces the takes `old` gave with `new`, applying only the difference
/// of the two as multisets (round 11): a take in both is left in place, so
/// an account whose one new incarnation adds one take updates one loss, not
/// every loss of every earlier incarnation. Each take is a count, so the
/// result is the one taking all of `old` back and giving all of `new` gives.
fn retake(state: &mut GovernanceState, old: &[Take], new: &[Take]) {
    let mut old: Vec<&Take> = old.iter().collect();
    let mut new: Vec<&Take> = new.iter().collect();
    old.sort_unstable();
    new.sort_unstable();
    let (mut left, mut right) = (0, 0);
    while left < old.len() || right < new.len() {
        match (old.get(left), new.get(right)) {
            (Some(gone), Some(came)) if gone == came => {
                left += 1;
                right += 1;
            }
            (Some(gone), Some(came)) if gone < came => {
                take(state, gone, false);
                left += 1;
            }
            (Some(gone), None) => {
                take(state, gone, false);
                left += 1;
            }
            (_, Some(came)) => {
                take(state, came, true);
                right += 1;
            }
            (None, None) => break,
        }
    }
}

/// One take added to or taken from what its loss takes.
fn take(state: &mut GovernanceState, take: &Take, add: bool) {
    let (loss, account, incarnation, channel) = *take;
    state.takes.update(
        loss,
        |takes| {
            if add {
                if channel.is_some() {
                    takes.channel = channel;
                }
                *takes
                    .accounts
                    .entry(account)
                    .or_default()
                    .entry(incarnation)
                    .or_default() += 1;
            } else if let Some(taken) = takes.accounts.get_mut(&account) {
                if let Some(count) = taken.get_mut(&incarnation) {
                    *count -= 1;
                    if *count == 0 {
                        taken.remove(&incarnation);
                    }
                }
                if taken.is_empty() {
                    takes.accounts.remove(&account);
                }
            }
        },
        |takes| takes.accounts.is_empty(),
    );
}

impl Book {
    /// Every part that read `dep` is computed again.
    fn mark(&mut self, dep: Dep) {
        if let Some(parts) = self.readers.get(&dep) {
            self.dirty.extend(parts.iter().copied());
        }
    }

    /// Records what `part` read this time, dropping what it read before.
    fn replace_reads(&mut self, part: Part, reads: Vec<Dep>) {
        for dep in self.reads.remove(&part).unwrap_or_default() {
            if let Some(parts) = self.readers.get_mut(&dep) {
                parts.remove(&part);
                if parts.is_empty() {
                    self.readers.remove(&dep);
                }
            }
        }
        for dep in &reads {
            self.readers.entry(*dep).or_default().insert(part);
        }
        if !reads.is_empty() {
            self.reads.insert(part, reads);
        }
    }

    fn apply(&mut self, state: &mut GovernanceState, graph: &Graph, cuts: &Cuts, now_ms: u64) {
        #[cfg(test)]
        {
            self.permission_work = [0; 5];
        }
        #[cfg(test)]
        let started = std::time::Instant::now();
        self.space(state, &Ctx::new(graph, cuts, now_ms));
        #[cfg(test)]
        {
            self.part_nanos[5].0 += started.elapsed().as_nanos() as u64;
            self.part_nanos[5].1 += 1;
        }
        while let Some(part) = self.dirty.pop_first() {
            #[cfg(test)]
            let started = std::time::Instant::now();
            #[cfg(test)]
            let slot = match part {
                Part::Record(_) => 0,
                Part::Everyone => 1,
                Part::Channel(_) | Part::Category(_) => 2,
                Part::RoleLosses(_) | Part::Incarnation(..) | Part::Account(_) => 3,
                Part::WordFilter | Part::AutoMod => 4,
            };
            #[cfg(test)]
            {
                self.permission_work[slot] += 1;
            }
            let ctx = Ctx::new(graph, cuts, now_ms);
            let mut deps = Vec::new();
            match part {
                Part::Account(account) => self.row_keys.extend([
                    SpaceRowKey::Member(account),
                    SpaceRowKey::Incarnations(account),
                    SpaceRowKey::Bans(account),
                    SpaceRowKey::OpenInvites(account),
                ]),
                Part::Category(category) => self.row_keys.extend([
                    SpaceRowKey::Category(category),
                    SpaceRowKey::CategoryOverrides(category),
                ]),
                Part::Record(_)
                | Part::Everyone
                | Part::Channel(_)
                | Part::RoleLosses(_)
                | Part::Incarnation(..)
                | Part::WordFilter
                | Part::AutoMod => {}
            }
            match part {
                Part::Record(operation_id) => self.record(state, &ctx, operation_id),
                Part::Everyone => self.everyone(state, &ctx),
                Part::Category(category_id) => self.category(state, &ctx, category_id),
                Part::Channel(channel_id) => self.channel(state, &ctx, channel_id),
                Part::RoleLosses(role_id) => {
                    #[cfg(test)]
                    let started = std::time::Instant::now();
                    self.role_losses(state, &ctx, role_id);
                    #[cfg(test)]
                    {
                        let tally = self.record_nanos.entry("role losses").or_default();
                        tally.0 += started.elapsed().as_nanos() as u64;
                        tally.1 += 1;
                    }
                }
                Part::Incarnation(account_id, incarnation_id) => {
                    #[cfg(test)]
                    let started = std::time::Instant::now();
                    // Only a row its account made is kept current here.
                    if self
                        .incarnation_rows
                        .contains_key(&(account_id, incarnation_id))
                        && self.incarnation(state, &ctx, account_id, incarnation_id, &mut deps)
                    {
                        self.dirty.insert(Part::Account(account_id));
                    }
                    #[cfg(test)]
                    {
                        let tally = self.record_nanos.entry("incarnations").or_default();
                        tally.0 += started.elapsed().as_nanos() as u64;
                        tally.1 += 1;
                    }
                }
                Part::Account(account_id) => self.account(state, &ctx, account_id, &mut deps),
                Part::WordFilter => {
                    if resolve_word_filter(&ctx, &mut self.word_filter) {
                        self.word_filter_changed = true;
                    }
                }
                Part::AutoMod => {
                    if resolve_automod(&ctx, &mut self.automod) {
                        self.automod_changed = true;
                    }
                }
            }
            deps.extend(ctx.into_reads().into_iter().map(Dep::Graph));
            deps.sort_unstable();
            deps.dedup();
            self.replace_reads(part, deps);
            #[cfg(test)]
            {
                let nanos = started.elapsed().as_nanos() as u64;
                self.part_nanos[slot].0 += nanos;
                self.part_nanos[slot].1 += 1;
                if let Part::Record(operation_id) = part
                    && let Some(node) = graph.get(operation_id)
                {
                    let kind = super::super::action_kind(&graph.nodes[node].action);
                    let tally = self.record_nanos.entry(kind).or_default();
                    tally.0 += nanos;
                    tally.1 += 1;
                }
            }
        }
        if self.word_filter_changed {
            self.word_filter_changed = false;
            state.word_filter_versions = Arc::new(self.word_filter.values().cloned().collect());
        }
        if self.automod_changed {
            self.automod_changed = false;
            state.automod_versions = Arc::new(self.automod.values().cloned().collect());
        }
        if self.moderation_changed {
            self.moderation_changed = false;
            state.moderation = Arc::new(SpaceModeration::from_records(self.moderation.values()));
        }
        self.commit_space_rows(state);
        #[cfg(test)]
        self.cross_check_all_takes(state, graph, cuts, now_ms);
    }

    /// Brings the Space's row set up to `state` (round 11): only the rows of
    /// the keys the parts computed in this apply may have changed are taken
    /// out and put back, so a commit costs the changed keys, not the state.
    /// The settings row is weighed every time; the first apply builds the
    /// set whole. The count and root are stored in the state for its digest.
    fn commit_space_rows(&mut self, state: &mut GovernanceState) {
        let row_keys = std::mem::take(&mut self.row_keys);
        let all_members = std::mem::take(&mut self.all_members);
        #[cfg(test)]
        if !KEPT_SPACE_ROWS.with(std::cell::Cell::get) {
            self.space_rows = None;
            state.space_rows = KeptRowsCommitment(None);
            return;
        }
        let rows = match &mut self.space_rows {
            Some(rows) => {
                let mut keys: BTreeSet<SpaceRowKey> = row_keys;
                keys.insert(SpaceRowKey::Settings);
                // A member that left had its own account part, which named
                // its row; every other member's row reads the mask.
                if all_members {
                    keys.extend(
                        state
                            .members
                            .keys()
                            .map(|account| SpaceRowKey::Member(*account)),
                    );
                }
                for key in keys {
                    rows.replace(key, state.space_rows_of(key));
                }
                rows
            }
            None => {
                let mut rows = SpaceRows {
                    set: CheckpointSet::new(CheckpointList::State),
                    by_key: BTreeMap::new(),
                };
                let keys: Vec<SpaceRowKey> = state.space_row_keys().collect();
                for key in keys {
                    rows.replace(key, state.space_rows_of(key));
                }
                self.space_rows.insert(rows)
            }
        };
        state.space_rows = KeptRowsCommitment(Some((rows.set.len(), rows.set.root())));
        #[cfg(test)]
        if super::super::checkpoint::cross_check_space_rows() {
            let whole = hub_core::governance_checkpoint::checkpoint_set_root(
                CheckpointList::State,
                state.space_checkpoint_entries().iter().map(Vec::as_slice),
            );
            assert_eq!(
                state.space_rows.0,
                Some(whole),
                "the kept Space rows differ from the whole state's"
            );
        }
    }

    // ---- The Space ----------------------------------------------------

    /// The Space's own settings and its chain of ownership: what the owner,
    /// every former owner and the content judge read.
    fn space(&mut self, state: &mut GovernanceState, ctx: &Ctx<'_>) {
        let graph = ctx.graph();
        let chain = ctx.ownership_chain();
        state.genesis = chain.first().and_then(|node| {
            let record = &graph.nodes[*node];
            match &record.action {
                Action::SpaceCreated(created) => Some(ScopedSpaceGenesis {
                    identity: created.genesis,
                    founder_account_id: created.genesis.creator_account_id,
                    name: created.name.clone(),
                    default_member_permissions: created.default_member_permissions,
                    operation_id: record.id(),
                }),
                _ => None,
            }
        });
        let owner = ctx.owner();
        if owner != state.owner {
            for account in state.owner.into_iter().chain(owner) {
                self.dirty.insert(Part::Account(account));
            }
            state.owner = owner;
        }
        state.ownership_offers = ctx
            .open_offers()
            .into_iter()
            .filter_map(|offer| {
                let record = &graph.nodes[offer];
                match &record.action {
                    Action::OwnershipOffered(offered) => Some(GovernanceOwnershipOffer {
                        operation_id: record.id(),
                        offering_account_id: record.author(),
                        heir_account_id: offered.new_owner_account_id,
                        heir_membership_operation_id: offered.new_owner_membership_operation_id,
                    }),
                    _ => None,
                }
            })
            .collect();
        state.ownership_dispute = ctx
            .disputed()
            .into_iter()
            .map(|acceptance| graph.nodes[acceptance].author())
            .collect();
        let mut title_tops: BTreeMap<(AccountId, DeviceId, u32), (u64, RoomOperationId)> =
            BTreeMap::new();
        for title in ctx.subject(super::super::subject::OWNER) {
            let record = &graph.nodes[*title];
            if !matches!(
                record.action,
                Action::OwnershipOffered(_)
                    | Action::OwnershipAccepted(_)
                    | Action::OwnershipOfferClosed(_)
            ) {
                continue;
            }
            let body = record.body();
            let top = title_tops
                .entry((
                    body.author_account_id,
                    body.author_device_id,
                    body.author_device_generation,
                ))
                .or_insert((0, record.id()));
            if (body.author_seq, record.id()) > *top {
                *top = (body.author_seq, record.id());
            }
        }
        state.title_tops = title_tops;
        state.archived = !effective_of(ctx, SubjectId::SpaceArchived).is_empty();
        state.critical_unknown_authors = ctx
            .bucket(Watch::CriticalUnknown)
            .iter()
            .filter(|node| graph.nodes[**node].verdict.is_admitted())
            .map(|node| graph.nodes[*node].author())
            .collect();
        let space_field = |field| SubjectId::of(&SubjectKey::SpaceField(field));
        state.name = state.genesis.as_ref().map(|genesis| genesis.name.clone());
        if let Some(node) = current(ctx, space_field(SpaceField::Name), |_| true)
            && let Action::SpaceUpdated(update) = &graph.nodes[node].action
        {
            state.name = update.name.clone();
        }
        state.description =
            current(ctx, space_field(SpaceField::Description), |_| true).and_then(|node| {
                match &graph.nodes[node].action {
                    Action::SpaceUpdated(update) => update.description.clone(),
                    _ => None,
                }
            });
        state.giphy_rating =
            current(ctx, space_field(SpaceField::GiphyRating), |_| true).and_then(|node| {
                match &graph.nodes[node].action {
                    Action::SpaceUpdated(update) => update.ext.giphy_rating,
                    _ => None,
                }
            });
        // 2026-11-29 covers: the latest update that carries the banner
        // decides it, set or cleared.
        state.banner = current(
            ctx,
            space_field(SpaceField::Banner),
            |action| matches!(action, Action::SpaceUpdated(update) if update.ext.banner.is_some()),
        )
        .and_then(|node| match &graph.nodes[node].action {
            Action::SpaceUpdated(update) => {
                update
                    .ext
                    .banner
                    .clone()
                    .flatten()
                    .map(|cover| ScopedCoverState {
                        operation_id: graph.nodes[node].id(),
                        cover,
                    })
            }
            _ => None,
        });
        state.avatar = None;
        if let Some(node) = current(ctx, space_field(SpaceField::Avatar), |_| true)
            && let Action::SpaceAvatarSet(set) = &graph.nodes[node].action
        {
            let operation_id = graph.nodes[node].id();
            state.avatar = set.avatar.clone().map(|avatar| ScopedSpaceAvatarState {
                operation_id,
                avatar,
            });
        }
        state.join_policy = current(ctx, space_field(SpaceField::JoinPolicy), |_| true).and_then(
            |node| match &graph.nodes[node].action {
                Action::SpaceJoinPolicySet(set) => Some((graph.nodes[node].id(), set.policy)),
                _ => None,
            },
        );
        state.infrastructure = current(ctx, space_field(SpaceField::Infrastructure), |_| true)
            .and_then(|node| match &graph.nodes[node].action {
                Action::SpaceInfrastructureSet(set) => Some((graph.nodes[node].id(), set.clone())),
                _ => None,
            });
        state.onboarding = current(ctx, space_field(SpaceField::Onboarding), |_| true).and_then(
            |node| match &graph.nodes[node].action {
                Action::OnboardingSet(set) => {
                    Some((graph.nodes[node].id(), std::sync::Arc::new((**set).clone())))
                }
                _ => None,
            },
        );
        state.history_policy = current(ctx, space_field(SpaceField::HistoryPolicy), |_| true)
            .and_then(|node| match &graph.nodes[node].action {
                Action::SpaceHistoryPolicySet(set) => Some((graph.nodes[node].id(), set.history)),
                _ => None,
            });
        state.word_filter_settings = current(ctx, space_field(SpaceField::WordFilter), |_| true)
            .and_then(|node| word_filter_version(ctx, node));
        state.word_filter_pages.clear();
        for page in 0..ROOM_WORD_FILTER_PAGES {
            let Ok(page) = u8::try_from(page) else {
                continue;
            };
            let current_page = current(ctx, SubjectId::WordFilterPage(page), |_| true)
                .and_then(|node| word_filter_version(ctx, node));
            if let Some(version) = current_page {
                state.word_filter_pages.insert(page, version);
            }
        }
        state.automod_settings = current(ctx, space_field(SpaceField::AutoMod), |_| true)
            .and_then(|node| automod_version(ctx, node));
        state.automod_domain_pages.clear();
        for page in 0..ROOM_AUTOMOD_DOMAIN_PAGES {
            let Ok(page) = u8::try_from(page) else {
                continue;
            };
            let current_page = current(ctx, SubjectId::AutoModDomainPage(page), |_| true)
                .and_then(|node| automod_version(ctx, node));
            if let Some(version) = current_page {
                state.automod_domain_pages.insert(page, version);
            }
        }

        // Every open, effective acceptance of the heir's logical link is a
        // loss of the old owner's ownership, not only the link's least-id
        // name: the old owner must record each in every channel it holds a
        // lane in (ADR 0063 F6).
        let takes: Vec<Take> = chain
            .windows(2)
            .flat_map(|pair| {
                let Some((account, membership)) = ownership_of(graph, pair[0]) else {
                    return Vec::new();
                };
                let group = ctx.link_group(pair[1]);
                let heir = graph.nodes[pair[1]].author();
                ctx.open_acceptance_list(pair[0])
                    .into_iter()
                    .filter(|acceptance| {
                        graph.nodes[*acceptance].author() == heir
                            && group.contains(acceptance)
                            && graph.nodes[*acceptance].verdict.is_effective()
                    })
                    .map(|acceptance| (graph.nodes[acceptance].id(), account, membership, None))
                    .collect()
            })
            .collect();
        if takes != self.chain_takes {
            retake(state, &self.chain_takes, &takes);
            self.chain_takes = takes;
        }
        let owners: BTreeSet<AccountId> = chain
            .iter()
            .filter_map(|link| ownership_of(graph, *link))
            .map(|(owner, _)| owner)
            .collect();
        if owners != self.chain_owners {
            let changed: Vec<AccountId> = owners
                .symmetric_difference(&self.chain_owners)
                .copied()
                .collect();
            self.dirty.extend(changed.into_iter().map(Part::Account));
            self.chain_owners = owners;
        }

        let view_owner = ctx
            .owner()
            .zip(ctx.owner_incarnation().map(|node| graph.nodes[node].id()));
        let lost = lost_ownerships(graph, &chain, &ctx.spent_by());
        let owner_record = ctx.owned_link().map(|link| graph.nodes[link].id());
        if state.view.owner != view_owner
            || state.view.owner_record != owner_record
            || state.view.lost_ownerships != lost
        {
            let view = Arc::make_mut(&mut state.view);
            view.owner = view_owner;
            view.owner_record = owner_record;
            view.lost_ownerships = lost;
        }
    }

    /// Shared Everyone state participates in the same dependency book as
    /// channel and account parts. Both subject bucket changes and a previously
    /// read version's verdict change recompute it; ordinary events read nothing.
    fn everyone(&mut self, state: &mut GovernanceState, ctx: &Ctx<'_>) {
        let default_mask = ctx.default_mask();
        let everyone_had = ctx.everyone_had();
        let everyone_losses = ctx.everyone_losses();
        if state.view.default_mask == default_mask
            && state.view.everyone_had == everyone_had
            && state.view.everyone_losses == everyone_losses
        {
            return;
        }
        for loss in &state.view.everyone_losses {
            state.permission_losses.remove(&loss.revocation_id);
        }
        for loss in &everyone_losses {
            state.permission_losses.insert(
                loss.revocation_id,
                (
                    None,
                    hub_core::room_permission_controls::RoomPermissionOverrideTarget::Everyone,
                ),
            );
        }
        // Every member's row reads the mask (`permission_of`).
        self.all_members |= state.view.default_mask != default_mask;
        let view = Arc::make_mut(&mut state.view);
        view.default_mask = default_mask;
        view.everyone_had = everyone_had;
        view.everyone_losses = everyone_losses;
    }

    /// One role's shared losses: which of its reductions and deletions take
    /// bits a channel judges, and whether a removal of it does (rules lane
    /// R2, D2). One part per role, never one per holder.
    fn role_losses(
        &mut self,
        state: &mut GovernanceState,
        ctx: &Ctx<'_>,
        role_id: RoomOperationId,
    ) {
        let access_named = self.access_roles.contains_key(&role_id);
        let reaches_all =
            ctx.loss_reaches_channels(Some(role_id), RoomPermissions::ALL_ASSIGNABLE, |_| {
                access_named
            });
        let graph = ctx.graph();
        let mut losses = BTreeSet::new();
        for (loss, bits, _) in ctx.reductions(role_id) {
            if ctx.loss_reaches_channels(Some(role_id), bits, |_| access_named) {
                losses.insert(graph.nodes[loss].id());
            }
        }
        if reaches_all {
            losses.extend(
                ctx.deletions(role_id)
                    .into_iter()
                    .map(|loss| graph.nodes[loss].id()),
            );
        }
        let old = self.role_losses.remove(&role_id).unwrap_or_default();
        for loss in old {
            if !losses.contains(&loss) {
                state.role_losses.remove(&loss);
            }
        }
        for loss in &losses {
            state.role_losses.insert(*loss, role_id);
        }
        let before = state.role_channels.contains_key(&role_id);
        if before != reaches_all {
            state.role_channels.set(role_id, reaches_all.then_some(()));
            // Holders' removal takes read this: a role that starts or stops
            // reaching channels must refresh every account part that holds it.
            self.mark(Dep::Role(role_id));
        }
        self.role_losses.insert(role_id, losses);
    }

    // ---- Records ------------------------------------------------------

    /// One record's part: what it gives now, in place of what it gave.
    fn record(
        &mut self,
        state: &mut GovernanceState,
        ctx: &Ctx<'_>,
        operation_id: RoomOperationId,
    ) {
        let contributions = ctx
            .graph()
            .get(operation_id)
            .map(|node| contributions(ctx, node))
            .unwrap_or_default();
        // Any role record may have added, changed or lost a reduction: its
        // shared losses are computed again even when its contribution to the
        // role's current definition did not change (rules lane R2).
        if let Some(node) = ctx.graph().get(operation_id) {
            for write in ctx.graph().nodes[node].header.writes.as_slice() {
                if let SubjectKey::Role(role_id) = write.subject {
                    self.dirty.insert(Part::RoleLosses(role_id));
                }
            }
        }
        let old = self.contributed.remove(&operation_id).unwrap_or_default();
        if old != contributions {
            for contribution in &old {
                self.contribute(state, operation_id, contribution, false);
            }
            for contribution in &contributions {
                self.contribute(state, operation_id, contribution, true);
            }
        }
        if !contributions.is_empty() {
            self.contributed.insert(operation_id, contributions);
        }
    }

    /// Adds what record `id` gives, or takes it back.
    fn contribute(
        &mut self,
        state: &mut GovernanceState,
        id: RoomOperationId,
        contribution: &Contribution,
        add: bool,
    ) {
        match contribution {
            Contribution::Created(at) => set(&mut state.created, id, *at, add),
            Contribution::ChannelAuthor(channel, author) => state.channel_authors.update(
                *channel,
                |authors| {
                    let count = authors.entry(*author).or_default();
                    if add {
                        *count += 1;
                    } else {
                        *count = count.saturating_sub(1);
                        if *count == 0 {
                            authors.remove(author);
                        }
                    }
                },
                BTreeMap::is_empty,
            ),
            Contribution::Admitted(reason) => set(&mut state.admitted, id, *reason, add),
            Contribution::Founder(account) => {
                set(&mut state.founders, id, *account, add);
                state.founder_accounts.update(
                    *account,
                    |count| {
                        *count = if add {
                            count.saturating_add(1)
                        } else {
                            count.saturating_sub(1)
                        };
                    },
                    |count| *count == 0,
                );
                index(&mut self.founders_of, *account, id, add);
                self.dirty.insert(Part::Account(*account));
            }
            Contribution::IneffectiveEpoch(epoch_id, channel) => state.ineffective_epochs.update(
                *epoch_id,
                |announcements| keep(announcements, id, *channel, add),
                BTreeMap::is_empty,
            ),
            Contribution::GroupPendingClosed(request) => {
                count(&mut state.group_pending_closed, *request, add)
            }
            Contribution::GroupPending(record) => {
                set(&mut state.group_pending, id, Arc::clone(record), add)
            }
            Contribution::Invite(invite) => {
                set(&mut state.invites, id, invite.clone(), add);
                index(&mut self.invites_to, invite.target_account_id, id, add);
                self.dirty.insert(Part::Account(invite.target_account_id));
            }
            Contribution::JoinHistory(history) => {
                set(&mut state.join_histories, id, *history, add);
            }
            Contribution::Accepted(account) => {
                index(&mut self.accepted, *account, id, add);
                self.dirty.insert(Part::Account(*account));
            }
            Contribution::Epoch(channel, epoch) => {
                if epoch.audience.is_some_and(|b| b.operation.is_none())
                    && let Some(previous) = epoch
                        .audience_root
                        .as_ref()
                        .and_then(|r| r.previous_root_id)
                {
                    state.audience_successors.update(
                        previous,
                        |ids| {
                            if add {
                                ids.insert(id);
                            } else {
                                ids.remove(&id);
                            }
                        },
                        BTreeSet::is_empty,
                    );
                }
                if let Some(binding) = epoch.audience {
                    state.audience_channels.update(
                        binding.root_id,
                        |channels| {
                            let ids = channels.entry(*channel).or_default();
                            if add {
                                ids.insert(id, binding.policy_stamp);
                            } else {
                                ids.remove(&id);
                            }
                            if ids.is_empty() {
                                channels.remove(channel);
                            }
                        },
                        BTreeMap::is_empty,
                    );
                }
                state.epochs.update(
                    epoch.epoch_id,
                    |announcements| keep(announcements, id, epoch.as_ref().clone(), add),
                    BTreeMap::is_empty,
                );
                state.channel_epochs.update(
                    *channel,
                    |epochs| keep(epochs, (epoch.epoch, id), epoch.epoch_id, add),
                    BTreeMap::is_empty,
                );
            }
            Contribution::DeviceFix(account, device, generation, tops) => {
                self.row_keys.insert(SpaceRowKey::DeviceFixes(*account));
                state.device_fixes.update(
                    *account,
                    |fixes| keep(fixes, (*device, *generation, id), tops.clone(), add),
                    BTreeMap::is_empty,
                );
            }
            Contribution::Denial(denial) => {
                let subject = denial.subject_account_id;
                self.row_keys.insert(SpaceRowKey::Denial(id));
                set(&mut state.denials, id, denial.clone(), add);
                state.account_denials.update(
                    subject,
                    |denials| {
                        if add {
                            denials.insert(id);
                        } else {
                            denials.remove(&id);
                        }
                    },
                    BTreeSet::is_empty,
                );
                self.dirty.insert(Part::Account(subject));
            }
            Contribution::Role(role) => {
                self.row_keys.insert(SpaceRowKey::Role(id));
                set(&mut state.roles, id, role.clone(), add);
                self.mark(Dep::Role(id));
                self.dirty.insert(Part::RoleLosses(role.role_id));
            }
            Contribution::WordFilter(version) => {
                let key = (version.created_at_ms, id);
                keep(&mut self.word_filter, key, version.clone(), add);
                self.word_filter_changed = true;
                self.dirty.insert(Part::WordFilter);
            }
            Contribution::AutoMod(version) => {
                let key = (version.created_at_ms, id);
                keep(&mut self.automod, key, version.clone(), add);
                self.automod_changed = true;
                self.dirty.insert(Part::AutoMod);
            }
            Contribution::Moderation(record) => {
                keep(&mut self.moderation, id, record.clone(), add);
                self.moderation_changed = true;
            }
            Contribution::JoinedAt(at) => set(&mut state.joined_at, id, *at, add),
            Contribution::JoinLink(link) => {
                self.row_keys.insert(SpaceRowKey::JoinLink(id));
                set(&mut state.join_links, id, link.clone(), add);
            }
            Contribution::JoinLinkRevoked(link) => {
                self.row_keys.insert(SpaceRowKey::JoinLink(*link));
                count(&mut state.join_link_revocations, *link, add);
            }
            Contribution::JoinLinkUse(link) => {
                self.row_keys.insert(SpaceRowKey::JoinLink(*link));
                count(&mut state.join_link_uses, *link, add);
            }
            Contribution::Sound(sound) => {
                self.row_keys.insert(SpaceRowKey::Sound(id));
                set(&mut state.space_sounds, id, sound.clone(), add);
            }
            Contribution::Thread(thread) => state.threads.update(
                thread.channel_id,
                |threads| keep(threads, id, thread.clone(), add),
                BTreeMap::is_empty,
            ),
            Contribution::Approval(channel, revision) => state.approvals.update(
                *channel,
                |approved| {
                    if add {
                        approved.entry(*revision).or_default().insert(id);
                    } else if let Some(approvals) = approved.get_mut(revision) {
                        approvals.remove(&id);
                        if approvals.is_empty() {
                            approved.remove(revision);
                        }
                    }
                },
                BTreeMap::is_empty,
            ),
            Contribution::Pin(channel, message) => state.pins.update(
                *channel,
                |pins| keep(pins, id, *message, add),
                BTreeMap::is_empty,
            ),
            Contribution::Category(category_id) => {
                index(&mut self.category_creations, *category_id, id, add);
                self.dirty.insert(Part::Category(*category_id));
            }
            Contribution::ChannelCreated(channel, kind) => {
                index(&mut self.channel_creations, *channel, id, add);
                Arc::make_mut(&mut state.view).channels.update(
                    *channel,
                    |kinds| keep(kinds, id, *kind, add),
                    BTreeMap::is_empty,
                );
                self.dirty.insert(Part::Channel(*channel));
            }
            Contribution::MemberGrant(channel, account, membership) => {
                state.member_grants.update(
                    *channel,
                    |accounts| {
                        if add {
                            accounts
                                .entry(*account)
                                .or_default()
                                .entry(*membership)
                                .or_default()
                                .insert(id);
                            return;
                        }
                        let Some(memberships) = accounts.get_mut(account) else {
                            return;
                        };
                        if let Some(grants) = memberships.get_mut(membership) {
                            grants.remove(&id);
                            if grants.is_empty() {
                                memberships.remove(membership);
                            }
                        }
                        if memberships.is_empty() {
                            accounts.remove(account);
                        }
                    },
                    BTreeMap::is_empty,
                );
            }
            Contribution::LiveGrant(channel, grant) => state.live_grants.update(
                *channel,
                |grants| keep(grants, id, *grant, add),
                BTreeMap::is_empty,
            ),
            Contribution::AccessRole(role) => {
                let named = self.access_roles.contains_key(role);
                index(&mut self.access_roles, *role, id, add);
                if named != self.access_roles.contains_key(role) {
                    self.mark(Dep::Role(*role));
                    self.dirty.insert(Part::RoleLosses(*role));
                }
            }
            Contribution::Revoked(revoked) => {
                for revocation in &revoked.revocations {
                    set(
                        &mut state.access_revocations,
                        *revocation,
                        (revoked.channel, revoked.grantee),
                        add,
                    );
                }
                #[cfg(test)]
                keep(&mut self.revoked, id, revoked.clone(), add);
            }
            Contribution::Access(channel, grant) => {
                Arc::make_mut(&mut state.view).access.update(
                    *channel,
                    |grants| keep(grants, id, grant.clone(), add),
                    BTreeMap::is_empty,
                );
            }
            Contribution::IneffectiveGrant(channel, account, membership) => {
                Arc::make_mut(&mut state.view)
                    .ineffective_member_grants
                    .update(
                        *channel,
                        |grants| {
                            let key = (*account, *membership);
                            if add {
                                grants.entry(key).or_default().insert(id);
                            } else if let Some(ids) = grants.get_mut(&key) {
                                ids.remove(&id);
                                if ids.is_empty() {
                                    grants.remove(&key);
                                }
                            }
                        },
                        BTreeMap::is_empty,
                    );
            }
        }
    }

    // ---- Categories and channels ---------------------------------------

    /// One category's current record: its first effective creation's, with
    /// its current name, order and archive.
    fn category(
        &mut self,
        state: &mut GovernanceState,
        ctx: &Ctx<'_>,
        category_id: RoomCategoryId,
    ) {
        let graph = ctx.graph();
        let created = self
            .category_creations
            .get(&category_id)
            .into_iter()
            .flatten()
            .find_map(|creation| ctx.lookup(*creation));
        let category = created.and_then(|node| {
            let Action::CategoryCreated(creation) = &graph.nodes[node].action else {
                return None;
            };
            let subject = SubjectId::Category(category_id);
            let name = current(ctx, subject, |action| match action {
                Action::CategoryCreated(_) => true,
                Action::CategoryUpdated(update) => update.name.is_some(),
                _ => false,
            })
            .and_then(|node| match &graph.nodes[node].action {
                Action::CategoryCreated(creation) => Some(creation.name.clone()),
                Action::CategoryUpdated(update) => update.name.clone(),
                _ => None,
            })
            .unwrap_or_else(|| creation.name.clone());
            let order_key = current(ctx, subject, |action| match action {
                Action::CategoryCreated(_) => true,
                Action::CategoryUpdated(update) => update.order_key.is_some(),
                _ => false,
            })
            .and_then(|node| match &graph.nodes[node].action {
                Action::CategoryCreated(creation) => Some(creation.order_key.clone()),
                Action::CategoryUpdated(update) => update.order_key.clone(),
                _ => None,
            })
            .unwrap_or_else(|| creation.order_key.clone());
            let archived = effective_of(ctx, subject)
                .into_iter()
                .any(|other| matches!(graph.nodes[other].action, Action::CategoryArchived(_)));
            Some(ScopedSpaceCategory {
                operation_id: graph.nodes[node].id(),
                name,
                order_key,
                archived,
            })
        });
        state.categories.set(category_id, category);
        let overrides = ctx.category_overrides(category_id);
        state
            .category_overrides
            .set(category_id, (!overrides.is_empty()).then_some(overrides));
    }

    /// One channel's current settings and placement: its first effective
    /// creation's, with its current fields.
    fn channel(&mut self, state: &mut GovernanceState, ctx: &Ctx<'_>, channel: RoomChannelId) {
        let graph = ctx.graph();
        // ADR 0061: the overrides that apply are the category's while the
        // channel's latest sync record names one, read by reference; its own
        // otherwise. Placement plays no part.
        let own = ctx.channel_overrides(channel);
        let sync = super::permission_sync(ctx, channel);
        let source = super::inherited_category(ctx, channel);
        let overrides = match source {
            Some(category) => ctx.category_overrides(category),
            None => own.clone(),
        };
        state
            .own_overrides
            .set(channel, (!own.is_empty()).then_some(own));
        state.permission_sources.set(channel, source);
        state.permission_syncs.set(
            channel,
            sync.map(|node| match &graph.nodes[node].action {
                Action::ChannelPermissionSyncSet(set) => set.category_id,
                _ => None,
            }),
        );
        let overrides = (!overrides.is_empty()).then_some(overrides);
        if state.view.channel_overrides.get(&channel) != overrides.as_ref() {
            // A category's loss stands in every channel synced with it, so
            // each loss is counted by the channels holding it.
            if let Some(old) = state.view.channel_overrides.get(&channel) {
                for layer in old.values() {
                    for loss in &layer.losses {
                        let count = self.loss_holders.entry(loss.revocation_id).or_default();
                        *count = count.saturating_sub(1);
                        if *count == 0 {
                            self.loss_holders.remove(&loss.revocation_id);
                            state.permission_losses.remove(&loss.revocation_id);
                        }
                    }
                }
            }
            if let Some(next) = &overrides {
                // A category's loss belongs to no one channel.
                let holder = source.is_none().then_some(channel);
                for (target, layer) in next {
                    for loss in &layer.losses {
                        *self.loss_holders.entry(loss.revocation_id).or_default() += 1;
                        state
                            .permission_losses
                            .insert(loss.revocation_id, (holder, *target));
                    }
                }
            }
            Arc::make_mut(&mut state.view)
                .channel_overrides
                .set(channel, overrides);
        }
        let created = self
            .channel_creations
            .get(&channel)
            .into_iter()
            .flatten()
            .find_map(|creation| ctx.lookup(*creation));
        let Some((node, creation)) = created.and_then(|node| match &graph.nodes[node].action {
            Action::ChannelCreated(creation) => Some((node, creation)),
            _ => None,
        }) else {
            state.channels.set(channel, None);
            state.placements.set(channel, None);
            state.channel_apps.set(channel, None);
            state.forum_tags.set(channel, None);
            return;
        };
        let field = |field| {
            SubjectId::of(&SubjectKey::ChannelField {
                channel_id: channel,
                field,
            })
        };
        let name = current(
            ctx,
            field(ChannelField::Name),
            |action| matches!(action, Action::ChannelUpdated(update) if update.name.is_some()),
        )
        .and_then(|node| match &graph.nodes[node].action {
            Action::ChannelUpdated(update) => update.name.clone(),
            _ => None,
        })
        .unwrap_or_else(|| creation.name.clone());
        let topic = current(
            ctx,
            field(ChannelField::Topic),
            |action| matches!(action, Action::ChannelUpdated(update) if update.topic.is_some()),
        )
        .and_then(|node| match &graph.nodes[node].action {
            Action::ChannelUpdated(update) => update.topic.clone(),
            _ => None,
        })
        .filter(|topic| !topic.as_str().is_empty());
        // Test round 1, T10: the creation's icon until an update sets or
        // clears it.
        let icon_update = current(
            ctx,
            field(ChannelField::Icon),
            |action| matches!(action, Action::ChannelUpdated(update) if update.icon.is_some()),
        );
        let icon = match icon_update.map(|node| &graph.nodes[node].action) {
            Some(Action::ChannelUpdated(update)) => update.icon.clone().flatten(),
            _ => creation.icon.clone(),
        };
        // #214: the latest update that carries the chat decides it, set or
        // cleared; the creation names none.
        let chat = current(
            ctx,
            field(ChannelField::Chat),
            |action| matches!(action, Action::ChannelUpdated(update) if update.ext.chat.is_some()),
        )
        .and_then(|node| match &graph.nodes[node].action {
            Action::ChannelUpdated(update) => update.ext.chat.flatten(),
            _ => None,
        });
        // 2026-11-29 covers: the latest update that carries the cover
        // decides it, set or cleared; the creation names none.
        let cover = current(
            ctx,
            field(ChannelField::Cover),
            |action| matches!(action, Action::ChannelUpdated(update) if update.ext.cover.is_some()),
        )
        .and_then(|node| match &graph.nodes[node].action {
            Action::ChannelUpdated(update) => {
                update
                    .ext
                    .cover
                    .clone()
                    .flatten()
                    .map(|cover| ScopedCoverState {
                        operation_id: graph.nodes[node].id(),
                        cover,
                    })
            }
            _ => None,
        });
        let placement = current(ctx, field(ChannelField::Placement), |_| true).and_then(
            |placement| match &graph.nodes[placement].action {
                Action::ChannelPlacementSet(set) => Some(ScopedChannelPlacement {
                    category_id: set.category_id,
                    order_key: set.order_key.clone(),
                }),
                _ => None,
            },
        );
        let app = current_app(ctx, field(ChannelField::App)).and_then(|node| {
            match &graph.nodes[node].action {
                Action::ChannelAppSet(app) => Some((graph.nodes[node].id(), app.clone())),
                _ => None,
            }
        });
        state.channel_apps.set(channel, app);
        let forum_tags = current(ctx, field(ChannelField::ForumTags), |action| {
            matches!(action, Action::ForumTagsSet(_))
        })
        .and_then(|node| match &graph.nodes[node].action {
            Action::ForumTagsSet(set) => Some((
                graph.nodes[node].id(),
                ScopedForumTags {
                    tags: set.tags.as_slice().to_vec(),
                    require_tag: set.require_tag,
                },
            )),
            _ => None,
        });
        state.forum_tags.set(channel, forum_tags);
        let archived = effective_of(ctx, SubjectId::ChannelArchived(channel))
            .into_iter()
            .map(|archive| graph.nodes[archive].id())
            .min();
        state.channels.set(
            channel,
            Some(ScopedSpaceChannel {
                operation_id: graph.nodes[node].id(),
                name,
                topic,
                icon,
                chat,
                cover,
                channel_type: creation.channel_type,
                // Review M2: only a text channel holds the pack.
                expressions: crate::scoped_space::marks_expressions_channel(creation),
                archived,
            }),
        );
        state.placements.set(channel, placement);
    }

    // ---- Accounts -----------------------------------------------------

    /// One account's part (see the module documentation): `deps` gathers
    /// what it read of the record parts.
    fn account(
        &mut self,
        state: &mut GovernanceState,
        ctx: &Ctx<'_>,
        account: AccountId,
        deps: &mut Vec<Dep>,
    ) {
        let graph = ctx.graph();
        // An account the state knows: one that joined, the owner, or one a
        // denial names (a ban need not name an account that ever joined).
        let known = self.founders_of.contains_key(&account)
            || state.owner == Some(account)
            || state.account_denials.contains_key(&account);
        let incarnations: Vec<NodeId> = if known {
            ctx.incarnations(account)
        } else {
            Vec::new()
        };
        let incarnation_ids: BTreeSet<RoomOperationId> = incarnations
            .iter()
            .map(|node| graph.nodes[*node].id())
            .collect();
        let bans: BTreeSet<RoomOperationId> = if known {
            state
                .account_denials
                .get(&account)
                .into_iter()
                .flatten()
                .copied()
                .filter(|denial_id| {
                    state
                        .denials
                        .get(denial_id)
                        .is_some_and(|denial| denial.kind == RoomScopedDenialKind::ACCOUNT_BANNED)
                })
                .filter(|ban| !lifted(ctx, account, *ban))
                .collect()
        } else {
            BTreeSet::new()
        };
        let standing = if known {
            member(ctx, state, account, deps)
        } else {
            None
        };
        let open = open_invites(ctx, state, account, self.invites_to.get(&account));

        // Round 11: each incarnation's row is its own part, computed here
        // only when new; a row's takes are applied as it changes.
        for incarnation in &incarnations {
            let incarnation_id = graph.nodes[*incarnation].id();
            #[cfg(test)]
            let every = !INCARNATION_PARTS.with(std::cell::Cell::get);
            #[cfg(not(test))]
            let every = false;
            if every
                || !self
                    .incarnation_rows
                    .contains_key(&(account, incarnation_id))
            {
                let own = ctx.sibling();
                let mut own_deps = Vec::new();
                self.incarnation(state, &own, account, incarnation_id, &mut own_deps);
                own_deps.extend(own.into_reads().into_iter().map(Dep::Graph));
                own_deps.sort_unstable();
                own_deps.dedup();
                self.replace_reads(Part::Incarnation(account, incarnation_id), own_deps);
            }
        }
        self.drop_incarnation_rows(state, account, &incarnation_ids);

        let view_known =
            self.chain_owners.contains(&account) || self.accepted.contains_key(&account);
        // An account the view reads is one the state knows: a chain owner or
        // an accepted account has a record founding an incarnation.
        #[cfg(test)]
        assert!(
            known || !view_known || ctx.sibling().incarnations(account).is_empty(),
            "{account:?} is read by the view but unknown"
        );
        let (view_incarnations, view_grants) = if view_known {
            let mut taken = BTreeMap::new();
            let mut grants = Vec::new();
            for incarnation in &incarnations {
                let incarnation_id = graph.nodes[*incarnation].id();
                let row = &self.incarnation_rows[&(account, incarnation_id)];
                taken.insert(incarnation_id, row.takers.clone());
                grants.extend(row.grants.iter().cloned());
            }
            (Some(taken), (!grants.is_empty()).then_some(grants))
        } else {
            (None, None)
        };

        state.incarnations.set(
            account,
            (!incarnation_ids.is_empty()).then_some(incarnation_ids),
        );
        state.bans.set(account, (!bans.is_empty()).then_some(bans));
        let before = state.members.get(&account);
        let after = standing.as_ref();
        state.report_moderators -=
            usize::from(before.is_some_and(Member::grants_report_moderation));
        state.report_moderators += usize::from(after.is_some_and(Member::grants_report_moderation));
        #[cfg(test)]
        let standing_for_takes = standing.clone();
        state.replace_member(account, standing);
        state
            .open_invites
            .set(account, (!open.is_empty()).then_some(open));
        if state.view.incarnations.get(&account) != view_incarnations.as_ref()
            || state.view.grants.get(&account) != view_grants.as_ref()
        {
            let view = Arc::make_mut(&mut state.view);
            view.incarnations.set(account, view_incarnations);
            view.grants.set(account, view_grants);
        }
        #[cfg(test)]
        if super::super::rules::rule_memo_cross_check() {
            // A context of its own, so the part's reads stay its own.
            let mut oracle = self.takes_oracle(
                &ctx.sibling(),
                state,
                account,
                &incarnations,
                standing_for_takes.as_ref(),
            );
            let mut descriptors = self.descriptor_takes(state, account);
            oracle.sort_unstable();
            oracle.dedup();
            descriptors.sort_unstable();
            descriptors.dedup();
            if known && !view_known {
                // `grants_of` and the view need `view_known`; the pre-R2
                // takes needed only `known`. They still agree because an
                // account holding a grant always has a chain or an
                // acceptance, so assert it rather than assume it.
                let shared: Vec<&Take> = oracle
                    .iter()
                    .filter(|take| state.role_losses.contains_key(&take.0))
                    .collect();
                assert!(
                    shared.is_empty(),
                    "grants of {account:?} outside view_known: {shared:?}"
                );
            }
            assert_eq!(descriptors, oracle, "shared takes for {account:?}");
        }
    }

    /// One incarnation's part (round 11): its row computed again, the
    /// difference of its takes applied to the state. Only a row its
    /// account's part made is kept current; a record founding no effective
    /// incarnation any more drops its row. Returns whether the row changed,
    /// which its account gathers.
    fn incarnation(
        &mut self,
        state: &mut GovernanceState,
        ctx: &Ctx<'_>,
        account: AccountId,
        incarnation_id: RoomOperationId,
        deps: &mut Vec<Dep>,
    ) -> bool {
        let graph = ctx.graph();
        let key = (account, incarnation_id);
        #[cfg(test)]
        {
            self.incarnation_rows_computed += 1;
        }
        let row = ctx
            .lookup(incarnation_id)
            .filter(|node| graph.nodes[*node].verdict.is_effective())
            .map(|node| self.incarnation_row(ctx, state, account, node, deps));
        let old = self.incarnation_rows.remove(&key);
        let changed = old != row;
        retake(
            state,
            old.as_ref().map_or(&[], |old| old.takes.as_slice()),
            row.as_ref().map_or(&[], |row| row.takes.as_slice()),
        );
        if let Some(row) = row {
            self.incarnation_rows.insert(key, row);
        }
        changed
    }

    /// Drops the row of every incarnation of `account` not in `current`,
    /// taking back what it took (round 11).
    fn drop_incarnation_rows(
        &mut self,
        state: &mut GovernanceState,
        account: AccountId,
        current: &BTreeSet<RoomOperationId>,
    ) {
        let first = RoomOperationId::from_bytes([0; 32]);
        let last = RoomOperationId::from_bytes([0xff; 32]);
        let gone: Vec<RoomOperationId> = self
            .incarnation_rows
            .range((account, first)..=(account, last))
            .map(|((_, incarnation), _)| *incarnation)
            .filter(|incarnation| !current.contains(incarnation))
            .collect();
        for incarnation in gone {
            if let Some(row) = self.incarnation_rows.remove(&(account, incarnation)) {
                retake(state, &row.takes, &[]);
            }
            self.replace_reads(Part::Incarnation(account, incarnation), Vec::new());
        }
    }

    /// One incarnation's row: the denials taking it as the content judge
    /// reads them, what every loss takes of it, and its grants with what
    /// takes from them.
    fn incarnation_row(
        &self,
        ctx: &Ctx<'_>,
        state: &GovernanceState,
        account: AccountId,
        incarnation: NodeId,
        deps: &mut Vec<Dep>,
    ) -> IncarnationRow {
        let graph = ctx.graph();
        let incarnation_id = graph.nodes[incarnation].id();
        let takers: Vec<RoomOperationId> = ctx
            .lane_takers(account, incarnation)
            .into_iter()
            .map(|denial| graph.nodes[denial].id())
            .collect();
        let mut takes: Vec<Take> = takers
            .iter()
            .map(|denial| (*denial, account, incarnation_id, None))
            .collect();
        self.grant_takes(ctx, state, account, incarnation, deps, &mut takes);
        let mut grants = Vec::new();
        grants_of(ctx, account, incarnation, &mut grants);
        IncarnationRow {
            takes,
            takers,
            grants,
        }
    }

    /// What the losses of one incarnation's role assignments and Admin
    /// appointments take of it (today's `ScopedLossIndex`). A role loss that
    /// takes no bit any channel judges, from a role no access grant names,
    /// takes nothing in a channel and is left out (P-SPACE-AUTHZ slice AZ1,
    /// [`Ctx::loss_reaches_channels`]): no channel waits on a record of it.
    fn grant_takes(
        &self,
        ctx: &Ctx<'_>,
        state: &GovernanceState,
        account: AccountId,
        incarnation: NodeId,
        deps: &mut Vec<Dep>,
        takes: &mut Vec<Take>,
    ) {
        let graph = ctx.graph();
        let incarnation_id = graph.nodes[incarnation].id();
        let assigned = ctx.bucket(Watch::AssignOf(incarnation_id)).iter();
        let appointed = ctx.subject(SubjectId::Admin(incarnation_id)).iter();
        for grant in assigned.chain(appointed).copied() {
            let record = &graph.nodes[grant];
            if !record.verdict.is_effective() {
                continue;
            }
            let role = match &record.action {
                Action::RoleAssigned(assignment) if assignment.subject_account_id == account => {
                    Some(assignment.role_id)
                }
                Action::AdminAppointed(appointment)
                    if appointment.subject_account_id == account =>
                {
                    None
                }
                _ => continue,
            };
            if let Some(role) = role {
                deps.push(Dep::Role(role));
            }
            // Role reductions and deletions are shared descriptors now; only
            // the grant's own removals are one take each (rules lane R2).
            let reaches = match role {
                None => true,
                Some(role) => state.role_channels.contains_key(&role),
            };
            if !reaches {
                continue;
            }
            for removal in ctx.removals(grant) {
                if ctx.grant_saw(grant, removal, role)
                    || ctx.saw_ending(removal, account, incarnation)
                {
                    continue;
                }
                takes.push((graph.nodes[removal].id(), account, incarnation_id, None));
            }
        }
    }

    /// Test-only: the pre-R2 per-member role and access takes, for the
    /// equality check. Every descriptor's read-time answer must equal it.
    #[cfg(test)]
    fn takes_oracle(
        &self,
        ctx: &Ctx<'_>,
        state: &GovernanceState,
        account: AccountId,
        incarnations: &[NodeId],
        standing: Option<&Member>,
    ) -> Vec<Take> {
        let graph = ctx.graph();
        let mut takes = Vec::new();
        for incarnation in incarnations {
            let incarnation_id = graph.nodes[*incarnation].id();
            for denial in ctx.lane_takers(account, *incarnation) {
                takes.push((graph.nodes[denial].id(), account, incarnation_id, None));
            }
            let assigned = ctx.bucket(Watch::AssignOf(incarnation_id)).iter();
            let appointed = ctx.subject(SubjectId::Admin(incarnation_id)).iter();
            for grant in assigned.chain(appointed).copied() {
                let record = &graph.nodes[grant];
                if !record.verdict.is_effective() {
                    continue;
                }
                let role = match &record.action {
                    Action::RoleAssigned(assignment)
                        if assignment.subject_account_id == account =>
                    {
                        Some(assignment.role_id)
                    }
                    Action::AdminAppointed(appointment)
                        if appointment.subject_account_id == account =>
                    {
                        None
                    }
                    _ => continue,
                };
                let reductions = role.map(|role| ctx.reductions(role)).unwrap_or_default();
                for (loss, bits, ..) in
                    ctx.grant_losses(grant, role, account, *incarnation, reductions)
                {
                    let access_named = |role| self.access_roles.contains_key(&role);
                    if ctx.loss_reaches_channels(role, bits, access_named) {
                        takes.push((graph.nodes[loss].id(), account, incarnation_id, None));
                    }
                }
            }
        }
        if let Some(member) = standing
            && state.owner != Some(account)
        {
            for revoked in self.revoked.values() {
                let reached = match revoked.grantee {
                    RoomChannelAccessGrantee::Member {
                        account_id,
                        membership_operation_id,
                    } => (account_id == account).then_some(membership_operation_id),
                    RoomChannelAccessGrantee::Role { role_id } => member
                        .roles
                        .contains_key(&role_id)
                        .then_some(member.membership),
                    RoomChannelAccessGrantee::Everyone => Some(member.membership),
                };
                if let Some(incarnation) = reached {
                    for revocation in &revoked.revocations {
                        takes.push((*revocation, account, incarnation, Some(revoked.channel)));
                    }
                }
            }
        }
        takes
    }

    /// Test-only: the state's full take answer, as its read methods give it:
    /// every loss it records for `account`, per-member takes included. The
    /// ownership chain's takes are not an account part's.
    #[cfg(test)]
    fn descriptor_takes(&self, state: &GovernanceState, account: AccountId) -> Vec<Take> {
        let chain: BTreeSet<RoomOperationId> = self.chain_takes.iter().map(|take| take.0).collect();
        let mut losses: BTreeSet<RoomOperationId> =
            state.takes.iter().map(|(loss, _)| *loss).collect();
        losses.extend(state.role_losses.keys().copied());
        losses.extend(state.access_revocations.keys().copied());
        losses.retain(|loss| !chain.contains(loss));
        let mut takes = Vec::new();
        for loss in losses {
            let channel = state
                .access_revocations
                .get(&loss)
                .map(|(channel, _)| *channel);
            for incarnation in state.loss_incarnations(loss, account) {
                takes.push((loss, account, incarnation, channel));
            }
        }
        takes
    }

    /// Test-only: after a full apply, every account's take answer must equal
    /// the pre-R2 expansion, including accounts no part recomputed this time
    /// (a stale hit would show here). Small fixtures only: the oracle is the
    /// pairwise fold this lane replaced.
    #[cfg(test)]
    fn cross_check_all_takes(
        &self,
        state: &GovernanceState,
        graph: &Graph,
        cuts: &Cuts,
        now_ms: u64,
    ) {
        if !super::super::rules::rule_memo_cross_check() {
            return;
        }
        let accounts: BTreeSet<AccountId> = self
            .founders_of
            .keys()
            .copied()
            .chain(self.accepted.keys().copied())
            .chain(self.chain_owners.iter().copied())
            .chain(state.members.keys().copied())
            .chain(state.incarnations.keys().copied())
            .chain(state.view.grants.keys().copied())
            .chain(self.incarnation_rows.keys().map(|(account, _)| *account))
            .collect();
        if accounts.len() > 32 {
            return;
        }
        for account in accounts {
            let ctx = Ctx::new(graph, cuts, now_ms);
            let incarnations = ctx.incarnations(account);
            let standing = state.members.get(&account);
            let mut oracle = self.takes_oracle(&ctx, state, account, &incarnations, standing);
            let mut descriptors = self.descriptor_takes(state, account);
            oracle.sort_unstable();
            oracle.dedup();
            descriptors.sort_unstable();
            descriptors.dedup();
            assert_eq!(descriptors, oracle, "all takes for {account:?}");
        }
    }
}

/// One more under `key` in `map`, or one fewer.
fn count<K: ShardKey + Clone>(map: &mut Sharded<K, u32>, key: K, add: bool) {
    map.update(
        key,
        |count| {
            if add {
                *count += 1;
            } else {
                *count = count.saturating_sub(1);
            }
        },
        |count| *count == 0,
    );
}

/// `value` under `key` in `map`, or taken out.
fn set<K: ShardKey + Clone, V: Clone>(map: &mut Sharded<K, V>, key: K, value: V, add: bool) {
    if add {
        map.insert(key, value);
    } else {
        map.remove(&key);
    }
}

/// Everything record `node` gives the state on its own (see the module
/// documentation).
fn contributions(ctx: &Ctx<'_>, node: NodeId) -> Vec<Contribution> {
    let graph = ctx.graph();
    let record = &graph.nodes[node];
    let operation_id = record.id();
    let mut given = vec![Contribution::Created(record.body().created_at_ms)];
    let channel = record.channel();
    if let Some(channel) = channel
        && record.is_present()
    {
        given.push(Contribution::ChannelAuthor(channel, record.author()));
    }
    let reason = match &record.verdict {
        GovernanceVerdict::Effective => None,
        GovernanceVerdict::NoEffect(reason) => Some(*reason),
        _ => return given,
    };
    given.push(Contribution::Admitted(reason));
    let effective = reason.is_none();
    if reason == Some(crate::ScopedRejectReason::GroupApprovalRequired)
        && matches!(
            record.action,
            Action::TargetInviteCreated(_) | Action::JoinLinkCreated(_)
        )
    {
        given.push(Contribution::GroupPending(Arc::clone(&record.operation)));
    }
    match (&record.action, channel) {
        (Action::SpaceCreated(created), _) if effective => {
            given.push(Contribution::Founder(created.genesis.creator_account_id));
        }
        (Action::TargetInviteCreated(invite), _) if effective => {
            let members = effective_of(ctx, SubjectId::Invite(operation_id));
            let accepted_by = members
                .iter()
                .copied()
                .filter(|member| {
                    matches!(graph.nodes[*member].action, Action::TargetInviteAccepted(_))
                })
                .map(|member| graph.nodes[member].id())
                .min();
            let cancelled = members.iter().any(|member| {
                matches!(
                    graph.nodes[*member].action,
                    Action::TargetInviteCancelled(_)
                )
            });
            given.push(Contribution::Invite(ScopedSpaceInvite {
                issuer_account_id: record.author(),
                issuer_device_id: record.body().author_device_id,
                target_account_id: invite.target_account_id,
                issued_at_ms: record.body().created_at_ms,
                expires_at_ms: invite.expires_at_ms,
                accepted_by,
                cancelled,
            }));
            if let Some(link) = invite.ext.link {
                given.push(Contribution::JoinLinkUse(link));
            }
        }
        (Action::JoinLinkCreated(created), _) if effective => {
            given.push(Contribution::JoinLink(GovernanceJoinLink {
                operation_id,
                creator_account_id: record.author(),
                link_key: created.link_key,
                created_at_ms: record.body().created_at_ms,
                expires_at_ms: created.expires_at_ms,
                max_uses: created.max_uses,
                requires_approval: created.requires_approval,
                mirror_role: created.ext.mirror_role,
                generation: created.ext.generation.unwrap_or(0),
                seen_generation: if created.ext.generation.unwrap_or(0) == 0 {
                    0
                } else {
                    ctx.generation_for(node)
                },
            }));
        }
        (Action::TargetInviteCancelled(cancellation), _) if effective => {
            if ctx.is_group() {
                given.push(Contribution::GroupPendingClosed(
                    cancellation.invite_operation_id,
                ));
            }
        }
        (Action::JoinLinkRevoked(revocation), _) if effective => {
            if ctx.is_group() {
                given.push(Contribution::GroupPendingClosed(
                    revocation.link_operation_id,
                ));
            }
            given.push(Contribution::JoinLinkRevoked(revocation.link_operation_id));
        }
        (Action::TargetInviteAccepted(acceptance), _) => {
            if record.author() == acceptance.target_account_id {
                given.push(Contribution::Founder(acceptance.target_account_id));
            }
            if effective {
                given.push(Contribution::Accepted(acceptance.target_account_id));
                given.push(Contribution::JoinHistory(invite_history(
                    ctx,
                    acceptance.invite_operation_id,
                )));
                // P-MODERATION-SCALE section 6: the issuer signs the invite's
                // time, so a joiner cannot move it.
                if let Some(joined_at) = ctx.joined_at(node) {
                    given.push(Contribution::JoinedAt(joined_at));
                }
            }
        }
        (Action::ChannelKeyEpoch(announcement), _) => {
            let Ok(epoch_id) = derive_channel_key_epoch_id(&announcement.epoch) else {
                return given;
            };
            // Kept by its line (P-KEY-BUNDLE): a channel's, or the Space's.
            if !effective {
                given.push(Contribution::IneffectiveEpoch(
                    epoch_id,
                    announcement.epoch.channel_id,
                ));
            } else {
                given.push(Contribution::Epoch(
                    announcement.epoch.channel_id,
                    Box::new(ScopedChannelKeyEpoch {
                        audience: announcement.ext.audience,
                        audience_root: announcement
                            .ext
                            .audience_root
                            .clone()
                            .or_else(|| {
                                let node = ctx.lookup(announcement.ext.audience?.operation?)?;
                                match &ctx.record(node).action {
                                    Action::ChannelKeyEpoch(root) => root.ext.audience_root.clone(),
                                    _ => None,
                                }
                            })
                            .map(Arc::new),
                        epoch_id,
                        epoch_id_body: announcement.epoch,
                        epoch: announcement.epoch.epoch,
                        key_commitment: announcement.epoch.key_commitment,
                        key_bundle: announcement.ext.key_bundle,
                        operation_id,
                    }),
                ));
            }
        }
        (Action::DevicePastFixed(fix), _) if effective => {
            let subject = super::super::subject::SubjectId::DevicePast(
                fix.subject_account_id,
                fix.device_id,
                fix.device_generation,
            );
            let body = graph.nodes[node].body();
            let author = (body.author_device_id, body.author_device_generation);
            let first = !ctx.subject(subject).iter().any(|other| {
                let other_body = graph.nodes[*other].body();
                *other != node
                    && (
                        other_body.author_device_id,
                        other_body.author_device_generation,
                    ) != author
                    && graph.reaches(node, *other)
            });
            given.push(Contribution::DeviceFix(
                fix.subject_account_id,
                fix.device_id,
                fix.device_generation,
                super::DeviceFixRecord {
                    author: (body.author_device_id, body.author_device_generation),
                    first,
                    tops: fix
                        .tops
                        .as_slice()
                        .iter()
                        .map(|top| (top.scope_id, (top.author_seq, top.operation_id)))
                        .collect(),
                },
            ));
        }
        (Action::Denial(denial), _) if effective => {
            #[cfg(test)]
            if !INCARNATION_PARTS.with(std::cell::Cell::get) {
                let _ = ctx.subject(SubjectId::Member(denial.subject_account_id));
            }
            let mut ended: BTreeSet<RoomOperationId> = ctx
                .denial_ended_incarnations(node)
                .into_iter()
                .map(|incarnation| graph.nodes[incarnation].id())
                .collect();
            ended.extend(denial.grant_operation_id);
            given.push(Contribution::Denial(GovernanceDenial {
                kind: denial.kind,
                subject_account_id: denial.subject_account_id,
                ended,
                issuer_account_id: graph.nodes[node].author(),
            }));
        }
        (Action::RoleDefined(_), _) if effective => {
            if let Some(role) = role_of(ctx, operation_id) {
                given.push(Contribution::Role(role));
            }
        }
        (Action::SpaceSoundAdded(_), _) if effective => {
            if let Some(sound) = space_sound_of(ctx, node) {
                given.push(Contribution::Sound(sound));
            }
        }
        (Action::ThreadCreated(_), _) if effective => {
            if let Some(thread) = thread_of(ctx, node) {
                given.push(Contribution::Thread(thread));
            }
        }
        (Action::WordFilterSet(_) | Action::WordFilterEntriesSet(_), _) if effective => {
            if let Some(version) = word_filter_version(ctx, node) {
                given.push(Contribution::WordFilter(version));
            }
        }
        (Action::AutoModSet(_) | Action::AutoModLinkDomainsSet(_), _) if effective => {
            if let Some(version) = automod_version(ctx, node) {
                given.push(Contribution::AutoMod(version));
            }
        }
        (
            Action::MemberPurged(_)
            | Action::ContentPruned(_)
            | Action::ChannelSlowModeSet(_)
            | Action::NewMemberWaitSet(_)
            | Action::MemberTimedOut(_)
            | Action::SpaceJoinGuardSet(_)
            | Action::OnboardingSet(_)
            | Action::OnboardingAccepted(_),
            _,
        ) if effective => {
            if let Some(moderation) = moderation_record(ctx, node) {
                given.push(Contribution::Moderation(moderation));
            }
        }
        (Action::MessageApproved(approval), Some(channel)) if effective => {
            given.push(Contribution::Approval(
                channel,
                approval.revision_operation_id,
            ));
        }
        (Action::MessagePinned(pin), Some(channel)) if effective => {
            let unpinned = effective_of(
                ctx,
                SubjectId::of(&SubjectKey::Pin {
                    channel_id: channel,
                    message_create_operation_id: pin.message_create_operation_id,
                }),
            )
            .into_iter()
            .any(|other| {
                matches!(
                    &graph.nodes[other].action,
                    Action::MessageUnpinned(unpin) if unpin.pin_operation_id == operation_id
                )
            });
            if !unpinned {
                given.push(Contribution::Pin(channel, pin.message_create_operation_id));
            }
        }
        (Action::CategoryCreated(creation), _) if effective => {
            if let Ok(category_id) = derive_room_category_id(&creation.category) {
                given.push(Contribution::Category(category_id));
            }
        }
        (Action::ChannelCreated(creation), Some(channel)) if effective => {
            given.push(Contribution::ChannelCreated(channel, creation.channel_type));
        }
        (Action::ChannelAccessGranted(grant), Some(channel)) if effective => {
            let revocations: Vec<RoomOperationId> = ctx
                .access_revocations(channel, node)
                .into_iter()
                .map(|revocation| graph.nodes[revocation].id())
                .collect();
            given.push(Contribution::Access(
                channel,
                AccessGrant {
                    grantee: grant.grantee,
                    level: access_level(grant.mode),
                    revocations: revocations.clone(),
                },
            ));
            if channel_exists(ctx, channel) {
                if let RoomChannelAccessGrantee::Member {
                    account_id,
                    membership_operation_id,
                } = grant.grantee
                {
                    given.push(Contribution::MemberGrant(
                        channel,
                        account_id,
                        membership_operation_id,
                    ));
                }
                if let RoomChannelAccessGrantee::Role { role_id } = grant.grantee {
                    given.push(Contribution::AccessRole(role_id));
                }
                if revocations.is_empty() {
                    given.push(Contribution::LiveGrant(
                        channel,
                        LiveGrant {
                            grantee: grant.grantee,
                            mode: grant.mode,
                            history: grant.history,
                            created_at_ms: record.body().created_at_ms,
                        },
                    ));
                } else {
                    given.push(Contribution::Revoked(Revoked {
                        channel,
                        grantee: grant.grantee,
                        revocations,
                    }));
                }
            }
        }
        (Action::ChannelAccessGranted(grant), Some(channel)) => {
            if let RoomChannelAccessGrantee::Member {
                account_id,
                membership_operation_id,
            } = grant.grantee
            {
                given.push(Contribution::IneffectiveGrant(
                    channel,
                    account_id,
                    membership_operation_id,
                ));
            }
        }
        _ => {}
    }
    given
}

/// Whether an effective creation of `channel` stands.
fn channel_exists(ctx: &Ctx<'_>, channel: RoomChannelId) -> bool {
    ctx.subject(SubjectId::Channel(channel)).iter().any(|node| {
        let record = ctx.record(*node);
        record.verdict.is_effective() && matches!(record.action, Action::ChannelCreated(_))
    })
}

/// The role `role_id` defines as it stands: its name and look from the write
/// that names it -- the two travel together, so one never mixes with
/// another's -- and its mask now. `None` once deleted.
fn role_of(ctx: &Ctx<'_>, role_id: RoomOperationId) -> Option<ScopedSpaceRole> {
    let graph = ctx.graph();
    if ctx.role_deleted(role_id) {
        return None;
    }
    let namer = ctx
        .role_maxima(role_id)
        .into_iter()
        .max_by_key(|node| conflict_key(ctx, *node))?;
    let (name, color, badge, hoist) = match &graph.nodes[namer].action {
        Action::RoleDefined(definition) => (
            definition.name.clone(),
            definition.color,
            definition.badge.clone(),
            definition.hoist,
        ),
        Action::RoleUpdated(update) => (
            update.name.clone(),
            update.color,
            update.badge.clone(),
            update.hoist,
        ),
        _ => return None,
    };
    Some(ScopedSpaceRole {
        role_id,
        name,
        permissions: ctx.role_mask(role_id),
        color,
        badge,
        hoist,
    })
}

/// The sound the effective add `add` founds as it stands (soundboard design
/// 2.3): its name and emoji from the current write of the two -- the add or
/// an update -- and its clip, uploader and time from the add. `None` once a
/// removal of it has effect: a removal is terminal, so no update, concurrent
/// or later, brings the sound back.
fn space_sound_of(ctx: &Ctx<'_>, add: NodeId) -> Option<ScopedSpaceSound> {
    let graph = ctx.graph();
    let record = &graph.nodes[add];
    let Action::SpaceSoundAdded(added) = &record.action else {
        return None;
    };
    let sound_id = record.id();
    let subject = SubjectId::Sound(sound_id);
    let removed = effective_of(ctx, subject)
        .into_iter()
        .any(|node| matches!(graph.nodes[node].action, Action::SpaceSoundRemoved(_)));
    if removed {
        return None;
    }
    let namer = current(ctx, subject, |action| {
        matches!(
            action,
            Action::SpaceSoundAdded(_) | Action::SpaceSoundUpdated(_)
        )
    })?;
    let (name, emoji) = match &graph.nodes[namer].action {
        Action::SpaceSoundAdded(added) => (added.name.clone(), added.emoji.clone()),
        Action::SpaceSoundUpdated(update) => (update.name.clone(), update.emoji.clone()),
        _ => return None,
    };
    Some(ScopedSpaceSound {
        sound_id,
        name,
        emoji,
        clip: added.clip,
        uploader: record.author(),
        created_at_ms: record.body().created_at_ms,
    })
}

/// The thread the effective `THREAD_CREATED` `created` starts, as its
/// settings stand (docs/design/threads.md): each field from the current write
/// of it -- the creation or an update -- by the conflict order.
fn thread_of(ctx: &Ctx<'_>, created: NodeId) -> Option<ScopedSpaceThread> {
    let graph = ctx.graph();
    let record = &graph.nodes[created];
    let Action::ThreadCreated(creation) = &record.action else {
        return None;
    };
    let channel_id = record.channel()?;
    let thread_id = record.id();
    let subject = SubjectId::Thread(thread_id);
    let update = |sets: fn(&hub_core::room_scoped_control::RoomThreadUpdatedAction) -> bool| {
        current(
            ctx,
            subject,
            |action| matches!(action, Action::ThreadUpdated(update) if sets(update)),
        )
        .and_then(|node| match &graph.nodes[node].action {
            Action::ThreadUpdated(update) => Some(update.clone()),
            _ => None,
        })
    };
    let title = update(|u| u.title.is_some())
        .and_then(|u| u.title)
        .unwrap_or_else(|| creation.title.clone());
    let archived = update(|u| u.archived.is_some())
        .and_then(|u| u.archived)
        .unwrap_or(false);
    let locked = update(|u| u.locked.is_some())
        .and_then(|u| u.locked)
        .unwrap_or(false);
    let hidden = update(|u| u.hidden.is_some())
        .and_then(|u| u.hidden)
        .unwrap_or(false);
    let auto_archive = update(|u| u.auto_archive.is_some())
        .and_then(|u| u.auto_archive)
        .unwrap_or(creation.auto_archive);
    let tags = update(|u| u.tags.is_some())
        .and_then(|u| u.tags)
        .unwrap_or_else(|| creation.tags.clone());
    Some(ScopedSpaceThread {
        thread_id,
        channel_id,
        anchor: creation.anchor,
        creator: record.author(),
        created_at_ms: record.body().created_at_ms,
        title,
        archived,
        locked,
        hidden,
        auto_archive,
        tags: tags.as_slice().to_vec(),
    })
}

/// `account`'s current membership and standing, `None` for no current
/// membership. Each role it holds counts while the role stands.
fn member(
    ctx: &Ctx<'_>,
    state: &GovernanceState,
    account: AccountId,
    deps: &mut Vec<Dep>,
) -> Option<Member> {
    let graph = ctx.graph();
    let incarnation = ctx.current_membership(account)?;
    let membership = graph.nodes[incarnation].id();
    let appointments: BTreeSet<RoomOperationId> = ctx
        .subject(SubjectId::Admin(membership))
        .iter()
        .copied()
        .filter(|grant| {
            matches!(graph.nodes[*grant].action, Action::AdminAppointed(_))
                && grant_stands(ctx, *grant)
        })
        .map(|grant| graph.nodes[grant].id())
        .collect();
    let mut roles: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>> = BTreeMap::new();
    for assignment in ctx.bucket(Watch::AssignOf(membership)) {
        if let Action::RoleAssigned(action) = &graph.nodes[*assignment].action {
            deps.push(Dep::Role(action.role_id));
            if grant_stands(ctx, *assignment) && state.roles.contains_key(&action.role_id) {
                roles
                    .entry(action.role_id)
                    .or_default()
                    .insert(graph.nodes[*assignment].id());
            }
        }
    }
    let member = Member {
        membership,
        // Only role-local powers are materialized per member. Everyone is a
        // shared layer read by permission_of, so an edit touches no account part.
        permissions: roles
            .keys()
            .filter_map(|role| state.roles.get(role))
            .fold(RoomPermissions::NONE, |mask, role| {
                mask.union(role.permissions)
            }),
        admin: ctx.is_admin(account),
        appointments,
        roles,
    };
    Some(member)
}

/// Of the effective invites to `account`, those open: neither accepted nor
/// cancelled, and one a join through would stand against its denials -- its
/// read of the account's membership had seen each, and for a ban an unban
/// of it (the rules' `join_standing`). An invite predating a kick, ban or
/// leave of its target is none it joins through.
fn open_invites(
    ctx: &Ctx<'_>,
    state: &GovernanceState,
    account: AccountId,
    invites: Option<&BTreeSet<RoomOperationId>>,
) -> BTreeSet<RoomOperationId> {
    let graph = ctx.graph();
    let subject = SubjectId::Member(account);
    let mut open = BTreeSet::new();
    for invite_id in invites.into_iter().flatten() {
        let Some(invite) = state.invites.get(invite_id) else {
            continue;
        };
        if invite.accepted_by.is_some() || invite.cancelled {
            continue;
        }
        let Some(node) = ctx.lookup(*invite_id) else {
            continue;
        };
        let unbans: Vec<NodeId> = effective_of(ctx, subject)
            .into_iter()
            .filter(|other| matches!(graph.nodes[*other].action, Action::ObservedUnban(_)))
            .collect();
        let lifted_here = |ban: RoomOperationId| {
            unbans.iter().any(|unban| {
                matches!(
                    &graph.nodes[*unban].action,
                    Action::ObservedUnban(action)
                        if action.observed_ban_ids.as_slice().contains(&ban)
                ) && ctx.dominates(node, subject, *unban)
            })
        };
        let stands = state
            .account_denials
            .get(&account)
            .into_iter()
            .flatten()
            .all(|denial_id| {
                let Some(denial) = ctx.lookup(*denial_id) else {
                    return false;
                };
                let banned = state
                    .denials
                    .get(denial_id)
                    .is_some_and(|denial| denial.kind == RoomScopedDenialKind::ACCOUNT_BANNED);
                ctx.dominates(node, subject, denial) && (!banned || lifted_here(*denial_id))
            });
        if stands {
            open.insert(*invite_id);
        }
    }
    open
}

/// Every effective role assignment and Admin appointment of one
/// incarnation, with the losses that take from it (today's
/// `ScopedLossIndex`), into `grants`: a role's grant gives its mask now, and
/// every removal, deletion and reduction standing at it takes from it.
fn grants_of(
    ctx: &Ctx<'_>,
    account: AccountId,
    incarnation: NodeId,
    grants: &mut Vec<GrantLosses>,
) {
    let graph = ctx.graph();
    let membership = graph.nodes[incarnation].id();
    let assigned = ctx.bucket(Watch::AssignOf(membership)).iter();
    let appointed = ctx.subject(SubjectId::Admin(membership)).iter();
    for grant in assigned.chain(appointed).copied() {
        let record = &graph.nodes[grant];
        if !record.verdict.is_effective() {
            continue;
        }
        let (role_id, standing, had, reductions) = match &record.action {
            Action::RoleAssigned(assignment) if assignment.subject_account_id == account => {
                let role = assignment.role_id;
                let defined = ctx
                    .lookup(role)
                    .is_some_and(|definition| graph.nodes[definition].verdict.is_effective());
                if !defined {
                    continue;
                }
                (
                    Some(role),
                    ctx.role_mask(role),
                    ctx.role_had(role),
                    ctx.reductions(role),
                )
            }
            Action::AdminAppointed(appointment) if appointment.subject_account_id == account => (
                None,
                RoomPermissions::ALL_ASSIGNABLE,
                RoomPermissions::ALL_ASSIGNABLE,
                Vec::new(),
            ),
            _ => continue,
        };
        let losses = ctx
            .grant_losses(grant, role_id, account, incarnation, reductions)
            .into_iter()
            .map(|(loss, bits, reduction, giver)| GrantLoss {
                revocation_id: graph.nodes[loss].id(),
                bits,
                reduction,
                restored_by: giver.map(|giver| graph.nodes[giver].id()),
            })
            .collect();
        grants.push(GrantLosses {
            grant_operation_id: record.id(),
            role_id,
            membership_operation_id: membership,
            standing,
            had,
            losses,
        });
    }
}

/// Every ownership a handover took, as an Admin appointment of the
/// incarnation it was held under that the acceptance removed (ADR 0063):
/// until a channel's record of the acceptance cuts them, the old owner's
/// lanes of that incarnation there hold everything, as they did. The last
/// link, when `spent_by` contenders took it without an effective handover,
/// is lost to each of them.
fn lost_ownerships(
    graph: &Graph,
    chain: &[NodeId],
    spent_by: &[NodeId],
) -> BTreeMap<AccountId, Vec<GrantLosses>> {
    let mut lost: BTreeMap<AccountId, Vec<GrantLosses>> = BTreeMap::new();
    let mut lose = |link: NodeId, takers: &[NodeId]| {
        let Some((account, membership)) = ownership_of(graph, link) else {
            return;
        };
        lost.entry(account).or_default().push(GrantLosses {
            grant_operation_id: graph.nodes[link].id(),
            role_id: None,
            membership_operation_id: membership,
            standing: RoomPermissions::ALL_ASSIGNABLE,
            had: RoomPermissions::ALL_ASSIGNABLE,
            losses: takers
                .iter()
                .map(|taker| GrantLoss {
                    revocation_id: graph.nodes[*taker].id(),
                    bits: RoomPermissions::ALL_ASSIGNABLE,
                    reduction: false,
                    restored_by: None,
                })
                .collect(),
        });
    };
    for pair in chain.windows(2) {
        lose(pair[0], &pair[1..]);
    }
    if let Some(last) = chain.last()
        && !spent_by.is_empty()
    {
        lose(*last, spent_by);
    }
    lost
}

/// The history policy the invite `invite_id` read: of the policy records
/// its read of the Space's history policy names as seen, the current one
/// by the conflict order; `ALL_RETAINED` when it names none with effect.
pub(in crate::governance) fn invite_history(
    ctx: &Ctx<'_>,
    invite_id: RoomOperationId,
) -> RoomHistoryEntitlement {
    let graph = ctx.graph();
    let policy = SubjectKey::SpaceField(SpaceField::HistoryPolicy);
    let subject = SubjectId::of(&policy);
    let seen: Vec<NodeId> = ctx
        .lookup(invite_id)
        .map(|invite| &graph.nodes[invite].header)
        .into_iter()
        .flat_map(|header| header.reads.as_slice())
        .filter(|read| read.subject == policy)
        .flat_map(|read| read.seen.as_slice())
        .filter_map(|seen| ctx.lookup(*seen))
        .filter(|seen| graph.nodes[*seen].verdict.is_effective())
        .collect();
    seen.iter()
        .copied()
        .filter(|node| {
            !seen
                .iter()
                .any(|other| other != node && ctx.dominates(*other, subject, *node))
        })
        .max_by_key(|node| conflict_key(ctx, *node))
        .and_then(|node| match &graph.nodes[node].action {
            Action::SpaceHistoryPolicySet(set) => Some(set.history),
            _ => None,
        })
        .unwrap_or(RoomHistoryEntitlement::ALL_RETAINED)
}

/// Whether an effective unban lifts the ban `ban` of `account`.
fn lifted(ctx: &Ctx<'_>, account: AccountId, ban: RoomOperationId) -> bool {
    effective_of(ctx, SubjectId::Member(account))
        .into_iter()
        .any(|node| {
            matches!(
                &ctx.record(node).action,
                Action::ObservedUnban(unban) if unban.observed_ban_ids.as_slice().contains(&ban)
            )
        })
}

/// The word-filter record `node` as a version: `None` for a record of
/// another kind.
fn word_filter_version(ctx: &Ctx<'_>, node: NodeId) -> Option<GovernanceWordFilterVersion> {
    let record = ctx.record(node);
    let part = match &record.action {
        Action::WordFilterSet(set) => GovernanceWordFilterPart::Settings(set.clone()),
        Action::WordFilterEntriesSet(set) => GovernanceWordFilterPart::Page {
            page: set.page,
            entries: set.entries.as_slice().to_vec(),
        },
        _ => return None,
    };
    Some(GovernanceWordFilterVersion {
        operation_id: record.id(),
        created_at_ms: record.body().created_at_ms,
        part,
        seen_at_ms: None,
        rank: 0,
    })
}

/// Sets each word-filter record's [`GovernanceWordFilterVersion::seen_at_ms`]
/// and [`GovernanceWordFilterVersion::rank`] among the effective records of
/// its part, as `current` judges them (R5-D-02). Returns whether any moved.
#[expect(
    clippy::type_complexity,
    reason = "Ranking retains timestamped operation keys alongside graph nodes per subject."
)]
fn resolve_word_filter(
    ctx: &Ctx<'_>,
    versions: &mut BTreeMap<(u64, RoomOperationId), GovernanceWordFilterVersion>,
) -> bool {
    let graph = ctx.graph();
    let mut parts: BTreeMap<SubjectId, Vec<((u64, RoomOperationId), NodeId)>> = BTreeMap::new();
    for (key, version) in versions.iter() {
        let subject = match &version.part {
            GovernanceWordFilterPart::Settings(_) => {
                SubjectId::of(&SubjectKey::SpaceField(SpaceField::WordFilter))
            }
            GovernanceWordFilterPart::Page { page, .. } => SubjectId::WordFilterPage(*page),
        };
        if let Some(node) = graph.get(version.operation_id) {
            parts.entry(subject).or_default().push((*key, node));
        }
    }
    let mut moved = false;
    for (subject, records) in parts {
        let mut ranked: Vec<_> = records
            .iter()
            .map(|(key, node)| (conflict_key(ctx, *node), *key, *node))
            .collect();
        ranked.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (rank, (_, key, node)) in ranked.iter().enumerate() {
            let seen_at_ms = records
                .iter()
                .filter(|(_, other)| ctx.dominates(*other, subject, *node))
                .map(|((created_at_ms, _), _)| *created_at_ms)
                .min();
            let rank = u32::try_from(rank).unwrap_or(u32::MAX);
            if let Some(version) = versions.get_mut(key)
                && (version.seen_at_ms, version.rank) != (seen_at_ms, rank)
            {
                version.seen_at_ms = seen_at_ms;
                version.rank = rank;
                moved = true;
            }
        }
    }
    moved
}

/// The AutoMod record `node` as a version: `None` for a record of another
/// kind.
fn automod_version(ctx: &Ctx<'_>, node: NodeId) -> Option<GovernanceAutoModVersion> {
    let record = ctx.record(node);
    let part = match &record.action {
        Action::AutoModSet(set) => GovernanceAutoModPart::Settings(set.clone()),
        Action::AutoModLinkDomainsSet(set) => GovernanceAutoModPart::LinkDomains {
            page: set.page,
            domains: set.domains.as_slice().to_vec(),
        },
        _ => return None,
    };
    Some(GovernanceAutoModVersion {
        operation_id: record.id(),
        created_at_ms: record.body().created_at_ms,
        part,
        seen_at_ms: None,
        rank: 0,
    })
}

/// Sets each AutoMod record's [`GovernanceAutoModVersion::seen_at_ms`] and
/// [`GovernanceAutoModVersion::rank`] among the effective records of its
/// part, as `current` judges them (R5-D-02). Returns whether any moved.
#[expect(
    clippy::type_complexity,
    reason = "Ranking retains timestamped operation keys alongside graph nodes per subject."
)]
fn resolve_automod(
    ctx: &Ctx<'_>,
    versions: &mut BTreeMap<(u64, RoomOperationId), GovernanceAutoModVersion>,
) -> bool {
    let graph = ctx.graph();
    let mut parts: BTreeMap<SubjectId, Vec<((u64, RoomOperationId), NodeId)>> = BTreeMap::new();
    for (key, version) in versions.iter() {
        let subject = match &version.part {
            GovernanceAutoModPart::Settings(_) => {
                SubjectId::of(&SubjectKey::SpaceField(SpaceField::AutoMod))
            }
            GovernanceAutoModPart::LinkDomains { page, .. } => SubjectId::AutoModDomainPage(*page),
        };
        if let Some(node) = graph.get(version.operation_id) {
            parts.entry(subject).or_default().push((*key, node));
        }
    }
    let mut moved = false;
    for (subject, records) in parts {
        let mut ranked: Vec<_> = records
            .iter()
            .map(|(key, node)| (conflict_key(ctx, *node), *key, *node))
            .collect();
        ranked.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (rank, (_, key, node)) in ranked.iter().enumerate() {
            let seen_at_ms = records
                .iter()
                .filter(|(_, other)| ctx.dominates(*other, subject, *node))
                .map(|((created_at_ms, _), _)| *created_at_ms)
                .min();
            let rank = u32::try_from(rank).unwrap_or(u32::MAX);
            if let Some(version) = versions.get_mut(key)
                && (version.seen_at_ms, version.rank) != (seen_at_ms, rank)
            {
                version.seen_at_ms = seen_at_ms;
                version.rank = rank;
                moved = true;
            }
        }
    }
    moved
}

/// The moderation record `node` as the state keeps it (P-MODERATION-SCALE):
/// `None` for a record of another kind, or a channel's without its channel.
fn moderation_record(ctx: &Ctx<'_>, node: NodeId) -> Option<ModerationRecord> {
    let record = ctx.record(node);
    let operation_id = record.id();
    let created_at_ms = record.body().created_at_ms;
    let setting = |value| ModerationSetting {
        operation_id,
        created_at_ms,
        value,
    };
    Some(match &record.action {
        Action::MemberPurged(purge) => ModerationRecord::Purge {
            subject_account_id: purge.subject_account_id,
            purge: ModerationPurge {
                operation_id,
                created_at_ms,
                since_ms: purge.since_ms,
            },
        },
        Action::ContentPruned(prune) => ModerationRecord::Prune {
            channel_id: record.channel()?,
            prune: ModerationPrune {
                operation_id,
                created_at_ms,
                before_ms: prune.before_ms,
                kept: prune.kept.as_slice().to_vec(),
                spared: ctx.prune_spared(node),
            },
        },
        Action::ChannelSlowModeSet(set) => ModerationRecord::SlowMode {
            channel_id: record.channel()?,
            setting: setting(set.seconds),
        },
        Action::NewMemberWaitSet(set) => ModerationRecord::NewMemberWait(setting(set.minutes)),
        Action::MemberTimedOut(timeout) => ModerationRecord::Timeout {
            subject_account_id: timeout.subject_account_id,
            timeout: ModerationTimeout {
                operation_id,
                created_at_ms,
                until_ms: timeout.until_ms,
            },
        },
        Action::SpaceJoinGuardSet(guard) => ModerationRecord::JoinGuard(JoinGuardVersion {
            operation_id,
            created_at_ms,
            lockdown: guard.lockdown,
            max_joins: guard.max_joins,
            per_minutes: guard.per_minutes,
            invite_generation: guard.invite_generation,
        }),
        Action::OnboardingSet(set) => ModerationRecord::Onboarding(OnboardingVersion {
            operation_id,
            created_at_ms,
            enabled: set.enabled,
            required_version: set.required_version,
            applies_from_ms: set.applies_from_ms,
            self_roles: set.self_roles.as_slice().to_vec(),
        }),
        Action::OnboardingAccepted(accepted) => ModerationRecord::OnboardingAccepted {
            membership_operation_id: accepted.membership_operation_id,
            acceptance: OnboardingAcceptance {
                operation_id,
                created_at_ms,
                accepted_version: accepted.accepted_version,
            },
        },
        _ => return None,
    })
}

/// Whether the effective `grant`, an assignment or appointment, stands: no
/// valid removal ended it.
fn grant_stands(ctx: &Ctx<'_>, grant: NodeId) -> bool {
    ctx.record(grant).verdict.is_effective() && ctx.removals(grant).is_empty()
}
