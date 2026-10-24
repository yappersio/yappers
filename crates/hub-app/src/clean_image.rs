//! Content disarm for received raster images: a peer's PNG, JPEG or WebP is
//! decoded here, by the memory-safe `image` crate within fixed pixel,
//! dimension and allocation limits, and only a fresh encoding of its pixels
//! reaches a webview. Metadata, trailing data and the original bitstream stay
//! behind; saving the original remains the protected export's job.
//!
//! An animated PNG or WebP keeps its first frame and says so. GIF has no
//! decoder in this build, so it is not handled here.

use std::{
    collections::VecDeque,
    io::Cursor,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageFormat, Limits,
    codecs::{
        jpeg::{JpegDecoder, JpegEncoder},
        png::{CompressionType, FilterType, PngDecoder, PngEncoder},
        webp::WebPDecoder,
    },
};

/// No received image larger than this is decoded (40 MP, the viewer's bound).
pub const CLEAN_IMAGE_MAX_PIXELS: u64 = crate::ATTACHMENT_IMAGE_PREVIEW_MAX_PIXELS;
const CLEAN_IMAGE_MAX_DIMENSION: u32 = 32768;
const CLEAN_IMAGE_MAX_DECODE_BYTES: u64 = 160 * 1024 * 1024;
/// The longest edge the viewer is handed.
pub const CLEAN_IMAGE_VIEWER_EDGE: u32 = 4096;
/// The longest edge an inline image is handed.
pub const CLEAN_IMAGE_INLINE_EDGE: u32 = 1024;
const JPEG_QUALITY: u8 = 90;
const CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;

/// A fresh encoding of a received image's pixels.
#[derive(Debug, PartialEq, Eq)]
pub struct CleanImage {
    pub bytes: Vec<u8>,
    pub mime_type: &'static str,
    pub width: u32,
    pub height: u32,
    /// The source was animated; this is its first frame.
    pub first_frame_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CleanImageError {
    #[error("the image type is not decoded here")]
    Unsupported,
    #[error("the image exceeds the decode limits")]
    TooLarge,
    #[error("the image could not be decoded")]
    Malformed,
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(CLEAN_IMAGE_MAX_DIMENSION);
    limits.max_image_height = Some(CLEAN_IMAGE_MAX_DIMENSION);
    limits.max_alloc = Some(CLEAN_IMAGE_MAX_DECODE_BYTES);
    limits
}

fn malformed(_: image::ImageError) -> CleanImageError {
    CleanImageError::Malformed
}

/// Decodes `decoder` after its declared size passed the limits, with its
/// orientation applied to the pixels.
pub(crate) fn decode_bounded(
    mut decoder: impl ImageDecoder,
) -> Result<DynamicImage, CleanImageError> {
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return Err(CleanImageError::Malformed);
    }
    if width > CLEAN_IMAGE_MAX_DIMENSION
        || height > CLEAN_IMAGE_MAX_DIMENSION
        || u64::from(width) * u64::from(height) > CLEAN_IMAGE_MAX_PIXELS
        || decoder.total_bytes() > CLEAN_IMAGE_MAX_DECODE_BYTES
    {
        return Err(CleanImageError::TooLarge);
    }
    decoder
        .set_limits(limits())
        .map_err(|_| CleanImageError::TooLarge)?;
    let orientation = decoder.orientation().map_err(malformed)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(malformed)?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// The decoded first frame of `bytes`, oriented, and whether it was animated.
pub(crate) fn decode_received(bytes: &[u8]) -> Result<(DynamicImage, bool), CleanImageError> {
    let format = image::guess_format(bytes).map_err(|_| CleanImageError::Unsupported)?;
    let cursor = Cursor::new(bytes);
    match format {
        ImageFormat::Png => {
            let decoder =
                PngDecoder::with_limits(cursor, limits()).map_err(|error| match error {
                    image::ImageError::Limits(_) => CleanImageError::TooLarge,
                    _ => CleanImageError::Malformed,
                })?;
            let animated = decoder.is_apng().map_err(malformed)?;
            Ok((decode_bounded(decoder)?, animated))
        }
        ImageFormat::Jpeg => Ok((
            decode_bounded(JpegDecoder::new(cursor).map_err(malformed)?)?,
            false,
        )),
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(cursor).map_err(malformed)?;
            let animated = decoder.has_animation();
            Ok((decode_bounded(decoder)?, animated))
        }
        _ => Err(CleanImageError::Unsupported),
    }
}

/// Re-encodes `image`: a lossless PNG when it has alpha, else a JPEG at
/// quality 90, with no metadata either way.
pub(crate) fn encode_clean(
    image: &DynamicImage,
) -> Result<(Vec<u8>, &'static str), CleanImageError> {
    let mut bytes = Vec::new();
    let (width, height) = (image.width(), image.height());
    if image.color().has_alpha() {
        let pixels = image.to_rgba8();
        PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::Adaptive)
            .write_image(pixels.as_raw(), width, height, ExtendedColorType::Rgba8)
            .map_err(malformed)?;
        Ok((bytes, "image/png"))
    } else {
        let pixels = image.to_rgb8();
        JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY)
            .write_image(pixels.as_raw(), width, height, ExtendedColorType::Rgb8)
            .map_err(malformed)?;
        Ok((bytes, "image/jpeg"))
    }
}

