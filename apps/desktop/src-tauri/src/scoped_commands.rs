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
    ScopedInviteLinkResponse, ScopedMarkChannelReadResponse, ScopedMarkSpaceReadResponse,
    ScopedMessagePageResponse, ScopedMessageReactorsResponse, ScopedMessageSentResponse,
    ScopedMessagesAroundResponse, ScopedOperationResponse, ScopedOperationsResponse,
    ScopedPinnedMessagesResponse, ScopedRedeemInviteLinkResponse, ScopedSharedSpacesResponse,
    ScopedSpaceChannelsResponse, ScopedSpaceListResponse, ScopedSpaceMemberSearchResponse,
    ScopedSpaceMembersByIdResponse, ScopedSpaceMembersPageResponse,
    ScopedSyncingSpaceLeaveResponse, ScopedTargetedInvitesResponse,
};
use crate::state::{PresenceSettings, ScopedChannelTypers, ScopedSpacePresenceResponse};

#[tauri::command]
pub async fn scoped_spaces_dashboard(
    state: State<'_, DesktopState>,
    space_ids: Option<Vec<String>>,
) -> Result<ScopedSpacesDashboardResponse, CommandError> {
    match space_ids {
        Some(ids) => state.scoped_spaces_dashboard_for(Some(ids)).await,
        None => state.scoped_spaces_dashboard().await,
    }
    .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_list_spaces(
    state: State<'_, DesktopState>,
) -> Result<ScopedSpaceListResponse, CommandError> {
    state.scoped_list_spaces().await.map_err(Into::into)
}

/// 0.0.1 test #75: tries a Space this device is still fetching again now.
#[tauri::command]
pub async fn scoped_retry_syncing_space(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    state
        .scoped_retry_syncing_space(space_id)
        .await
        .map_err(Into::into)
}

/// 0.0.1 tests #75 and #185: leaves a Space this device is still fetching,
/// at once or once its state arrives.
#[tauri::command]
pub async fn scoped_remove_syncing_space(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedSyncingSpaceLeaveResponse, CommandError> {
    state
        .scoped_remove_syncing_space(space_id)
        .await
        .map_err(Into::into)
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

/// B5: with `after`, only the messages newer than it (`before` is then ignored).
#[tauri::command]
pub async fn scoped_channel_messages(
    space_id: String,
    channel_id: String,
    before: Option<String>,
    after: Option<String>,
    limit: usize,
    state: State<'_, DesktopState>,
) -> Result<ScopedMessagePageResponse, CommandError> {
    match after {
        Some(after) => {
            state
                .scoped_channel_messages_after(space_id, channel_id, after, limit)
                .await
        }
        None => {
            state
                .scoped_channel_messages(space_id, channel_id, before, limit)
                .await
        }
    }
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
/// 1, T20); `mentions`, the account ids the mention picker picked, are told
/// of it (P-PRESENCE-SCALE D4).
///
/// FE-02: `request_id` names the send request whose unsent row the commit
/// drops; a request sent already answers with its message.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn scoped_send_message(
    space_id: String,
    channel_id: String,
    text: String,
    reply_to: Option<String>,
    mentions: Option<Vec<String>>,
    references: Option<Vec<crate::state::ScopedTextReferenceInput>>,
    request_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedMessageSentResponse, CommandError> {
    state
        .scoped_send_text_for_request(
            space_id,
            channel_id,
            text,
            reply_to,
            mentions.unwrap_or_default(),
            references,
            request_id,
        )
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_edit_message(
    space_id: String,
    channel_id: String,
    create_operation_id: String,
    text: String,
    references: Option<Vec<crate::state::ScopedTextReferenceInput>>,
    state: State<'_, DesktopState>,
) -> Result<ScopedMessageSentResponse, CommandError> {
    state
        .scoped_edit_message(space_id, channel_id, create_operation_id, text, references)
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
pub async fn scoped_channel_read_marker(
    space_id: String,
    channel_id: String,
    state: State<'_, DesktopState>,
) -> Result<Option<String>, CommandError> {
    state
        .scoped_channel_read_marker(space_id, channel_id)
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

/// #217: marks every channel of a Space read through its newest held message.
#[tauri::command]
pub async fn scoped_mark_space_read(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedMarkSpaceReadResponse, CommandError> {
    state
        .scoped_mark_space_read(space_id)
        .await
        .map_err(Into::into)
}

/// P-PRESENCE-SCALE section 3: one page of a Space's members, `after` the
/// previous page's `next`.
#[tauri::command]
pub async fn scoped_space_members_page(
    space_id: String,
    after: Option<String>,
    limit: usize,
    state: State<'_, DesktopState>,
) -> Result<ScopedSpaceMembersPageResponse, CommandError> {
    state
        .scoped_space_members_page(space_id, after, limit)
        .await
        .map_err(Into::into)
}

/// G7-01: the member rows a changed member card made stale.
#[tauri::command]
pub async fn scoped_space_members_by_id(
    space_id: String,
    account_ids: Vec<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedSpaceMembersByIdResponse, CommandError> {
    state
        .scoped_space_members_by_id(space_id, account_ids)
        .await
        .map_err(Into::into)
}

/// Which of the reader's Spaces list each of a batch of accounts (owner, 2026-10-24).
#[tauri::command]
pub async fn scoped_shared_spaces(
    account_ids: Vec<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedSharedSpacesResponse, CommandError> {
    state.scoped_shared_spaces(account_ids).map_err(Into::into)
}

/// #52: a picker's member search, a bounded page at a time.
#[tauri::command]
pub async fn scoped_search_space_members(
    space_id: String,
    query: String,
    after: Option<String>,
    limit: usize,
    state: State<'_, DesktopState>,
) -> Result<ScopedSpaceMemberSearchResponse, CommandError> {
    state
        .scoped_search_space_members(space_id, query, after, limit)
        .await
        .map_err(Into::into)
}

/// P-PRESENCE-SCALE section 3: asks for the newer cards of the member rows
/// on screen.
#[tauri::command]
pub async fn scoped_request_member_cards(
    space_id: String,
    account_ids: Vec<String>,
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    state
        .scoped_request_member_cards(space_id, account_ids)
        .map_err(Into::into)
}

/// P-PRESENCE-SCALE section 3: the photo a member shows in a Space, as raw
/// bytes (a [`tauri::ipc::Response`], an `ArrayBuffer` in the webview);
/// empty when it shows none. Fetched first when this device lacks it.
#[tauri::command]
pub async fn scoped_member_photo(
    space_id: String,
    account_id: String,
    state: State<'_, DesktopState>,
) -> Result<tauri::ipc::Response, CommandError> {
    let bytes = state.scoped_member_photo(space_id, account_id).await?;
    // Only a clean re-encoding of the peer's photo reaches the webview.
    Ok(tauri::ipc::Response::new(
        crate::state::clean_images::clean_photo_bytes(bytes).await,
    ))
}

/// P-PRESENCE-SCALE section 5 and D2: what the window shows -- a Space and
/// its open channel, or nothing.
#[tauri::command]
pub async fn scoped_set_on_screen(
    space_id: Option<String>,
    channel_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    state
        .scoped_set_on_screen(space_id, channel_id)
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

/// Plan slice S44f: every member of the Space with its online presence, or
/// with `channel_id` only the people in that voice channel; see
/// `state/presence_settings.rs`.
#[tauri::command]
pub async fn scoped_space_presence(
    space_id: String,
    channel_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedSpacePresenceResponse, CommandError> {
    state
        .scoped_space_presence(space_id, channel_id)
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

/// ADR 0055 plan slice S42d: a page of a channel's pinned messages, newest
/// pin first, those older than `before`.
#[tauri::command]
pub async fn scoped_pinned_messages(
    space_id: String,
    channel_id: String,
    before: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedPinnedMessagesResponse, CommandError> {
    state
        .scoped_pinned_messages(space_id, channel_id, before)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn contact_presence(
    state: State<'_, DesktopState>,
) -> Result<crate::state::ContactPresenceResponse, CommandError> {
    state.contact_presence().await.map_err(Into::into)
}
