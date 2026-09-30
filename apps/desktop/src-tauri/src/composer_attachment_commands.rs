//! Pasted and dropped files as Tauri commands (test round 1, wave 4, the composer lane). Each
//! forwards to its `DesktopState` method in `state/composer_attachments.rs`, which holds the
//! guards, the staging and the error codes; every answer is the selection as the picker answers
//! with it. A Space channel and a DM have a command each, like the picker's, so a caller names
//! its target by the command it calls. They are `async` so a large paste is written on the async
//! runtime and never on the thread that draws the window.

use std::path::PathBuf;

use tauri::State;

use crate::commands::CommandError;
use crate::state::{AttachmentSelectionBase, DesktopState, PickSpaceAttachmentsResponse};

/// Stages the bytes a user pasted (`data`, base64) as a file named `file_name` and adds it to the
/// selection `base` names for a Space channel, or starts one.
#[tauri::command]
pub async fn stage_pasted_space_attachment(
    space_id: String,
    channel_id: String,
    base: Option<AttachmentSelectionBase>,
    file_name: String,
    data: String,
    state: State<'_, DesktopState>,
) -> Result<PickSpaceAttachmentsResponse, CommandError> {
    state
        .stage_pasted_space_attachment(space_id, channel_id, base, file_name, data)
        .map_err(Into::into)
}

/// The DM twin of `stage_pasted_space_attachment`.
#[tauri::command]
pub async fn stage_pasted_dm_attachment(
    peer_account_id: String,
    base: Option<AttachmentSelectionBase>,
    file_name: String,
    data: String,
    state: State<'_, DesktopState>,
) -> Result<PickSpaceAttachmentsResponse, CommandError> {
    state
        .stage_pasted_dm_attachment(peer_account_id, base, file_name, data)
        .map_err(Into::into)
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
