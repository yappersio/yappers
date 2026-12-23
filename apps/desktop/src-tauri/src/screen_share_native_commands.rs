//! The native screen capture's commands on macOS (T13, SS8) and Windows
//! (decision 2026-11-21). Each forwards
//! to its `DesktopState` method in `state/screen_share/native.rs`, which says
//! how a native share runs; `src/bridge/screenShareBridge.ts` is the
//! frontend's side. The rest of a native share -- its state, its stop, the
//! stream volume, watching -- uses the commands of `screen_share_commands.rs`.
//!
//! - `screen_share_start_native` shows the system picker for a screen or a
//!   window and goes live with what is picked; its channel carries the share's
//!   events, as `screen_share_start`'s does, and `capture_ended` when the
//!   capture stops on its own.
//! - `screen_share_native_sources` (Windows) lists the monitors or the
//!   windows the app's own picker offers, with thumbnails; the id of the one
//!   the person picks goes with `screen_share_start_native` or
//!   `screen_share_change_source_native`.
//! - `screen_share_change_source_native` shows the picker again, or shares
//!   the app's own picker's choice.
//! - `screen_share_cancel_pick_native` closes an open picker as cancelled:
//!   the webview's Stop while a start or a change of source waits on it.
//! - `screen_share_update_native` takes a new quality, or the sound turned on
//!   or off.
//! - `screen_share_open_capture_settings` (macOS) opens System Settings at
//!   Privacy & Security > Screen Recording, for a capture refused as
//!   `screen_share_capture_denied`.

use std::sync::Arc;

#[cfg(target_os = "macos")]
use tauri::AppHandle;
use tauri::ipc::Channel;
#[cfg(target_os = "macos")]
use tauri_plugin_opener::OpenerExt;

use crate::account_host::Active;
use crate::command_error::CommandError;
#[cfg(target_os = "macos")]
use crate::state::DesktopStateError;
use crate::state::{
    NativeChangeInput, NativePreviewDto, NativeShareInput, NativeUpdateInput,
    ScreenShareStartedResponse, SharerEventDto, SharerSink,
};

/// Privacy & Security > Screen Recording in System Settings.
#[cfg(target_os = "macos")]
const SCREEN_RECORDING_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

#[tauri::command]
pub async fn screen_share_start_native(
    request: NativeShareInput,
    events: Channel<SharerEventDto>,
    state: Active,
) -> Result<ScreenShareStartedResponse, CommandError> {
    let sink: SharerSink = Arc::new(move |event| events.send(event).is_ok());
    state
        .screen_share_start_native(request, sink)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn screen_share_native_preview(
    generation: String,
    state: Active,
) -> Result<NativePreviewDto, CommandError> {
    state
        .screen_share_native_preview(&generation)
        .map_err(Into::into)
}

#[tauri::command]
pub async fn screen_share_change_source_native(
    request: Option<NativeChangeInput>,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_change_source_native(request.unwrap_or_default())
        .await
        .map_err(Into::into)
}

/// The monitors or windows the app's own picker offers, with thumbnails.
#[cfg(target_os = "windows")]
#[tauri::command]
pub async fn screen_share_native_sources(
    request: crate::state::NativeSourcesInput,
    state: Active,
) -> Result<Vec<crate::state::NativeSourceDto>, CommandError> {
    state
        .screen_share_native_sources(request)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub fn screen_share_cancel_pick_native(state: Active) {
    state.screen_share_cancel_pick_native();
}

#[tauri::command]
pub async fn screen_share_update_native(
    request: NativeUpdateInput,
    state: Active,
) -> Result<(), CommandError> {
    state
        .screen_share_update_native(request)
        .await
        .map_err(Into::into)
}

/// Opens System Settings where Screen Recording is allowed; the address is
/// this one only, never the page's.
#[cfg(target_os = "macos")]
#[tauri::command]
pub fn screen_share_open_capture_settings(app: AppHandle) -> Result<(), CommandError> {
    app.opener()
        .open_url(SCREEN_RECORDING_SETTINGS, None::<&str>)
        .map_err(|_| DesktopStateError::screen_share_capture_failed().into())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn the_settings_address_is_screen_recording() {
        assert!(SCREEN_RECORDING_SETTINGS.starts_with("x-apple.systempreferences:"));
        assert!(SCREEN_RECORDING_SETTINGS.ends_with("Privacy_ScreenCapture"));
    }
}
