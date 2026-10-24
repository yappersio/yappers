//! The clean copies of received images the webview is handed instead of the
//! peer's bytes (`hub_app::clean_image`), cached by the attachment, photo or
//! link they came from. A cached attachment is returned only after the
//! caller has checked its authority again.

use std::sync::Arc;

use hub_app::{
    CleanImage, CleanImageError, CleanImageResult, clean_image, clean_image_cache,
    clean_image_cache_key,
};
use hub_core::ids::AccountId;
use tokio::sync::{Semaphore, SemaphorePermit};

/// Full-size decodes take up to the 160 MiB decode limit: one at a time.
static CLEAN_IMAGE_WORKERS: Semaphore = Semaphore::const_new(1);
/// A GIF's re-encode runs longest: it has a worker of its own, so a long
/// animation never holds up a photo, a thumbnail or a still behind it.
pub(super) static GIF_WORKERS: Semaphore = Semaphore::const_new(1);
/// The GIFs that may wait for [`GIF_WORKERS`] holding their source (at most
/// 8 MiB each) after giving back the slot that bounded their read: an inline
/// attachment's thumbnail slot, a link image's fetch permit.
pub(crate) static GIF_QUEUE: Semaphore = Semaphore::const_new(2);
/// The fetched link GIFs that may wait for [`GIF_WORKERS`] holding their body
/// (at most 8 MiB each): a budget of their own, so link previews of other
/// types never wait behind them and inline GIFs keep their [`GIF_QUEUE`].
pub(crate) static LINK_GIF_PLACES: Semaphore = Semaphore::const_new(2);
/// The longest edge of a profile, member or Space photo.
const PHOTO_EDGE: u32 = 1024;

/// The cache key of `account`'s attachment `target` in `variant`.
pub(super) fn attachment_key(account: AccountId, variant: &str, target: &[&str]) -> [u8; 32] {
    let mut parts: Vec<&[u8]> = vec![b"attachment", account.as_bytes(), variant.as_bytes()];
    parts.extend(target.iter().map(|part| part.as_bytes()));
    clean_image_cache_key(&parts)
}

pub(crate) fn cached(key: &[u8; 32]) -> Option<CleanImageResult> {
    clean_image_cache().get(key)
}

/// Caches `bytes`, an image already made safe for the webview, under `key`.
pub(super) fn remember(key: [u8; 32], bytes: Vec<u8>, width: u32, height: u32) {
    let mime_type = if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else {
        "image/png"
    };
    clean_image_cache().insert(
        key,
        Ok(Arc::new(CleanImage {
            bytes,
            mime_type,
            width,
            height,
            first_frame_only: false,
        })),
    );
}

/// Remembers that `key`'s image is not shown, so it is not decoded again.
pub(super) fn remember_failure(key: [u8; 32]) {
    clean_image_cache().insert(key, Err(CleanImageError::Unsupported));
}

/// Cleans `bytes` off the executor, one decode at a time, and caches the
/// result under `key`.
pub(crate) async fn clean_and_cache(
    key: [u8; 32],
    bytes: Vec<u8>,
    max_edge: u32,
) -> CleanImageResult {
    let workers = if hub_app::is_gif(&bytes) {
        &GIF_WORKERS
    } else {
        &CLEAN_IMAGE_WORKERS
    };
    let Ok(permit) = workers.acquire().await else {
        return Err(CleanImageError::Malformed);
    };
    clean_with(permit, key, bytes, max_edge).await
}

/// [`clean_and_cache`] for a GIF that already holds a [`GIF_QUEUE`] place:
/// the place is given back once the GIF worker is held.
pub(crate) async fn clean_queued_gif_and_cache(
    place: SemaphorePermit<'static>,
    key: [u8; 32],
    bytes: Vec<u8>,
    max_edge: u32,
) -> CleanImageResult {
    let Ok(permit) = GIF_WORKERS.acquire().await else {
        return Err(CleanImageError::Malformed);
    };
    drop(place);
    clean_with(permit, key, bytes, max_edge).await
}

async fn clean_with(
    _permit: SemaphorePermit<'static>,
    key: [u8; 32],
    bytes: Vec<u8>,
    max_edge: u32,
) -> CleanImageResult {
    let result = tokio::task::spawn_blocking(move || clean_image(&bytes, max_edge).map(Arc::new))
        .await
        .unwrap_or(Err(CleanImageError::Malformed));
    clean_image_cache().insert(key, result.clone());
    result
}

/// A received photo's clean copy, cached by its bytes; `None` for none or for
/// one that does not decode. A photo is at most [`PHOTO_EDGE`] a side
/// (`hub_core`'s avatar bounds): a larger one is refused from its header,
/// before any pixel is decoded. The decode itself runs as every other does,
/// one at a time off the executor ([`clean_and_cache`]).
pub(crate) async fn clean_photo(bytes: Vec<u8>) -> Option<Arc<CleanImage>> {
    if bytes.is_empty() {
        return None;
    }
    let key = clean_image_cache_key(&[b"photo", &bytes]);
    if let Some(result) = cached(&key) {
        return result.ok();
    }
    if !hub_app::image_dimensions(&bytes)
        .is_some_and(|(width, height)| width <= PHOTO_EDGE && height <= PHOTO_EDGE)
    {
        remember_failure(key);
        return None;
    }
    clean_and_cache(key, bytes, PHOTO_EDGE).await.ok()
}

/// [`clean_photo`]'s bytes, empty when there is no clean copy.
pub(crate) async fn clean_photo_bytes(bytes: Vec<u8>) -> Vec<u8> {
    clean_photo(bytes)
        .await
        .map_or_else(Vec::new, |image| image.bytes.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn photos_are_reencoded_and_bad_empty_or_oversized_ones_give_nothing() {
        let icon = include_bytes!("../../icons/icon.png").to_vec();
        let clean = clean_photo_bytes(icon.clone()).await;
        // The icon has alpha, so its clean copy is a fresh PNG.
        assert!(clean.starts_with(&[0x89, b'P', b'N', b'G']) && clean != icon);
        assert_eq!(clean_photo_bytes(icon).await, clean);
        assert!(clean_photo_bytes(b"not a photo".to_vec()).await.is_empty());
        assert!(clean_photo_bytes(Vec::new()).await.is_empty());
    }

    #[tokio::test]
    async fn attachment_results_are_cached_per_account_and_variant() {
        let account = AccountId::from_bytes([7; 32]);
        let key = attachment_key(account, "viewer", &["dm", "a", "b"]);
        assert_ne!(key, attachment_key(account, "inline", &["dm", "a", "b"]));
        assert_ne!(
            key,
            attachment_key(AccountId::from_bytes([8; 32]), "viewer", &["dm", "a", "b"])
        );
        assert_eq!(
            clean_and_cache(key, b"broken".to_vec(), 64).await,
            Err(CleanImageError::Unsupported)
        );
        assert_eq!(cached(&key), Some(Err(CleanImageError::Unsupported)));
    }
}
