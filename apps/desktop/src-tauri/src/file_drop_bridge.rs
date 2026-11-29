//! Windows WebView2 file drops (round 3). With Tauri's native drag-drop off (so text drops reach
//! the page), a dropped file reaches the page as a DOM `File`. The page can hand those `File`s
//! back to the host with `window.chrome.webview.postMessageWithAdditionalObjects`; WebView2 turns
//! each into an `ICoreWebView2File` whose `Path` is the file's real path. This module turns such a
//! message into a keyed path grant (`DesktopState::grant_dropped_paths_for`), which the page then
//! spends by its random drop id through the existing add-dropped-paths command. The page never
//! names a path: only a real `File` object's host-side path is granted.
//!
//! Wry already registered a `WebMessageReceived` handler for Tauri's IPC (a string message).
//! This adds a second handler alongside it, not replacing it: every message reaches both, Tauri's
//! handler keeps its own, and this one ignores everything that is not exactly the drop message
//! shape with additional objects. The page's drop message is an object, so Tauri's string IPC
//! handler sees no command in it.

use std::path::PathBuf;

use serde::Deserialize;
use tauri::{AppHandle, Manager};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2File, ICoreWebView2WebMessageReceivedEventArgs,
    ICoreWebView2WebMessageReceivedEventArgs2,
};
use webview2_com::{WebMessageReceivedEventHandler, take_pwstr};
use windows_core::{Interface, PWSTR};

use crate::state::valid_drop_id;

pub(crate) const FILE_DROP_GRANTED_EVENT: &str = "yappers://file-drop-granted";

const FILE_DROP_MESSAGE_KIND: &str = "yappers-file-drop";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DropMessage {
    kind: String,
    id: String,
}

/// The drop id a page message names, only for the exact file-drop shape: an object with just
/// `kind` and `id`, the kind exact and the id 32 hex characters. Text-only or malformed messages
/// name nothing.
pub(crate) fn drop_message_id(json: &str) -> Option<String> {
    let message: DropMessage = serde_json::from_str(json).ok()?;
    (message.kind == FILE_DROP_MESSAGE_KIND && valid_drop_id(&message.id)).then_some(message.id)
}

/// Adds the file-drop listener to the main window's WebView2. Where the WebView2 runtime has no
/// additional-object message API, the listener stays out of the way and the page's streamed
/// staging fallback runs instead.
pub(crate) fn install(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let app = app.clone();
    if let Err(error) = window.with_webview(move |platform| {
        let controller = platform.controller();
        let webview = match unsafe { controller.CoreWebView2() } {
            Ok(webview) => webview,
            Err(error) => {
                tracing::warn!(%error, "the file-drop bridge has no WebView2");
                return;
            }
        };
        let handler = WebMessageReceivedEventHandler::create(Box::new(move |_sender, args| {
            let Some(args) = args else {
                return Ok(());
            };
            let Some((drop_id, paths)) = read_drop(&args) else {
                return Ok(());
            };
            if let Some(state) = crate::account_host::current(&app)
                && state.grant_dropped_paths_for(&drop_id, &paths)
            {
                crate::account_events::emit_account(
                    &app,
                    state.event_session_id(),
                    FILE_DROP_GRANTED_EVENT,
                    serde_json::json!({ "id": drop_id }),
                );
            }
            Ok(())
        }));
        let mut token = 0;
        if let Err(error) = unsafe { webview.add_WebMessageReceived(&handler, &mut token) } {
            tracing::warn!(%error, "the file-drop bridge could not listen");
        }
    }) {
        tracing::warn!(%error, "the file-drop bridge could not attach");
    }
}

/// The drop id and real paths of a message that carries `ICoreWebView2File` objects. A message of
/// the right shape with no file, or a non-file additional object, grants nothing.
fn read_drop(args: &ICoreWebView2WebMessageReceivedEventArgs) -> Option<(String, Vec<PathBuf>)> {
    // Only the app's own page may grant a drop, even if the main frame ever showed other content.
    let mut source = PWSTR::null();
    unsafe { args.Source(&mut source) }.ok()?;
    if !app_origin(&take_pwstr(source)) {
        return None;
    }
    let mut json = PWSTR::null();
    unsafe { args.WebMessageAsJson(&mut json) }.ok()?;
    let drop_id = drop_message_id(&take_pwstr(json))?;
    let objects = unsafe {
        args.cast::<ICoreWebView2WebMessageReceivedEventArgs2>()
            .ok()?
            .AdditionalObjects()
            .ok()?
    };
    let mut count = 0;
    unsafe { objects.Count(&mut count) }.ok()?;
    let mut paths = Vec::new();
    for index in 0..count {
        let object = unsafe { objects.GetValueAtIndex(index) }.ok()?;
        let Ok(file) = object.cast::<ICoreWebView2File>() else {
            continue;
        };
        let mut path = PWSTR::null();
        if unsafe { file.Path(&mut path) }.is_err() {
            continue;
        }
        let path = take_pwstr(path);
        if !path.is_empty() {
            paths.push(PathBuf::from(path));
        }
    }
    drop_grant(drop_id, paths)
}

/// Whether `source` (the posting document's URL) is the app's own page.
fn app_origin(source: &str) -> bool {
    [
        "tauri://localhost/",
        "http://tauri.localhost/",
        "https://tauri.localhost/",
    ]
    .iter()
    .any(|origin| source == origin.trim_end_matches('/') || source.starts_with(origin))
}

/// A drop id and its real paths, or nothing for a message that carried no file.
fn drop_grant(drop_id: String, paths: Vec<PathBuf>) -> Option<(String, Vec<PathBuf>)> {
    (!paths.is_empty()).then_some((drop_id, paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_apps_own_page_may_grant_a_drop() {
        assert!(app_origin("tauri://localhost"));
        assert!(app_origin("http://tauri.localhost/spaces"));
        assert!(!app_origin("https://tauri.localhost.evil.example/"));
        assert!(!app_origin("https://example.com/"));
        assert!(!app_origin("http://127.0.0.1:1420/"));
    }

    fn id() -> String {
        "ab".repeat(16)
    }

    #[test]
    fn only_the_exact_file_drop_shape_names_a_drop() {
        assert_eq!(
            drop_message_id(&format!(
                r#"{{"kind":"yappers-file-drop","id":"{}"}}"#,
                id()
            )),
            Some(id())
        );
        for refused in [
            r#"{"kind":"yappers-file-drop","id":"short"}"#.to_owned(),
            r#"{"kind":"other","id":"abababababababababababababababab"}"#.to_owned(),
            format!(
                r#"{{"kind":"yappers-file-drop","id":"{}","extra":1}}"#,
                id()
            ),
            r#"{"kind":"yappers-file-drop","id":"zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"}"#.to_owned(),
            "yappers-file-drop".to_owned(),
            r#""yappers-file-drop""#.to_owned(),
            format!(r#"{{"id":"{}"}}"#, id()),
        ] {
            assert_eq!(drop_message_id(&refused), None, "{refused}");
        }
    }

    #[test]
    fn a_message_without_a_file_grants_nothing() {
        assert_eq!(drop_grant(id(), Vec::new()), None);
        let path = PathBuf::from(r"C:\Users\Deniz\film.mp4");
        assert_eq!(
            drop_grant(id(), vec![path.clone()]),
            Some((id(), vec![path]))
        );
    }
}
