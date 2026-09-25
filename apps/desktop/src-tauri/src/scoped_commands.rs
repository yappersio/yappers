//! Scoped-room Tauri commands (ADR 0055 plan slice S7b1a): the scoped
//! protocol's own Space commands, beside the account, contact and message
//! commands in `commands.rs`. Each forwards straight to its `DesktopState`
//! method; see `state/scoped_spaces.rs` for the guards, DTOs and error
//! mapping.

use tauri::State;

use crate::commands::CommandError;
use crate::state::{
    DesktopState, ScopedCancelInviteResponse, ScopedChannelAccessChoice, ScopedChannelType,
    ScopedCreateChannelResponse, ScopedCreateSpaceResponse, ScopedDeleteMessageResponse,
    ScopedInviteLinkResponse, ScopedMarkChannelReadResponse, ScopedMessagePageResponse,
    ScopedMessageSentResponse, ScopedRedeemInviteLinkResponse, ScopedSpaceChannelsResponse,
    ScopedSpaceListResponse, ScopedSpaceMembersResponse,
};

#[tauri::command]
pub async fn scoped_list_spaces(
    state: State<'_, DesktopState>,
) -> Result<ScopedSpaceListResponse, CommandError> {
    state.scoped_list_spaces().await.map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_create_space(
    name: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedCreateSpaceResponse, CommandError> {
    state.scoped_create_space(name).await.map_err(Into::into)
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
    state: State<'_, DesktopState>,
) -> Result<ScopedCreateChannelResponse, CommandError> {
    match channel_type {
        ScopedChannelType::Text => state.scoped_create_channel(space_id, name, access).await,
        ScopedChannelType::Voice => {
            state
                .scoped_create_voice_channel(space_id, name, access)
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

#[tauri::command]
pub async fn scoped_send_message(
    space_id: String,
    channel_id: String,
    text: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedMessageSentResponse, CommandError> {
    state
        .scoped_send_message(space_id, channel_id, text)
        .await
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
pub async fn scoped_redeem_invite_link(
    link_text: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedRedeemInviteLinkResponse, CommandError> {
    state
        .scoped_redeem_invite_link(link_text)
        .await
        .map_err(Into::into)
}
