//! The app's health (R-STORE-8; see `state/app_health.rs`): damaged and
//! repaired store tables, the content storage budget, whether the deferred
//! store checks finished, and the network subsystems the running network runs
//! without. `src/bridge/appHealthBridge.ts` is the frontend's side.

use crate::account_host::Active;
use crate::state::AppHealthResponse;

/// Answers at any time: it needs no ready account and changes nothing.
#[tauri::command]
pub async fn get_app_health(state: Active) -> Result<AppHealthResponse, ()> {
    Ok(state.app_health().await)
}
