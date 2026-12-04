//! The WebView2 child runner: every setting S0b proved, unchanged. The view is
//! a child of the main window with its own data directory, a dead loopback
//! proxy, no implicit loopback bypass, no DNS and no non-proxied WebRTC UDP.

use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Manager};
use wry::{WebContext, WebView, WebViewBuilderExtWindows};

use super::{Availability, OpenView, ViewIpc, ViewRequest};

pub(super) const NETWORK_BLOCK: &str = "webview2: closed host-owned loopback proxy, no loopback bypass, \
     no DNS resolution and no non-proxied WebRTC UDP";

pub(super) fn availability() -> Availability {
    Availability::yes()
}

pub(super) fn build(app: &AppHandle, request: ViewRequest) -> Result<OpenView, String> {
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
    keep_main_view_following_the_window(&window);
    let mut context = WebContext::new(Some(data_dir.clone()));
    let proxy_port = proxy.port;
    // The probe's debugger port belongs to the app view; the self-test view
    // that closes just before it must not hold the same port.
    let cdp_port = match ipc {
        ViewIpc::App(_) => view_cdp_port(),
        ViewIpc::SelfTest(_) => None,
    };
    let renderer_host = Arc::clone(&host);
    let builder = super::webview_builder(bounds, &host, ipc, &archive, &mut context)
        .with_url(&view_url)
        .with_additional_browser_args(browser_arguments(proxy_port, cdp_port));
    let view = builder
        .build_as_child(&window)
        .map_err(|error| format!("the mini app view could not be built: {error}"))?;
    watch_renderer(&view, renderer_host);
    refuse_dialogs_and_permissions(&view)?;
    let native_visible = native_visible(&view).unwrap_or(false);
    let in_private = in_private_mode(&view);
    Ok(OpenView {
        view,
        _context: context,
        instance,
        data_dir,
        _proxy: proxy,
        native_visible,
        in_private,
        content_rules: None,
    })
}

/// Owner bug 2026-12-04: after a Yapp view closed, resizing the window no longer resized the app.
/// wry 0.55's `Drop` for every WebView2 view, a child one too, detaches the parent window's resize
/// subclass (`dettach_parent_subclass`): that subclass belongs to the main webview, so dropping
/// any Yapp view (the engine self-test's too) left the main webview at its old size. Tauri's own
/// auto-resize (its `Resized` handler sets the webview's bounds) replaces it, and a move tells the
/// engine the window moved, as the lost subclass did, so its popups and IME stay in place. Once
/// per process, before the first child exists; while wry's subclass still lives both size the
/// webview to the same box. Tauri's auto-resize keeps the webview's share of the window as it is
/// now, so a minimized or zero-sized window is skipped and the next build tries again.
fn keep_main_view_following_the_window(window: &tauri::WebviewWindow) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    if INSTALLED.load(Ordering::Acquire) {
        return;
    }
    let minimized = window.is_minimized().unwrap_or(true);
    let size = window
        .inner_size()
        .map(|size| (size.width, size.height))
        .ok();
    if !may_follow_the_window(minimized, size) {
        return;
    }
    let main: &tauri::Webview = window.as_ref();
    if let Err(error) = main.set_auto_resize(true) {
        tracing::warn!(%error, "the main view could not follow the window's size");
        return;
    }
    INSTALLED.store(true, Ordering::Release);
    let moved = window.clone();
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Moved(_)) {
            let _ = moved.with_webview(|webview| {
                // SAFETY: a plain call on the main webview's own controller, on the UI thread.
                let _ = unsafe { webview.controller().NotifyParentWindowPositionChanged() };
            });
        }
    });
}

/// Whether the window's size now is one the main view's share can be taken from.
fn may_follow_the_window(minimized: bool, inner_size: Option<(u32, u32)>) -> bool {
    !minimized && inner_size.is_some_and(|(width, height)| width > 0 && height > 0)
}

/// WebView2 reports a renderer that crashed, was killed or hangs (its own unresponsive detection)
/// as a process failure. The view runs in its own engine process, so only this Yapp is affected;
/// the watchdog closes it and tells the person.
fn watch_renderer(view: &WebView, host: Arc<Mutex<super::HostState>>) {
    use webview2_com::ProcessFailedEventHandler;
    use wry::WebViewExtWindows;
    let handler = ProcessFailedEventHandler::create(Box::new(move |_sender, _args| {
        super::super::mark_renderer_gone(&host);
        Ok(())
    }));
    let mut token = 0_i64;
    if let Err(error) = unsafe { view.webview().add_ProcessFailed(&handler, &mut token) } {
        tracing::warn!(%error, "the Yapp view's process failure event could not be watched");
    }
}

