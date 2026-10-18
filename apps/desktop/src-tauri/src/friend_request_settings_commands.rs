//! Backlog item 7h: who may send this account a friend request, as Tauri commands. Each
//! forwards to its `DesktopState` method; see `hub_app::FriendRequestSources` for the rule.

use tauri::State;

use crate::commands::CommandError;
use crate::state::{DesktopState, FriendRequestSourcesDto};

#[tauri::command]
pub async fn friend_request_sources(
    state: State<'_, DesktopState>,
) -> Result<FriendRequestSourcesDto, CommandError> {
    // Code review P5 #5: on a runtime worker, never the UI thread; the store read hands the
    // worker's other tasks on.
    Ok(hub_app::run_store_work(|| state.friend_request_sources()))
}

/// Keeps both switches; answers with the setting as kept.
#[tauri::command]
pub async fn set_friend_request_sources(
    sources: FriendRequestSourcesDto,
    state: State<'_, DesktopState>,
) -> Result<FriendRequestSourcesDto, CommandError> {
    hub_app::run_store_work(|| state.set_friend_request_sources(sources)).map_err(Into::into)
}
