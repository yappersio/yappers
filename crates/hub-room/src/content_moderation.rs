//! The content rules of a Space's moderation (P-MODERATION-SCALE): what a
//! purge, a prune, slow mode, the new-member posting wait, the per-author
//! rate limit and monotonic lane times make of one message create.
//!
//! Every rule reads only signed data -- the moderation records with effect,
//! the create's own signed time, lane position and anchor, its author's
//! other creates in the channel and its incarnation's join time -- so every
//! device holding the same records reaches the same verdict, whatever order
//! they arrived in. A create a rule covers has no effect: it shows nowhere,
//! and its object is neither kept nor served.
//!
//! - **Purge** (`MEMBER_PURGED`, decision D1): every create of the subject,
//!   in every channel, signed at or after the purge's `since_ms` and written
//!   before the purge -- where its lane's anchor at its position does not
//!   hold the purge.
//! - **Prune** (`CONTENT_PRUNED`): every create of the channel signed before
//!   its `before_ms`, but the pinned creates it keeps and the creates of the
//!   authors it spares: the role order a purge follows (hostile audit GV-1) --
//!   a prune by anyone but the owner spares the owner and every Admin.
//! - **Slow mode** (`CHANNEL_SLOW_MODE_SET`, decisions D4 and D5): a create
//!   whose author's previous create in the channel lies within the interval
//!   selected at its signed causal position; holders of
//!   `delete_others_messages` or `moderate_messages` are exempt.
//! - **New-member wait** (`NEW_MEMBER_WAIT_SET`, decision D7): a create
//!   signed less than the wait in force after its incarnation's join -- the
//!   later of its invite's and its acceptance's signed times.
//! - **Timeout** (`MEMBER_TIMED_OUT`, moderation pack 2026-11-27): a create
//!   of the subject signed before the `until_ms` of the timeout version in
//!   force for it -- the latest of the subject's versions that was signed no
//!   later than the create, or that the create's lane anchor holds. A version
//!   with `until_ms` 0 lifts it. See "Timeouts" below.
//! - **Rate limit** (decision D3): a create whose author's previous
//!   [`SPACE_MESSAGE_RATE_LIMIT_CREATES`] creates in the channel, merged
//!   across its devices in signed-time order, all lie within
//!   [`SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS`] before it.
//! - **Lane times** ([`lane_time_backwards`]): a create signed earlier than
//!   its predecessor in its lane chain, by no more than the allowed skew. A
//!   predecessor more than the skew ahead of the create was signed by a
//!   wrong clock, so the step back from it is accepted: one message dated
//!   far ahead never hides its author's later ones until its date
//!   ([`lane_stamp`] is what an honest device signs).
//!
//! # Timeouts
//!
//! A timeout is neither a loss nor a removal: its subject keeps its
//! membership, roles and reading, so ADR 0066's loss rule does not apply
//! and nothing is marked "arrived after removal". It is judged by the
//! create's signed time as slow mode and the new-member wait are, with one
//! causal addition, as a purge is: a create whose lane anchor already held a
//! timeout version had seen it, so a timed-out author cannot sign a time
//! before the version to escape it once its device holds it. Unlike the
//! settings above, no skew reaches back before the timeout's own signed time
//! (swarm 2026-12-05): a create signed before it, from an anchor that does
//! not hold it, was written before the timeout and always stays -- a timeout
//! only stops what comes after it and never hides past messages. A backdated
//! create -- a modified client claiming a time before the timeout reached it,
//! from an anchor that does not hold it -- stands, as its chain time allows
//! (ADR 0066 "Open"); a moderator can still delete it. A timed-out member's
//! reactions, poll votes, voice, streams, soundboard plays and app writes are
//! refused by the same version in force ([`SpaceModeration::timeout_until_at`]),
//! and its `THREAD_CREATED` and `THREAD_UPDATED` records have no effect in
//! governance, judged by the record's signed time the same way.
//!
//! # Join guard
//!
//! `SPACE_JOIN_GUARD_SET` is judged by signed time like the settings above:
//! the guard in force for a record is the latest effective version signed no
//! later than it plus the skew ([`SpaceModeration::join_guard_at`]). While its
//! lockdown is on no invite and no acceptance has effect, and turning it on
//! raises its `invite_generation`: an invite or join link carries the
//! generation it was minted under, and a join through one older than the
//! guard in force has no effect, so what was out before a lockdown stays dead
//! after it is lifted. Each check is one compare per guard version.
//!
//! # Accepted limits (moderation pack)
//!
//! - **The join rate is honest-device policy.** A link device sends a join
//!   past "N joins per M minutes" to the approval book, counting the
//!   members' signed join times, so every honest link device agrees. It is
//!   no verdict: an invite a modified link device mints past the rate still
//!   has effect, as the device's own surge mode never does either.
//! - **Reactions, poll votes, voice and app writes read the reader's clock.**
//!   They are not message creates and carry no verdict: a timed-out member's
//!   reaction state or vote is not taken while its timeout lasts by the
//!   receiving device's clock, its voice is not heard and its app writes are
//!   refused. A state refused meanwhile and offered again after the timeout
//!   ends may be taken then. Only message creates are judged by signed time.
//!
//! Every rule binds every create alike. A create at a lane position no anchor
//! covers has no effect before any of them (P-SPACE-AUTHZ section 1, the
//! content judge's `Unanchored`). Readers select pacing settings at that anchor
//! under ADR 0060's freshness bound; the timestamp helpers provide its fallback.

