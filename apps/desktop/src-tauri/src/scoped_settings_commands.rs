//! Scoped-room desktop commands for categories/channel ordering, message
//! search, the Space avatar, and approval joins (ADR 0055 plan slice
//! S7b1b): beside `scoped_commands.rs`'s own S7b1a commands rather than
//! folding into that file. Each forwards straight to its `DesktopState`
//! method; see `state/scoped_space_settings.rs` for the guards, DTOs and
//! error mapping.

use tauri::State;

use crate::commands::CommandError;
use crate::state::{
    DesktopState, ScopedApproveJoinRequestResponse, ScopedCreateCategoryResponse,
    ScopedDenyJoinRequestResponse, ScopedFetchSpaceAvatarResponse, ScopedHistoryPolicyResponse,
    ScopedJoinGuardResponse, ScopedJoinLinkResponse, ScopedJoinLinksResponse,
    ScopedJoinPolicyResponse, ScopedJoinRequestCountsResponse, ScopedMessageSearchResponse,
    ScopedOperationResponse, ScopedPendingJoinRequestsResponse, ScopedPendingJoinsResponse,
    ScopedRedeemJoinLinkResponse, ScopedSpaceAvatarImageResponse,
};

#[tauri::command]
pub async fn scoped_space_relays(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<crate::state::ScopedSpaceRelaysResponse, CommandError> {
    state
        .scoped_space_relays(space_id)
        .await
        .map_err(Into::into)
}

/// #197: the Space's pinned relays with the live state this device already knows, read
/// without dialing; a relay it does not use comes back address only.
#[tauri::command]
pub async fn scoped_space_relay_status(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<crate::state::ScopedSpaceRelayStatusResponse, CommandError> {
    state
        .scoped_space_relay_status(space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_set_space_relays(
    space_id: String,
    relays: Vec<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_set_space_relays(space_id, relays)
        .await
        .map_err(Into::into)
}

/// R7-4: trusts the Space's own relays the dialog showed (`relays`) in privacy mode, or no
/// longer.
#[tauri::command]
pub async fn scoped_set_space_relay_trust(
    space_id: String,
    relays: Vec<String>,
    trusted: bool,
    state: State<'_, DesktopState>,
) -> Result<crate::state::ScopedSpaceRelaysResponse, CommandError> {
    state
        .scoped_set_space_relay_trust(space_id, relays, trusted)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_create_category(
    space_id: String,
    name: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedCreateCategoryResponse, CommandError> {
    state
        .scoped_create_category(space_id, name)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_rename_category(
    space_id: String,
    category_id: String,
    name: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_rename_category(space_id, category_id, name)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_archive_category(
    space_id: String,
    category_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_archive_category(space_id, category_id)
        .await
        .map_err(Into::into)
}

/// ADR 0061: a move into a category with a sync to it in one batch.
#[tauri::command]
pub async fn scoped_move_channel_and_sync(
    space_id: String,
    channel_id: String,
    category_id: String,
    after_channel_id: Option<String>,
    before_channel_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<crate::state::ScopedMoveAndSyncResponse, CommandError> {
    state
        .scoped_move_channel_and_sync(
            space_id,
            channel_id,
            category_id,
            after_channel_id,
            before_channel_id,
        )
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_move_channel(
    space_id: String,
    channel_id: String,
    category_id: Option<String>,
    after_channel_id: Option<String>,
    before_channel_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_move_channel(
            space_id,
            channel_id,
            category_id,
            after_channel_id,
            before_channel_id,
        )
        .await
        .map_err(Into::into)
}

/// ADR 0055 plan slice S41d: renames the channel and/or sets its topic and/or
/// its icon (test round 1, T10); an empty `topic` or `icon` clears it.
#[tauri::command]
pub async fn scoped_update_channel(
    space_id: String,
    channel_id: String,
    name: Option<String>,
    topic: Option<String>,
    icon: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_update_channel(space_id, channel_id, name, topic, icon)
        .await
        .map_err(Into::into)
}

/// #214: sets or clears the text channel a voice channel names as its chat.
#[tauri::command]
pub async fn scoped_set_voice_chat(
    space_id: String,
    channel_id: String,
    chat_channel_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_set_voice_chat(space_id, channel_id, chat_channel_id)
        .await
        .map_err(Into::into)
}

/// ADR 0055 plan slice S41d.
#[tauri::command]
pub async fn scoped_delete_channel(
    space_id: String,
    channel_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_delete_channel(space_id, channel_id)
        .await
        .map_err(Into::into)
}

/// ADR 0055 plan slice S41d.
#[tauri::command]
pub async fn scoped_rename_space(
    space_id: String,
    name: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_rename_space(space_id, name)
        .await
        .map_err(Into::into)
}

/// ADR 0055 plan slice S41d: owner only.
#[tauri::command]
pub async fn scoped_delete_space(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_delete_space(space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_search_messages(
    space_id: String,
    channel_id: String,
    query: String,
    cursor: Option<String>,
    limit: usize,
    state: State<'_, DesktopState>,
) -> Result<ScopedMessageSearchResponse, CommandError> {
    state
        .scoped_search_messages(space_id, channel_id, query, cursor, limit)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_set_space_avatar(
    space_id: String,
    avatar_base64: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_set_space_avatar(space_id, avatar_base64)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_clear_space_avatar(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_clear_space_avatar(space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_space_avatar_image(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedSpaceAvatarImageResponse, CommandError> {
    let response = state.scoped_space_avatar_image(space_id).await?;
    Ok(response.into_clean().await)
}

#[tauri::command]
pub async fn scoped_fetch_space_avatar(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedFetchSpaceAvatarResponse, CommandError> {
    state
        .scoped_fetch_space_avatar(space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_join_policy(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedJoinPolicyResponse, CommandError> {
    state.scoped_join_policy(space_id).await.map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_set_join_policy(
    space_id: String,
    policy: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_set_join_policy(space_id, policy)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_history_policy(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedHistoryPolicyResponse, CommandError> {
    state
        .scoped_history_policy(space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_set_history_policy(
    space_id: String,
    policy: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_set_history_policy(space_id, policy)
        .await
        .map_err(Into::into)
}

/// P-RANGED-HISTORY: the history window this device joins the Space with,
/// chosen in the join dialog before the join is redeemed.
#[tauri::command]
pub async fn scoped_choose_join_history(
    space_id: String,
    history: String,
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    state
        .scoped_choose_join_history(space_id, history)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_create_join_link(
    space_id: String,
    expires_in_ms: Option<u64>,
    max_uses: Option<u16>,
    requires_approval: bool,
    state: State<'_, DesktopState>,
) -> Result<ScopedJoinLinkResponse, CommandError> {
    state
        .scoped_create_join_link(space_id, expires_in_ms, max_uses, requires_approval)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_join_link_text(
    space_id: String,
    link_operation_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedJoinLinkResponse, CommandError> {
    state
        .scoped_join_link_text(space_id, link_operation_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_join_links(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedJoinLinksResponse, CommandError> {
    state.scoped_join_links(space_id).await.map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_join_guard(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedJoinGuardResponse, CommandError> {
    state.scoped_join_guard(space_id).await.map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_revoke_join_link(
    space_id: String,
    link_operation_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_revoke_join_link(space_id, link_operation_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_redeem_join_link(
    link_text: String,
    display_name: Option<String>,
    note: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<ScopedRedeemJoinLinkResponse, CommandError> {
    state
        .scoped_redeem_join_link(link_text, display_name, note)
        .await
        .map_err(Into::into)
}

/// #36: the waiting join requests per Space.
#[tauri::command]
pub async fn scoped_join_request_counts(
    state: State<'_, DesktopState>,
) -> Result<ScopedJoinRequestCountsResponse, CommandError> {
    state.scoped_join_request_counts().await.map_err(Into::into)
}

/// #35: the join requests this device waits on.
#[tauri::command]
pub async fn scoped_pending_joins(
    state: State<'_, DesktopState>,
) -> Result<ScopedPendingJoinsResponse, CommandError> {
    state.scoped_pending_joins().await.map_err(Into::into)
}

/// #35: stops waiting on a join request, or dismisses its refusal.
#[tauri::command]
pub async fn scoped_cancel_pending_join(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<bool, CommandError> {
    state
        .scoped_cancel_pending_join(space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_pending_join_requests(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedPendingJoinRequestsResponse, CommandError> {
    state
        .scoped_pending_join_requests(space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_approve_join_request(
    space_id: String,
    requester_account_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedApproveJoinRequestResponse, CommandError> {
    state
        .scoped_approve_join_request(space_id, requester_account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_deny_join_request(
    space_id: String,
    requester_account_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedDenyJoinRequestResponse, CommandError> {
    state
        .scoped_deny_join_request(space_id, requester_account_id)
        .await
        .map_err(Into::into)
}
