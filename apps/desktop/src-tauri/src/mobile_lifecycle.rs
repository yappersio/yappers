use std::time::Duration;

use tauri::{App, AppHandle, Manager, RunEvent};

use crate::state::DesktopState;

const EXIT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);

pub fn install(_app: &mut App) -> tauri::Result<()> {
    Ok(())
}

pub fn handle_run_event(app: &AppHandle, event: RunEvent) {
    if matches!(event, RunEvent::Exit) {
        let outcome = tauri::async_runtime::block_on(async {
            tokio::time::timeout(
                EXIT_SHUTDOWN_TIMEOUT,
                app.state::<DesktopState>().shutdown_network(),
            )
            .await
            .ok()
        });
        let clean = app
            .state::<DesktopState>()
            .consume_shutdown_outcome(outcome);
        if !clean {
            eprintln!("Hub mobile shutdown completed in a degraded state");
        }
    }
}
