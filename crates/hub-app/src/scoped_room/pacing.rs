//! Slow mode, the new-member posting wait and the per-author rate limit as
//! an honest client keeps them (P-MODERATION-SCALE sections 4 to 6).
//!
//! Every device judges a message create by the same rules
//! (`hub_room::content_moderation`, read in `index`'s moderation module): one
//! over the rate limit, inside a channel's slow-mode interval or inside the
//! new-member wait has no effect and shows nowhere. An honest client never
//! sends such a message: [`ScopedRoomUseCases::refuse_paced_send`] refuses it
//! before anything is signed ([`ScopedRoomError::SendPaced`]), and
//! [`ScopedRoomUseCases::send_pacing`] tells a composer how long to wait. It
//! also signs each lane operation no earlier than the one before it while
//! that one is within the allowed skew of its clock
//! ([`ScopedRoomUseCases::lane_time`]), so a clock that steps back never costs
//! a message, and one signed by a clock far ahead never holds later ones.
//!
//! Slow mode is a channel setting (`CHANNEL_SLOW_MODE_SET`, in the channel's
//! own scope, `manage_channels`); the wait a Space setting
//! (`NEW_MEMBER_WAIT_SET`, `manage_space`). Holders of
//! `delete_others_messages` or `moderate_messages`, the owner among them, are
//! exempt from all three (decision D5).

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    limits::SPACE_MESSAGE_RATE_LIMIT_CREATES,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        RoomChannelSlowModeSetAction, RoomNewMemberWaitSetAction, RoomScopedControlAction,
    },
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{
    GovernanceState, ScopedRejectReason, new_member_wait_free_at, rate_limit_free_at,
    slow_mode_free_at,
};

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, governance, index, projection};
use crate::StateInvalidationScope;

#[cfg(test)]
thread_local! {
    /// Test-only: this thread's sends skip the honest refusal, as a modified
    /// client's would, so a test can show what every reader makes of them.
    pub(super) static MODIFIED_CLIENT: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Which rule a message waits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedSendPace {
    /// The per-author rate limit: "You are sending messages too fast".
    TooFast,
    SlowMode,
    NewMemberWait,
    /// Moderation pack: the account is in timeout ("You're in timeout
    /// until ..."); no exemption lifts it.
    TimedOut,
    /// Space onboarding: the account has not finished the Space's
    /// onboarding; it posts once it accepts.
    OnboardingPending,
}

/// How long the local account's next message in a channel waits, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSendWait {
    pub pace: ScopedSendPace,
    pub until_ms: u64,
}

/// What a composer shows of a channel's pacing for the local account: the
/// channel's slow-mode interval, the Space's new-member wait, whether the
/// account is exempt from both, and the wait its next message has now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSendPacing {
    pub slow_mode_seconds: u32,
    pub new_member_wait_minutes: u32,
    pub exempt: bool,
    pub wait: Option<ScopedSendWait>,
    /// #56: when the local account's newcomer probation ends, while it is on
    /// it (`super::probation`).
    pub newcomer_until_ms: Option<u64>,
}

impl ScopedRoomUseCases {
    /// `channel_id`'s pacing for the local account now (see the module
    /// doc). Requires membership ([`ScopedRoomError::NotSpaceMember`]).
    pub fn send_pacing(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<ScopedSendPacing, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let now_ms = self.app.scoped_room_runtime.word_filters().now_ms()?;
        let moderation = state.moderation();
        let wait = match state.channel_lane_basis(channel_id, account_id) {
            Some(_) => {
                let membership =
                    authoring::writing_membership(&state, room_id, channel_id, account_id)?;
                self.send_wait(&state, channel_id, account_id, membership, now_ms)?
            }
            None => None,
        };
        Ok(ScopedSendPacing {
            slow_mode_seconds: moderation.slow_mode_seconds(channel_id),
            new_member_wait_minutes: moderation.new_member_wait_minutes(),
            exempt: index::pacing_exempt(&state, account_id),
            wait,
            newcomer_until_ms: super::member_profiles::newcomer_until(&state, account_id, now_ms),
        })
    }

