//! Scoped-room desktop commands for the Space's AutoMod rules (2026-11-27):
//! reading them and setting them. Each forwards straight to its
//! `DesktopState` method; see `state/scoped_automod.rs` for the guards, DTOs,
//! wire names and error mapping.

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::{ScopedAutoModInput, ScopedAutoModResponse, ScopedOperationsResponse};

#[tauri::command]
pub async fn scoped_automod(
    space_id: String,
    state: Active,
) -> Result<ScopedAutoModResponse, CommandError> {
    state.scoped_automod(space_id).await.map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_set_automod(
    space_id: String,
    rule: ScopedAutoModInput,
    state: Active,
) -> Result<ScopedOperationsResponse, CommandError> {
    state
        .scoped_set_automod(space_id, rule)
        .await
        .map_err(Into::into)
}
