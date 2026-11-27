//! Link previews as Tauri commands (test round 1): a Space join preview for
//! an invite link, a join link or a Space code (T8, `state/join_preview.rs`),
//! and a safe fetch of the image a link in a message points at (T16,
//! `link_image.rs`). The host refuses every link fetch while previews are
//! off or Private mode is on (`state/link_previews.rs`, M10), whatever the
//! renderer asks.

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::link_image::{LinkImage, LinkImageError};
use crate::state::{DesktopState, LinkPreviewsResponse, ScopedJoinPreviewResponse};
use serde::Serialize;

/// M-06: `user_asked` is true when the user asked for the preview (a "Load
/// preview" click on a card that read `needsClick`); a card showing itself
/// leaves it out.
#[tauri::command]
pub async fn scoped_preview_join(
    link_or_code: String,
    user_asked: Option<bool>,
    state: Active,
) -> Result<ScopedJoinPreviewResponse, CommandError> {
    // Private mode refuses every preview fetch, as it does for images and metadata. This path
    // used to dial while the host reported `allowed: false`.
    if !state.link_previews_allowed() {
        return Err(CommandError::from_code("link_previews_off"));
    }
    let dial = if user_asked.unwrap_or(false) {
        hub_app::ScopedPreviewDial::UserAsked
    } else {
        hub_app::ScopedPreviewDial::Unasked
    };
    state
        .scoped_preview_join(link_or_code, dial)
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

fn previews_allowed(state: &DesktopState) -> Result<(), LinkImageCommandError> {
    if state.link_previews_allowed() {
        Ok(())
    } else {
        Err(LinkImageError::PreviewsOff.into())
    }
}

#[tauri::command]
pub fn link_previews_get(state: Active) -> LinkPreviewsResponse {
    state.link_previews_get()
}

#[tauri::command]
pub async fn link_previews_set(
    enabled: bool,
    state: Active,
) -> Result<LinkPreviewsResponse, CommandError> {
    state.link_previews_set(enabled).map_err(Into::into)
}

/// The image `url` points at, as raw bytes: a [`tauri::ipc::Response`],
/// which the webview receives as an `ArrayBuffer` -- one byte of the content
/// type's length, the content type, then the image (see
/// `link_image::LinkImage::into_response_bytes`).
#[tauri::command]
pub async fn fetch_link_image(
    url: String,
    request_id: Option<String>,
    state: Active,
) -> Result<tauri::ipc::Response, LinkImageCommandError> {
    previews_allowed(&state)?;
    let fetcher = state.runtime().link_image_fetcher()?;
    let (image, place) = fetcher
        .fetch_request_queued(
            &url,
            request_id.as_deref(),
            Some(&crate::state::clean_images::LINK_GIF_PLACES),
        )
        .await?;
    Ok(tauri::ipc::Response::new(
        clean_link_image(image, place).await?.into_response_bytes(),
    ))
}

/// The webview is handed a clean re-encoding of a fetched PNG, JPEG, WebP or
/// GIF (`hub_app::clean_image`), never the server's bytes.
/// A GIF arrives holding its `place` in the bounded GIF queue.
async fn clean_link_image(
    image: LinkImage,
    place: Option<tokio::sync::SemaphorePermit<'static>>,
) -> Result<LinkImage, LinkImageError> {
    let key = hub_app::clean_image_cache_key(&[b"link", &image.bytes]);
    let clean = match (crate::state::clean_images::cached(&key), place) {
        (Some(cached), _) => cached,
        (None, Some(place)) => {
            crate::state::clean_images::clean_queued_gif_and_cache(
                place,
                key,
                image.bytes,
                hub_app::CLEAN_IMAGE_VIEWER_EDGE,
            )
            .await
        }
        (None, None) => {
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
pub fn cancel_link_image(request_id: String, state: Active) -> Result<(), LinkImageCommandError> {
    state
        .runtime()
        .link_image_fetcher()?
        .cancel_image(&request_id);
    Ok(())
}

#[tauri::command]
pub async fn fetch_link_metadata(
    url: String,
    state: Active,
) -> Result<crate::link_metadata::LinkMetadata, LinkImageCommandError> {
    previews_allowed(&state)?;
    let fetcher = state.runtime().link_image_fetcher()?;
    crate::link_metadata::fetch(&fetcher, &url)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn fetch_link_media(
    url: String,
    state: Active,
) -> Result<tauri::ipc::Response, LinkImageCommandError> {
    previews_allowed(&state)?;
    let media = state
        .runtime()
        .link_image_fetcher()?
        .fetch_media(&url)
        .await?;
    Ok(tauri::ipc::Response::new(media.into_response_bytes()))
}
