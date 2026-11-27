use crate::account_host::Active;
use crate::{
    command_error::CommandError,
    state::{CreatedGroupDto, GroupCallDto, GroupInfoDto, ScopedOperationResponse},
};
#[tauri::command]
pub async fn scoped_list_groups(state: Active) -> Result<Vec<GroupInfoDto>, CommandError> {
    state.scoped_list_groups().await.map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_group_info(
    group_id: String,
    state: Active,
) -> Result<GroupInfoDto, CommandError> {
    state.scoped_group_info(group_id).await.map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_create_group(
    name: String,
    members: Vec<String>,
    state: Active,
) -> Result<CreatedGroupDto, CommandError> {
    state
        .scoped_create_group(name, members)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_update_group_info(
    group_id: String,
    name: Option<String>,
    description: Option<String>,
    state: Active,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_update_group_info(group_id, name, description)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_group_call(
    group_id: String,
    state: Active,
) -> Result<GroupCallDto, CommandError> {
    state.scoped_group_call(group_id).await.map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_decline_group_call(
    group_id: String,
    state: Active,
) -> Result<(), CommandError> {
    state
        .scoped_decline_group_call(group_id)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_group_call_attention(
    group_id: String,
    muted: bool,
    dnd: bool,
    state: Active,
) -> Result<(), CommandError> {
    state
        .scoped_group_call_attention(group_id, muted, dnd)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_group_members(
    group_id: String,
    after: Option<String>,
    limit: usize,
    state: Active,
) -> Result<crate::state::ScopedSpaceMembersPageResponse, CommandError> {
    state
        .scoped_group_members(group_id, after, limit)
        .await
        .map_err(Into::into)
}
/// Once joined, the group's sound pack clips this device lacks are fetched in
/// the background (soundboard, design 2.5).
#[tauri::command]
pub async fn scoped_join_group_call(
    group_id: String,
    state: Active,
) -> Result<crate::state::ScopedVoiceStateResponse, CommandError> {
    let joined = state.scoped_join_group_call(group_id.clone()).await?;
    state.state().prefetch_space_sounds(&group_id);
    Ok(joined)
}
#[tauri::command]
pub async fn scoped_group_action(
    group_id: String,
    action: String,
    account_id: Option<String>,
    state: Active,
) -> Result<crate::state::GroupActionDto, CommandError> {
    state
        .scoped_group_action(group_id, action, account_id)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_group_invite(
    group_id: String,
    account_id: String,
    state: Active,
) -> Result<crate::state::GroupInvitationDto, CommandError> {
    state
        .scoped_group_invite(group_id, account_id)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_group_settings(
    group_id: String,
    everyone_invites: bool,
    everyone_edits: bool,
    approval: bool,
    full_history: bool,
    state: Active,
) -> Result<(), CommandError> {
    state
        .scoped_group_settings(
            group_id,
            everyone_invites,
            everyone_edits,
            approval,
            full_history,
        )
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_group_approvals(
    group_id: String,
    state: Active,
) -> Result<Vec<crate::state::GroupApprovalDto>, CommandError> {
    state
        .scoped_group_approvals(group_id)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_approve_group_request(
    group_id: String,
    operation_id: String,
    kind: String,
    state: Active,
) -> Result<crate::state::GroupApprovalResultDto, CommandError> {
    state
        .scoped_approve_group_request(group_id, operation_id, kind)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_create_group_link(
    group_id: String,
    expires_in_ms: Option<u64>,
    max_uses: Option<u16>,
    requires_approval: bool,
    state: Active,
) -> Result<crate::state::GroupLinkCreatedDto, CommandError> {
    state
        .scoped_create_group_link(group_id, expires_in_ms, max_uses, requires_approval)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_deny_group_request(
    group_id: String,
    operation_id: String,
    state: Active,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_deny_group_request(group_id, operation_id)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_group_approved_link_text(
    group_id: String,
    requested: String,
    approved: String,
    state: Active,
) -> Result<crate::state::ScopedJoinLinkResponse, CommandError> {
    state
        .scoped_group_approved_link_text(group_id, requested, approved)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_groups_page(
    after: Option<String>,
    limit: usize,
    state: Active,
) -> Result<crate::state::GroupListPageDto, CommandError> {
    state
        .scoped_groups_page(after, limit)
        .await
        .map_err(Into::into)
}
