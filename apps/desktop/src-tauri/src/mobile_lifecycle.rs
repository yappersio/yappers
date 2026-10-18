use std::time::Duration;

use tauri::{App, AppHandle, Manager, RunEvent};

use crate::state::DesktopState;

const EXIT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);

pub fn install(_app: &mut App) -> tauri::Result<()> {
    Ok(())
}

pub fn handle_run_event(app: &AppHandle, event: RunEvent) {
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
        let Some(state) = app.try_state::<DesktopState>() else {
            return;
        };
        let outcome = tauri::async_runtime::block_on(async {
            tokio::time::timeout(EXIT_SHUTDOWN_TIMEOUT, state.shutdown_network())
                .await
                .ok()
        });
        let clean = state.consume_shutdown_outcome(outcome);
        if !clean {
            eprintln!("Hub mobile shutdown completed in a degraded state");
        }
    }
}