use std::collections::BTreeMap;

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomOperationId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, SPACE_MESSAGE_RATE_LIMIT_CREATES, SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS,
    },
    room_permissions::RoomPermissions,
};

/// The permissions that exempt a member from slow mode and the new-member
/// wait (decision D5): managing or moderating messages.
pub const MODERATION_EXEMPT: RoomPermissions =
    RoomPermissions::DELETE_OTHERS_MESSAGES.union(RoomPermissions::MODERATE_MESSAGES);

/// Why a message create has no effect under the Space's moderation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModerationCover {
    /// The `MEMBER_PURGED` record named.
    Purged(RoomOperationId),
    /// The `CONTENT_PRUNED` record named.
    Pruned(RoomOperationId),
    LaneTimeBackwards,
    RateLimited,
    SlowMode,
    NewMemberWait,
    /// The `MEMBER_TIMED_OUT` version in force for the create.
    TimedOut(RoomOperationId),
    /// Space onboarding: the author's membership had not accepted the
    /// onboarding in force when it signed the create.
    OnboardingPending,
}

/// One effective `MEMBER_PURGED` of one subject.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModerationPurge {
    pub operation_id: RoomOperationId,
    pub created_at_ms: u64,
    pub since_ms: u64,
}

impl ModerationPurge {
    /// Whether it covers a create of its subject signed at `created_at_ms`
    /// (decision D1). `anchor_holds` is whether the anchor in force at the
    /// create's lane position holds the purge: the create was written after
    /// it.
    #[must_use]
    pub fn covers(&self, created_at_ms: u64, anchor_holds: bool) -> bool {
        created_at_ms >= self.since_ms && !anchor_holds
    }
}

/// One effective `CONTENT_PRUNED` of one channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModerationPrune {
    pub operation_id: RoomOperationId,
    pub created_at_ms: u64,
    pub before_ms: u64,
    /// The pinned creates it keeps, ascending.
    pub kept: Vec<RoomOperationId>,
    /// Hostile audit GV-1: the authors whose creates it leaves, ascending -- for a prune by
    /// anyone but the owner, the owner it faces and every Admin to it, as a purge's role order
    /// reads them; none for the owner's own prune.
    pub spared: Vec<AccountId>,
}

impl ModerationPrune {
    /// Whether it covers the create `create_operation_id` by `author`, signed at
    /// `created_at_ms`, of its channel: one signed before both its cutoff and the prune itself,
    /// so a prune never hides content created after it, neither kept nor by a spared author.
    #[must_use]
    pub fn covers(
        &self,
        create_operation_id: RoomOperationId,
        author: AccountId,
        created_at_ms: u64,
    ) -> bool {
        created_at_ms < self.cutoff_ms()
            && self.kept.binary_search(&create_operation_id).is_err()
            && self.spared.binary_search(&author).is_err()
    }

