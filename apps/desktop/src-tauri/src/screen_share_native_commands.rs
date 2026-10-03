//! The native screen capture's commands on macOS (T13, SS8). Each forwards
//! to its `DesktopState` method in `state/screen_share/native.rs`, which says
//! how a native share runs; `src/bridge/screenShareBridge.ts` is the
//! frontend's side. The rest of a native share -- its state, its stop, the
//! stream volume, watching -- uses the commands of `screen_share_commands.rs`.
//!
//! - `screen_share_start_native` shows the system picker for a screen or a
//!   window and goes live with what is picked; its channel carries the share's
//!   events, as `screen_share_start`'s does, and `capture_ended` when the
//!   capture stops on its own.
//! - `screen_share_change_source_native` shows the picker again.
//! - `screen_share_cancel_pick_native` closes an open picker as cancelled:
//!   the webview's Stop while a start or a change of source waits on it.
//! - `screen_share_update_native` takes a new quality, or the sound turned on
//!   or off.
//! - `screen_share_open_capture_settings` opens System Settings at Privacy &
//!   Security > Screen Recording, for a capture refused as
//!   `screen_share_capture_denied`.

use std::sync::Arc;

use tauri::{AppHandle, State, ipc::Channel};
use tauri_plugin_opener::OpenerExt;

use crate::commands::CommandError;
use crate::state::{
    DesktopState, DesktopStateError, NativeShareInput, NativeUpdateInput,
    ScreenShareStartedResponse, SharerEventDto, SharerSink,
};

/// Privacy & Security > Screen Recording in System Settings.
const SCREEN_RECORDING_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

#[tauri::command]
pub async fn screen_share_start_native(
    request: NativeShareInput,
    events: Channel<SharerEventDto>,
    state: State<'_, DesktopState>,
) -> Result<ScreenShareStartedResponse, CommandError> {
    let sink: SharerSink = Arc::new(move |event| events.send(event).is_ok());
    state
        .screen_share_start_native(request, sink)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn screen_share_change_source_native(
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    state
        .screen_share_change_source_native()
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub fn screen_share_cancel_pick_native(state: State<'_, DesktopState>) {
    state.screen_share_cancel_pick_native();
}

#[tauri::command]
pub async fn screen_share_update_native(
    request: NativeUpdateInput,
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    state
        .screen_share_update_native(request)
        .await
        .map_err(Into::into)
}

/// Opens System Settings where Screen Recording is allowed; the address is
/// this one only, never the page's.
#[tauri::command]
pub fn screen_share_open_capture_settings(app: AppHandle) -> Result<(), CommandError> {
    app.opener()
        .open_url(SCREEN_RECORDING_SETTINGS, None::<&str>)
        .map_err(|_| DesktopStateError::screen_share_capture_failed().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_native_command_is_registered_for_macos() {
        let source = include_str!("lib.rs");
        let handler = source
            .split_once(".invoke_handler(tauri::generate_handler![")
            .and_then(|(_, rest)| rest.split_once("])"))
            .map(|(handler, _)| handler)
            .expect("Tauri handler list is present");
        for command in [
            "screen_share_start_native",
            "screen_share_change_source_native",
            "screen_share_update_native",
            "screen_share_open_capture_settings",
        ] {
            let at = handler
                .find(&format!("screen_share_native_commands::{command},"))
                .unwrap_or_else(|| panic!("missing command registration: {command}"));
            assert!(
                handler[..at]
                    .trim_end()
                    .ends_with("#[cfg(target_os = \"macos\")]"),
                "{command} is registered for macOS only"
            );
        }
    }

    #[test]
    fn the_settings_address_is_screen_recording() {
        assert!(SCREEN_RECORDING_SETTINGS.starts_with("x-apple.systempreferences:"));
        assert!(SCREEN_RECORDING_SETTINGS.ends_with("Privacy_ScreenCapture"));
    }
}
