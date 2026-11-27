//! Friend safety words: each account's own six words, the friend's six words, and this device's
//! local "verified" mark. Nothing is sent or synced; see `hub_app::FriendSafetyStatus`.

use serde::Serialize;

use crate::{account_host::Active, command_error::CommandError};

/// The two rows a friend's profile shows, and whether this device marked them verified.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FriendSafetyWordsDto {
    own_words: Vec<&'static str>,
    peer_words: Vec<&'static str>,
    verified: bool,
}

impl FriendSafetyWordsDto {
    fn from_status(status: hub_app::FriendSafetyStatus) -> Self {
        Self {
            own_words: status.own_words.to_vec(),
            peer_words: status.peer_words.to_vec(),
            verified: status.verified,
        }
    }
}

#[tauri::command]
pub async fn friend_safety_words(
    peer_account_id: String,
    state: Active,
) -> Result<FriendSafetyWordsDto, CommandError> {
    let peer = crate::state::parse_account_id(&peer_account_id)
        .map_err(|_| CommandError::from_code("invalid_account_id"))?;
    hub_app::run_store_work(|| friend_safety_status(&state, peer)).map_err(CommandError::from_code)
}

#[tauri::command]
pub async fn set_friend_safety_verified(
    peer_account_id: String,
    verified: bool,
    state: Active,
) -> Result<FriendSafetyWordsDto, CommandError> {
    let peer = crate::state::parse_account_id(&peer_account_id)
        .map_err(|_| CommandError::from_code("invalid_account_id"))?;
    let now_ms = hub_core::time::unix_now_ms_saturating();
    hub_app::run_store_work(|| {
        let identity = state
            .app()
            .store()
            .local_identity()
            .map_err(|_| "friend_safety_unavailable")?
            .ok_or("local_identity_unavailable")?;
        state
            .app()
            .set_friend_safety_verified(identity.account_id(), peer, verified, now_ms)
            .map(FriendSafetyWordsDto::from_status)
            .map_err(|_| "friend_safety_unavailable")
    })
    .map_err(CommandError::from_code)
}

fn friend_safety_status(
    state: &Active,
    peer: hub_core::ids::AccountId,
) -> Result<FriendSafetyWordsDto, &'static str> {
    let identity = state
        .app()
        .store()
        .local_identity()
        .map_err(|_| "friend_safety_unavailable")?
        .ok_or("local_identity_unavailable")?;
    state
        .app()
        .friend_safety_status(identity.account_id(), peer)
        .map(FriendSafetyWordsDto::from_status)
        .map_err(|_| "friend_safety_unavailable")
}