    /// The time content must be signed before to be covered: the cutoff, but never later
    /// than the prune's own signed time.
    #[must_use]
    pub fn cutoff_ms(&self) -> u64 {
        self.before_ms.min(self.created_at_ms)
    }
}

/// Space red team (data loss #2): whether a prune signed at `signed_at_ms` may name the cutoff
/// `before_ms`: no later than its own signed time plus the allowed clock skew. Both the
/// evaluator and the fold refuse a later one, so every member judges it alike.
#[must_use]
pub fn prune_cutoff_allowed(before_ms: u64, signed_at_ms: u64) -> bool {
    before_ms <= signed_at_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
}

/// One effective `MEMBER_TIMED_OUT` version of one subject: its subject
/// may not post before `until_ms`; 0 lifts an earlier version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModerationTimeout {
    pub operation_id: RoomOperationId,
    pub created_at_ms: u64,
    pub until_ms: u64,
}

impl ModerationTimeout {
    /// Whether it covers a create signed at `created_at_ms`.
    #[must_use]
    pub fn covers(&self, created_at_ms: u64) -> bool {
        created_at_ms < self.until_ms
    }
}

/// Whether a timeout signed at `signed_at_ms` may end at `until_ms`: a lift
/// (0), or no later than [`MEMBER_TIMEOUT_MAX_MS`] after its own signed time
/// plus the allowed skew. Both the evaluator and the fold refuse a later one.
///
/// [`MEMBER_TIMEOUT_MAX_MS`]: hub_core::limits::MEMBER_TIMEOUT_MAX_MS
#[must_use]
pub fn timeout_until_allowed(until_ms: u64, signed_at_ms: u64) -> bool {
    until_ms
        <= signed_at_ms
            .saturating_add(hub_core::limits::MEMBER_TIMEOUT_MAX_MS)
            .saturating_add(ALLOWED_CLOCK_SKEW_MS)
}

/// One effective `SPACE_JOIN_GUARD_SET` version: the Space's lockdown and
/// join rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JoinGuardVersion {
    pub operation_id: RoomOperationId,
    pub created_at_ms: u64,
    pub lockdown: bool,
    /// Link joins admitted at once per window; 0 for no rate.
    pub max_joins: u32,
    pub per_minutes: u32,
    /// The invite generation: invites and links minted under an older one
    /// admit nobody. The highest of this version's and every earlier one's,
    /// so a version from a view that had not seen a raise never lowers it.
    pub invite_generation: u32,
}

/// One effective `ONBOARDING_SET` version (Space onboarding): what the
/// gate reads. The texts live in the record, which the state keeps for the
/// current version only (`GovernanceState::onboarding`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnboardingVersion {
    pub operation_id: RoomOperationId,
    pub created_at_ms: u64,
    pub enabled: bool,
    pub required_version: u32,
    pub applies_from_ms: u64,
    /// The self-assignable roles, ascending.
    pub self_roles: Vec<RoomOperationId>,
}

impl OnboardingVersion {
    /// Whether it asks a membership that began at `joined_at_ms`.
    #[must_use]
    pub fn asks(&self, joined_at_ms: u64) -> bool {
        self.enabled && joined_at_ms >= self.applies_from_ms
    }
}

/// One effective `ONBOARDING_ACCEPTED` of one membership incarnation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnboardingAcceptance {
    pub operation_id: RoomOperationId,
    pub created_at_ms: u64,
    pub accepted_version: u32,
}

/// One effective version of a setting: slow mode's seconds or the
/// new-member wait's minutes, 0 for off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModerationSetting {
    pub operation_id: RoomOperationId,
    pub created_at_ms: u64,
    pub value: u32,
}

/// One effective moderation record, as the governance state keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModerationRecord {
    Purge {
        subject_account_id: AccountId,
        purge: ModerationPurge,
    },
    Prune {
        channel_id: RoomChannelId,
        prune: ModerationPrune,
    },
    SlowMode {
        channel_id: RoomChannelId,
        setting: ModerationSetting,
    },
    NewMemberWait(ModerationSetting),
    Timeout {
        subject_account_id: AccountId,
        timeout: ModerationTimeout,
    },
    JoinGuard(JoinGuardVersion),
    Onboarding(OnboardingVersion),
    OnboardingAccepted {
        membership_operation_id: RoomOperationId,
        acceptance: OnboardingAcceptance,
    },
}

