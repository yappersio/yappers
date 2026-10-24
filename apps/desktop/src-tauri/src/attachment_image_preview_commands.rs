//! Bounded native GIF/static WebP image bytes, or JSON null fallback.

use crate::{
    commands::CommandError,
    state::{
        DesktopState,
        attachment_thumbnails::{AttachmentThumbnailTarget, StoredAttachmentThumbnailTarget},
    },
};
use tauri::{
    State,
    ipc::{InvokeResponseBody, Response},
};

fn image_response(bytes: Option<Vec<u8>>) -> Response {
    Response::new(match bytes {
        Some(bytes) => InvokeResponseBody::Raw(bytes),
        None => InvokeResponseBody::Json("null".to_owned()),
    })
}

#[tauri::command]
pub async fn attachment_selection_image_preview(
    target: AttachmentThumbnailTarget,
    selection_token: String,
    generation: u32,
    attachment_index: u32,
    state: State<'_, DesktopState>,
) -> Result<Response, CommandError> {
    state
        .attachment_selection_image_preview(target, selection_token, generation, attachment_index)
        .await
        .map(image_response)
        .map_err(Into::into)
}

/// File safety: which of a selection's first `file_count` files are photos
/// whose metadata cannot be removed, so the composer asks before sending.
#[tauri::command]
pub async fn attachment_selection_unstrippable_photos(
    target: AttachmentThumbnailTarget,
    selection_token: String,
    generation: u32,
    file_count: u32,
    state: State<'_, DesktopState>,
) -> Result<Vec<u32>, CommandError> {
    state
        .attachment_selection_unstrippable_photos(target, selection_token, generation, file_count)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn attachment_stored_image_preview(
    target: StoredAttachmentThumbnailTarget,
    state: State<'_, DesktopState>,
) -> Result<Response, CommandError> {
    state
        .attachment_stored_image_preview(target)
        .await
        .map(image_response)
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::ipc::IpcResponse;

    #[test]
    fn image_preview_response_keeps_raw_bytes_and_serializes_null_fallback() {
        assert!(
            matches!(image_response(Some(vec![1, 2, 3])).body().unwrap(), InvokeResponseBody::Raw(bytes) if bytes == vec![1, 2, 3])
        );
        assert!(
            matches!(image_response(None).body().unwrap(), InvokeResponseBody::Json(json) if json == "null")
        );
    }
}
