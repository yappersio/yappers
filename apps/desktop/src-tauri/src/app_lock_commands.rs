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
//! account created or imported. A successful unlock or password set, changed or removed sends
//! `deadhand-changed` too (`deadhand_commands.rs`).
//!
//! The duress password at `app_unlock` never answers: it wipes this device
//! and restarts the app at onboarding (test round 1, T44).
//!
//! `app_lock` stops a screen share and a watch (T13, `state/screen_share.rs`).

use tauri::{AppHandle, Manager};

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::deadhand_commands::{emit_deadhand_status, wipe_and_restart};
use crate::state::{AppLockStatusResponse, AppUnlock, LockIndicatorsResponse};

pub(crate) const APP_LOCK_CHANGED_EVENT: &str = "app-lock-changed";

#[tauri::command]
pub async fn app_password_status(app: AppHandle) -> Result<AppLockStatusResponse, CommandError> {
    let state = crate::commands::opened_state(&app).await?;
    // Code review P5 #5: on a runtime worker, never the UI thread; the store read hands the
    // worker's other tasks on.
    hub_app::run_store_work(|| state.app_lock_status()).map_err(Into::into)
}

/// 0.0.1 test #171: the content-free facts the lock screen may show while the
/// app is locked (counts and the connection mode only). The store read runs on
/// a worker, never the UI thread.
#[tauri::command]
pub async fn lock_indicators(state: Active) -> Result<LockIndicatorsResponse, CommandError> {
    Ok(hub_app::run_store_work(|| state.lock_indicators()))
}

#[tauri::command]
pub async fn app_password_set(
    current_password: Option<String>,
    new_password: String,
    app: AppHandle,
    state: Active,
) -> Result<AppLockStatusResponse, CommandError> {
    let status = state
        .app_password_set(current_password, new_password)
        .await?;
    crate::lock_settings_commands::forget_platform_key(&state);
    emit(&app, &state, status);
    emit_deadhand_status(&app);
    Ok(status)
}

#[tauri::command]
pub async fn app_password_remove(
    current_password: String,
    app: AppHandle,
    state: Active,
) -> Result<AppLockStatusResponse, CommandError> {
    let status = state.app_password_remove(current_password).await?;
    crate::lock_settings_commands::forget_platform_key(&state);
    emit(&app, &state, status);
    emit_deadhand_status(&app);
    crate::chat_lock_commands::emit_current(&app);
    Ok(status)
}

/// Unlocks the app; the first unlock after a start also starts the network,
/// which waited for the keys. The duress password wipes instead.
#[tauri::command]
pub async fn app_unlock(
    password: String,
    app: AppHandle,
    state: Active,
) -> Result<AppLockStatusResponse, CommandError> {
    let outcome = state.app_unlock(password).await.inspect_err(|error| {
        if let Some(startup) = app.try_state::<crate::startup_recovery::DesktopStartup>() {
            startup.record_unlock_failure(error);
        }
    })?;
    match outcome {
        AppUnlock::Unlocked {
            status,
            keys_opened,
        } => {
            if let Some(startup) = app.try_state::<crate::startup_recovery::DesktopStartup>() {
                startup.set_failure(None);
            }
            emit(&app, &state, status);
            emit_deadhand_status(&app);
            if keys_opened {
                crate::spawn_network_start(app, state.runtime());
            }
            Ok(status)
        }
        AppUnlock::Duress => {
            wipe_and_restart(
                &app,
                &state,
                crate::deadhand_commands::WipeScope::WholeDevice,
            )
            .await?;
            unreachable!("a whole-device wipe restarts the app")
        }
    }
}

/// Locks the UI. A locked app keeps neither broadcasting its screen nor
/// showing a stream: the screen share and the watch stop first (T13).
#[tauri::command]
pub async fn app_lock(
    app: AppHandle,
    state: Active,
) -> Result<AppLockStatusResponse, CommandError> {
    #[cfg(target_os = "android")]
    let change = crate::android_background::begin_notice_privacy_change(&state);
    let status = state.app_lock();
    #[cfg(target_os = "android")]
    if let Some(change) = change {
        // The final status read can fail after the native flag has changed.
        change.finish(state.notice_ui_locked());
    } else if state.notice_ui_locked() {
        crate::push_commands::clear_delivered_notifications();
    }
    let status = status?;
    // Delivered notices show message text and sender names outside this window: a lock must
    // retract them before the lock screen is the only thing the app shows.
    #[cfg(desktop)]
    crate::system_notification::retract_all(&app);
    #[cfg(target_os = "ios")]
    crate::push_commands::clear_delivered_notifications();
    // #173 D5: the Locked chats session closes with the app lock.
    state.chat_lock_close();
    state.screen_share_lock_stop().await;
    // A native mini app view cannot be covered by the lock screen's DOM.
    crate::webxdc::hide_for_lock(&app).await;
    // App lock ends a shown pairing code; restore the standing cover.
    crate::commands::restore_pairing_code_capture(&app, &state);
    emit(&app, &state, status);
    crate::chat_lock_commands::emit_current(&app);
    Ok(status)
}

/// Sends the current status as `app-lock-changed`, for a change made outside
/// these commands (an account created or imported with a password).
pub(crate) fn emit_app_lock_status(app: &AppHandle) {
    if let Some(state) = crate::account_host::current(app.app_handle())
        && let Ok(status) = state.app_lock_status()
    {
        emit(app, &state, status);
    }
}

/// Sends the lock status as the other unlocks do (`lock_settings_commands.rs`).
pub(crate) fn emit_status(
    app: &AppHandle,
    state: &crate::state::DesktopState,
    status: AppLockStatusResponse,
) {
    emit(app, state, status);
}

fn emit(app: &AppHandle, state: &crate::state::DesktopState, status: AppLockStatusResponse) {
    let chat_lock_open = state.chat_lock_session_open();
    crate::mirror_privacy_cover(status.password_set() || chat_lock_open);
    crate::account_events::emit_account(
        app,
        state.event_session_id(),
        APP_LOCK_CHANGED_EVENT,
        &status,
    );
    #[cfg(target_os = "android")]
    crate::android_push::try_pending_accept(app);
}
