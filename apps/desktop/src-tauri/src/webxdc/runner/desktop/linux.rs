//! The WebKitGTK child runner (X11): wry's ephemeral context (a separate data
//! manager, no persisted profile), the closed host-owned proxy, and the engine
//! switches that remove DNS prefetch, WebRTC, media capture and the page cache
//! before the app document loads. The `xdc` scheme is registered on that ephemeral context
//! only. A Wayland session has no X11 window handle for wry's child view, so
//! the app starts on XWayland where one is offered (`prefer_x11_backend`);
//! without an X display the feature stays off.

use tauri::{AppHandle, Manager};
use webkit2gtk::{
    PermissionRequestExt, SettingsExt, WebContextExt, WebViewExt as WebkitViewExt,
    WebsiteDataManagerExt,
};
use wry::{ProxyConfig, ProxyEndpoint, WebContext, WebView, WebViewExtUnix};

use super::{Availability, OpenView, ViewRequest};

pub(super) const NETWORK_BLOCK: &str = "webkitgtk: an ephemeral context behind a closed host-owned \
     loopback proxy, with WebRTC, media capture, DNS prefetch and the page cache off";

const LINUX_X11_REQUIRED: &str = "Yapps need X11 on Linux: wry's child WebKitGTK view needs an X11 window handle.      Yappers starts on XWayland by itself; this session has no X display, or GDK_BACKEND chose another backend.";

pub(super) fn availability() -> Availability {
    let backend = std::env::var("GDK_BACKEND").ok();
    let display = std::env::var_os("DISPLAY").is_some();
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    if super::linux_x11_session(backend.as_deref(), display, wayland) {
        Availability::yes()
    } else {
        Availability::no(LINUX_X11_REQUIRED)
    }
}

pub(super) fn build(app: &AppHandle, request: ViewRequest) -> Result<OpenView, String> {
    if !availability().available {
        return Err(LINUX_X11_REQUIRED.to_owned());
    }
    let ViewRequest {
        bounds,
        instance,
        data_dir,
        view_url,
        archive,
        host,
        ipc,
        proxy,
    } = request;
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "the main window is unavailable".to_owned())?;
    let mut context = WebContext::new(Some(data_dir.clone()));
    let builder = super::webview_builder(bounds, &host, ipc, &archive, &mut context)
        .with_url("about:blank")
        .with_proxy_config(ProxyConfig::Http(ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: proxy.port.to_string(),
        }));
    let view = builder
        .build_as_child(&window)
        .map_err(|error| format!("the mini app view could not be built: {error}"))?;
    let webkit = view.webview();
    // The view shows only about:blank until here; without its settings the
    // engine block cannot be applied, so the app document never loads.
    let settings = webkit
        .settings()
        .ok_or_else(|| "the mini app view has no WebKit settings to turn WebRTC off".to_owned())?;
    settings.set_enable_dns_prefetching(false);
    settings.set_enable_webrtc(false);
    settings.set_enable_media_stream(false);
    settings.set_enable_page_cache(false);
    // A Yapp's requestFullscreen would otherwise put the whole Yappers window in full screen.
    settings.set_enable_fullscreen(false);
    webkit.connect_enter_fullscreen(|_view| true);
    // And its print command would open the GTK print dialog over the host.
    webkit.connect_print(|_view, _operation| true);
    // Hostile audit YI-3, as Android does: no engine dialog over the host -- each one is handled
    // here unanswered, so `alert` returns, `confirm` is false and `prompt` is null -- and every
    // permission request (notifications included) is denied.
    webkit.connect_script_dialog(|_view, _dialog| true);
    webkit.connect_permission_request(|_view, request| {
        request.deny();
        true
    });
    if let Some(manager) = webkit
        .context()
        .and_then(|context| context.website_data_manager())
    {
        manager.set_itp_enabled(true);
    }
    // Report the engine's own data manager, not the intent: an ephemeral
    // context is the only thing that proves no profile is written.
    let in_private = webkit
        .context()
        .and_then(|context| context.website_data_manager())
        .map(|manager| manager.is_ephemeral());
    view.load_url(&view_url)
        .map_err(|error| format!("the mini app document could not be loaded: {error}"))?;
    Ok(OpenView {
        view,
        _context: context,
        instance,
        data_dir,
        _proxy: proxy,
        native_visible: true,
        in_private,
        content_rules: None,
    })
}

pub(super) fn native_visible(_view: &WebView) -> Option<bool> {
    None
}