/// Hostile audit YI-3, as Android does: a Yapp opens no engine dialog (`alert`, `confirm`,
/// `prompt`, `beforeunload`) and no permission prompt over the host. With the default dialogs
/// off, WebView2 raises `ScriptDialogOpening`; the handler never accepts, so each dialog
/// answers as dismissed. Every permission request (notifications included) is denied. The
/// view is not shown without both.
fn refuse_dialogs_and_permissions(view: &WebView) -> Result<(), String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PERMISSION_STATE_DENY, ICoreWebView2PermissionRequestedEventArgs,
    };
    use webview2_com::{PermissionRequestedEventHandler, ScriptDialogOpeningEventHandler};
    use wry::WebViewExtWindows;
    let webview = view.webview();
    let refused = |error: windows_core::Error| {
        format!("the mini app view's dialogs and permission prompts could not be refused: {error}")
    };
    unsafe {
        webview
            .Settings()
            .and_then(|settings| settings.SetAreDefaultScriptDialogsEnabled(false))
            .map_err(refused)?;
        let mut token = 0_i64;
        webview
            .add_ScriptDialogOpening(
                &ScriptDialogOpeningEventHandler::create(Box::new(|_sender, _args| Ok(()))),
                &mut token,
            )
            .map_err(refused)?;
        webview
            .add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(
                    |_sender, args: Option<ICoreWebView2PermissionRequestedEventArgs>| {
                        if let Some(args) = args {
                            args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                        }
                        Ok(())
                    },
                )),
                &mut token,
            )
            .map_err(refused)?;
    }
    Ok(())
}

pub(super) fn native_visible(view: &WebView) -> Option<bool> {
    use wry::WebViewExtWindows;
    let controller = view.controller();
    let mut visible = windows_core::BOOL::default();
    let read = unsafe { controller.IsVisible(&mut visible) };
    Some(read.is_ok() && visible.as_bool())
}

/// Whether WebView2 reports this controller as an InPrivate profile.
fn in_private_mode(view: &WebView) -> Option<bool> {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_13;
    use windows_core::Interface;
    use wry::WebViewExtWindows;
    let webview = view.webview().cast::<ICoreWebView2_13>().ok()?;
    let profile = unsafe { webview.Profile() }.ok()?;
    let mut value = windows_core::BOOL::default();
    let read = unsafe { profile.IsInPrivateModeEnabled(&mut value) };
    read.is_ok().then(|| value.as_bool())
}

/// The WebView2 environment arguments S0b proved: a dead proxy, no implicit
/// loopback bypass, no DNS and no non-proxied WebRTC UDP. wry replaces its
/// defaults when this is set, so the three default switches are repeated.
fn browser_arguments(proxy_port: u16, cdp_port: Option<u16>) -> String {
    let mut arguments = format!(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
--proxy-server=http://127.0.0.1:{proxy_port} \
--proxy-bypass-list=\"<-loopback>\" \
--host-resolver-rules=\"MAP * ~NOTFOUND\" \
--disable-background-networking \
--force-webrtc-ip-handling-policy=disable_non_proxied_udp"
    );
    if let Some(port) = cdp_port {
        arguments.push_str(&format!(" --remote-debugging-port={port}"));
    }
    arguments
}

#[cfg(feature = "runtime-e2e")]
fn view_cdp_port() -> Option<u16> {
    std::env::var("HUB_WEBXDC_E2E_VIEW_CDP_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
}

#[cfg(not(feature = "runtime-e2e"))]
fn view_cdp_port() -> Option<u16> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_main_view_follows_the_window_before_any_child_view_exists() {
        let source = include_str!("windows.rs");
        let body = &source[source.find("pub(super) fn build(").unwrap()..];
        let keep = body
            .find("keep_main_view_following_the_window(&window)")
            .unwrap();
        let child = body.find(".build_as_child(&window)").unwrap();
        assert!(
            keep < child,
            "the main view must follow the window before a child view can drop"
        );
        assert!(source.contains("set_auto_resize(true)"));
    }

    #[test]
    fn a_minimized_or_empty_window_waits_for_the_next_build() {
        assert!(may_follow_the_window(false, Some((1280, 800))));
        assert!(!may_follow_the_window(true, Some((1280, 800))));
        assert!(!may_follow_the_window(false, Some((0, 800))));
        assert!(!may_follow_the_window(false, Some((1280, 0))));
        assert!(!may_follow_the_window(false, None));
    }

    #[test]
    fn the_network_block_is_the_s0b_set() {
        let arguments = browser_arguments(40123, None);
        for expected in [
            "--proxy-server=http://127.0.0.1:40123",
            "--proxy-bypass-list=\"<-loopback>\"",
            "--host-resolver-rules=\"MAP * ~NOTFOUND\"",
            "--disable-background-networking",
            "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection",
        ] {
            assert!(arguments.contains(expected), "missing {expected}");
        }
        assert!(!arguments.contains("--remote-debugging-port"));
        assert!(browser_arguments(9, Some(9222)).contains("--remote-debugging-port=9222"));
    }
}
