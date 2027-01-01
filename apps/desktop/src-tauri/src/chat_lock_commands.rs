//! #173: the eight chat-lock commands and the `chat-lock-changed` event. Every command forwards
//! to `state/chat_lock.rs`; the gate's platform prompt and app password check live there, never in
//! the webview. Each change sends the whole [`ChatLockStatus`], ordered by its `seq`, as
//! `app-lock-changed` does.

use serde::Deserialize;
use tauri::{AppHandle, Manager};

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::{ChatLockGate, ChatLockSession, ChatLockStatus, DesktopState};

pub(crate) const CHAT_LOCK_CHANGED_EVENT: &str = "chat-lock-changed";

/// The localized words the host shows in its own prompt, from the catalog. `usePassword` makes
/// the gate skip the platform prompt and ask for the app password.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatLockGateCopy {
    reason: String,
    use_password: bool,
}

impl ChatLockGateCopy {
    fn reason(&self) -> &str {
        let reason = self.reason.trim();
        if reason.is_empty() || reason.chars().count() > 256 {
            "Open your locked chats"
        } else {
            reason
        }
    }
}

#[tauri::command]
pub async fn chat_lock_status(
    refresh_device_auth: Option<bool>,
    state: Active,
) -> Result<ChatLockStatus, CommandError> {
    state
        .chat_lock_status(refresh_device_auth.unwrap_or(false))
        .await
}

/// Real input while the Locked view is open: the webview sends it from the app lock's input
/// events, at most once a minute. It carries no setting and no duration: the host owns the limit.
#[tauri::command]
pub async fn chat_lock_touch(app: AppHandle, state: Active) -> Result<(), CommandError> {
    if state.chat_lock_touch() {
        arm_idle_close(&app, &state);
    }
    Ok(())
}

#[tauri::command]
pub async fn chat_lock_open(
    password: Option<String>,
    copy: ChatLockGateCopy,
    app: AppHandle,
    state: Active,
) -> Result<ChatLockSession, CommandError> {
    let session = state
        .chat_lock_open(ChatLockGate {
            password,
            use_password: copy.use_password,
            reason: copy.reason().to_owned(),
        })
        .await?;
    let _ = state
        .screen_share_stop_control(hub_app::ControlEnd::ChatLocked)
        .await;
    arm_idle_close(&app, &state);
    emit(&app, &state, &session.status);
    Ok(session)
}

#[tauri::command]
pub async fn chat_lock_open_with_code(
    code: String,
    app: AppHandle,
    state: Active,
) -> Result<ChatLockSession, CommandError> {
    if code.chars().count() > 256 {
        return Err(CommandError::from_code("chat_lock_no_match"));
    }
    let session = state.chat_lock_open_with_code(&code).await?;
    let _ = state
        .screen_share_stop_control(hub_app::ControlEnd::ChatLocked)
        .await;
    arm_idle_close(&app, &state);
    emit(&app, &state, &session.status);
    Ok(session)
}

#[tauri::command]
pub async fn chat_lock_close(
    app: AppHandle,
    state: Active,
) -> Result<ChatLockStatus, CommandError> {
    state.chat_lock_close();
    state.disarm_chat_lock_idle_close();
    let status = state.chat_lock_event_status().await?;
    emit(&app, &state, &status);
    Ok(status)
}

#[tauri::command]
pub async fn chat_lock_set(
    chat: String,
    locked: bool,
    password: Option<String>,
    copy: ChatLockGateCopy,
    app: AppHandle,
    state: Active,
) -> Result<ChatLockStatus, CommandError> {
    #[cfg(target_os = "android")]
    let notice_change = crate::android_background::begin_notice_privacy_change(&state);
    let status = state
        .chat_lock_set(
            &chat,
            locked,
            ChatLockGate {
                password,
                use_password: copy.use_password,
                reason: copy.reason().to_owned(),
            },
        )
        .await?;
    if locked {
        // A notice for this chat was delivered with its text before the lock; the lock covers
        // the window, not the OS notification centre. Clear every delivered notice rather than
        // guess a platform's per-conversation tag for a locked Space's channels.
        #[cfg(desktop)]
        crate::system_notification::retract_all(&app);
        #[cfg(target_os = "ios")]
        crate::push_commands::clear_delivered_notifications();
    }
    #[cfg(target_os = "android")]
    if let Some(change) = notice_change {
        change.finish(locked);
    } else if locked {
        crate::push_commands::clear_delivered_notifications();
    }
    arm_idle_close(&app, &state);
    emit(&app, &state, &status);
    Ok(status)
}

#[tauri::command]
pub async fn chat_lock_set_code(
    code: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<ChatLockSession, CommandError> {
    #[cfg(target_os = "android")]
    let notice_change = crate::android_background::begin_notice_privacy_change(&state);
    let session = state.chat_lock_set_code(code.as_deref()).await?;
    #[cfg(target_os = "android")]
    if let Some(change) = notice_change {
        change.finish(false);
    }
    arm_idle_close(&app, &state);
    emit(&app, &state, &session.status);
    Ok(session)
}

#[tauri::command]
pub async fn chat_lock_set_entry_hidden(
    hidden: bool,
    app: AppHandle,
    state: Active,
) -> Result<ChatLockSession, CommandError> {
    #[cfg(target_os = "android")]
    let notice_change = crate::android_background::begin_notice_privacy_change(&state);
    let session = state.chat_lock_set_entry_hidden(hidden).await?;
    #[cfg(target_os = "android")]
    if let Some(change) = notice_change {
        change.finish(hidden);
    } else if hidden {
        crate::push_commands::clear_delivered_notifications();
    }
    arm_idle_close(&app, &state);
    emit(&app, &state, &session.status);
    Ok(session)
}

#[tauri::command]
pub async fn chat_lock_reset_code(
    password: Option<String>,
    copy: ChatLockGateCopy,
    app: AppHandle,
    state: Active,
) -> Result<ChatLockStatus, CommandError> {
    #[cfg(target_os = "android")]
    let notice_change = crate::android_background::begin_notice_privacy_change(&state);
    let status = state
        .chat_lock_reset_code(ChatLockGate {
            password,
            use_password: copy.use_password,
            reason: copy.reason().to_owned(),
        })
        .await?;
    #[cfg(target_os = "android")]
    if let Some(change) = notice_change {
        change.finish(false);
    }
    arm_idle_close(&app, &state);
    emit(&app, &state, &status);
    Ok(status)
}

/// Arms the host's one idle-close task after a command that recorded real activity; an idle
/// close is announced with the same event every other change uses, whoever finds it first.
fn arm_idle_close(app: &AppHandle, state: &DesktopState) {
    let app = app.clone();
    state.arm_chat_lock_idle_close(move || emit_current(&app));
}

fn emit(app: &AppHandle, state: &crate::state::DesktopState, status: &ChatLockStatus) {
    // The mobile privacy cover stays on while a locked chat's content is on screen.
    crate::mirror_privacy_cover(status.app_password || status.session_open);
    crate::account_events::emit_account(
        app,
        state.event_session_id(),
        CHAT_LOCK_CHANGED_EVENT,
        status,
    );
}

/// Reads the status and sends it as `chat-lock-changed`; for a close made outside these commands
/// (the app lock, the window going away) that the UI must hear.
pub(crate) fn emit_current(app: &AppHandle) {
    let app = app.clone();
    crate::crash_capture::spawn_logged(async move {
        let Some(state) = crate::account_host::current(app.app_handle()) else {
            return;
        };
        if let Ok(status) = state.chat_lock_event_status().await {
            emit(&app, &state, &status);
        }
    });
}
