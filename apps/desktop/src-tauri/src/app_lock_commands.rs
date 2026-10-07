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
//! account created or imported. A password set, changed or removed sends
//! `deadhand-changed` too (`deadhand_commands.rs`).
//!
//! The duress password at `app_unlock` never answers: it wipes this device
//! and restarts the app at onboarding (test round 1, T44).
//!
//! `app_lock` stops a screen share and a watch (T13, `state/screen_share.rs`).

use tauri::{AppHandle, Emitter, Manager, State};

use crate::commands::CommandError;
use crate::deadhand_commands::{emit_deadhand_status, wipe_and_restart};
use crate::state::{AppLockStatusResponse, AppUnlock, DesktopState};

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
    emit_deadhand_status(&app);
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
    emit_deadhand_status(&app);
    Ok(status)
}

/// Unlocks the app; the first unlock after a start also starts the network,
/// which waited for the keys. The duress password wipes instead.
#[tauri::command]
pub async fn app_unlock(
    password: String,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppLockStatusResponse, CommandError> {
    match state.app_unlock(password).await? {
        AppUnlock::Unlocked {
            status,
            keys_opened,
        } => {
            emit(&app, status);
            if keys_opened {
                crate::spawn_network_start(app);
            }
            Ok(status)
        }
        AppUnlock::Duress => wipe_and_restart(&app, &state).await,
    }
}

/// Locks the UI. A locked app keeps neither broadcasting its screen nor
/// showing a stream: the screen share and the watch stop first (T13), and on
/// macOS a YouTube link's own window closes (`link_video_window.rs`).
#[tauri::command]
pub async fn app_lock(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<AppLockStatusResponse, CommandError> {
    let status = state.app_lock()?;
    state.screen_share_lock_stop().await;
    #[cfg(target_os = "macos")]
    crate::link_video_window::close_link_video_windows(&app);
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

#[cfg(test)]
mod tests {
    /// T13: locking the app stops a screen share and a watch, and does so
    /// before the lock is announced.
    #[test]
    fn locking_the_app_stops_screen_sharing_before_it_says_so() {
        let source = include_str!("app_lock_commands.rs");
        let (_, rest) = source
            .split_once("pub async fn app_lock(")
            .expect("the app_lock command is present");
        let (command, _) = rest.split_once("\n}\n").expect("the command ends");
        let stop = command
            .find("state.screen_share_lock_stop().await;")
            .expect("the lock stops screen sharing");
        let announced = command
            .find("emit(&app, status);")
            .expect("the lock is announced");
        assert!(
            stop < announced,
            "screen sharing stops before the lock is announced"
        );
    }
}