/// Every effective moderation record of a Space, by what it binds, each
/// list ascending by (signed time, id). Built whole when a record changes;
/// a Space without any is empty and costs one check per read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpaceModeration {
    purges: BTreeMap<AccountId, Vec<ModerationPurge>>,
    prunes: BTreeMap<RoomChannelId, Vec<ModerationPrune>>,
    slow_modes: BTreeMap<RoomChannelId, Vec<ModerationSetting>>,
    waits: Vec<ModerationSetting>,
    timeouts: BTreeMap<AccountId, Vec<ModerationTimeout>>,
    join_guards: Vec<JoinGuardVersion>,
    onboardings: Vec<OnboardingVersion>,
    acceptances: BTreeMap<RoomOperationId, Vec<OnboardingAcceptance>>,
}

impl SpaceModeration {
    /// The moderation of `records`, in any order.
    pub fn from_records<'a>(records: impl IntoIterator<Item = &'a ModerationRecord>) -> Self {
        let mut moderation = Self::default();
        for record in records {
            match record {
                ModerationRecord::Purge {
                    subject_account_id,
                    purge,
                } => moderation
                    .purges
                    .entry(*subject_account_id)
                    .or_default()
                    .push(*purge),
                ModerationRecord::Prune { channel_id, prune } => moderation
                    .prunes
                    .entry(*channel_id)
                    .or_default()
                    .push(prune.clone()),
                ModerationRecord::SlowMode {
                    channel_id,
                    setting,
                } => moderation
                    .slow_modes
                    .entry(*channel_id)
                    .or_default()
                    .push(*setting),
                ModerationRecord::NewMemberWait(setting) => moderation.waits.push(*setting),
                ModerationRecord::Timeout {
                    subject_account_id,
                    timeout,
                } => moderation
                    .timeouts
                    .entry(*subject_account_id)
                    .or_default()
                    .push(*timeout),
                ModerationRecord::JoinGuard(version) => moderation.join_guards.push(*version),
                ModerationRecord::Onboarding(version) => {
                    moderation.onboardings.push(version.clone())
                }
                ModerationRecord::OnboardingAccepted {
                    membership_operation_id,
                    acceptance,
                } => moderation
                    .acceptances
                    .entry(*membership_operation_id)
                    .or_default()
                    .push(*acceptance),
            }
        }
        for purges in moderation.purges.values_mut() {
            purges.sort_by_key(|purge| (purge.created_at_ms, purge.operation_id));
        }
        for prunes in moderation.prunes.values_mut() {
            prunes.sort_by_key(|prune| (prune.created_at_ms, prune.operation_id));
        }
        for settings in moderation.slow_modes.values_mut() {
            settings.sort_by_key(|setting| (setting.created_at_ms, setting.operation_id));
        }
        moderation
            .waits
            .sort_by_key(|setting| (setting.created_at_ms, setting.operation_id));
        for timeouts in moderation.timeouts.values_mut() {
            timeouts.sort_by_key(|timeout| (timeout.created_at_ms, timeout.operation_id));
        }
        moderation
            .join_guards
            .sort_by_key(|version| (version.created_at_ms, version.operation_id));
        moderation
            .onboardings
            .sort_by_key(|version| (version.created_at_ms, version.operation_id));
        for acceptances in moderation.acceptances.values_mut() {
            acceptances
                .sort_by_key(|acceptance| (acceptance.created_at_ms, acceptance.operation_id));
        }
        // The invite generation never falls back: a version signed from a
        // view that had not seen a raise keeps the raise.
        let mut generation = 0;
        for version in &mut moderation.join_guards {
            generation = generation.max(version.invite_generation);
            version.invite_generation = generation;
        }
        moderation
    }

    /// Whether the Space holds no moderation record with effect.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.purges.is_empty()
            && self.prunes.is_empty()
            && self.slow_modes.is_empty()
            && self.waits.is_empty()
            && self.timeouts.is_empty()
            && self.join_guards.is_empty()
            && self.onboardings.is_empty()
            && self.acceptances.is_empty()
    }

    /// The current onboarding version, the latest signed.
    #[must_use]
    pub fn onboarding(&self) -> Option<&OnboardingVersion> {
        self.onboardings.last()
    }

    /// The onboarding in force for a record signed at `at_ms`: the latest
    /// version signed no later than `at_ms` plus the skew.
    #[must_use]
    pub fn onboarding_at(&self, at_ms: u64) -> Option<&OnboardingVersion> {
        let bound = at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS);
        self.onboardings
            .iter()
            .take_while(|version| version.created_at_ms <= bound)
            .last()
    }

    /// Every effective acceptance of the membership incarnation
    /// `membership`, oldest first.
    #[must_use]
    pub fn onboarding_acceptances(&self, membership: RoomOperationId) -> &[OnboardingAcceptance] {
        self.acceptances.get(&membership).map_or(&[], Vec::as_slice)
    }

    /// The onboarding in force for a record signed at `at_ms` whose causal
    /// position holds what `holds` says: the newest version signed no later
    /// than `at_ms` plus the skew, or a newer one the record had seen
    /// (`holds`, read only for versions signed later than that), as a
    /// timeout's version in force is chosen: a record backdated under a
    /// version it had seen gains nothing.
    pub fn onboarding_for<E>(
        &self,
        at_ms: u64,
        mut holds: impl FnMut(RoomOperationId) -> Result<bool, E>,
    ) -> Result<Option<&OnboardingVersion>, E> {
        let bound = at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS);
        for version in self.onboardings.iter().rev() {
            if version.created_at_ms <= bound || holds(version.operation_id)? {
                return Ok(Some(version));
            }
        }
        Ok(None)
    }

    /// Whether the membership incarnation `membership`, begun at
    /// `joined_at_ms`, is held by the onboarding gate for a record signed at
    /// `at_ms` (Space onboarding), judged by signed time alone
    /// ([`Self::onboarding_pending_under`] with [`Self::onboarding_at`]): what
    /// a reaction, a vote, voice and app writes, and an honest composer read.
    #[must_use]
    pub fn onboarding_pending_at(
        &self,
        membership: RoomOperationId,
        joined_at_ms: u64,
        at_ms: u64,
    ) -> bool {
        self.onboarding_at(at_ms).is_some_and(|version| {
            self.onboarding_pending_under(version, membership, joined_at_ms, at_ms)
        })
    }

    /// Whether `version`, the onboarding in force for a record signed at
    /// `at_ms`, holds the membership incarnation `membership` begun at
    /// `joined_at_ms`: it is on and asks a membership of that age, and no
    /// acceptance of the incarnation signed no later than `at_ms` plus the
    /// skew names its required version or a later one. Exemptions (owner,
    /// `manage_space`) are the caller's. One look at the incarnation's
    /// acceptances.
    #[must_use]
    pub fn onboarding_pending_under(
        &self,
        version: &OnboardingVersion,
        membership: RoomOperationId,
        joined_at_ms: u64,
        at_ms: u64,
    ) -> bool {
        if !version.asks(joined_at_ms) {
            return false;
        }
        let bound = at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS);
        !self
            .onboarding_acceptances(membership)
            .iter()
            .take_while(|acceptance| acceptance.created_at_ms <= bound)
            .any(|acceptance| acceptance.accepted_version >= version.required_version)
    }

    /// Every effective timeout version of `account_id`, oldest first.
    #[must_use]
    pub fn timeouts_of(&self, account_id: AccountId) -> &[ModerationTimeout] {
        self.timeouts.get(&account_id).map_or(&[], Vec::as_slice)
    }

    /// Every account with an effective timeout version, with its latest one.
    pub fn latest_timeouts(&self) -> impl Iterator<Item = (AccountId, &ModerationTimeout)> + '_ {
        self.timeouts
            .iter()
            .filter_map(|(account_id, versions)| Some((*account_id, versions.last()?)))
    }

    /// When `account_id`'s timeout in force at `at_ms` ends -- the latest of
    /// its versions signed no later than `at_ms` plus the skew -- if it is
    /// timed out then: what a reaction, a vote, voice and app writes, and an
    /// honest composer read, by the action's signed time or the clock.
    #[must_use]
    pub fn timeout_until_at(&self, account_id: AccountId, at_ms: u64) -> Option<u64> {
        let bound = at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS);
        self.timeouts_of(account_id)
            .iter()
            .take_while(|timeout| timeout.created_at_ms <= bound)
            .last()
            .filter(|timeout| timeout.covers(at_ms))
            .map(|timeout| timeout.until_ms)
    }

    /// The timeout version covering `account_id`'s create signed at
    /// `created_at_ms`, if one does (see the module doc's "Timeouts"): the
    /// newest version signed no later than the create, or one the create's
    /// anchor holds (`anchor_holds`, read only for versions signed later than
    /// it), when it covers the create. No skew widens the start: a create
    /// signed before a timeout, from an anchor that does not hold it, was
    /// written before it and stays, so a timeout never hides past messages.
    pub fn timeout_covering<E>(
        &self,
        account_id: AccountId,
        created_at_ms: u64,
        mut anchor_holds: impl FnMut(RoomOperationId) -> Result<bool, E>,
    ) -> Result<Option<RoomOperationId>, E> {
        for timeout in self.timeouts_of(account_id).iter().rev() {
            if timeout.created_at_ms <= created_at_ms || anchor_holds(timeout.operation_id)? {
                return Ok(timeout
                    .covers(created_at_ms)
                    .then_some(timeout.operation_id));
            }
        }
        Ok(None)
    }

    /// The join guard in force for a record signed at `at_ms`: the latest
    /// version signed no later than `at_ms` plus the skew.
    #[must_use]
    pub fn join_guard_at(&self, at_ms: u64) -> Option<&JoinGuardVersion> {
        let bound = at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS);
        self.join_guards
            .iter()
            .take_while(|version| version.created_at_ms <= bound)
            .last()
    }

    /// The current join guard, the latest version.
    #[must_use]
    pub fn join_guard(&self) -> Option<&JoinGuardVersion> {
        self.join_guards.last()
    }

    /// Every account with an effective purge, with its purges, oldest
    /// first.
    pub fn purges(&self) -> impl Iterator<Item = (AccountId, &[ModerationPurge])> + '_ {
        self.purges
            .iter()
            .map(|(account_id, purges)| (*account_id, purges.as_slice()))
    }

    /// Every effective purge of `account_id`, oldest first.
    #[must_use]
    pub fn purges_of(&self, account_id: AccountId) -> &[ModerationPurge] {
        self.purges.get(&account_id).map_or(&[], Vec::as_slice)
    }

    /// Every effective prune of `channel_id`, oldest first.
    #[must_use]
    pub fn prunes_of(&self, channel_id: RoomChannelId) -> &[ModerationPrune] {
        self.prunes.get(&channel_id).map_or(&[], Vec::as_slice)
    }

    /// The first purge of `account_id` covering its create signed at
    /// `created_at_ms`, `anchor_holds` reading each purge as
    /// [`ModerationPurge::covers`] does.
    pub fn purge_covering<E>(
        &self,
        account_id: AccountId,
        created_at_ms: u64,
        mut anchor_holds: impl FnMut(RoomOperationId) -> Result<bool, E>,
    ) -> Result<Option<RoomOperationId>, E> {
        for purge in self.purges_of(account_id) {
            if created_at_ms < purge.since_ms {
                continue;
            }
            if purge.covers(created_at_ms, anchor_holds(purge.operation_id)?) {
                return Ok(Some(purge.operation_id));
            }
        }
        Ok(None)
    }

    /// The first prune of `channel_id` covering its create
    /// `create_operation_id` by `author` signed at `created_at_ms`.
    #[must_use]
    pub fn prune_covering(
        &self,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        author: AccountId,
        created_at_ms: u64,
    ) -> Option<RoomOperationId> {
        self.prunes_of(channel_id)
            .iter()
            .find(|prune| prune.covers(create_operation_id, author, created_at_ms))
            .map(|prune| prune.operation_id)
    }

    /// The latest cutoff of `channel_id`'s prunes: content signed before it
    /// is pruned but for the creates a prune keeps.
    #[must_use]
    pub fn prune_floor(&self, channel_id: RoomChannelId) -> Option<u64> {
        self.prunes_of(channel_id)
            .iter()
            .map(ModerationPrune::cutoff_ms)
            .max()
    }

    /// `channel_id`'s slow-mode interval in seconds in force for a create
    /// signed at `created_at_ms` (decision D4), 0 for off.
    #[must_use]
    pub fn slow_mode_seconds_at(&self, channel_id: RoomChannelId, created_at_ms: u64) -> u32 {
        self.slow_modes
            .get(&channel_id)
            .map_or(0, |settings| setting_at(settings, created_at_ms))
    }

    /// `channel_id`'s current slow-mode interval in seconds, 0 for off.
    #[must_use]
    pub fn slow_mode_seconds(&self, channel_id: RoomChannelId) -> u32 {
        self.slow_mode_seconds_at(channel_id, u64::MAX)
    }

    /// The new-member wait in minutes in force for a create signed at
    /// `created_at_ms` (decision D4), 0 for off.
    #[must_use]
    pub fn new_member_wait_minutes_at(&self, created_at_ms: u64) -> u32 {
        setting_at(&self.waits, created_at_ms)
    }

    /// The current new-member wait in minutes, 0 for off.
    #[must_use]
    pub fn new_member_wait_minutes(&self) -> u32 {
        self.new_member_wait_minutes_at(u64::MAX)
    }

    /// Effective pacing versions whose omission can make a signed anchor stale.
    pub fn pacing_versions(
        &self,
        channel: RoomChannelId,
    ) -> impl Iterator<Item = &ModerationSetting> {
        self.waits
            .iter()
            .chain(self.slow_modes.get(&channel).into_iter().flatten())
    }

    /// Values selected by the governance subject resolver at a signed position.
    #[must_use]
    pub fn pacing_values(&self, channel: RoomChannelId, records: &[RoomOperationId]) -> (u32, u32) {
        let value = |settings: &[ModerationSetting]| {
            settings
                .iter()
                .find(|version| records.contains(&version.operation_id))
                .map_or(0, |version| version.value)
        };
        (
            self.slow_modes
                .get(&channel)
                .map_or(0, |settings| value(settings)),
            value(&self.waits),
        )
    }

    /// Whether any slow mode or new-member wait was ever set: what the
    /// per-create reads of those two rules wait on.
    #[must_use]
    pub fn has_pacing_settings(&self) -> bool {
        !self.slow_modes.is_empty() || !self.waits.is_empty()
    }
}

