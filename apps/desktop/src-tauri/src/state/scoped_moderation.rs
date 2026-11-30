//! Scoped-room desktop commands' state methods for kick, ban, unban and
//! leave, and the local account's standing to use them (ADR 0055 plan slice
//! S36a): beside `scoped_spaces.rs`/`scoped_space_settings.rs` rather than
//! folded into either. Reuses their id parsers, their
//! `ScopedRoomError`/`ScopedProjectionError` mapping and
//! [`ScopedOperationResponse`] -- each write answers only the operation id it
//! authored -- and adds no mapping of its own: `scoped_room_error_kind`
//! already buckets every refusal these use cases raise. One the Space's rules
//! decide (no `kick`, `ban` or `unban` bit, the owner as subject, a second
//! ban) is `scoped_rejected`, an unban with no ban to lift is
//! `scoped_not_found`, and a subject or local account that is no member is
//! `scoped_not_member`.
//!
//! Every write keeps `scoped_spaces.rs`'s own order -- ids parsed first, the
//! device unlocked with no lock held, the binding checked under
//! `self.operations` -- and reads the clock only after that, under the lock
//! its commit runs under, so a write that waited for the lock never carries a
//! time from before the writes that ran while it waited.
//!
//! P-MODERATION-SCALE adds a member's purge (alone, or in a ban's batch), a
//! prune of old content, slow mode, the new-member wait, the dry runs that
//! count what a purge or prune deletes here, and a composer's pacing. A
//! purge window is `"hour"`, `"day"`, `"week"` or `"all"`.

use hub_app::{
    ScopedJoinGuard, ScopedMassDenial, ScopedMassDenialReport, ScopedMassSkip, ScopedPrunePreview,
    ScopedPurgePreview, ScopedPurgeWindow, ScopedRoomError, ScopedSendPace, ScopedSendPacing,
    ScopedSpaceBan, ScopedSpaceModeration,
};
use hub_core::ids::{RoomChannelId, RoomOperationId};
use hub_crypto::DeviceKeyBundle;
use serde::Serialize;

use crate::latency_trace::CommandTrace;

use super::scoped_roles::{ScopedOperationsResponse, scoped_operations_response};
use super::scoped_space_settings::ScopedOperationResponse;
use super::scoped_spaces::{
    map_scoped_projection_error, map_scoped_room_error, parse_scoped_account_id,
    parse_scoped_channel_id, parse_scoped_room_id, scoped_invalid_input, scoped_stale_binding,
};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

// -- Response DTOs --

/// Mirrors [`ScopedSpaceModeration`]. The bans are read on their own
/// (`scoped_space_bans`, #93), never with the member list.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSpaceModerationResponse {
    can_kick: bool,
    can_ban: bool,
    can_unban: bool,
    can_leave: bool,
    can_purge: bool,
    can_prune: bool,
    can_set_new_member_wait: bool,
    new_member_wait_minutes: u32,
    /// Moderation pack: `moderate_members` and `manage_space`.
    can_time_out: bool,
    can_set_join_guard: bool,
    /// The join guard: lockdown, and link joins per window (0 for none).
    lockdown: bool,
    join_max_joins: u32,
    join_per_minutes: u32,
    /// Every member in timeout now, with when it ends.
    timed_out: Vec<ScopedTimedOutDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedTimedOutDto {
    account_id: String,
    until_ms: u64,
}

/// Moderation pack: what a mass kick or ban did. `skipped[].reason` is
/// `"notAllowed"`, `"privileged"`, `"notMember"` or `"alreadyBanned"`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedMassDenialResponse {
    denied: Vec<String>,
    skipped: Vec<ScopedMassSkipDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedMassSkipDto {
    account_id: String,
    reason: &'static str,
}

/// Moderation pack: the members the raid shortcut names.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedRecentJoinsResponse {
    account_ids: Vec<String>,
}

const fn mass_skip_name(skip: ScopedMassSkip) -> &'static str {
    match skip {
        ScopedMassSkip::NotAllowed => "notAllowed",
        ScopedMassSkip::Privileged => "privileged",
        ScopedMassSkip::NotMember => "notMember",
        ScopedMassSkip::AlreadyBanned => "alreadyBanned",
    }
}

