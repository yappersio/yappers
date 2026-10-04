//! Scoped-room Tauri commands (ADR 0055 plan slice S7b1a): the scoped
//! protocol's own Space commands, beside the account, contact and message
//! commands in `commands.rs`. Each forwards straight to its `DesktopState`
//! method; see `state/scoped_spaces.rs` for the guards, DTOs and error
//! mapping.

use tauri::State;

use crate::commands::CommandError;
use crate::state::ScopedSpacesDashboardResponse;
use crate::state::{
    DesktopState, ScopedCancelInviteResponse, ScopedChannelAccessChoice, ScopedChannelType,
    ScopedCreateChannelResponse, ScopedCreateSpaceResponse, ScopedDeleteMessageResponse,
    ScopedInviteLinkResponse, ScopedMarkChannelReadResponse, ScopedMessagePageResponse,
    ScopedMessageReactorsResponse, ScopedMessageSentResponse, ScopedMessagesAroundResponse,
    ScopedOperationResponse, ScopedOperationsResponse, ScopedPinnedMessagesResponse,
    ScopedRedeemInviteLinkResponse, ScopedSpaceChannelsResponse, ScopedSpaceListResponse,
    ScopedSpaceMembersResponse, ScopedTargetedInvitesResponse,
};
use crate::state::{PresenceSettings, ScopedChannelTypers, ScopedSpacePresenceResponse};

