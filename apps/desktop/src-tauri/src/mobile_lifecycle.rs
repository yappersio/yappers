use std::time::Duration;

use tauri::{App, AppHandle, Manager, RunEvent};

const EXIT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);

/// The app webview's label (`tauri.conf.json`), as on the desktop.
pub(crate) const MAIN_WINDOW_LABEL: &str = "main";

pub fn install(_app: &mut App) -> tauri::Result<()> {
    Ok(())
}

/// A phone has no tray: its webview is never put to sleep behind a hidden window, so there is no
/// call or share state to watch (the desktop's P3 dormancy watch).
pub(crate) fn spawn_dormancy_watch(
    _app: AppHandle,
    _runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
}

/// A phone's window is never hidden in a tray, so showing it needs no wake.
pub(crate) fn mark_main_window_shown(_app: &AppHandle) {}

pub fn handle_run_event(app: &AppHandle, event: RunEvent) {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if let RunEvent::WindowEvent { event, .. } = &event {
        let foreground = match event {
            tauri::WindowEvent::Suspended => Some(false),
            tauri::WindowEvent::Resumed => Some(true),
            _ => None,
        };
        // Recorded even while a swap runs, so the new account applies it at its open; the open
        // account hears it at once (H1).
        if let Some(state) = foreground
            .and_then(|foreground| crate::account_host::foreground_changed(app, foreground))
        {
            match event {
                tauri::WindowEvent::Suspended => {
                    // #173 D5: the app going to the background closes the Locked chats session.
                    state.mic_test_hidden(true);
                    state.chat_lock_close();
                    crate::chat_lock_commands::emit_current(app);
                    crate::webxdc::close_for_background(app);
                    let app = app.clone();
                    crate::crash_capture::spawn_blocking_logged(move || {
                        if let Some(state) = crate::account_host::current(app.app_handle()) {
                            state.prepare_for_background();
                        }
                    });
                }
                tauri::WindowEvent::Resumed => {
                    // FT-08: a transfer the system paused when the background window ran out
                    // is due again at once.
                    state.mic_test_hidden(false);
                    state.account_foreground();
                    state.app().resume_attachment_transfers();
                }
                _ => {}
            }
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if matches!(
        &event,
        RunEvent::WindowEvent {
            event: tauri::WindowEvent::Resumed,
            ..
        }
    ) && let Some(state) = crate::account_host::current(app.app_handle())
    {
        let generation = state.network_change_generation();
        crate::crash_capture::spawn_logged(async move {
            state.notify_network_change(generation).await;
        });
    }
    // While the window is away the webview is paused and Rust tells of news (#3).
    #[cfg(target_os = "android")]
    if let RunEvent::WindowEvent { event, .. } = &event {
        match event {
            tauri::WindowEvent::Suspended => crate::background_notify::set_background(Some(
                hub_core::time::unix_now_ms_saturating().max(1),
            )),
            tauri::WindowEvent::Resumed => crate::background_notify::set_background(None),
            _ => {}
        }
    }
    if matches!(event, RunEvent::Exit) {
        // FT-08: the transfer service never outlives the app that owns the transfers.
        #[cfg(target_os = "android")]
        crate::android_background::stop_transfer_service();
        let Some(state) = crate::account_host::current(app.app_handle()) else {
            return;
        };
        let outcome = crate::shutdown_on_worker(app, EXIT_SHUTDOWN_TIMEOUT);
        let clean = state.consume_shutdown_outcome(outcome);
        if !clean {
            eprintln!("Hub mobile shutdown completed in a degraded state");
        }
    }
}