fn mass_denial_response(report: ScopedMassDenialReport) -> ScopedMassDenialResponse {
    ScopedMassDenialResponse {
        denied: report
            .denied
            .iter()
            .map(|account| encode_id(account.as_bytes()))
            .collect(),
        skipped: report
            .skipped
            .iter()
            .map(|(account, skip)| ScopedMassSkipDto {
                account_id: encode_id(account.as_bytes()),
                reason: mass_skip_name(*skip),
            })
            .collect(),
    }
}

/// The longest timeout the desktop asks for, as the core allows.
const TIMEOUT_DURATIONS_MS: [u64; 6] = [
    60_000,
    5 * 60_000,
    10 * 60_000,
    60 * 60_000,
    24 * 60 * 60_000,
    7 * 24 * 60 * 60_000,
];

/// #93: the Space's bans for the bans page of Space settings.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSpaceBansResponse {
    bans: Vec<ScopedSpaceBanDto>,
}

/// Mirrors [`ScopedPurgePreview`]: at least `messages`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedPurgePreviewResponse {
    messages: u64,
    capped: bool,
}

/// Mirrors [`ScopedPrunePreview`]: at least `messages` and `attachments`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedPrunePreviewResponse {
    messages: u64,
    attachments: u64,
    oldest_at_ms: Option<u64>,
    capped: bool,
}

/// Mirrors [`ScopedSendPacing`]; `wait.pace` is `"tooFast"`, `"slowMode"`
/// or `"newMemberWait"`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSendPacingResponse {
    slow_mode_seconds: u32,
    new_member_wait_minutes: u32,
    exempt: bool,
    wait: Option<ScopedSendWaitDto>,
    newcomer_until_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedSendWaitDto {
    pace: &'static str,
    until_ms: u64,
}

pub(super) const fn scoped_send_pace_name(pace: ScopedSendPace) -> &'static str {
    match pace {
        ScopedSendPace::TooFast => "tooFast",
        ScopedSendPace::SlowMode => "slowMode",
        ScopedSendPace::NewMemberWait => "newMemberWait",
        ScopedSendPace::TimedOut => "timedOut",
        ScopedSendPace::OnboardingPending => "onboardingPending",
    }
}

fn scoped_send_pacing_response(pacing: ScopedSendPacing) -> ScopedSendPacingResponse {
    ScopedSendPacingResponse {
        slow_mode_seconds: pacing.slow_mode_seconds,
        new_member_wait_minutes: pacing.new_member_wait_minutes,
        exempt: pacing.exempt,
        wait: pacing.wait.map(|wait| ScopedSendWaitDto {
            pace: scoped_send_pace_name(wait.pace),
            until_ms: wait.until_ms,
        }),
        newcomer_until_ms: pacing.newcomer_until_ms,
    }
}

/// A purge window's wire name.
fn parse_purge_window(value: &str) -> Result<ScopedPurgeWindow, DesktopStateError> {
    match value {
        "hour" => Ok(ScopedPurgeWindow::LastHour),
        "day" => Ok(ScopedPurgeWindow::LastDay),
        "week" => Ok(ScopedPurgeWindow::LastWeek),
        "all" => Ok(ScopedPurgeWindow::All),
        _ => Err(scoped_invalid_input()),
    }
}

