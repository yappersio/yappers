//! Small previews of token-bound selections and authorized local attachments.

use tauri::State;

use crate::{
    commands::CommandError,
    state::{
        DesktopState,
        attachment_thumbnails::{
            AttachmentThumbnailResponse, AttachmentThumbnailTarget, StoredAttachmentThumbnailTarget,
        },
    },
};

#[tauri::command]
pub async fn attachment_selection_thumbnail(
    target: AttachmentThumbnailTarget,
    selection_token: String,
    generation: u32,
    attachment_index: u32,
    state: State<'_, DesktopState>,
) -> Result<Option<AttachmentThumbnailResponse>, CommandError> {
    state
        .attachment_selection_thumbnail(target, selection_token, generation, attachment_index)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn attachment_stored_thumbnail(
    target: StoredAttachmentThumbnailTarget,
    state: State<'_, DesktopState>,
) -> Result<Option<AttachmentThumbnailResponse>, CommandError> {
    state
        .attachment_stored_thumbnail(target)
        .await
        .map_err(Into::into)
}