/// Decodes a received PNG, JPEG or WebP within the limits and re-encodes it,
/// scaled down to at most `max_edge` pixels a side. Blocking: call it off
/// the async executor.
pub fn clean_image(bytes: &[u8], max_edge: u32) -> Result<CleanImage, CleanImageError> {
    let (mut image, first_frame_only) = decode_received(bytes)?;
    if image.width() > max_edge || image.height() > max_edge {
        // The integer box filter, not `resize`: no float frame of the source.
        image = image.thumbnail(max_edge, max_edge);
    }
    let (bytes, mime_type) = encode_clean(&image)?;
    Ok(CleanImage {
        bytes,
        mime_type,
        width: image.width(),
        height: image.height(),
        first_frame_only,
    })
}

/// A cache key for a clean image: the source's identity and the variant.
pub fn clean_image_cache_key(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("yappers clean image cache key v1");
    for part in parts {
        hasher.update(&(part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    *hasher.finalize().as_bytes()
}

pub type CleanImageResult = Result<Arc<CleanImage>, CleanImageError>;

/// Clean images by key, least recently used out first, within
/// [`CACHE_MAX_BYTES`]; a failure is remembered as well, so a list of bad
/// images is not decoded again on every render.
#[derive(Default)]
pub struct CleanImageCache {
    entries: Mutex<(VecDeque<([u8; 32], CleanImageResult)>, usize)>,
}

fn entry_bytes(result: &CleanImageResult) -> usize {
    64 + result.as_ref().map_or(0, |image| image.bytes.len())
}

impl CleanImageCache {
    pub fn get(&self, key: &[u8; 32]) -> Option<CleanImageResult> {
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let position = guard.0.iter().position(|(held, _)| held == key)?;
        let entry = guard.0.remove(position)?;
        let result = entry.1.clone();
        guard.0.push_back(entry);
        Some(result)
    }

    pub fn insert(&self, key: [u8; 32], result: CleanImageResult) {
        let size = entry_bytes(&result);
        if size > CACHE_MAX_BYTES {
            return;
        }
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let (entries, total) = &mut *guard;
        if let Some(position) = entries.iter().position(|(held, _)| *held == key)
            && let Some((_, old)) = entries.remove(position)
        {
            *total -= entry_bytes(&old);
        }
        while *total + size > CACHE_MAX_BYTES {
            let Some((_, old)) = entries.pop_front() else {
                break;
            };
            *total -= entry_bytes(&old);
        }
        entries.push_back((key, result));
        *total += size;
    }

    pub fn held_bytes(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1
    }
}

/// The process's one clean-image cache.
pub fn clean_image_cache() -> &'static CleanImageCache {
    static CACHE: OnceLock<CleanImageCache> = OnceLock::new();
    CACHE.get_or_init(CleanImageCache::default)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32, alpha: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        let (channels, color) = if alpha {
            (4, ExtendedColorType::Rgba8)
        } else {
            (3, ExtendedColorType::Rgb8)
        };
        PngEncoder::new(&mut bytes)
            .write_image(
                &vec![90; (width * height * channels) as usize],
                width,
                height,
                color,
            )
            .unwrap();
        bytes
    }

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        JpegEncoder::new(&mut bytes)
            .encode(
                &vec![120; (width * height * 3) as usize],
                width,
                height,
                ExtendedColorType::Rgb8,
            )
            .unwrap();
        bytes
    }

    /// `jpeg` with an EXIF APP1 that carries orientation 6 (rotate 90).
    fn rotated_jpeg(width: u32, height: u32) -> Vec<u8> {
        let source = jpeg(width, height);
        let mut bytes = source[..2].to_vec();
        bytes.extend_from_slice(&[
            0xff, 0xe1, 0, 34, b'E', b'x', b'i', b'f', 0, 0, b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0,
            0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ]);
        bytes.extend_from_slice(&source[2..]);
        bytes
    }

    fn crc(bytes: &[u8]) -> u32 {
        let mut crc = !0_u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320 & 0_u32.wrapping_sub(crc & 1));
            }
        }
        !crc
    }

    #[test]
    fn png_jpeg_and_webp_come_back_as_fresh_bytes_without_metadata() {
        let opaque = png(30, 20, false);
        let clean = clean_image(&opaque, CLEAN_IMAGE_VIEWER_EDGE).unwrap();
        assert_eq!(clean.mime_type, "image/jpeg");
        assert_eq!((clean.width, clean.height), (30, 20));
        assert!(!clean.first_frame_only);
        assert_ne!(clean.bytes, opaque);
        let alpha = clean_image(&png(4, 4, true), CLEAN_IMAGE_VIEWER_EDGE).unwrap();
        assert_eq!(alpha.mime_type, "image/png");
        assert!(alpha.bytes.starts_with(b"\x89PNG"));

        let rotated = clean_image(&rotated_jpeg(6, 4), CLEAN_IMAGE_VIEWER_EDGE).unwrap();
        assert_eq!((rotated.width, rotated.height), (4, 6));
        assert!(!rotated.bytes.windows(4).any(|window| window == b"Exif"));

        let webp = data_encoding::BASE64
            .decode(b"UklGRh4AAABXRUJQVlA4TBEAAAAvAAAAAAdQoIIUsP+BiOh/AAA=")
            .unwrap();
        let clean = clean_image(&webp, CLEAN_IMAGE_INLINE_EDGE).unwrap();
        assert_eq!((clean.width, clean.height), (1, 1));
        assert!(!clean.bytes.starts_with(b"RIFF"));
    }

    #[test]
    fn large_images_are_scaled_to_the_edge_keeping_their_aspect() {
        let clean = clean_image(&png(2048, 512, false), CLEAN_IMAGE_INLINE_EDGE).unwrap();
        assert_eq!((clean.width, clean.height), (1024, 256));
    }

    #[test]
    fn huge_dimensions_are_refused_before_any_pixel_is_allocated() {
        // A valid IHDR claiming 60000 x 60000 over a 1 x 1 image.
        let mut bomb = png(1, 1, false);
        bomb[16..20].copy_from_slice(&60000_u32.to_be_bytes());
        bomb[20..24].copy_from_slice(&60000_u32.to_be_bytes());
        let sum = crc(&bomb[12..29]);
        bomb[29..33].copy_from_slice(&sum.to_be_bytes());
        assert_eq!(
            clean_image(&bomb, CLEAN_IMAGE_VIEWER_EDGE),
            Err(CleanImageError::TooLarge)
        );
        // Within the side limit but past the pixel limit: 8000 x 8000 = 64 MP.
        bomb[16..20].copy_from_slice(&8000_u32.to_be_bytes());
        bomb[20..24].copy_from_slice(&8000_u32.to_be_bytes());
        let sum = crc(&bomb[12..29]);
        bomb[29..33].copy_from_slice(&sum.to_be_bytes());
        assert_eq!(
            clean_image(&bomb, CLEAN_IMAGE_VIEWER_EDGE),
            Err(CleanImageError::TooLarge)
        );
    }

    #[test]
    fn truncated_mismatched_and_unsupported_bytes_are_refused() {
        let whole = png(40, 40, false);
        assert_eq!(
            clean_image(&whole[..whole.len() / 2], CLEAN_IMAGE_VIEWER_EDGE),
            Err(CleanImageError::Malformed)
        );
        let photo = jpeg(16, 16);
        // A PNG signature over JPEG data: the decoder chosen by the bytes refuses it.
        let mut disguised = b"\x89PNG\r\n\x1a\n".to_vec();
        disguised.extend_from_slice(&photo);
        assert_eq!(
            clean_image(&disguised, CLEAN_IMAGE_VIEWER_EDGE),
            Err(CleanImageError::Malformed)
        );
        for bytes in [
            b"GIF89a\x01\0\x01\0\0\0\0;".as_slice(),
            b"<svg onload='x()'/>",
            b"MZ\0\0",
            b"",
        ] {
            assert_eq!(
                clean_image(bytes, CLEAN_IMAGE_VIEWER_EDGE),
                Err(CleanImageError::Unsupported)
            );
        }
    }

    #[test]
    fn cache_keeps_results_within_its_byte_budget_least_recent_out_first() {
        let cache = CleanImageCache::default();
        let image = |size: usize| {
            Ok(Arc::new(CleanImage {
                bytes: vec![0; size],
                mime_type: "image/png",
                width: 1,
                height: 1,
                first_frame_only: false,
            }))
        };
        let key = |n: u8| clean_image_cache_key(&[&[n]]);
        cache.insert(key(1), image(CACHE_MAX_BYTES / 2 - 64));
        cache.insert(key(2), Err(CleanImageError::Malformed));
        assert!(cache.get(&key(1)).is_some());
        cache.insert(key(3), image(CACHE_MAX_BYTES / 2 - 64));
        // Two halves fill the budget with their 64-byte entry cost: key 2, least recently used, goes.
        assert!(cache.get(&key(2)).is_none());
        assert!(cache.get(&key(1)).is_some() && cache.get(&key(3)).is_some());
        assert!(cache.held_bytes() <= CACHE_MAX_BYTES);
        cache.insert(key(4), image(CACHE_MAX_BYTES + 1));
        assert!(cache.get(&key(4)).is_none());
        assert_ne!(key(1), clean_image_cache_key(&[&[1], &[]]));
    }
}