/// Every channel id of `channel_ids`, `None` for every channel.
fn parse_channel_ids(
    channel_ids: Option<Vec<String>>,
) -> Result<Option<Vec<RoomChannelId>>, DesktopStateError> {
    channel_ids
        .map(|ids| ids.iter().map(|id| parse_scoped_channel_id(id)).collect())
        .transpose()
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedSpaceBanDto {
    account_id: String,
    ban_operation_ids: Vec<String>,
    banned_at_ms: Option<u64>,
    banned_by_account_id: Option<String>,
}

fn scoped_space_ban_dto(ban: ScopedSpaceBan) -> ScopedSpaceBanDto {
    ScopedSpaceBanDto {
        account_id: encode_id(ban.account_id.as_bytes()),
        ban_operation_ids: ban
            .ban_operation_ids
            .iter()
            .map(|id| encode_id(id.as_bytes()))
            .collect(),
        banned_at_ms: ban.banned_at_ms,
        banned_by_account_id: ban.banned_by.map(|account| encode_id(account.as_bytes())),
    }
}

fn scoped_space_moderation_response(
    moderation: ScopedSpaceModeration,
) -> ScopedSpaceModerationResponse {
    ScopedSpaceModerationResponse {
        can_kick: moderation.can_kick,
        can_ban: moderation.can_ban,
        can_unban: moderation.can_unban,
        can_leave: moderation.can_leave,
        can_purge: moderation.can_purge,
        can_prune: moderation.can_prune,
        can_set_new_member_wait: moderation.can_set_new_member_wait,
        new_member_wait_minutes: moderation.new_member_wait_minutes,
        can_time_out: moderation.can_time_out,
        can_set_join_guard: moderation.can_set_join_guard,
        lockdown: moderation.join_guard.lockdown,
        join_max_joins: moderation.join_guard.max_joins,
        join_per_minutes: moderation.join_guard.per_minutes,
        timed_out: moderation
            .timed_out
            .iter()
            .map(|(account, until_ms)| ScopedTimedOutDto {
                account_id: encode_id(account.as_bytes()),
                until_ms: *until_ms,
            })
            .collect(),
    }
}

impl DesktopState {
    /// Needs `kick`; the owner and an account that is no member cannot be
    /// kicked (ADR 0055 plan slice S36a).
    pub async fn scoped_kick_member(
        &self,
        space_id: String,
        account_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_moderation_write(move |device, now| {
            scoped.kick_member(device, room_id, account_id, now)
        })
        .await
    }

    /// ADR 0066 section 7: the owner voids one loss the moderation log
    /// lists as voidable.
    pub async fn scoped_void_loss(
        &self,
        space_id: String,
        loss_operation_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let loss = super::scoped_spaces::parse_scoped_operation_id(&loss_operation_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_moderation_write(move |device, now| {
            scoped.void_loss(device, room_id, loss, now)
        })
        .await
    }

    /// Needs `ban`; the account need not be a member, but the owner and an
    /// account already banned are refused (ADR 0055 plan slice S36a). With
    /// `purge`, the ban also deletes the account's messages within that
    /// window (P-MODERATION-SCALE), which needs `delete_others_messages`.
    pub async fn scoped_ban_member(
        &self,
        space_id: String,
        account_id: String,
        purge: Option<String>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        let purge = purge.as_deref().map(parse_purge_window).transpose()?;
        let scoped = self.app.scoped_rooms();
        self.scoped_moderation_write(move |device, now| {
            scoped.ban_member(device, room_id, account_id, purge, now)
        })
        .await
    }

    /// Deletes the account's messages within `window` for everyone
    /// (P-MODERATION-SCALE); needs `delete_others_messages`, never the
    /// owner, an Admin only by the owner.
    pub async fn scoped_purge_member(
        &self,
        space_id: String,
        account_id: String,
        window: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        let window = parse_purge_window(&window)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_moderation_write(move |device, now| {
            scoped.purge_member_messages(device, room_id, account_id, window, now)
        })
        .await
    }

    /// How many of the account's messages within `window` this device holds:
    /// what a purge's confirmation shows. Signs nothing.
    pub async fn scoped_purge_preview(
        &self,
        space_id: String,
        account_id: String,
        window: String,
    ) -> Result<ScopedPurgePreviewResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        let window = parse_purge_window(&window)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let preview: ScopedPurgePreview = self
            .app
            .scoped_rooms()
            .purge_preview(room_id, account_id, window, now_ms()?)
            .map_err(map_scoped_room_error)?;
        Ok(ScopedPurgePreviewResponse {
            messages: preview.messages,
            capped: preview.capped,
        })
    }

    /// Deletes the content signed before `before_ms` of `channel_ids`, or of
    /// every text channel when `None`, keeping pinned messages when
    /// `keep_pinned` (P-MODERATION-SCALE); needs `manage_channels` and
    /// `delete_others_messages`. Answers one operation id per channel.
    pub async fn scoped_prune_content(
        &self,
        space_id: String,
        channel_ids: Option<Vec<String>>,
        before_ms: u64,
        keep_pinned: bool,
    ) -> Result<ScopedOperationsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_ids = parse_channel_ids(channel_ids)?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = now_ms().map(|now| {
            self.app.scoped_rooms().prune_content(
                device.signing_device(),
                room_id,
                channel_ids.as_deref(),
                before_ms,
                keep_pinned,
                now,
            )
        });
        let operation_ids = result?.map_err(map_scoped_room_error)?;
        Ok(scoped_operations_response(operation_ids))
    }

    /// What a prune would delete here: the dry run its dialog shows. Signs
    /// nothing.
    pub async fn scoped_prune_preview(
        &self,
        space_id: String,
        channel_ids: Option<Vec<String>>,
        before_ms: u64,
        keep_pinned: bool,
    ) -> Result<ScopedPrunePreviewResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_ids = parse_channel_ids(channel_ids)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let preview: ScopedPrunePreview = self
            .app
            .scoped_rooms()
            .prune_preview(room_id, channel_ids.as_deref(), before_ms, keep_pinned)
            .map_err(map_scoped_room_error)?;
        Ok(ScopedPrunePreviewResponse {
            messages: preview.messages,
            attachments: preview.attachments,
            oldest_at_ms: preview.oldest_at_ms,
            capped: preview.capped,
        })
    }

    /// Sets a channel's slow mode in seconds, 0 for off (P-MODERATION-SCALE);
    /// needs `manage_channels`.
    pub async fn scoped_set_slow_mode(
        &self,
        space_id: String,
        channel_id: String,
        seconds: u32,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_moderation_write(move |device, now| {
            scoped.set_channel_slow_mode(device, room_id, channel_id, seconds, now)
        })
        .await
    }

    /// Moderation pack: puts the account in timeout for `duration_ms` --
    /// one of the six durations the member menu offers -- or lifts it with
    /// `None`; needs `moderate_members`.
    pub async fn scoped_time_out_member(
        &self,
        space_id: String,
        account_id: String,
        duration_ms: Option<u64>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        if duration_ms.is_some_and(|duration| !TIMEOUT_DURATIONS_MS.contains(&duration)) {
            return Err(scoped_invalid_input());
        }
        let scoped = self.app.scoped_rooms();
        self.scoped_moderation_write(move |device, now| {
            scoped.time_out_member(device, room_id, account_id, duration_ms, now)
        })
        .await
    }

    /// Moderation pack: sets the Space's join guard; needs `manage_space`.
    pub async fn scoped_set_join_guard(
        &self,
        space_id: String,
        lockdown: bool,
        max_joins: u32,
        per_minutes: u32,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        if (max_joins == 0) != (per_minutes == 0) {
            return Err(scoped_invalid_input());
        }
        let guard = ScopedJoinGuard {
            lockdown,
            max_joins,
            per_minutes,
        };
        let scoped = self.app.scoped_rooms();
        self.scoped_moderation_write(move |device, now| {
            scoped.set_join_guard(device, room_id, guard, now)
        })
        .await
    }

    /// Moderation pack: kicks (`"kick"`) or bans (`"ban"`) every account of
    /// `account_ids`, at most 500, in one batch; answers who was removed and
    /// who was left out, with why.
    pub async fn scoped_mass_deny(
        &self,
        space_id: String,
        action: String,
        account_ids: Vec<String>,
    ) -> Result<ScopedMassDenialResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let action = match action.as_str() {
            "kick" => ScopedMassDenial::Kick,
            "ban" => ScopedMassDenial::Ban,
            _ => return Err(scoped_invalid_input()),
        };
        if account_ids.len() > hub_core::limits::MASS_MODERATION_MAX_MEMBERS {
            return Err(scoped_invalid_input());
        }
        let subjects = account_ids
            .iter()
            .map(|id| parse_scoped_account_id(id))
            .collect::<Result<Vec<_>, _>>()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = now_ms().map(|now| {
            self.app.scoped_rooms().mass_deny_members(
                device.signing_device(),
                room_id,
                action,
                &subjects,
                now,
            )
        });
        let report = result?.map_err(map_scoped_room_error)?;
        Ok(mass_denial_response(report))
    }

    /// Moderation pack, the raid shortcut: every member who joined in the
    /// last `minutes` minutes that a mass ban may name. Signs nothing.
    pub async fn scoped_recent_joins(
        &self,
        space_id: String,
        minutes: u32,
    ) -> Result<ScopedRecentJoinsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        if minutes == 0 || minutes > 24 * 60 {
            return Err(scoped_invalid_input());
        }
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let since = now_ms()?.saturating_sub(u64::from(minutes) * 60_000);
        let accounts = self
            .app
            .scoped_rooms()
            .members_joined_since(room_id, since)
            .map_err(map_scoped_room_error)?;
        Ok(ScopedRecentJoinsResponse {
            account_ids: accounts
                .iter()
                .map(|account| encode_id(account.as_bytes()))
                .collect(),
        })
    }

    /// Sets the Space's new-member posting wait in minutes, 0 for off
    /// (P-MODERATION-SCALE); needs `manage_space`.
    pub async fn scoped_set_new_member_wait(
        &self,
        space_id: String,
        minutes: u32,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_moderation_write(move |device, now| {
            scoped.set_new_member_wait(device, room_id, minutes, now)
        })
        .await
    }

    /// A composer's pacing in one channel: its slow mode, the Space's
    /// new-member wait, and how long the local account's next message waits
    /// (P-MODERATION-SCALE). Signs nothing.
    pub async fn scoped_send_pacing(
        &self,
        space_id: String,
        channel_id: String,
    ) -> Result<ScopedSendPacingResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let pacing = self
            .app
            .scoped_rooms()
            .send_pacing(room_id, channel_id)
            .map_err(map_scoped_room_error)?;
        Ok(scoped_send_pacing_response(pacing))
    }

    /// Needs `unban`; lifts every ban of the account in force here and
    /// restores no membership (ADR 0055 plan slice S36a).
    pub async fn scoped_unban_member(
        &self,
        space_id: String,
        account_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_moderation_write(move |device, now| {
            scoped.unban_member(device, room_id, account_id, now)
        })
        .await
    }

    /// The local account's own leave; the owner cannot leave (ADR 0055 plan
    /// slice S36a).
    pub async fn scoped_leave_space(
        &self,
        space_id: String,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_moderation_write(move |device, now| scoped.leave_space(device, room_id, now))
            .await
    }

    /// Signs nothing, so this never unlocks the device (ADR 0055 plan slice
    /// S36a).
    pub async fn scoped_space_moderation(
        &self,
        space_id: String,
    ) -> Result<ScopedSpaceModerationResponse, DesktopStateError> {
        let mut trace = CommandTrace::start("space_moderation");
        let room_id = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.write().await;
        trace.locked();
        self.ready_account()?;
        let moderation = self
            .app
            .scoped_rooms()
            .space_moderation(room_id)
            .map_err(map_scoped_projection_error)?;
        Ok(scoped_space_moderation_response(moderation))
    }

    /// #93: the Space's bans for the bans page of Space settings. Signs
    /// nothing. Needs `ban` or `unban`.
    pub async fn scoped_space_bans(
        &self,
        space_id: String,
    ) -> Result<ScopedSpaceBansResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let bans = self
            .app
            .scoped_rooms()
            .space_bans(room_id)
            .map_err(map_scoped_projection_error)?;
        Ok(ScopedSpaceBansResponse {
            bans: bans.into_iter().map(scoped_space_ban_dto).collect(),
        })
    }

    /// The four writes' shared order (see this module's own doc): `author`
    /// runs under `self.operations` with the unlocked device and the time
    /// read there.
    pub(super) async fn scoped_moderation_write(
        &self,
        author: impl FnOnce(&DeviceKeyBundle, u64) -> Result<RoomOperationId, ScopedRoomError>
        + Send
        + 'static,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(scoped_stale_binding());
        }
        let clock = now_ms();
        // A kick or ban seals a key to every reader of each channel it
        // rotates: off the async runtime, which it would otherwise hold.
        let (result, device) = tokio::task::spawn_blocking(move || {
            let result = clock.map(|now| author(device.signing_device(), now));
            (result, device)
        })
        .await
        .map_err(|error| {
            tracing::warn!(?error, "scoped moderation: the write task failed");
            DesktopStateError::StateUnavailable
        })?;
        device.lock();
        let operation_id = result?.map_err(map_scoped_room_error)?;
        Ok(ScopedOperationResponse::new(operation_id))
    }
}

