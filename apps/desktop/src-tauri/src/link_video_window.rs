//! Whether the yappers.io video wrapper page is really there. On macOS the app's own origin gives
//! YouTube no usable Referer, so YouTube plays inside an https wrapper page on our domain; until
//! that page is published the domain redirects elsewhere and the player must open the browser
//! instead. The bridge coalesces requests and retries failures. Never follow redirects.
//! Nothing here creates a webview: the wrapper is an ordinary iframe in the page.

/// The wrapper page, on the catalog's own host.
const WRAPPER_URL: &str = "https://yappers.io/embed/video/";

/// Whether the wrapper answers 200 on our own host (not a redirect).
#[tauri::command]
pub async fn link_video_wrapper_available() -> bool {
    crate::webxdc_catalog::answers_directly(WRAPPER_URL).await
}
