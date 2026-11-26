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
//!   its `before_ms`, but the pinned creates it keeps.
//! - **Slow mode** (`CHANNEL_SLOW_MODE_SET`, decisions D4 and D5): a create
//!   whose author's previous create in the channel lies within the interval
//!   selected at its signed causal position; holders of
//!   `delete_others_messages` or `moderate_messages` are exempt.
//! - **New-member wait** (`NEW_MEMBER_WAIT_SET`, decision D7): a create
//!   signed less than the wait in force after its incarnation's join -- the
//!   later of its invite's and its acceptance's signed times.
//! - **Rate limit** (decision D3): a create whose author's previous
//!   [`SPACE_MESSAGE_RATE_LIMIT_CREATES`] creates in the channel, merged
//!   across its devices in signed-time order, all lie within
//!   [`SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS`] before it.
//! - **Lane times**: a create signed earlier than its predecessor in its
//!   lane chain.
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
}

impl ModerationPrune {
    /// Whether it covers the create `create_operation_id`, signed at
    /// `created_at_ms`, of its channel: one signed before both its cutoff and the prune itself,
    /// so a prune never hides content created after it.
    #[must_use]
    pub fn covers(&self, create_operation_id: RoomOperationId, created_at_ms: u64) -> bool {
        created_at_ms < self.cutoff_ms() && self.kept.binary_search(&create_operation_id).is_err()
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
        moderation
    }

    /// Whether the Space holds no moderation record with effect.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.purges.is_empty()
            && self.prunes.is_empty()
            && self.slow_modes.is_empty()
            && self.waits.is_empty()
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
    /// `create_operation_id` signed at `created_at_ms`.
    #[must_use]
    pub fn prune_covering(
        &self,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        created_at_ms: u64,
    ) -> Option<RoomOperationId> {
        self.prunes_of(channel_id)
            .iter()
            .find(|prune| prune.covers(create_operation_id, created_at_ms))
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
