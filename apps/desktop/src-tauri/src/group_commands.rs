use crate::{
    commands::CommandError,
    state::{CreatedGroupDto, DesktopState, GroupCallDto, GroupInfoDto, ScopedOperationResponse},
};
use tauri::State;
#[tauri::command]
pub async fn scoped_list_groups(
    state: State<'_, DesktopState>,
) -> Result<Vec<GroupInfoDto>, CommandError> {
    state.scoped_list_groups().await.map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_group_info(
    group_id: String,
    state: State<'_, DesktopState>,
) -> Result<GroupInfoDto, CommandError> {
    state.scoped_group_info(group_id).await.map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_create_group(
    name: String,
    members: Vec<String>,
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_update_group_info(group_id, name, description)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_group_call(
    group_id: String,
    state: State<'_, DesktopState>,
) -> Result<GroupCallDto, CommandError> {
    state.scoped_group_call(group_id).await.map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_decline_group_call(
    group_id: String,
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
) -> Result<crate::state::ScopedSpaceMembersPageResponse, CommandError> {
    state
        .scoped_group_members(group_id, after, limit)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_join_group_call(
    group_id: String,
    video: bool,
    state: State<'_, DesktopState>,
) -> Result<crate::state::ScopedVoiceStateResponse, CommandError> {
    state
        .scoped_join_group_call(group_id, video)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_group_action(
    group_id: String,
    action: String,
    account_id: Option<String>,
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
) -> Result<crate::state::GroupListPageDto, CommandError> {
    state
        .scoped_groups_page(after, limit)
        .await
        .map_err(Into::into)
}