/// The latest of `settings`, ascending by signed time, signed no later than
/// `created_at_ms` plus the skew (decision D4); 0 before the first.
fn setting_at(settings: &[ModerationSetting], created_at_ms: u64) -> u32 {
    let bound = created_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS);
    settings
        .iter()
        .take_while(|setting| setting.created_at_ms <= bound)
        .last()
        .map_or(0, |setting| setting.value)
}

/// Whether a create signed at `created_at_ms` is over the rate limit
/// (decision D3): `previous` are the signed times of its author's creates in
/// the channel before it, newest first, and the
/// [`SPACE_MESSAGE_RATE_LIMIT_CREATES`] newest all lie within
/// [`SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS`] before it.
#[must_use]
pub fn over_rate_limit(created_at_ms: u64, previous: &[u64]) -> bool {
    rate_limit_free_at(previous).is_some_and(|free_at| created_at_ms < free_at)
}

/// When a create of an author whose previous creates in the channel were
/// signed at `previous`, newest first, is no longer over the rate limit:
/// once the oldest of its last [`SPACE_MESSAGE_RATE_LIMIT_CREATES`] leaves
/// the window. `None` while it has fewer.
#[must_use]
pub fn rate_limit_free_at(previous: &[u64]) -> Option<u64> {
    previous
        .get(SPACE_MESSAGE_RATE_LIMIT_CREATES - 1)
        .map(|oldest| oldest.saturating_add(SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS))
}