    /// Sets `channel_id`'s slow mode to `seconds` between one member's
    /// messages, 0 for off (`CHANNEL_SLOW_MODE_SET`): refused past
    /// [`hub_core::limits::CHANNEL_SLOW_MODE_MAX_SECONDS`]
    /// ([`ScopedRoomError::Limit`])
    /// and as the channel's other settings are, needing `manage_channels`
    /// and access to it. Returns the setting's own operation id.
    pub fn set_channel_slow_mode(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        seconds: u32,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        if seconds > hub_core::limits::CHANNEL_SLOW_MODE_MAX_SECONDS {
            return Err(ScopedRoomError::Limit(
                hub_core::bounded::LimitError::Items {
                    actual: seconds as usize,
                    limit: hub_core::limits::CHANNEL_SLOW_MODE_MAX_SECONDS as usize,
                },
            ));
        }
        let action = RoomChannelSlowModeSetAction {
            version: WireVersion::new(),
            seconds,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_slow_mode_set(&action)?;
        self.author_channel_setting(
            device,
            room_id,
            channel_id,
            &control,
            ScopedRejectReason::SlowModePermissionDenied,
            vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
            ],
            now_ms,
        )
    }

    /// Sets the Space's new-member posting wait to `minutes`, 0 for off
    /// (`NEW_MEMBER_WAIT_SET`): refused past
    /// [`hub_core::limits::NEW_MEMBER_WAIT_MAX_MINUTES`]
    /// ([`ScopedRoomError::Limit`]), and without `manage_space`
    /// ([`ScopedRoomError::Rejected`] with `NewMemberWaitPermissionDenied`).
    /// Returns the setting's own operation id.
    pub fn set_new_member_wait(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        minutes: u32,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        if minutes > hub_core::limits::NEW_MEMBER_WAIT_MAX_MINUTES {
            return Err(ScopedRoomError::Limit(
                hub_core::bounded::LimitError::Items {
                    actual: minutes as usize,
                    limit: hub_core::limits::NEW_MEMBER_WAIT_MAX_MINUTES as usize,
                },
            ));
        }
        let action = RoomNewMemberWaitSetAction {
            version: WireVersion::new(),
            minutes,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::new_member_wait_set(&action)?;
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_SPACE))
        {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::NewMemberWaitPermissionDenied,
            ));
        }
        // The wait shows in every channel's composer.
        let mut invalidations = vec![StateInvalidationScope::Space { room_id }];
        invalidations.extend(
            projection::known_channel_ids(&self.app, room_id)?
                .into_iter()
                .map(|channel_id| StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                }),
        );
        self.author_space_setting(device, room_id, &control, invalidations, now_ms)
    }

    /// The honest sender's refusal (see the module doc): a message create
    /// by `account_id` under its incarnation `membership` in `channel_id`,
    /// about to be signed at `now_ms`, is refused with
    /// [`ScopedRoomError::SendPaced`] when a rule would leave it without
    /// effect.
    pub(super) fn refuse_paced_send(
        &self,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        account_id: AccountId,
        membership: RoomOperationId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        #[cfg(test)]
        if MODIFIED_CLIENT.with(std::cell::Cell::get)
            || self.app.scoped_room_runtime.index_knobs().paces_freely()
        {
            return Ok(());
        }
        #[cfg(feature = "swarm-hooks")]
        if crate::swarm_hooks::skips(crate::swarm_hooks::SKIP_PACING) {
            return Ok(());
        }
        match self.send_wait(state, channel_id, account_id, membership, now_ms)? {
            Some(wait) => Err(ScopedRoomError::SendPaced {
                room_id: state.room_id(),
                channel_id,
                pace: wait.pace,
                retry_at_ms: wait.until_ms,
            }),
            None => Ok(()),
        }
    }

    /// Space flood #1: the honest editor's refusal, as [`Self::refuse_paced_send`]
    /// is the sender's: an edit by `account_id` in `channel_id`, about to be
    /// signed at `now_ms`, is refused with [`ScopedRoomError::SendPaced`]
    /// (`TooFast`) while its previous edits there are at the rate limit,
    /// unless it is exempt; and while it is in timeout.
    pub(super) fn refuse_paced_edit(
        &self,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        account_id: AccountId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        #[cfg(test)]
        if MODIFIED_CLIENT.with(std::cell::Cell::get)
            || self.app.scoped_room_runtime.index_knobs().paces_freely()
        {
            return Ok(());
        }
        #[cfg(feature = "swarm-hooks")]
        if crate::swarm_hooks::skips(crate::swarm_hooks::SKIP_PACING) {
            return Ok(());
        }
        let room_id = state.room_id();
        if state.onboarding_pending(account_id, now_ms) {
            return Err(ScopedRoomError::SendPaced {
                room_id,
                channel_id,
                pace: ScopedSendPace::OnboardingPending,
                retry_at_ms: u64::MAX,
            });
        }
        if let Some(until_ms) = state.moderation().timeout_until_at(account_id, now_ms) {
            return Err(ScopedRoomError::SendPaced {
                room_id,
                channel_id,
                pace: ScopedSendPace::TimedOut,
                retry_at_ms: until_ms,
            });
        }
        if index::pacing_exempt(state, account_id) {
            return Ok(());
        }
        let topic = index::channel_topic(room_id, channel_id)?;
        let previous = index::author_edits_since(
            self.app.store(),
            topic,
            account_id,
            0,
            SPACE_MESSAGE_RATE_LIMIT_CREATES,
        )?;
        match rate_limit_free_at(&previous) {
            Some(retry_at_ms) if now_ms < retry_at_ms => Err(ScopedRoomError::SendPaced {
                room_id,
                channel_id,
                pace: ScopedSendPace::TooFast,
                retry_at_ms,
            }),
            _ => Ok(()),
        }
    }

    /// When `account_id`'s next create in `channel_id` under `membership`,
    /// signed at `now_ms`, would have effect again, if it would have none
    /// now: the latest of the rules it waits on.
    fn send_wait(
        &self,
        state: &GovernanceState,
        channel_id: RoomChannelId,
        account_id: AccountId,
        membership: RoomOperationId,
        now_ms: u64,
    ) -> Result<Option<ScopedSendWait>, ScopedRoomError> {
        // Space onboarding: a member the gate holds posts nothing until it
        // accepts.
        if state.onboarding_pending(account_id, now_ms) {
            return Ok(Some(ScopedSendWait {
                pace: ScopedSendPace::OnboardingPending,
                until_ms: u64::MAX,
            }));
        }
        // Moderation pack: a timeout binds moderators too, and outlasts
        // every pacing wait.
        if let Some(until_ms) = state.moderation().timeout_until_at(account_id, now_ms) {
            return Ok(Some(ScopedSendWait {
                pace: ScopedSendPace::TimedOut,
                until_ms,
            }));
        }
        if index::pacing_exempt(state, account_id) {
            return Ok(None);
        }
        let moderation = state.moderation();
        let topic = index::channel_topic(state.room_id(), channel_id)?;
        let previous = index::author_creates_before(
            self.app.store(),
            topic,
            account_id,
            None,
            0,
            SPACE_MESSAGE_RATE_LIMIT_CREATES,
        )?;
        let waits = [
            (ScopedSendPace::TooFast, rate_limit_free_at(&previous)),
            (
                ScopedSendPace::SlowMode,
                slow_mode_free_at(
                    previous.first().copied(),
                    moderation.slow_mode_seconds_at(channel_id, now_ms),
                ),
            ),
            (
                ScopedSendPace::NewMemberWait,
                state.joined_at(membership).and_then(|joined_at_ms| {
                    new_member_wait_free_at(
                        joined_at_ms,
                        moderation.new_member_wait_minutes_at(now_ms),
                    )
                }),
            ),
        ];
        Ok(waits
            .into_iter()
            .filter_map(|(pace, until)| {
                until
                    .filter(|until_ms| *until_ms > now_ms)
                    .map(|until_ms| ScopedSendWait { pace, until_ms })
            })
            .max_by_key(|wait| wait.until_ms))
    }

    /// The time an honest device signs its next operation in the writer
    /// lane `writer` at, read at `now_ms` ([`hub_room::lane_stamp`]): never
    /// earlier than the lane's latest operation it signed while that lies
    /// within the allowed skew of now, so a clock that steps back never
    /// leaves a message without effect (see the module doc), and now once
    /// it lies further ahead, so one operation signed by a clock far ahead
    /// never drags every later one to its date. An exempt account's times
    /// are not judged, so they stand as read.
    pub(super) fn lane_time(
        &self,
        state: &GovernanceState,
        writer: RoomScopeIdBody,
        account_id: AccountId,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> Result<u64, ScopedRoomError> {
        if index::pacing_exempt(state, account_id) {
            return Ok(now_ms);
        }
        // A modified client signs whatever time it likes, an earlier one
        // than its lane predecessor's included (AS-7, OR-4).
        #[cfg(test)]
        if MODIFIED_CLIENT.with(std::cell::Cell::get)
            || self.app.scoped_room_runtime.index_knobs().paces_freely()
        {
            return Ok(now_ms);
        }
        let (_, previous) = authoring::next_author_step(
            self.app.store(),
            writer,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let Some(previous) = previous else {
            return Ok(now_ms);
        };
        let previous_at = index::content_created_at(&self.app, writer.room_id, previous)?;
        Ok(hub_room::lane_stamp(now_ms, previous_at))
    }
}
