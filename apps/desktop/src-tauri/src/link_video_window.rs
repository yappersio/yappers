//! macOS YouTube playback uses the system browser. Tauri 2.11.5 injects IPC into
//! external webviews even without capabilities, and its channel fetch bypasses the
//! remote-origin ACL. A local iframe also fails YouTube's Referer requirement on
//! `tauri://localhost`. Never create a remote Tauri webview for this player.

/// Whether YouTube playback must leave the app for the system browser.
#[tauri::command]
pub fn link_video_browser_required() -> bool {
    cfg!(target_os = "macos")
}

#[cfg(test)]
mod tests {
    #[test]
    fn macos_routes_youtube_to_the_system_browser() {
        assert_eq!(
            super::link_video_browser_required(),
            cfg!(target_os = "macos")
        );
    }
}