/// When an author whose previous create in the channel was signed at
/// `previous` may create there again under a slow mode of `seconds`.
#[must_use]
pub fn slow_mode_free_at(previous: Option<u64>, seconds: u32) -> Option<u64> {
    if seconds == 0 {
        return None;
    }
    previous.map(|previous| previous.saturating_add(u64::from(seconds) * 1_000))
}

/// Whether a create signed at `created_at_ms` lies within a slow mode of
/// `seconds` after its author's previous create there, signed at
/// `previous`.
#[must_use]
pub fn within_slow_mode(created_at_ms: u64, previous: Option<u64>, seconds: u32) -> bool {
    slow_mode_free_at(previous, seconds).is_some_and(|free_at| created_at_ms < free_at)
}

/// Lane times (P-MODERATION-SCALE section 4): whether a create signed at
/// `created_at_ms` steps back from its lane predecessor, signed at
/// `previous_ms`, which gives it no effect. Only a step of at most
/// [`ALLOWED_CLOCK_SKEW_MS`] counts: a predecessor further ahead than that
/// was dated by a wrong clock (every reader holds such content from view
/// until its time), and a step back from it is the clock being corrected.
/// Judged on the two signed times alone, so every device judges the same.
#[must_use]
pub fn lane_time_backwards(created_at_ms: u64, previous_ms: u64) -> bool {
    created_at_ms < previous_ms
        && previous_ms <= created_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)
}

