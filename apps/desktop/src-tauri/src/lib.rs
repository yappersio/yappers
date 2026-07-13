mod commands;
mod state;

use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            app.manage(state::DesktopState::open(None)?);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![commands::get_app_snapshot])
        .run(tauri::generate_context!())
        .expect("desktop runtime failed");
}
