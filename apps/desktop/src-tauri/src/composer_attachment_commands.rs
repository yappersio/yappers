//! Pasted and dropped files as Tauri commands (test round 1, wave 4, the composer lane). Each
//! forwards to its `DesktopState` method in `state/composer_attachments.rs`, which holds the
//! guards, the staging and the error codes; every answer is the selection as the picker answers
//! with it. A Space channel and a DM have a command each, like the picker's, so a caller names
//! its target by the command it calls; a paste names it in a header beside its raw bytes. They
//! are `async` so a large paste is written on the async runtime and never on the thread that
//! draws the window.

use std::path::PathBuf;

use tauri::State;
use tauri::ipc::{InvokeBody, Request};

use crate::commands::CommandError;
use crate::state::{
    AttachmentSelectionBase, DesktopState, DesktopStateError, PASTED_HEADER, PasteProgress,
    PickSpaceAttachmentsResponse, pasted_header,
};

/// Takes one piece of a paste -- the request's raw body, never text -- that its `x-yappers-paste`
/// header names; the piece that completes the paste adds the file to the tray of the Space
/// channel or DM the header names, or starts one.
#[tauri::command]
pub async fn stage_pasted_attachment(
    request: Request<'_>,
    state: State<'_, DesktopState>,
) -> Result<PasteProgress, CommandError> {
    let piece = pasted_header(
        request
            .headers()
            .get(PASTED_HEADER)
            .and_then(|value| value.to_str().ok()),
    )?;
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err(DesktopStateError::SpaceAttachmentPasteInvalid.into());
    };
    state.stage_pasted(piece, bytes).map_err(Into::into)
}

/// Adds the files at `paths`, dropped on a Space channel, to the selection `base` names, or
/// starts one.
#[tauri::command]
pub async fn add_dropped_space_attachments(
    space_id: String,
    channel_id: String,
    base: Option<AttachmentSelectionBase>,
    paths: Vec<PathBuf>,
    state: State<'_, DesktopState>,
) -> Result<PickSpaceAttachmentsResponse, CommandError> {
    state
        .add_dropped_space_attachments(space_id, channel_id, base, paths)
        .map_err(Into::into)
}

/// The DM twin of `add_dropped_space_attachments`.
#[tauri::command]
pub async fn add_dropped_dm_attachments(
    peer_account_id: String,
    base: Option<AttachmentSelectionBase>,
    paths: Vec<PathBuf>,
    state: State<'_, DesktopState>,
) -> Result<PickSpaceAttachmentsResponse, CommandError> {
    state
        .add_dropped_dm_attachments(peer_account_id, base, paths)
        .map_err(Into::into)
}
