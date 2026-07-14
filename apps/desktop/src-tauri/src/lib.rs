mod commands;
mod network;
mod projection;
mod state;

use tauri::{AppHandle, Manager};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .setup(|app| {
            app.manage(state::DesktopState::open(None)?);
            spawn_account_state_listener(app.handle().clone());
            spawn_network_start(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_app_snapshot,
            commands::create_account,
            commands::import_account,
            commands::enable_device_admin,
            commands::start_device_pairing,
            commands::resume_device_pairing,
            commands::cancel_device_pairing,
            commands::approve_pairing,
            commands::publish_friend_code,
            commands::request_friend,
            commands::accept_contact,
            commands::send_packet,
            commands::get_recent_activity,
            commands::get_activity_page,
            commands::retry_delivery,
            commands::cancel_delivery,
            commands::revoke_device,
            commands::ignore_contact,
            commands::block_contact,
            commands::update_profile
        ])
        .build(tauri::generate_context!())
        .expect("desktop runtime build failed");
    app.run(|app, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            let _ = tauri::async_runtime::block_on(
                app.state::<state::DesktopState>().shutdown_network(),
            );
        }
    });
}

fn spawn_network_start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Some(revision) = app.state::<state::DesktopState>().start_network().await {
            commands::emit_revision(&app, revision);
        }
    });
}

fn spawn_account_state_listener(app: AppHandle) {
    let mut changes = app
        .state::<state::DesktopState>()
        .subscribe_account_state_changes();
    tauri::async_runtime::spawn(async move {
        loop {
            let change = match changes.recv().await {
                Ok(change) => Some(change),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            };
            if let Some(revision) = app
                .state::<state::DesktopState>()
                .apply_account_state_change(change)
                .await
            {
                commands::emit_revision(&app, revision);
            }
        }
    });
}
