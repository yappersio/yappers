//! Backlog item 7h: who may send this account a friend request, as Tauri commands. Each
//! forwards to its `DesktopState` method; see `hub_app::FriendRequestSources` for the rule.

use tauri::State;

use crate::commands::CommandError;
use crate::state::{DesktopState, FriendRequestSourcesDto};

#[tauri::command]
pub fn friend_request_sources(state: State<'_, DesktopState>) -> FriendRequestSourcesDto {
    state.friend_request_sources()
}

/// Keeps both switches; answers with the setting as kept.
#[tauri::command]
pub fn set_friend_request_sources(
    sources: FriendRequestSourcesDto,
    state: State<'_, DesktopState>,
) -> Result<FriendRequestSourcesDto, CommandError> {
    state
        .set_friend_request_sources(sources)
        .map_err(Into::into)
}
