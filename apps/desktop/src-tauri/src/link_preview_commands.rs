//! Link previews as Tauri commands (test round 1): a Space join preview for
//! an invite link, a join link or a Space code (T8, `state/join_preview.rs`),
//! and a safe fetch of the image a link in a message points at (T16,
//! `link_image.rs`).

use serde::Serialize;
use tauri::State;

use crate::commands::CommandError;
use crate::link_image::{LinkImage, LinkImageError, link_image_fetcher};
use crate::state::{DesktopState, ScopedJoinPreviewResponse};

#[tauri::command]
pub async fn scoped_preview_join(
    link_or_code: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedJoinPreviewResponse, CommandError> {
    state
        .scoped_preview_join(link_or_code)
        .await
        .map_err(Into::into)
}

/// A `fetch_link_image` refusal, in the `{ code }` shape every command's
/// error takes.
#[derive(Debug, Serialize)]
pub struct LinkImageCommandError {
    code: &'static str,
}

impl From<LinkImageError> for LinkImageCommandError {
    fn from(error: LinkImageError) -> Self {
        Self { code: error.code() }
    }
}

/// The image `url` points at, as raw bytes: a [`tauri::ipc::Response`],
/// which the webview receives as an `ArrayBuffer` -- one byte of the content
/// type's length, the content type, then the image (see
/// `link_image::LinkImage::into_response_bytes`).
#[tauri::command]
pub async fn fetch_link_image(
    url: String,
    request_id: Option<String>,
) -> Result<tauri::ipc::Response, LinkImageCommandError> {
    let fetcher = link_image_fetcher()?;
    let image = match request_id.as_deref() {
        Some(id) => fetcher.fetch_request(&url, Some(id)).await?,
        None => fetcher.fetch(&url).await?,
    };
    Ok(tauri::ipc::Response::new(
        clean_link_image(image).await?.into_response_bytes(),
    ))
}

/// The webview is handed a clean re-encoding of a fetched PNG, JPEG or WebP
/// (`hub_app::clean_image`), never the server's bytes. A GIF, which no
/// native decoder here reads, keeps the fetch's own type and size checks.
async fn clean_link_image(image: LinkImage) -> Result<LinkImage, LinkImageError> {
    if image.content_type == "image/gif" {
        return Ok(image);
    }
    let key = hub_app::clean_image_cache_key(&[b"link", &image.bytes]);
    let clean = match crate::state::clean_images::cached(&key) {
        Some(cached) => cached,
        None => {
            crate::state::clean_images::clean_and_cache(
                key,
                image.bytes,
                hub_app::CLEAN_IMAGE_VIEWER_EDGE,
            )
            .await
        }
    }
    .map_err(|_| LinkImageError::NotAnImage)?;
    Ok(LinkImage {
        content_type: clean.mime_type,
        bytes: clean.bytes.clone(),
    })
}

#[tauri::command]
pub fn cancel_link_image(request_id: String) -> Result<(), LinkImageCommandError> {
    link_image_fetcher()?.cancel_image(&request_id);
    Ok(())
}

#[tauri::command]
pub async fn fetch_link_metadata(
    url: String,
) -> Result<crate::link_metadata::LinkMetadata, LinkImageCommandError> {
    crate::link_metadata::fetch(&url).await.map_err(Into::into)
}

#[tauri::command]
pub async fn fetch_link_media(url: String) -> Result<tauri::ipc::Response, LinkImageCommandError> {
    let media = link_image_fetcher()?.fetch_media(&url).await?;
    Ok(tauri::ipc::Response::new(media.into_response_bytes()))
}
