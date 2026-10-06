//! The app's health (R-STORE-8; see `state/app_health.rs`): damaged and
//! repaired store tables, the content storage budget, whether the deferred
//! store checks finished, and the network subsystems the running network runs
//! without. `src/bridge/appHealthBridge.ts` is the frontend's side.

use tauri::State;

use crate::state::{AppHealthResponse, DesktopState};

/// Answers at any time: it needs no ready account and changes nothing.
#[tauri::command]
pub async fn get_app_health(state: State<'_, DesktopState>) -> Result<AppHealthResponse, ()> {
    Ok(state.app_health().await)
}
