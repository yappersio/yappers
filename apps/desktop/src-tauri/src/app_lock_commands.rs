//! App password and app lock Tauri commands and their event (test round 1,
//! T30). Each command forwards to its `DesktopState` method; see
//! `state/app_lock.rs` for the rules, the status and the error codes. A
//! refused password entry carries `retryAtMs` beside its code when it names
//! when the next entry is allowed.
//!
//! ## Event
//!
//! `app-lock-changed` with the whole [`AppLockStatusResponse`] after every
//! change: a lock, an unlock, a password set, changed or removed, and an
//! account created or imported.

use tauri::{AppHandle, Emitter, Manager, State};

use crate::commands::CommandError;
use crate::state::{AppLockStatusResponse, DesktopState};

pub(crate) const APP_LOCK_CHANGED_EVENT: &str = "app-lock-changed";

#[tauri::command]
pub fn app_password_status(
    state: State<'_, DesktopState>,
) -> Result<AppLockStatusResponse, CommandError> {
    state.app_lock_status().map_err(Into::into)
}

#[tauri::command]
pub async fn app_password_set(
    current_password: Option<String>,
    new_password: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppLockStatusResponse, CommandError> {
    let status = state
        .app_password_set(current_password, new_password)
        .await?;
    emit(&app, status);
    Ok(status)
}

#[tauri::command]
pub async fn app_password_remove(
    current_password: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppLockStatusResponse, CommandError> {
    let status = state.app_password_remove(current_password).await?;
    emit(&app, status);
    Ok(status)
}

/// Unlocks the app; the first unlock after a start also starts the network,
/// which waited for the keys.
#[tauri::command]
pub async fn app_unlock(
    password: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppLockStatusResponse, CommandError> {
    let (status, keys_opened) = state.app_unlock(password).await?;
    emit(&app, status);
    if keys_opened {
        crate::spawn_network_start(app);
    }
    Ok(status)
}

#[tauri::command]
pub fn app_lock(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppLockStatusResponse, CommandError> {
    let status = state.app_lock()?;
    emit(&app, status);
    Ok(status)
}

/// Sends the current status as `app-lock-changed`, for a change made outside
/// these commands (an account created or imported with a password).
pub(crate) fn emit_app_lock_status(app: &AppHandle) {
    if let Some(state) = app.try_state::<DesktopState>()
        && let Ok(status) = state.app_lock_status()
    {
        emit(app, status);
    }
}

fn emit(app: &AppHandle, status: AppLockStatusResponse) {
    let _ = app.emit(APP_LOCK_CHANGED_EVENT, status);
}
