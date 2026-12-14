//! Moderation pack (2026-11-27): a member's timeout and the Space's join
//! guard (lockdown and join rate), as an honest client authors and keeps
//! them. Mass kick and ban live with the other denials (`super::denial`).
//!
//! **Timeout.** [`ScopedRoomUseCases::time_out_member`] authors one
//! `MEMBER_TIMED_OUT` naming its subject and when it ends; lifting early is
//! one more record ending at 0. Every device judges what the subject signs by
//! the version in force (`hub_room::content_moderation`): its messages, thread
//! replies included, have no effect while it lasts, nor have its thread
//! records (judged by governance at their signed time), and its reactions,
//! poll votes, voice, streams, soundboard plays and app writes are refused by
//! [`timed_out_until`]. It keeps
//! its membership, roles and reading. An honest client refuses its own sends
//! (`ScopedSendPace::TimedOut`) and shows the composer banner from it.
//!
//! **Join guard.** [`ScopedRoomUseCases::set_join_guard`] authors one
//! `SPACE_JOIN_GUARD_SET` (`manage_space`). While `lockdown` is on no join
//! has effect, and turning it on raises the Space's invite generation, so a
//! join through an invite or join link minted before it has none afterwards
//! either, judged by signed times on every device; moderators mint new links.
//! A link or approval device refuses joins before minting an invite, and a
//! manager's device refuses to invite ([`ScopedRoomError::SpaceLockedDown`]). The join rate sends link
//! joins past `max_joins` in the last `per_minutes` minutes -- counted from
//! the members' signed join times, so every link device agrees -- to the
//! approval book instead of admitting them ([`join_rate_exceeded`]).

use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId},
    limits::{JOIN_RATE_MAX_MINUTES, MEMBER_TIMEOUT_MAX_MS},
    room_moderation_controls::{RoomMemberTimedOutAction, RoomSpaceJoinGuardSetAction},
    room_permissions::RoomPermissions,
    room_scoped_control::RoomScopedControlAction,
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{GovernanceState, ScopedRejectReason};

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, governance, projection};
use crate::StateInvalidationScope;

/// The Space's join guard as a settings screen shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScopedJoinGuard {
    pub lockdown: bool,
    /// Link joins admitted at once per window; 0 for no rate.
    pub max_joins: u32,
    pub per_minutes: u32,
}

/// When `account_id`'s timeout in force at `at_ms` ends, if it is timed out
/// then: what a reaction, a vote, voice and app writes are refused by, read
/// at their signed time or this device's clock. Space onboarding: a member
/// the onboarding gate holds at `at_ms` (`GovernanceState::onboarding_pending`)
/// is refused the same way until it accepts, which reads as `u64::MAX`.
#[must_use]
pub(crate) fn timed_out_until(
    state: &GovernanceState,
    account_id: AccountId,
    at_ms: u64,
) -> Option<u64> {
    state
        .moderation()
        .timeout_until_at(account_id, at_ms)
        .or_else(|| {
            state
                .onboarding_pending(account_id, at_ms)
                .then_some(u64::MAX)
        })
}

/// Whether `account_id` speaks in `channel_id` now: voice standing Speak,
/// and not in timeout by this device's clock. What voice links and an app
/// room's live session read for the local account and each peer.
#[must_use]
pub(crate) fn speaks_now(
    state: &GovernanceState,
    account_id: AccountId,
    channel_id: hub_core::ids::RoomChannelId,
) -> bool {
    state.voice_standing(account_id, channel_id) == Some(hub_room::ScopedVoiceStanding::Speak)
        && timed_out_until(
            state,
            account_id,
            hub_core::time::unix_now_ms().unwrap_or_default(),
        )
        .is_none()
}

/// Whether `account_id` may stream in `channel_id` now -- screen, camera and
/// screen audio: its stream standing, and not in timeout by this device's
/// clock, as [`speaks_now`] reads voice. What voice links, the participant
/// list, a group's summary and its call read for the local account and each
/// peer.
#[must_use]
pub(crate) fn streams_now(
    state: &GovernanceState,
    account_id: AccountId,
    channel_id: hub_core::ids::RoomChannelId,
) -> bool {
    state.stream_standing(account_id, channel_id)
        && timed_out_until(
            state,
            account_id,
            hub_core::time::unix_now_ms().unwrap_or_default(),
        )
        .is_none()
}

/// The invite generation a new invite or join link is minted under: the
/// latest join guard's, absent for 0.
#[must_use]
pub(crate) fn invite_generation(state: &GovernanceState) -> Option<u32> {
    state
        .moderation()
        .join_guard()
        .map(|guard| guard.invite_generation)
        .filter(|generation| *generation > 0)
}

/// Whether the Space is in lockdown now, by the latest join guard.
#[must_use]
pub(crate) fn locked_down(state: &GovernanceState) -> bool {
    state
        .moderation()
        .join_guard()
        .is_some_and(|guard| guard.lockdown)
}

/// Whether one more link join at `now_ms` would pass the Space's join rate:
/// `max_joins` members or more joined -- by their signed join times -- in
/// the last `per_minutes` minutes. Such a join waits for approval.
#[must_use]
pub(crate) fn join_rate_exceeded(state: &GovernanceState, now_ms: u64) -> bool {
    let Some(guard) = state.moderation().join_guard() else {
        return false;
    };
    if guard.max_joins == 0 {
        return false;
    }
    let since = now_ms.saturating_sub(u64::from(guard.per_minutes) * 60_000);
    state.joins_since(since, guard.max_joins as usize) >= guard.max_joins as usize
}

