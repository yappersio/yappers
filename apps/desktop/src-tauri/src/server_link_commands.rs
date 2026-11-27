//! The server link as Tauri commands (self-hosting, 2026-10-14); see
//! `state/server_link.rs` for the link and how it applies. Reading a link
//! decodes it only, so the settings can test its relays and its mailbox with
//! `test_relay` and `test_mailbox` before applying it. Applying may restart
//! the account network, so `apply_server_link` invalidates the app snapshot
//! whatever its outcome, as the relay and mailbox settings do.

use tauri::AppHandle;

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::commands::emit_revision;
use crate::state::{DesktopStateError, ServerLink, ServerLinkAppliedResponse, ServerLinkResponse};

/// Decodes `link`; a refusal carries one of the `server_link_*` codes.
#[tauri::command]
pub fn read_server_link(link: String) -> Result<ServerLinkResponse, CommandError> {
    ServerLink::decode(&link)
        .map(ServerLinkResponse::from)
        .map_err(|error| DesktopStateError::ServerLinkInvalid(error).into())
}

/// The default relays and the operator's mailbox together, in one restart.
#[tauri::command]
pub async fn use_default_server(
    app: AppHandle,
    state: Active,
) -> Result<ServerLinkAppliedResponse, CommandError> {
    let result = state.use_default_server().await;
    emit_revision(&app, &state, state.revision());
    result.map_err(Into::into)
}

#[tauri::command]
pub async fn apply_server_link(
    link: String,
    app: AppHandle,
    state: Active,
) -> Result<ServerLinkAppliedResponse, CommandError> {
    let result = state.apply_server_link(&link).await;
    emit_revision(&app, &state, state.revision());
    result.map_err(Into::into)
}