/// The time an honest device signs its next lane operation at, at `now_ms`,
/// when its lane predecessor was signed at `previous_ms`: never earlier than
/// the predecessor while it lies within [`ALLOWED_CLOCK_SKEW_MS`] of now, so
/// a clock that steps back a little never costs a message, and `now_ms`
/// once the predecessor is further ahead (a clock that was far ahead and was
/// corrected), which [`lane_time_backwards`] accepts. The floor cannot be
/// capped below the skew (as `hub_core::message_clock::author_stamp` caps a
/// DM's): a stamp under its predecessor by less than the skew has no effect.
#[must_use]
pub fn lane_stamp(now_ms: u64, previous_ms: Option<u64>) -> u64 {
    match previous_ms {
        Some(previous) if previous <= now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS) => {
            now_ms.max(previous)
        }
        _ => now_ms,
    }
}

/// When a member who joined at `joined_at_ms` may first create under a
/// new-member wait of `minutes`.
#[must_use]
pub fn new_member_wait_free_at(joined_at_ms: u64, minutes: u32) -> Option<u64> {
    (minutes > 0).then(|| joined_at_ms.saturating_add(u64::from(minutes) * 60_000))
}

/// Whether a create signed at `created_at_ms` lies within a new-member wait
/// of `minutes` after its author joined at `joined_at_ms`.
#[must_use]
pub fn within_new_member_wait(created_at_ms: u64, joined_at_ms: u64, minutes: u32) -> bool {
    new_member_wait_free_at(joined_at_ms, minutes).is_some_and(|free_at| created_at_ms < free_at)
}

/// 6e E3: how long a newcomer stays on probation after its join, in a Space
/// with a new-member wait in force: no links, attachments or more than
/// [`NEWCOMER_MENTIONS`] mentions in its messages, and no friend requests
/// to members who are not friends. Not a verdict: content is encrypted, so
/// the honest composer refuses what probation forbids and every reader
/// shows a newcomer's message accordingly.
pub const NEWCOMER_PROBATION_MS: u64 = 24 * 60 * 60 * 1_000;
/// 6e E3: the most mentions a message of a newcomer on probation carries.
pub const NEWCOMER_MENTIONS: usize = 3;

/// Whether `at_ms` lies within the probation of a member who joined at
/// `joined_at_ms`, while a new-member wait of `wait_minutes` is in force:
/// a Space without the wait keeps no probation.
#[must_use]
pub fn within_newcomer_probation(at_ms: u64, joined_at_ms: u64, wait_minutes: u32) -> bool {
    wait_minutes > 0 && at_ms < joined_at_ms.saturating_add(NEWCOMER_PROBATION_MS)
}

#[cfg(test)]
#[path = "content_moderation_tests.rs"]
mod tests;
