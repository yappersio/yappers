//! Pasted and dropped files as Tauri commands (test round 1, wave 4, the composer lane). Each
//! forwards to its `DesktopState` method in `state/composer_attachments.rs`, which holds the
//! guards, the staging and the error codes; every answer is the selection as the picker answers
//! with it. A Space channel and a DM have a command each, like the picker's, so a caller names
//! its target by the command it calls; a paste names it in a header beside its raw bytes. They
//! are `async` so a large paste is written on the async runtime and never on the thread that
//! draws the window.

use std::path::PathBuf;

use tauri::http::HeaderMap;
use tauri::ipc::{InvokeBody, Request};

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::commands::json_body_bytes;
use crate::state::{
    AttachmentSelectionBase, DesktopStateError, PASTED_HEADER, PASTED_PIECE_MAX_BYTES,
    PasteProgress, PickSpaceAttachmentsResponse, pasted_header,
};

/// Takes one piece of a paste -- the request's raw body, or one base64 string in `piece` where
/// the webview has no raw body (Android) -- that its `x-yappers-paste` header, or that string's
/// `header` field, names; the piece that completes the paste adds the file to the tray of the
/// Space channel or DM the header names, or starts one.
#[tauri::command]
pub async fn stage_pasted_attachment(
    request: Request<'_>,
    state: Active,
) -> Result<PasteProgress, CommandError> {
    let piece = pasted_header(paste_header(request.headers(), request.body()))?;
    let bytes;
    let bytes: &[u8] = match request.body() {
        InvokeBody::Raw(bytes) => bytes,
        // Android's webview has no raw invoke body: the piece arrives as one base64 string.
        InvokeBody::Json(value) => {
            bytes = json_body_bytes(value, "piece", PASTED_PIECE_MAX_BYTES)
                .ok_or(DesktopStateError::SpaceAttachmentPasteInvalid)?;
            &bytes
        }
    };
    state.stage_pasted(piece, bytes).map_err(Into::into)
}

/// The text of a paste's header: the `x-yappers-paste` request header, or, where the webview
/// has no raw body (Android), the JSON body's `header` string. The command and the chat-lock
/// guard both read the target from here, so they can never disagree on it.
pub(crate) fn paste_header<'a>(headers: &'a HeaderMap, body: &'a InvokeBody) -> Option<&'a str> {
    let header = headers
        .get(PASTED_HEADER)
        .and_then(|value| value.to_str().ok());
    match body {
        InvokeBody::Json(value) => {
            header.or_else(|| value.get("header").and_then(|header| header.as_str()))
        }
        InvokeBody::Raw(_) => header,
    }
}

/// Adds the files a drop names to the selection `base` names, or starts one. A Windows WebView2
/// File message adds by its `drop_id` grant (no page-named paths); a native drop adds the
/// `paths` its window event granted.
#[tauri::command]
pub async fn add_dropped_space_attachments(
    space_id: String,
    channel_id: String,
    base: Option<AttachmentSelectionBase>,
    drop_id: Option<String>,
    paths: Option<Vec<PathBuf>>,
    state: Active,
) -> Result<PickSpaceAttachmentsResponse, CommandError> {
    state
        .add_dropped_space_attachments(space_id, channel_id, base, drop_id, paths)
        .map_err(Into::into)
}

/// The DM twin of `add_dropped_space_attachments`.
#[tauri::command]
pub async fn add_dropped_dm_attachments(
    peer_account_id: String,
    base: Option<AttachmentSelectionBase>,
    drop_id: Option<String>,
    paths: Option<Vec<PathBuf>>,
    state: Active,
) -> Result<PickSpaceAttachmentsResponse, CommandError> {
    state
        .add_dropped_dm_attachments(peer_account_id, base, drop_id, paths)
        .map_err(Into::into)
}

/// Forwarding: adds the plaintext of `source`, a file of a message this device holds, to the
/// selection `base` names for `target`, or starts one (see
/// `DesktopState::stage_forwarded_attachment`). The chat-lock guard checks the source's chat by
/// `source`; the target's chat is checked here, so a file never enters a locked chat's tray.
#[tauri::command]
pub async fn stage_forwarded_attachment(
    source: crate::state::attachment_thumbnails::StoredAttachmentThumbnailTarget,
    target: crate::state::PastedTarget,
    base: Option<AttachmentSelectionBase>,
    state: Active,
) -> Result<PickSpaceAttachmentsResponse, CommandError> {
    if state.chat_lock_blocks(target.chat_lock_target()?) {
        return Err(CommandError::from_code("chat_locked"));
    }
    state
        .stage_forwarded_attachment(source, target, base)
        .await
        .map_err(Into::into)
}
