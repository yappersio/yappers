//! Small previews of token-bound selections and authorized local attachments. B13: the PNG
//! crosses IPC as raw bytes (a [`tauri::ipc::Response`], an `ArrayBuffer` in the webview), no
//! JSON and no base64; an empty answer means no thumbnail. The bridge reads the size from the
//! PNG header.

use tauri::State;

use crate::{
    commands::CommandError,
    state::{
        DesktopState,
        attachment_thumbnails::{AttachmentThumbnailTarget, StoredAttachmentThumbnailTarget},
    },
};

fn png_response(thumbnail: Option<hub_app::AttachmentThumbnail>) -> tauri::ipc::Response {
    tauri::ipc::Response::new(thumbnail.map_or_else(Vec::new, |image| image.png_bytes))
}

#[tauri::command]
pub async fn attachment_selection_thumbnail(
    target: AttachmentThumbnailTarget,
    selection_token: String,
    generation: u32,
    attachment_index: u32,
    state: State<'_, DesktopState>,
) -> Result<tauri::ipc::Response, CommandError> {
    state
        .attachment_selection_thumbnail(target, selection_token, generation, attachment_index)
        .await
        .map(png_response)
        .map_err(Into::into)
}

#[tauri::command]
pub async fn attachment_stored_thumbnail(
    target: StoredAttachmentThumbnailTarget,
    state: State<'_, DesktopState>,
) -> Result<tauri::ipc::Response, CommandError> {
    state
        .attachment_stored_thumbnail(target)
        .await
        .map(png_response)
        .map_err(Into::into)
}