#[cfg(test)]
mod tests {
    use hub_core::{
        ids::RoomId,
        room_scope::{
            RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind,
            derive_room_scope_generation_id, derive_room_scope_id,
        },
        room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
        room_scoped_operation::SignedRoomScopedOperation,
        wire::WireVersion,
    };
    use serde_json::json;

    use super::*;
    use crate::state::{ScopedErrorKind, ScopedSpaceMembersPageResponse};

    /// Mirrors `scoped_spaces.rs`'s own `ready_state` test-harness
    /// convention: a fresh account, no network. The returned directory owns
    /// the vault/store files and must outlive `state`.
    async fn ready_state() -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        (directory, state)
    }

    fn account_id_of(state: &DesktopState) -> String {
        let snapshot = serde_json::to_value(state.snapshot().unwrap()).unwrap();
        snapshot["account"]["accountId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// `room_id`'s Space-governance scope as `state`'s own store holds it: the
    /// read hub-app's private `authoring::fetch_scope_operations` makes, with
    /// no work bound since a test Space holds a handful of operations.
    fn space_scope_operations(
        state: &DesktopState,
        room_id: RoomId,
    ) -> Vec<SignedRoomScopedOperation> {
        let scope_id = derive_room_scope_id(&RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::SPACE_GOVERNANCE,
            room_id,
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        })
        .unwrap();
        let (frontier, _pages) = build_room_scope_frontier(scope_id, &[]).unwrap();
        let generation_id = derive_room_scope_generation_id(&RoomScopeGenerationIdBody {
            version: WireVersion::new(),
            scope_id,
            frontier_commitment: derive_room_scope_frontier_commitment(&frontier).unwrap(),
        })
        .unwrap();
        state
            .app
            .store()
            .room_scoped_admission_operations(scope_id, generation_id, u64::MAX)
            .unwrap()
    }

    /// Creates a Space as `owner` and joins `member` to it with no network:
    /// the owner's invite, then the join the invite redemption's session
    /// exchange would run, through hub-app's own use cases -- each side
    /// registers the other's account authority, the member imports the
    /// owner's Space scope and accepts, and the owner imports the acceptance.
    /// The invite is authored directly rather than as a link: a link carries
    /// the owner's live network address (ADR 0055 plan slice S17b), and this
    /// harness runs no network. Returns the Space id.
    async fn space_with_member(owner: &DesktopState, member: &DesktopState) -> String {
        let created = owner
            .scoped_create_space("Moderation Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        let room_id = parse_scoped_room_id(&space_id).unwrap();
        let owner_rooms = owner.app.scoped_rooms();
        let member_rooms = member.app.scoped_rooms();
        let owner_authority = owner_rooms.local_account_authority(room_id).unwrap();
        let member_authority = member_rooms.local_account_authority(room_id).unwrap();
        member_rooms.register_account_authority(owner_authority);
        owner_rooms.register_account_authority(member_authority);

        let member_account_id = parse_scoped_account_id(&account_id_of(member)).unwrap();
        let owner_device = owner
            .app
            .unlock_local_device_platform_user()
            .await
            .expect("unlock the owner's device");
        let invited = owner_rooms.invite(
            owner_device.signing_device(),
            room_id,
            member_account_id,
            now_ms().unwrap(),
        );
        owner_device.lock();
        let ticket = invited.unwrap();
        let report = member_rooms
            .import_operations(room_id, space_scope_operations(owner, room_id), Vec::new())
            .unwrap();
        assert!(report.rejected.is_empty(), "{report:?}");

        let device = member
            .app
            .unlock_local_device_platform_user()
            .await
            .unwrap();
        let now = now_ms().unwrap();
        let joined = member_rooms
            .request_join(device.signing_device(), &ticket, now)
            .and_then(|request| {
                member_rooms.accept_join(device.signing_device(), &ticket, request, now)
            });
        device.lock();
        let acceptance = joined.unwrap();
        let report = owner_rooms
            .import_operations(room_id, vec![acceptance.clone()], Vec::new())
            .unwrap();
        assert!(
            report.admitted.contains(&acceptance.unsigned.operation_id),
            "{report:?}"
        );
        space_id
    }

    fn member_count(members: ScopedSpaceMembersPageResponse) -> usize {
        let members = serde_json::to_value(members).unwrap();
        members["members"].as_array().unwrap().len()
    }

    #[tokio::test]
    async fn kick_removes_the_member_from_the_member_list() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let member_account_id = account_id_of(&member);
        let space_id = space_with_member(&owner, &member).await;
        let members = owner
            .scoped_space_members_page(space_id.clone(), None, 500)
            .await
            .unwrap();
        assert_eq!(member_count(members), 2);

        let kicked = owner
            .scoped_kick_member(space_id.clone(), member_account_id.clone())
            .await
            .unwrap();
        let kicked = serde_json::to_value(kicked).unwrap();
        assert_eq!(kicked["operationId"].as_str().unwrap().len(), 64);

        let members = owner
            .scoped_space_members_page(space_id.clone(), None, 500)
            .await
            .unwrap();
        let members = serde_json::to_value(members).unwrap();
        let members = members["members"].as_array().unwrap();
        assert_eq!(members.len(), 1);
        assert_eq!(members[0]["isOwner"], true);
        let bans = owner.scoped_space_bans(space_id.clone()).await.unwrap();
        let bans = serde_json::to_value(bans).unwrap();
        assert_eq!(bans["bans"], json!([]), "a kick is no ban");

        assert!(matches!(
            owner.scoped_kick_member(space_id, member_account_id).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::NotMember))
        ));
    }

    #[tokio::test]
    async fn ban_then_unban_shows_and_clears_the_ban_in_moderation() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let member_account_id = account_id_of(&member);
        let space_id = space_with_member(&owner, &member).await;
        let moderation = owner
            .scoped_space_moderation(space_id.clone())
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(moderation).unwrap(),
            json!({
                "canKick": true,
                "canBan": true,
                "canUnban": true,
                "canLeave": false,
                "canPurge": true,
                "canPrune": true,
                "canSetNewMemberWait": true,
                "newMemberWaitMinutes": 0,
                "canTimeOut": true,
                "canSetJoinGuard": true,
                "lockdown": false,
                "joinMaxJoins": 0,
                "joinPerMinutes": 0,
                "timedOut": [],
            })
        );

        let banned = owner
            .scoped_ban_member(space_id.clone(), member_account_id.clone(), None)
            .await
            .unwrap();
        let banned = serde_json::to_value(banned).unwrap();
        let ban_operation_id = banned["operationId"].as_str().unwrap().to_owned();
        let bans = owner.scoped_space_bans(space_id.clone()).await.unwrap();
        let bans = serde_json::to_value(bans).unwrap();
        assert_eq!(bans["bans"][0]["accountId"], json!(member_account_id));
        assert_eq!(
            bans["bans"][0]["banOperationIds"],
            json!([ban_operation_id])
        );
        assert_eq!(
            bans["bans"][0]["bannedByAccountId"],
            json!(account_id_of(&owner))
        );
        assert!(bans["bans"][0]["bannedAtMs"].as_u64().is_some());
        let members = owner
            .scoped_space_members_page(space_id.clone(), None, 500)
            .await
            .unwrap();
        assert_eq!(member_count(members), 1, "a ban ends the membership");
        assert!(matches!(
            owner
                .scoped_ban_member(space_id.clone(), member_account_id.clone(), None)
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
        ));

        let unbanned = owner
            .scoped_unban_member(space_id.clone(), member_account_id.clone())
            .await
            .unwrap();
        let unbanned = serde_json::to_value(unbanned).unwrap();
        assert_eq!(unbanned["operationId"].as_str().unwrap().len(), 64);
        let bans = owner.scoped_space_bans(space_id.clone()).await.unwrap();
        assert_eq!(serde_json::to_value(bans).unwrap()["bans"], json!([]));
        assert!(matches!(
            owner.scoped_unban_member(space_id, member_account_id).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::NotFound))
        ));
    }

    #[tokio::test]
    async fn leaving_removes_the_space_from_the_leavers_space_list() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let space_id = space_with_member(&owner, &member).await;
        let listed = serde_json::to_value(member.scoped_list_spaces().await.unwrap()).unwrap();
        let spaces = listed["spaces"].as_array().unwrap();
        assert_eq!(spaces.len(), 1);
        assert_eq!(spaces[0]["spaceId"].as_str().unwrap(), space_id);
        assert_eq!(spaces[0]["isOwner"], false);

        let left = member.scoped_leave_space(space_id.clone()).await.unwrap();
        let left = serde_json::to_value(left).unwrap();
        assert_eq!(left["operationId"].as_str().unwrap().len(), 64);

        let listed = serde_json::to_value(member.scoped_list_spaces().await.unwrap()).unwrap();
        assert_eq!(listed["spaces"], json!([]));
        assert!(matches!(
            member.scoped_space_moderation(space_id.clone()).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::NotMember))
        ));
        assert!(matches!(
            owner.scoped_leave_space(space_id).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
        ));
    }

    #[tokio::test]
    async fn a_member_without_moderation_bits_is_refused_as_rejected() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let owner_account_id = account_id_of(&owner);
        let space_id = space_with_member(&owner, &member).await;
        let stranger = "5a".repeat(32);
        let moderation = member
            .scoped_space_moderation(space_id.clone())
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(moderation).unwrap(),
            json!({
                "canKick": false,
                "canBan": false,
                "canUnban": false,
                "canLeave": true,
                "canPurge": false,
                "canPrune": false,
                "canSetNewMemberWait": false,
                "newMemberWaitMinutes": 0,
                "canTimeOut": false,
                "canSetJoinGuard": false,
                "lockdown": false,
                "joinMaxJoins": 0,
                "joinPerMinutes": 0,
                "timedOut": [],
            })
        );

        let refusals = [
            member
                .scoped_kick_member(space_id.clone(), stranger.clone())
                .await,
            member
                .scoped_ban_member(space_id.clone(), stranger.clone(), None)
                .await,
            member
                .scoped_purge_member(space_id.clone(), stranger.clone(), "all".to_owned())
                .await,
            member
                .scoped_set_new_member_wait(space_id.clone(), 10)
                .await,
            member.scoped_unban_member(space_id.clone(), stranger).await,
            member
                .scoped_kick_member(space_id.clone(), owner_account_id)
                .await,
        ];
        for refusal in refusals {
            assert!(matches!(
                refusal,
                Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
            ));
        }
        let members = owner
            .scoped_space_members_page(space_id, None, 500)
            .await
            .unwrap();
        assert_eq!(member_count(members), 2);
    }

    #[tokio::test]
    async fn bad_moderation_ids_are_rejected_as_invalid_input() {
        let (_directory, state) = ready_state().await;
        let valid = "a".repeat(64);

        let refusals = [
            state
                .scoped_kick_member("not-a-space".to_owned(), valid.clone())
                .await,
            state
                .scoped_ban_member(valid.clone(), "short".to_owned(), None)
                .await,
            state
                .scoped_ban_member(valid.clone(), valid.clone(), Some("month".to_owned()))
                .await,
            state
                .scoped_purge_member(valid.clone(), valid.clone(), "forever".to_owned())
                .await,
            state.scoped_unban_member(valid, "A".repeat(64)).await,
            state.scoped_leave_space("x".repeat(64)).await,
        ];
        for refusal in refusals {
            assert!(matches!(
                refusal,
                Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
            ));
        }
        assert!(matches!(
            state.scoped_space_moderation("G".repeat(64)).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));
    }
}
