//! YouTube links on macOS. The app's page runs from `tauri://localhost`,
//! from which WebKit sends no `Referer`, and YouTube's embedded player now
//! refuses an embedder without one ("Video player configuration error",
//! error 153) -- in an iframe and loaded on its own alike; its `origin` and
//! `widget_referrer` parameters do not stand in for the header. YouTube's
//! watch page has no such rule, so on macOS a YouTube embed plays in a small
//! window of its own that loads the watch page at the link's start time.
//! Windows (`https://tauri.localhost`) and Linux keep the embedded player.
//!
//! The window:
//! - is built here from a checked video id and start, never from an address
//!   the page names; it gets no capability, so its page reaches no command;
//! - keeps no cookie or storage past its close (a non-persistent store);
//! - never gets the microphone or the camera: wry's UI delegate grants every
//!   media request without a prompt, so the window gets its own, which
//!   refuses them, before it leaves `about:blank` for YouTube;
//! - stays on YouTube's own pages: any other navigation, in a frame too, is
//!   cancelled;
//! - belongs to one embed (its owner): one window at a time, a new one closes
//!   the last, the embed's Stop or its message going away closes it, and the
//!   app lock closes it. Whichever way it closes, `link-video-closed` names
//!   its owner, so the embed shows its card again;
//! - stops playing when it closes: wry keeps a closed window's web view
//!   alive, so its page is emptied once the window is destroyed.

/// Whether a YouTube embed plays in a window of its own on this platform.
#[tauri::command]
pub fn link_video_window_supported() -> bool {
    cfg!(target_os = "macos") && !crate::runtime_background::enabled()
}

#[cfg(target_os = "macos")]
pub(crate) use macos::close_link_video_windows;

