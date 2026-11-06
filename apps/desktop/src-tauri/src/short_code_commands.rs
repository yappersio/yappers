//! Short codes as Tauri commands (plan slice FF1). Each command forwards to
//! its `DesktopState` method; see `state/short_codes.rs` for the DTOs and
//! error codes, and `scratchpad/friendcodes-contract.md` for the contract.
//! A friend request by code or to a Space member changes the app snapshot as
//! `request_friend` does, so it announces the revision the same way.

use tauri::{AppHandle, State};

use crate::commands::{CommandError, emit_friend_result};
use crate::state::{
    CurrentFriendShortCodeResponse, DesktopState, FriendControlResponse, FriendShortCodeResponse,
    PermanentFriendCodeResponse, ResolvedShortCodeResponse, RevokeSpaceShortCodeResponse,
    ScopedRedeemJoinLinkResponse, SpaceShortCodeDto, SpaceShortCodesResponse,
};

#[tauri::command]
pub async fn current_friend_short_code(
    state: State<'_, DesktopState>,
) -> Result<CurrentFriendShortCodeResponse, CommandError> {
    state.current_friend_short_code().await.map_err(Into::into)
}

#[tauri::command]
pub async fn friend_short_code(
    state: State<'_, DesktopState>,
) -> Result<FriendShortCodeResponse, CommandError> {
    state.friend_short_code().await.map_err(Into::into)
}

#[tauri::command]
pub async fn rotate_friend_short_code(
    state: State<'_, DesktopState>,
) -> Result<FriendShortCodeResponse, CommandError> {
    state.rotate_friend_short_code().await.map_err(Into::into)
}

#[tauri::command]
pub async fn permanent_friend_code(
    state: State<'_, DesktopState>,
) -> Result<PermanentFriendCodeResponse, CommandError> {
    state.permanent_friend_code().await.map_err(Into::into)
}

#[tauri::command]
pub async fn rotate_permanent_friend_code(
    state: State<'_, DesktopState>,
) -> Result<PermanentFriendCodeResponse, CommandError> {
    state
        .rotate_permanent_friend_code()
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn create_space_short_code(
    space_id: String,
    target_account_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<SpaceShortCodeDto, CommandError> {
    state
        .create_space_short_code(space_id, target_account_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn space_join_link_code(
    space_id: String,
    link_operation_id: String,
    state: State<'_, DesktopState>,
) -> Result<SpaceShortCodeDto, CommandError> {
    state
        .space_join_link_code(space_id, link_operation_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn space_short_codes(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<SpaceShortCodesResponse, CommandError> {
    // Code review P5 #5: on a runtime worker, never the UI thread; the store read hands the
    // worker's other tasks on.
    hub_app::run_store_work(|| state.space_short_codes(space_id)).map_err(Into::into)
}

#[tauri::command]
pub async fn revoke_space_short_code(
    code: String,
    state: State<'_, DesktopState>,
) -> Result<RevokeSpaceShortCodeResponse, CommandError> {
    // Code review P5 #5: on a runtime worker, never the UI thread; the store read hands the
    // worker's other tasks on.
    hub_app::run_store_work(|| state.revoke_space_short_code(code)).map_err(Into::into)
}

#[tauri::command]
pub async fn resolve_short_code(
    code: String,
    state: State<'_, DesktopState>,
) -> Result<ResolvedShortCodeResponse, CommandError> {
    state.resolve_short_code(code).await.map_err(Into::into)
}

#[tauri::command]
pub async fn request_friend_by_code(
    code: String,
    display_name: String,
    expected_account_id: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<FriendControlResponse, CommandError> {
    emit_friend_result(
        &app,
        &state,
        state
            .request_friend_by_code(code, display_name, expected_account_id)
            .await,
    )
}

#[tauri::command]
pub async fn request_friend_from_space(
    space_id: String,
    account_id: String,
    display_name: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<FriendControlResponse, CommandError> {
    emit_friend_result(
        &app,
        &state,
        state
            .request_friend_from_space(space_id, account_id, display_name)
            .await,
    )
}

#[tauri::command]
pub async fn join_space_by_code(
    code: String,
    display_name: Option<String>,
    note: Option<String>,
    expected_space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedRedeemJoinLinkResponse, CommandError> {
    state
        .join_space_by_code(code, display_name, note, expected_space_id)
        .await
        .map_err(Into::into)
}
