//! A preview's thumbnail: a fresh JPEG of an image's first frame, at most
//! [`LINK_PREVIEW_THUMBNAIL_EDGE`] pixels a side and [`LINK_PREVIEW_THUMBNAIL_BYTES`] bytes
//! (`hub_core::link_preview::LINK_PREVIEW_THUMBNAIL_MEDIA_TYPE`).
//!
//! The source is decoded by the memory-safe `image` crate within fixed dimension and
//! allocation limits, turned as its EXIF orientation asks, scaled down, its transparency
//! flattened onto a light grey, and only its pixels are encoded again by the pure-Rust JPEG
//! encoder: metadata, trailing data and the original bitstream stay behind. A thumbnail too
//! large at quality 80 is tried at lower qualities, then at smaller edges. The service makes
//! one from a page's image ([`encode_thumbnail`]); the requester makes one again from the
//! service's answer ([`reencode_thumbnail`]), which never decodes anything larger than a
//! thumbnail. Blocking work: run it in `spawn_blocking`.

use std::io::Cursor;

use hub_core::link_preview::{LINK_PREVIEW_THUMBNAIL_BYTES, LINK_PREVIEW_THUMBNAIL_EDGE};
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageFormat, Limits, RgbImage,
    codecs::{
        gif::GifDecoder,
        jpeg::{JpegDecoder, JpegEncoder},
        png::PngDecoder,
        webp::WebPDecoder,
    },
    metadata::Orientation,
};

/// No source image wider or taller than this is decoded.
const MAX_DIMENSION: u32 = 16_384;
/// The most a decode may allocate, its pixels included.
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;
/// The smaller edges a thumbnail too large at [`LINK_PREVIEW_THUMBNAIL_EDGE`] is tried at.
const SMALLER_EDGES: [u32; 6] = [320, 256, 200, 160, 128, 96];
/// The JPEG qualities tried at each edge, best first.
const QUALITIES: [u8; 4] = [80, 70, 60, 50];
/// What a transparent pixel shows: a light, neutral grey.
const BACKGROUND: u16 = 224;

/// Why no thumbnail was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ThumbnailError {
    #[error("the image is not a PNG, JPEG, GIF or WebP")]
    Unsupported,
    #[error("the image exceeds the decode limits, or no thumbnail of it fits")]
    TooLarge,
    #[error("the image could not be decoded or encoded")]
    Malformed,
}

/// A fresh JPEG thumbnail of `bytes`' first frame (a PNG, JPEG, GIF or WebP of at most
/// 16,384 pixels a side), as the module doc says.
pub fn encode_thumbnail(bytes: &[u8]) -> Result<Vec<u8>, ThumbnailError> {
    encode_decoded(decode(bytes, MAX_DIMENSION)?)
}

/// [`encode_thumbnail`] for an image that should already be a thumbnail (a preview service's
/// answer): one that declares more than [`LINK_PREVIEW_THUMBNAIL_EDGE`] pixels on either side is
/// [`ThumbnailError::TooLarge`] before a pixel is decoded.
pub fn reencode_thumbnail(bytes: &[u8]) -> Result<Vec<u8>, ThumbnailError> {
    encode_decoded(decode(bytes, LINK_PREVIEW_THUMBNAIL_EDGE)?)
}