/// The macOS window and its commands (Tauri registers a command by its own
/// module's path).
#[cfg(target_os = "macos")]
pub(crate) mod macos {
    use std::sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    };

    use std::{cell::RefCell, collections::HashMap};

    use block2::DynBlock;
    use objc2::{
        MainThreadMarker, MainThreadOnly, available, define_class, msg_send,
        rc::Retained,
        runtime::{NSObject, NSObjectProtocol, ProtocolObject},
    };
    use objc2_foundation::ns_string;
    use objc2_web_kit::{
        WKFrameInfo, WKMediaCaptureType, WKPermissionDecision, WKSecurityOrigin, WKUIDelegate,
        WKWebView,
    };
    use serde::Serialize;
    use tauri::{
        AppHandle, Emitter, Manager, State, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent,
    };

    use crate::state::DesktopState;
    use crate::window_lifecycle::MAIN_WINDOW_LABEL;

    /// Names the owner of a window that closed, whichever way it closed.
    pub(crate) const LINK_VIDEO_CLOSED_EVENT: &str = "link-video-closed";
    /// Every video window's label starts so; a number follows.
    const LABEL_PREFIX: &str = "link-video-";
    /// A start time is at most this many seconds (as `embedModel.ts` reads it).
    const MAX_START_SECONDS: u32 = 43_200;
    const MAX_OWNER_CHARS: usize = 64;
    /// YouTube's own hosts, the consent page included.
    const ALLOWED_HOSTS: [&str; 4] = [
        "youtube.com",
        "www.youtube.com",
        "m.youtube.com",
        "consent.youtube.com",
    ];

    /// The open window's label and its owner.
    static OPEN: Mutex<Option<(String, String)>> = Mutex::new(None);
    static NEXT: AtomicU64 = AtomicU64::new(1);

    thread_local! {
        /// Each window's web view and its UI delegate, by its label: a web
        /// view holds its delegate weakly. Used on the main thread only, as
        /// both are; a window's go when it is destroyed ([`empty_closed`]).
        static GUARDED: RefCell<HashMap<String, Guarded>> = RefCell::default();
    }

    /// A window's web view, and the UI delegate it holds weakly.
    struct Guarded {
        web_view: Retained<WKWebView>,
        _delegate: Retained<NoMediaDelegate>,
    }

    /// The window `label` was destroyed: wry keeps its web view alive, and
    /// the page in it would play on unseen. Its media is suspended -- paused,
    /// and kept from resuming whatever the page does (macOS 12 and later) --
    /// and it gets an empty page, which unloads YouTube's. Runs on the main
    /// thread.
    fn empty_closed(label: &str) {
        let Some(guarded) = GUARDED.with_borrow_mut(|guarded| guarded.remove(label)) else {
            return;
        };
        if available!(macos = 12.0) {
            // SAFETY: on the main thread, a web view this module kept; no
            // completion handler is needed.
            unsafe {
                guarded
                    .web_view
                    .setAllMediaPlaybackSuspended_completionHandler(true, None);
            }
        }
        // SAFETY: as above; an empty HTML string with no base URL loads
        // nothing from anywhere.
        let _ = unsafe {
            guarded
                .web_view
                .loadHTMLString_baseURL(ns_string!(""), None)
        };
    }

    define_class!(
        /// The window's UI delegate: it refuses the page the microphone and
        /// the camera, and offers nothing else (no new windows, no file
        /// panels).
        // SAFETY: NSObject has no subclassing requirements, and the class
        // implements no `Drop`.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "HubLinkVideoUIDelegate"]
        struct NoMediaDelegate;

        // SAFETY: NSObject's protocol, which NSObject implements.
        unsafe impl NSObjectProtocol for NoMediaDelegate {}

        // SAFETY: the selector and argument types are WKUIDelegate's, as
        // WebKit declares them; WebKit calls it on the main thread with a
        // decision handler valid for the call.
        unsafe impl WKUIDelegate for NoMediaDelegate {
            #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
            fn request_media_capture_permission(
                &self,
                _web_view: &WKWebView,
                _origin: &WKSecurityOrigin,
                _frame: &WKFrameInfo,
                _kind: WKMediaCaptureType,
                decision: &DynBlock<dyn Fn(WKPermissionDecision)>,
            ) {
                decision.call((MEDIA_DECISION,));
            }
        }
    );

    /// What the window answers every page that asks for the microphone or
    /// the camera.
    const MEDIA_DECISION: WKPermissionDecision = WKPermissionDecision::Deny;

    impl NoMediaDelegate {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(());
            // SAFETY: NSObject's `init` on a freshly allocated instance.
            unsafe { msg_send![super(this), init] }
        }
    }

    /// Gives the window's web view a [`NoMediaDelegate`], kept under
    /// `label`, then loads `url`. Both go through the event loop in this
    /// order, so the page never runs before the delegate is in place; the
    /// load is not asked for inside the delegate's closure, which holds the
    /// window store the load needs.
    fn guard_then_load(window: &tauri::WebviewWindow, label: &str, url: Url) {
        let label = label.to_owned();
        let installed = window.with_webview(move |webview| {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let delegate = NoMediaDelegate::new(mtm);
            // SAFETY: on macOS the platform web view is the window's
            // WKWebView, alive while the window is; it is retained here and
            // stays in GUARDED until the window is destroyed.
            let Some(web_view) = (unsafe { Retained::retain(webview.inner().cast::<WKWebView>()) })
            else {
                return;
            };
            // SAFETY: on the main thread; the web view holds the delegate
            // weakly, and GUARDED keeps it as long as the web view.
            unsafe { web_view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate))) };
            GUARDED.with_borrow_mut(|guarded| {
                guarded.insert(
                    label,
                    Guarded {
                        web_view,
                        _delegate: delegate,
                    },
                )
            });
        });
        if installed.is_err() || window.navigate(url).is_err() {
            let _ = window.close();
        }
    }

    /// A refusal, in the `{ code }` shape every command's error takes:
    /// `link_video_invalid` (no YouTube video, start or owner),
    /// `link_video_unavailable` (the window did not open) or `app_locked`.
    #[derive(Debug, Serialize)]
    pub(crate) struct LinkVideoError {
        code: &'static str,
    }

    const fn invalid() -> LinkVideoError {
        LinkVideoError {
            code: "link_video_invalid",
        }
    }

    const fn unavailable() -> LinkVideoError {
        LinkVideoError {
            code: "link_video_unavailable",
        }
    }

    /// The watch page of `video_id` at `start` seconds; `None` for a video id
    /// or a start that is no YouTube one.
    pub(super) fn watch_url(video_id: &str, start: Option<u32>) -> Option<Url> {
        let id_ok = video_id.len() == 11
            && video_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        if !id_ok || start.is_some_and(|start| start == 0 || start > MAX_START_SECONDS) {
            return None;
        }
        let start = start.map_or_else(String::new, |start| format!("&t={start}s"));
        Url::parse(&format!(
            "https://www.youtube.com/watch?v={video_id}{start}"
        ))
        .ok()
    }

    /// Whether the window may go to `url`: YouTube's own pages, and the blank
    /// documents its frames start from.
    pub(super) fn allowed(url: &Url) -> bool {
        match url.scheme() {
            "https" => url
                .host_str()
                .is_some_and(|host| ALLOWED_HOSTS.contains(&host)),
            "about" => matches!(url.path(), "blank" | "srcdoc"),
            _ => false,
        }
    }

    fn owner_ok(owner: &str) -> bool {
        (1..=MAX_OWNER_CHARS).contains(&owner.len())
            && owner
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    }

    /// Closes the open window, if `owner` owns it (any owner for `None`).
    fn close(app: &AppHandle, owner: Option<&str>) {
        let open = {
            let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
            if open
                .as_ref()
                .is_some_and(|(_, held)| owner.is_none_or(|owner| owner == held))
            {
                open.take()
            } else {
                None
            }
        };
        if let Some((label, _)) = open
            && let Some(window) = app.get_webview_window(&label)
        {
            let _ = window.close();
        }
    }

    /// Plays `video_id` from `start` seconds in a window of its own, for the
    /// embed `owner`, closing a window another embed opened. Refused while
    /// the app is locked.
    #[tauri::command]
    pub(crate) fn link_video_open(
        video_id: String,
        start: Option<u32>,
        owner: String,
        app: AppHandle,
        state: State<'_, DesktopState>,
    ) -> Result<(), LinkVideoError> {
        if crate::runtime_background::enabled() {
            return Err(unavailable());
        }
        if state.require_app_unlocked().is_err() {
            return Err(LinkVideoError { code: "app_locked" });
        }
        let url = watch_url(&video_id, start).ok_or_else(invalid)?;
        if !owner_ok(&owner) {
            return Err(invalid());
        }
        close(&app, None);
        let label = format!("{LABEL_PREFIX}{}", NEXT.fetch_add(1, Ordering::Relaxed));
        // The window opens blank and goes to YouTube once its own UI
        // delegate is in place (`guard_then_load`).
        let blank = Url::parse("about:blank").map_err(|_| unavailable())?;
        let mut builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(blank))
            .title("YouTube")
            .inner_size(800.0, 500.0)
            .min_inner_size(400.0, 260.0)
            .incognito(true)
            .disable_drag_drop_handler()
            .on_navigation(allowed);
        if let Some(main) = app.get_webview_window(MAIN_WINDOW_LABEL) {
            builder = builder.parent(&main).map_err(|_| unavailable())?;
        }
        let window = builder.build().map_err(|_| unavailable())?;
        *OPEN.lock().unwrap_or_else(PoisonError::into_inner) = Some((label.clone(), owner.clone()));
        guard_then_load(&window, &label, url);
        let closed = app.clone();
        window.on_window_event(move |event| {
            if matches!(event, WindowEvent::Destroyed) {
                let emptied = label.clone();
                let _ = closed.run_on_main_thread(move || empty_closed(&emptied));
                let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
                if open.as_ref().is_some_and(|(held, _)| *held == label) {
                    *open = None;
                }
                drop(open);
                let _ = closed.emit(LINK_VIDEO_CLOSED_EVENT, &owner);
            }
        });
        Ok(())
    }

    /// Closes the window `owner` opened; nothing for one it no longer owns.
    #[tauri::command]
    pub(crate) fn link_video_close(owner: String, app: AppHandle) {
        close(&app, Some(&owner));
    }

    /// The app locks: no video plays behind the lock.
    pub(crate) fn close_link_video_windows(app: &AppHandle) {
        close(app, None);
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_watch_page_is_built_from_a_video_id_and_a_start_only() {
            assert_eq!(
                watch_url("dQw4w9WgXcQ", None).unwrap().as_str(),
                "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
            );
            assert_eq!(
                watch_url("dQw4w9WgXcQ", Some(43)).unwrap().as_str(),
                "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=43s"
            );
            for bad in [
                "",
                "dQw4w9WgXc",
                "dQw4w9WgXcQQ",
                "dQw4w9WgX/Q",
                "dQw4w9WgX&Q",
            ] {
                assert!(watch_url(bad, None).is_none(), "{bad}");
            }
            assert!(watch_url("dQw4w9WgXcQ", Some(0)).is_none());
            assert!(watch_url("dQw4w9WgXcQ", Some(MAX_START_SECONDS + 1)).is_none());
        }

        #[test]
        fn the_window_stays_on_youtubes_own_pages() {
            for own in [
                "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
                "https://youtube.com/shorts/x",
                "https://m.youtube.com/",
                "https://consent.youtube.com/m?continue=x",
                "about:blank",
                "about:srcdoc",
            ] {
                assert!(allowed(&Url::parse(own).unwrap()), "{own}");
            }
            for other in [
                "http://www.youtube.com/",
                "https://www.youtube.com.evil.com/",
                "https://accounts.google.com/ServiceLogin",
                "https://example.com/",
                "tauri://localhost/",
                "about:config",
                "javascript:alert(1)",
            ] {
                assert!(!allowed(&Url::parse(other).unwrap()), "{other}");
            }
        }

        /// R08: the window's UI delegate takes WebKit's media request, and
        /// refuses it. Registering the class checks, in a debug build, that
        /// the method is the protocol's own.
        #[test]
        fn the_windows_delegate_refuses_the_microphone_and_the_camera() {
            use objc2::{ClassType, ProtocolType, sel};
            let class = NoMediaDelegate::class();
            assert!(class.conforms_to(<dyn WKUIDelegate>::protocol().unwrap()));
            assert!(class.responds_to(sel!(
                webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:
            )));
            assert_eq!(MEDIA_DECISION, WKPermissionDecision::Deny);
        }

        #[test]
        fn an_owner_is_a_short_plain_token() {
            assert!(owner_ok("embed-3f2a"));
            assert!(!owner_ok(""));
            assert!(!owner_ok("a b"));
            assert!(!owner_ok(&"a".repeat(MAX_OWNER_CHARS + 1)));
        }
    }
}
