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
//! - stays on YouTube's own pages: any other navigation, in a frame too, is
//!   cancelled;
//! - belongs to one embed (its owner): one window at a time, a new one closes
//!   the last, the embed's Stop or its message going away closes it, and the
//!   app lock closes it. Whichever way it closes, `link-video-closed` names
//!   its owner, so the embed shows its card again.

/// Whether a YouTube embed plays in a window of its own on this platform.
#[tauri::command]
pub fn link_video_window_supported() -> bool {
    cfg!(target_os = "macos")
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
        if state.require_app_unlocked().is_err() {
            return Err(LinkVideoError { code: "app_locked" });
        }
        let url = watch_url(&video_id, start).ok_or_else(invalid)?;
        if !owner_ok(&owner) {
            return Err(invalid());
        }
        close(&app, None);
        let label = format!("{LABEL_PREFIX}{}", NEXT.fetch_add(1, Ordering::Relaxed));
        let mut builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(url))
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
        let closed = app.clone();
        window.on_window_event(move |event| {
            if matches!(event, WindowEvent::Destroyed) {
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

        #[test]
        fn an_owner_is_a_short_plain_token() {
            assert!(owner_ok("embed-3f2a"));
            assert!(!owner_ok(""));
            assert!(!owner_ok("a b"));
            assert!(!owner_ok(&"a".repeat(MAX_OWNER_CHARS + 1)));
        }
    }
}
