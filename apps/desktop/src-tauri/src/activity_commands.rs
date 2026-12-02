//! Owner-approved activity status (2026-11-30): this device's local settings,
//! one detection sample, the live preview and the clear on stop. Detection
//! and matching live in `state/activity_status.rs`; the wire rides the
//! presence extension (`hub_core::presence_state::PresenceActivity`).

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::{ActivityCatalogEntryView, ActivitySettings, ActivityStatusView};

#[tauri::command]
pub async fn get_activity_settings(state: Active) -> Result<ActivitySettings, CommandError> {
    Ok(state.activity_settings())
}

#[tauri::command]
pub async fn set_activity_settings(
    state: Active,
    settings: ActivitySettings,
) -> Result<ActivitySettings, CommandError> {
    state
        .set_activity_settings(settings)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn activity_status(state: Active) -> Result<ActivityStatusView, CommandError> {
    Ok(state.activity_status_view())
}

#[tauri::command]
pub async fn activity_status_tick(state: Active) -> Result<ActivityStatusView, CommandError> {
    state.activity_tick().await.map_err(Into::into)
}

#[tauri::command]
pub async fn activity_status_stop(state: Active) -> Result<(), CommandError> {
    state.activity_stop().await.map_err(Into::into)
}

#[tauri::command]
pub async fn activity_catalog(
    state: Active,
) -> Result<Vec<ActivityCatalogEntryView>, CommandError> {
    Ok(state.activity_catalog())
}