impl ScopedRoomUseCases {
    /// Puts `subject_account_id` in timeout for `duration_ms` from `now_ms`,
    /// or lifts its timeout with `None` (`MEMBER_TIMED_OUT`). Needs
    /// `moderate_members`; the subject must be another current member, never
    /// the owner, and an Admin only by the owner. A duration past a week is
    /// refused ([`ScopedRoomError::Limit`]). Returns the record's id.
    pub fn time_out_member(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        duration_ms: Option<u64>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let until_ms = match duration_ms {
            None => 0,
            Some(duration) if duration == 0 || duration > MEMBER_TIMEOUT_MAX_MS => {
                return Err(ScopedRoomError::Limit(
                    hub_core::bounded::LimitError::Items {
                        actual: usize::try_from(duration).unwrap_or(usize::MAX),
                        limit: usize::try_from(MEMBER_TIMEOUT_MAX_MS).unwrap_or(usize::MAX),
                    },
                ));
            }
            Some(duration) => now_ms.saturating_add(duration),
        };
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        if !state
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MODERATE_MEMBERS))
        {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::TimeoutPermissionDenied,
            ));
        }
        if subject_account_id == account_id || state.owner_account_id() == Some(subject_account_id)
        {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::OwnerCannotBeTimedOut,
            ));
        }
        if !state.is_member(subject_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: subject_account_id,
            });
        }
        if state.owner_account_id() != Some(account_id) && state.is_admin(subject_account_id) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::PrivilegedSubject,
            ));
        }
        let action = RoomMemberTimedOutAction {
            version: WireVersion::new(),
            subject_account_id,
            until_ms,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::member_timed_out(&action)?;
        // The subject's messages show or hide in every channel, and its
        // badge in the member list.
        let invalidations = every_channel(self, room_id)?;
        self.author_space_setting(device, room_id, &control, invalidations, now_ms)
    }

    /// When `account_id`'s timeout in `room_id` ends, if it is in timeout
    /// at `now_ms`: what the member list's badge shows.
    #[cfg(test)]
    pub fn member_timed_out_until(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        now_ms: u64,
    ) -> Result<Option<u64>, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        Ok(timed_out_until(&state, account_id, now_ms))
    }

    /// Every member of `room_id` in timeout at `now_ms`, with when it ends.
    pub fn timed_out_members(
        &self,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<Vec<(AccountId, u64)>, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        Ok(state
            .moderation()
            .latest_timeouts()
            .filter_map(|(account_id, _)| {
                timed_out_until(&state, account_id, now_ms).map(|until| (account_id, until))
            })
            .filter(|(account_id, _)| state.is_member(*account_id))
            .collect())
    }

    /// Sets `room_id`'s join guard (`SPACE_JOIN_GUARD_SET`): the lockdown,
    /// and `max_joins` link joins per `per_minutes` minutes, both 0 for no
    /// rate. Needs `manage_space`; a window past a day or a rate naming one
    /// number without the other is refused. Returns the record's id.
    pub fn set_join_guard(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        guard: ScopedJoinGuard,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        if guard.per_minutes > JOIN_RATE_MAX_MINUTES {
            return Err(ScopedRoomError::Limit(
                hub_core::bounded::LimitError::Items {
                    actual: guard.per_minutes as usize,
                    limit: JOIN_RATE_MAX_MINUTES as usize,
                },
            ));
        }
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        // Turning the lockdown on raises the invite generation, so every
        // invite and link out before it stays dead after it.
        let current = state.moderation().join_guard().copied();
        let generation = current.map_or(0, |current| current.invite_generation);
        let raised = guard.lockdown && !current.is_some_and(|current| current.lockdown);
        let action = RoomSpaceJoinGuardSetAction {
            version: WireVersion::new(),
            lockdown: guard.lockdown,
            max_joins: guard.max_joins,
            per_minutes: guard.per_minutes,
            invite_generation: generation.saturating_add(u32::from(raised)),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_join_guard_set(&action)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        if !state
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_SPACE))
        {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::JoinGuardPermissionDenied,
            ));
        }
        let invalidations = vec![
            StateInvalidationScope::Space { room_id },
            StateInvalidationScope::SpaceModeration { room_id },
        ];
        self.author_space_setting(device, room_id, &control, invalidations, now_ms)
    }

    /// `room_id`'s current join guard; the default when none was set.
    pub fn join_guard(&self, room_id: RoomId) -> Result<ScopedJoinGuard, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        Ok(state
            .moderation()
            .join_guard()
            .map_or_else(ScopedJoinGuard::default, |guard| ScopedJoinGuard {
                lockdown: guard.lockdown,
                max_joins: guard.max_joins,
                per_minutes: guard.per_minutes,
            }))
    }

    /// Refuses a join with [`ScopedRoomError::SpaceLockedDown`] while the
    /// Space is in lockdown: what every invite, link join and approval path
    /// asks before it mints an invite.
    pub(super) fn refuse_locked_down(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
    ) -> Result<(), ScopedRoomError> {
        if locked_down(state) {
            return Err(ScopedRoomError::SpaceLockedDown { room_id });
        }
        Ok(())
    }
}

/// The Space's own scope and every channel's: what a timeout changes.
fn every_channel(
    rooms: &ScopedRoomUseCases,
    room_id: RoomId,
) -> Result<Vec<StateInvalidationScope>, ScopedRoomError> {
    let mut invalidations = vec![
        StateInvalidationScope::Space { room_id },
        StateInvalidationScope::SpaceModeration { room_id },
    ];
    invalidations.extend(
        projection::known_channel_ids(&rooms.app, room_id)?
            .into_iter()
            .map(|channel_id| StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            }),
    );
    Ok(invalidations)
}
