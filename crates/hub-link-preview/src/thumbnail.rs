//! A preview's thumbnail: a fresh lossless WebP of an image's first frame, at most
//! [`LINK_PREVIEW_THUMBNAIL_EDGE`] pixels a side and [`LINK_PREVIEW_THUMBNAIL_BYTES`] bytes.
//!
//! The source is decoded by the memory-safe `image` crate within fixed dimension and
//! allocation limits, turned as its EXIF orientation asks, scaled down, and only its pixels are
//! encoded again: metadata, trailing data and the original bitstream stay behind. A thumbnail
//! too large at the full edge is tried at smaller ones, each once as is and once with every
//! channel cut to 5 bits, which lossless WebP compresses far better. The service makes one from
//! a page's image; the requester makes one again from the service's WebP. Blocking work: run it
//! in `spawn_blocking`.

use std::{borrow::Cow, io::Cursor};

use hub_core::link_preview::{LINK_PREVIEW_THUMBNAIL_BYTES, LINK_PREVIEW_THUMBNAIL_EDGE};
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageFormat, Limits,
    codecs::{
        gif::GifDecoder,
        jpeg::JpegDecoder,
        png::PngDecoder,
        webp::{WebPDecoder, WebPEncoder},
    },
    metadata::Orientation,
};

/// No image wider or taller than this is decoded.
const MAX_DIMENSION: u32 = 16_384;
/// The most a decode may allocate, its pixels included.
const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;
/// The smaller edges a thumbnail too large at [`LINK_PREVIEW_THUMBNAIL_EDGE`] is tried at.
const SMALLER_EDGES: [u32; 6] = [320, 256, 200, 160, 128, 96];
/// The low bits every channel loses in a posterized try.
const POSTERIZE_MASK: u8 = 0xF8;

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

/// A fresh lossless WebP of `bytes`' first frame (a PNG, JPEG, GIF or WebP), as the module doc
/// says.
pub fn encode_thumbnail(bytes: &[u8]) -> Result<Vec<u8>, ThumbnailError> {
    let (decoded, orientation) = decode(bytes)?;
    // Scaled first and turned after: turning keeps the longest edge, and costs less small.
    let mut base = if decoded.width().max(decoded.height()) > LINK_PREVIEW_THUMBNAIL_EDGE {
        decoded.thumbnail(LINK_PREVIEW_THUMBNAIL_EDGE, LINK_PREVIEW_THUMBNAIL_EDGE)
    } else {
        decoded
    };
    base.apply_orientation(orientation);
    let longest = base.width().max(base.height());
    let mut tried = None;
    for edge in std::iter::once(LINK_PREVIEW_THUMBNAIL_EDGE).chain(SMALLER_EDGES) {
        let edge = edge.min(longest);
        if tried == Some(edge) {
            continue;
        }
        tried = Some(edge);
        let scaled = if longest > edge {
            Cow::Owned(base.thumbnail(edge, edge))
        } else {
            Cow::Borrowed(&base)
        };
        let (mut pixels, color) = if scaled.color().has_alpha() {
            (scaled.to_rgba8().into_raw(), ExtendedColorType::Rgba8)
        } else {
            (scaled.to_rgb8().into_raw(), ExtendedColorType::Rgb8)
        };
        let encoded = encode_webp(&pixels, scaled.width(), scaled.height(), color)?;
        if encoded.len() <= LINK_PREVIEW_THUMBNAIL_BYTES {
            return Ok(encoded);
        }
        for channel in &mut pixels {
            *channel &= POSTERIZE_MASK;
        }
        let encoded = encode_webp(&pixels, scaled.width(), scaled.height(), color)?;
        if encoded.len() <= LINK_PREVIEW_THUMBNAIL_BYTES {
            return Ok(encoded);
        }
    }
    Err(ThumbnailError::TooLarge)
}

fn encode_webp(
    pixels: &[u8],
    width: u32,
    height: u32,
    color: ExtendedColorType,
) -> Result<Vec<u8>, ThumbnailError> {
    let mut encoded = Vec::new();
    WebPEncoder::new_lossless(&mut encoded)
        .encode(pixels, width, height, color)
        .map_err(|_| ThumbnailError::Malformed)?;
    Ok(encoded)
}

/// The first frame of `bytes` and the orientation it asks for (not yet applied).
fn decode(bytes: &[u8]) -> Result<(DynamicImage, Orientation), ThumbnailError> {
    let cursor = Cursor::new(bytes);
    match image::guess_format(bytes).map_err(|_| ThumbnailError::Unsupported)? {
        ImageFormat::Png => decode_bounded(PngDecoder::new(cursor).map_err(decode_error)?),
        ImageFormat::Jpeg => decode_bounded(JpegDecoder::new(cursor).map_err(decode_error)?),
        ImageFormat::Gif => decode_bounded(GifDecoder::new(cursor).map_err(decode_error)?),
        ImageFormat::WebP => decode_bounded(WebPDecoder::new(cursor).map_err(decode_error)?),
        _ => Err(ThumbnailError::Unsupported),
    }
}

/// Decodes `decoder` once its declared size passed the limits.
fn decode_bounded(
    mut decoder: impl ImageDecoder,
) -> Result<(DynamicImage, Orientation), ThumbnailError> {
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return Err(ThumbnailError::Malformed);
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION || decoder.total_bytes() > MAX_DECODE_BYTES
    {
        return Err(ThumbnailError::TooLarge);
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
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
