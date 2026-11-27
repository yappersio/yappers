//! Local-only content inspection; reveal accepts only a successful save from this account.

use crate::account_host::Active;
use crate::{
    command_error::CommandError,
    state::{
        attachment_safety::AttachmentSafetyResponse,
        attachment_thumbnails::StoredAttachmentThumbnailTarget,
    },
};
#[tauri::command]
pub async fn attachment_content_safety(
    target: StoredAttachmentThumbnailTarget,
    state: Active,
) -> Result<AttachmentSafetyResponse, CommandError> {
    state
        .attachment_content_safety(target)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn attachment_reveal_saved(
    destination: String,
    state: Active,
) -> Result<(), CommandError> {
    state
        .attachment_reveal_saved(destination)
        .await
        .map_err(Into::into)
}
