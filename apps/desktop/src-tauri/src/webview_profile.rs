//! The WebView profile folder this process uses, set once before startup opens the
//! store: Start fresh and the deadhand move or delete it with the data folder, so the
//! new account does not start with the old inbox or UI storage.

use std::path::PathBuf;
use std::sync::OnceLock;

static PROFILE: OnceLock<PathBuf> = OnceLock::new();

/// Records the profile folder the window config or the mobile runtime uses.
pub(crate) fn install(path: PathBuf) {
    let _ = PROFILE.set(path);
}

/// The profile folder, once the start found one.
pub(crate) fn current() -> Option<PathBuf> {
    PROFILE.get().cloned()
}

/// Android keeps WebView data in `app_webview` beside the app's files folder.
#[cfg(target_os = "android")]
pub(crate) fn mobile_profile<R: tauri::Runtime>(app: &tauri::App<R>) -> Option<PathBuf> {
    use tauri::Manager;
    app.path()
        .app_data_dir()
        .ok()
        .map(|data| data.join("app_webview"))
}

/// iOS keeps WKWebView's default data store under the bundle identifier in the
/// container's `Library/WebKit`.
#[cfg(target_os = "ios")]
pub(crate) fn mobile_profile<R: tauri::Runtime>(app: &tauri::App<R>) -> Option<PathBuf> {
    use tauri::Manager;
    let home = app.path().home_dir().ok()?;
    Some(
        home.join("Library")
            .join("WebKit")
            .join(&app.config().identifier),
    )
}