#[tauri::command]
pub async fn scoped_spaces_dashboard(
    state: State<'_, DesktopState>,
) -> Result<ScopedSpacesDashboardResponse, CommandError> {
    state.scoped_spaces_dashboard().await.map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_list_spaces(
    state: State<'_, DesktopState>,
) -> Result<ScopedSpaceListResponse, CommandError> {
    state.scoped_list_spaces().await.map_err(Into::into)
}

/// Plan slice T15: the Space and, right after it, its `general-chat` text
/// channel and `general-voice` voice channel. A channel that cannot be made
/// never fails the command: the Space stays, and the response's
/// `defaultChannelsError` names why.
#[tauri::command]
pub async fn scoped_create_space(
    name: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedCreateSpaceResponse, CommandError> {
    state
        .scoped_create_space_with_default_channels(name)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_space_channels(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedSpaceChannelsResponse, CommandError> {
    state
        .scoped_space_channels(space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_create_channel(
    space_id: String,
    name: String,
    access: ScopedChannelAccessChoice,
    channel_type: ScopedChannelType,
    icon: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedCreateChannelResponse, CommandError> {
    match channel_type {
        ScopedChannelType::Text => {
            state
                .scoped_create_channel(space_id, name, access, icon)
                .await
        }
        ScopedChannelType::Voice => {
            state
                .scoped_create_voice_channel(space_id, name, access, icon)
                .await
        }
    }
    .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_channel_messages(
    space_id: String,
    channel_id: String,
    before: Option<String>,
    limit: usize,
    state: State<'_, DesktopState>,
) -> Result<ScopedMessagePageResponse, CommandError> {
    state
        .scoped_channel_messages(space_id, channel_id, before, limit)
        .await
        .map_err(Into::into)
}

/// Test round 1, T20: the page of a channel that holds one message, for
/// jumping to a replied-to message that is not loaded yet.
#[tauri::command]
pub async fn scoped_channel_messages_around(
    space_id: String,
    channel_id: String,
    create_operation_id: String,
    limit: usize,
    state: State<'_, DesktopState>,
) -> Result<ScopedMessagesAroundResponse, CommandError> {
    state
        .scoped_channel_messages_around(space_id, channel_id, create_operation_id, limit)
        .await
        .map_err(Into::into)
}

/// `reply_to`, a create operation id, makes the message a reply (test round
/// 1, T20).
#[tauri::command]
pub async fn scoped_send_message(
    space_id: String,
    channel_id: String,
    text: String,
    reply_to: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedMessageSentResponse, CommandError> {
    match reply_to {
        Some(reply_to) => {
            state
                .scoped_send_reply(space_id, channel_id, text, reply_to)
                .await
        }
        None => state.scoped_send_message(space_id, channel_id, text).await,
    }
    .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_edit_message(
    space_id: String,
    channel_id: String,
    create_operation_id: String,
    text: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedMessageSentResponse, CommandError> {
    state
        .scoped_edit_message(space_id, channel_id, create_operation_id, text)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_delete_message(
    space_id: String,
    channel_id: String,
    create_operation_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedDeleteMessageResponse, CommandError> {
    state
        .scoped_delete_message(space_id, channel_id, create_operation_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_mark_channel_read(
    space_id: String,
    channel_id: String,
    operation_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedMarkChannelReadResponse, CommandError> {
    state
        .scoped_mark_channel_read(space_id, channel_id, operation_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_space_members(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedSpaceMembersResponse, CommandError> {
    state
        .scoped_space_members(space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_create_invite_link(
    space_id: String,
    target_account_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedInviteLinkResponse, CommandError> {
    state
        .scoped_create_invite_link(space_id, target_account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_cancel_invite(
    space_id: String,
    invite_operation_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedCancelInviteResponse, CommandError> {
    state
        .scoped_cancel_invite(space_id, invite_operation_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_targeted_invites(
    space_id: String,
    cursor: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedTargetedInvitesResponse, CommandError> {
    state
        .scoped_targeted_invites(space_id, cursor)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_redeem_invite_link(
    link_text: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedRedeemInviteLinkResponse, CommandError> {
    state
        .scoped_redeem_invite_link(link_text)
        .await
        .map_err(Into::into)
}

/// Plan slice S44f: every member of the Space with its online presence; see
/// `state/presence_settings.rs`.
#[tauri::command]
pub async fn scoped_space_presence(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedSpacePresenceResponse, CommandError> {
    state
        .scoped_space_presence(space_id)
        .await
        .map_err(Into::into)
}

/// Plan slice S45c: this device types in the channel, or stops.
#[tauri::command]
pub async fn scoped_set_typing(
    space_id: String,
    channel_id: String,
    typing: bool,
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    state
        .scoped_set_typing(space_id, channel_id, typing)
        .map_err(Into::into)
}

/// Plan slice S45c: who types in the channel now, for a view shown after its
/// last typing event.
#[tauri::command]
pub async fn scoped_channel_typers(
    space_id: String,
    channel_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedChannelTypers, CommandError> {
    state
        .scoped_channel_typers(space_id, channel_id)
        .map_err(Into::into)
}

/// Plan slices S44f and S45c: this device's status sharing and typing
/// indicators.
#[tauri::command]
pub async fn get_presence_settings(
    state: State<'_, DesktopState>,
) -> Result<PresenceSettings, CommandError> {
    Ok(state.presence_settings())
}

/// Persists this device's status sharing and typing indicators and applies
/// them at once.
#[tauri::command]
pub async fn set_presence_settings(
    share_status: bool,
    typing_indicators: bool,
    state: State<'_, DesktopState>,
) -> Result<PresenceSettings, CommandError> {
    state
        .set_presence_settings(PresenceSettings {
            share_status,
            typing_indicators,
        })
        .await
        .map_err(Into::into)
}

/// ADR 0055 plan slice S42d: reacts to a message, or withdraws the reaction
/// when `present` is false.
#[tauri::command]
pub async fn scoped_set_reaction(
    space_id: String,
    channel_id: String,
    message_id: String,
    emoji: String,
    present: bool,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_set_reaction(space_id, channel_id, message_id, emoji, present)
        .await
        .map_err(Into::into)
}

/// ADR 0055 plan slice S42d: who reacted to a message with one emoji.
#[tauri::command]
pub async fn scoped_message_reactors(
    space_id: String,
    channel_id: String,
    message_id: String,
    emoji: String,
    limit: usize,
    state: State<'_, DesktopState>,
) -> Result<ScopedMessageReactorsResponse, CommandError> {
    state
        .scoped_message_reactors(space_id, channel_id, message_id, emoji, limit)
        .await
        .map_err(Into::into)
}

/// ADR 0055 plan slice S42d.
#[tauri::command]
pub async fn scoped_pin_message(
    space_id: String,
    channel_id: String,
    message_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_pin_message(space_id, channel_id, message_id)
        .await
        .map_err(Into::into)
}

/// ADR 0055 plan slice S42d.
#[tauri::command]
pub async fn scoped_unpin_message(
    space_id: String,
    channel_id: String,
    message_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationsResponse, CommandError> {
    state
        .scoped_unpin_message(space_id, channel_id, message_id)
        .await
        .map_err(Into::into)
}

/// ADR 0055 plan slice S42d: a channel's pinned messages, newest pin first.
#[tauri::command]
pub async fn scoped_pinned_messages(
    space_id: String,
    channel_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedPinnedMessagesResponse, CommandError> {
    state
        .scoped_pinned_messages(space_id, channel_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn contact_presence(
    state: State<'_, DesktopState>,
) -> Result<crate::state::ContactPresenceResponse, CommandError> {
    state.contact_presence().await.map_err(Into::into)
}