fn encode_decoded(
    (decoded, orientation): (DynamicImage, Orientation),
) -> Result<Vec<u8>, ThumbnailError> {
    // Scaled first and turned after: turning keeps the longest edge, and costs less small.
    let mut base = if decoded.width().max(decoded.height()) > LINK_PREVIEW_THUMBNAIL_EDGE {
        decoded.thumbnail(LINK_PREVIEW_THUMBNAIL_EDGE, LINK_PREVIEW_THUMBNAIL_EDGE)
    } else {
        decoded
    };
    base.apply_orientation(orientation);
    let base = DynamicImage::ImageRgb8(flattened(&base)?);
    let longest = base.width().max(base.height());
    let mut tried = None;
    for edge in std::iter::once(LINK_PREVIEW_THUMBNAIL_EDGE).chain(SMALLER_EDGES) {
        let edge = edge.min(longest);
        if tried == Some(edge) {
            continue;
        }
        tried = Some(edge);
        let scaled = if longest > edge {
            base.thumbnail(edge, edge).into_rgb8()
        } else {
            base.to_rgb8()
        };
        for quality in QUALITIES {
            let encoded = encode_jpeg(&scaled, quality)?;
            if encoded.len() <= LINK_PREVIEW_THUMBNAIL_BYTES {
                return Ok(encoded);
            }
        }
    }
    Err(ThumbnailError::TooLarge)
}

/// `image`'s pixels as RGB, each transparent one blended onto [`BACKGROUND`].
fn flattened(image: &DynamicImage) -> Result<RgbImage, ThumbnailError> {
    if !image.color().has_alpha() {
        return Ok(image.to_rgb8());
    }
    let rgba = image.to_rgba8();
    let mut pixels = Vec::with_capacity(rgba.as_raw().len() / 4 * 3);
    for pixel in rgba.pixels() {
        let [red, green, blue, alpha] = pixel.0;
        let alpha = u16::from(alpha);
        for channel in [red, green, blue] {
            let blended = (u16::from(channel) * alpha + BACKGROUND * (255 - alpha) + 127) / 255;
            pixels.push(u8::try_from(blended).unwrap_or(u8::MAX));
        }
    }
    RgbImage::from_raw(rgba.width(), rgba.height(), pixels).ok_or(ThumbnailError::Malformed)
}

fn encode_jpeg(image: &RgbImage, quality: u8) -> Result<Vec<u8>, ThumbnailError> {
    let mut encoded = Vec::new();
    JpegEncoder::new_with_quality(&mut encoded, quality)
        .encode(
            image.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgb8,
        )
        .map_err(|_| ThumbnailError::Malformed)?;
    Ok(encoded)
}

/// The first frame of `bytes`, at most `max_edge` pixels a side as declared, and the
/// orientation it asks for (not yet applied).
fn decode(bytes: &[u8], max_edge: u32) -> Result<(DynamicImage, Orientation), ThumbnailError> {
    let cursor = Cursor::new(bytes);
    match image::guess_format(bytes).map_err(|_| ThumbnailError::Unsupported)? {
        ImageFormat::Png => decode_bounded(PngDecoder::new(cursor), max_edge),
        ImageFormat::Jpeg => decode_bounded(JpegDecoder::new(cursor), max_edge),
        ImageFormat::Gif => decode_bounded(GifDecoder::new(cursor), max_edge),
        ImageFormat::WebP => decode_bounded(WebPDecoder::new(cursor), max_edge),
        _ => Err(ThumbnailError::Unsupported),
    }
}

/// Decodes `decoder` once its declared size passed the limits.
fn decode_bounded(
    decoder: image::ImageResult<impl ImageDecoder>,
    max_edge: u32,
) -> Result<(DynamicImage, Orientation), ThumbnailError> {
    let mut decoder = decoder.map_err(decode_error)?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return Err(ThumbnailError::Malformed);
    }
    if width > max_edge || height > max_edge || decoder.total_bytes() > MAX_DECODE_BYTES {
        return Err(ThumbnailError::TooLarge);
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(max_edge);
    limits.max_image_height = Some(max_edge);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    decoder
        .set_limits(limits)
        .map_err(|_| ThumbnailError::TooLarge)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let image = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    Ok((image, orientation))
}

fn decode_error(error: image::ImageError) -> ThumbnailError {
    match error {
        image::ImageError::Limits(_) => ThumbnailError::TooLarge,
        _ => ThumbnailError::Malformed,
    }
}

#[cfg(test)]
#[path = "thumbnail_tests.rs"]
mod tests;
