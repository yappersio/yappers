//! Local-only content inspection; reveal accepts only a successful save from this account.

use crate::{
    commands::CommandError,
    state::{
        DesktopState, attachment_safety::AttachmentSafetyResponse,
        attachment_thumbnails::StoredAttachmentThumbnailTarget,
    },
};
use tauri::State;

#[tauri::command]
pub async fn attachment_content_safety(
    target: StoredAttachmentThumbnailTarget,
    state: State<'_, DesktopState>,
) -> Result<AttachmentSafetyResponse, CommandError> {
    state
        .attachment_content_safety(target)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn attachment_reveal_saved(
    destination: String,
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    state
        .attachment_reveal_saved(destination)
        .await
        .map_err(Into::into)
}
