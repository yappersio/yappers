//! Content disarm for received raster images: a peer's PNG, JPEG or WebP is
//! decoded here, by the memory-safe `image` crate within fixed pixel,
//! dimension and allocation limits, and only a fresh encoding of its pixels
//! reaches a webview. Metadata, trailing data and the original bitstream stay
//! behind; saving the original remains the protected export's job.
//!
//! An animated PNG or WebP keeps its first frame and says so. A GIF keeps its
//! animation: the decoder composes each frame (disposal and blending are its
//! job), and the bounded frames are written as a fresh GIF that carries only
//! their delays and the loop count. A GIF past the frame or pixel budget is
//! handed over as its first frame, a still.

use std::{
    collections::VecDeque,
    io::Cursor,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use image::{
    AnimationDecoder, DynamicImage, ExtendedColorType, Frame, ImageDecoder, ImageEncoder,
    ImageFormat, Limits, RgbaImage,
    codecs::{
        gif::{GifDecoder, GifEncoder, Repeat},
        jpeg::{JpegDecoder, JpegEncoder},
        png::{CompressionType, FilterType, PngEncoder},
        webp::WebPDecoder,
    },
    metadata::Orientation,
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
/// A GIF's canvas is decoded whole for every frame: at most 16 MP of it.
const GIF_MAX_CANVAS_PIXELS: u64 = 16 * 1024 * 1024;
/// A GIF animates with at most this many frames ...
pub const GIF_MAX_FRAMES: usize = 300;
/// ... whose composed canvases take at most the decode budget together.
const GIF_FRAME_BUDGET_BYTES: u64 = CLEAN_IMAGE_MAX_DECODE_BYTES;
/// NeuQuant's sampling step for the fresh GIF's palettes (1 best, 30 fastest).
const GIF_ENCODE_SPEED: i32 = 20;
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

fn dimensions_allowed(width: u32, height: u32) -> Result<(), CleanImageError> {
    if width == 0 || height == 0 {
        return Err(CleanImageError::Malformed);
    }
    if width > CLEAN_IMAGE_MAX_DIMENSION
        || height > CLEAN_IMAGE_MAX_DIMENSION
        || u64::from(width) * u64::from(height) > CLEAN_IMAGE_MAX_PIXELS
    {
        return Err(CleanImageError::TooLarge);
    }
    Ok(())
}

/// Decodes `decoder` after its declared size passed the limits. The
/// orientation it asks for is returned, not applied: a caller that scales the
/// image down applies it after, on the smaller frame.
pub(crate) fn decode_bounded(
    mut decoder: impl ImageDecoder,
) -> Result<(DynamicImage, Orientation), CleanImageError> {
    let (width, height) = decoder.dimensions();
    dimensions_allowed(width, height)?;
    if decoder.total_bytes() > CLEAN_IMAGE_MAX_DECODE_BYTES {
        return Err(CleanImageError::TooLarge);
    }
    decoder
        .set_limits(limits())
        .map_err(|_| CleanImageError::TooLarge)?;
    let orientation = decoder.orientation().map_err(malformed)?;
    let image = DynamicImage::from_decoder(decoder).map_err(malformed)?;
    Ok((image, orientation))
}

/// A PNG decoded to 8 bits a channel (a 16-bit one is reduced as it is
/// decoded, so a large one stays within the byte budget), its orientation,
/// its colour profile, and whether it is animated (its default image is
/// what comes back).
pub(crate) struct DecodedPng {
    pub(crate) image: DynamicImage,
    pub(crate) orientation: Orientation,
    pub(crate) icc_profile: Option<Vec<u8>>,
    pub(crate) animated: bool,
}

pub(crate) fn decode_png_8bit(bytes: &[u8]) -> Result<DecodedPng, CleanImageError> {
    let budget = usize::try_from(CLEAN_IMAGE_MAX_DECODE_BYTES).unwrap_or(usize::MAX);
    let mut decoder =
        png::Decoder::new_with_limits(Cursor::new(bytes), png::Limits { bytes: budget });
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|error| match error {
        png::DecodingError::LimitsExceeded => CleanImageError::TooLarge,
        _ => CleanImageError::Malformed,
    })?;
    let info = reader.info();
    dimensions_allowed(info.width, info.height)?;
    let animated = info.animation_control.is_some();
    let orientation = info
        .exif_metadata
        .as_deref()
        .and_then(Orientation::from_exif_chunk)
        .unwrap_or(Orientation::NoTransforms);
    let icc_profile = info.icc_profile.as_deref().map(<[u8]>::to_vec);
    let (width, height) = (info.width, info.height);
    let size = reader
        .output_buffer_size()
        .ok_or(CleanImageError::TooLarge)?;
    if size as u64 > CLEAN_IMAGE_MAX_DECODE_BYTES {
        return Err(CleanImageError::TooLarge);
    }
    let mut pixels = vec![0; size];
    let frame = reader
        .next_frame(&mut pixels)
        .map_err(|_| CleanImageError::Malformed)?;
    pixels.truncate(frame.buffer_size());
    let malformed = || CleanImageError::Malformed;
    let image = match reader.output_color_type() {
        (png::ColorType::Grayscale, png::BitDepth::Eight) => DynamicImage::ImageLuma8(
            image::ImageBuffer::from_raw(width, height, pixels).ok_or_else(malformed)?,
        ),
        (png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => DynamicImage::ImageLumaA8(
            image::ImageBuffer::from_raw(width, height, pixels).ok_or_else(malformed)?,
        ),
        (png::ColorType::Rgb, png::BitDepth::Eight) => DynamicImage::ImageRgb8(
            image::ImageBuffer::from_raw(width, height, pixels).ok_or_else(malformed)?,
        ),
        (png::ColorType::Rgba, png::BitDepth::Eight) => DynamicImage::ImageRgba8(
            image::ImageBuffer::from_raw(width, height, pixels).ok_or_else(malformed)?,
        ),
        _ => return Err(CleanImageError::Malformed),
    };
    Ok(DecodedPng {
        image,
        orientation,
        icc_profile,
        animated,
    })
}

/// The decoded first frame of `bytes`, the orientation it asks for (not yet
/// applied), and whether it was animated.
pub(crate) fn decode_received(
    bytes: &[u8],
) -> Result<(DynamicImage, Orientation, bool), CleanImageError> {
    let format = image::guess_format(bytes).map_err(|_| CleanImageError::Unsupported)?;
    let cursor = Cursor::new(bytes);
    match format {
        ImageFormat::Png => {
            let decoded = decode_png_8bit(bytes)?;
            Ok((decoded.image, decoded.orientation, decoded.animated))
        }
        ImageFormat::Jpeg => {
            let (image, orientation) =
                decode_bounded(JpegDecoder::new(cursor).map_err(malformed)?)?;
            Ok((image, orientation, false))
        }
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(cursor).map_err(malformed)?;
            let animated = decoder.has_animation();
            let (image, orientation) = decode_bounded(decoder)?;
            Ok((image, orientation, animated))
        }
        _ => Err(CleanImageError::Unsupported),
    }
}

/// The width and height a PNG, JPEG or WebP declares, read from its header
/// without decoding a pixel; `None` for anything else.
pub fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let cursor = Cursor::new(bytes);
    match image::guess_format(bytes).ok()? {
        ImageFormat::Png => {
            let reader = png::Decoder::new(cursor).read_info().ok()?;
            Some((reader.info().width, reader.info().height))
        }
        ImageFormat::Jpeg => JpegDecoder::new(cursor)
            .ok()
            .map(|decoder| decoder.dimensions()),
        ImageFormat::WebP => WebPDecoder::new(cursor)
            .ok()
            .map(|decoder| decoder.dimensions()),
        ImageFormat::Gif => GifDecoder::new(cursor)
            .ok()
            .map(|decoder| decoder.dimensions()),
        _ => None,
    }
}

/// A received GIF, decoded frame by frame within the limits and written
/// again (see the module doc). Its canvas is checked from the header before
/// any frame is decoded; frames past [`GIF_MAX_FRAMES`] or the frame budget
/// are never decoded, and the GIF comes back as its first frame, a still.
fn clean_gif(bytes: &[u8], max_edge: u32) -> Result<CleanImage, CleanImageError> {
    let mut decoder = GifDecoder::new(Cursor::new(bytes)).map_err(malformed)?;
    let (width, height) = decoder.dimensions();
    dimensions_allowed(width, height)?;
    let canvas_pixels = u64::from(width) * u64::from(height);
    if canvas_pixels > GIF_MAX_CANVAS_PIXELS {
        return Err(CleanImageError::TooLarge);
    }
    decoder
        .set_limits(limits())
        .map_err(|_| CleanImageError::TooLarge)?;
    let repeat = match decoder.loop_count() {
        image::metadata::LoopCount::Infinite => Repeat::Infinite,
        image::metadata::LoopCount::Finite(count) => {
            Repeat::Finite(u16::try_from(count.get()).unwrap_or(u16::MAX))
        }
    };
    // Scaled once for every frame alike, so the frames keep one canvas.
    let scale = f64::from(max_edge) / f64::from(width.max(height));
    let (out_width, out_height) = if scale < 1.0 {
        (
            ((f64::from(width) * scale) as u32).max(1),
            ((f64::from(height) * scale) as u32).max(1),
        )
    } else {
        (width, height)
    };
    let mut frames: Vec<Frame> = Vec::new();
    let mut spent = 0_u64;
    let mut over_budget = false;
    for frame in decoder.into_frames() {
        if frames.len() == GIF_MAX_FRAMES {
            over_budget = true;
            break;
        }
        spent = spent.saturating_add(canvas_pixels * 4);
        if spent > GIF_FRAME_BUDGET_BYTES {
            over_budget = true;
            break;
        }
        // A frame that does not decode ends the animation where it broke.
        let Ok(frame) = frame else {
            break;
        };
        let delay = frame.delay();
        let buffer = frame.into_buffer();
        let buffer: RgbaImage = if (out_width, out_height) == (width, height) {
            buffer
        } else {
            image::imageops::thumbnail(&buffer, out_width, out_height)
        };
        frames.push(Frame::from_parts(buffer, 0, 0, delay));
    }
    let Some(first) = frames.first() else {
        return Err(CleanImageError::Malformed);
    };
    if over_budget {
        let still = DynamicImage::ImageRgba8(first.buffer().clone());
        let (bytes, mime_type) = encode_clean(&still)?;
        return Ok(CleanImage {
            bytes,
            mime_type,
            width: out_width,
            height: out_height,
            first_frame_only: true,
        });
    }
    let mut encoded = Vec::new();
    {
        let mut encoder = GifEncoder::new_with_speed(&mut encoded, GIF_ENCODE_SPEED);
        encoder.set_repeat(repeat).map_err(malformed)?;
        encoder.encode_frames(frames).map_err(malformed)?;
    }
    Ok(CleanImage {
        bytes: encoded,
        mime_type: "image/gif",
        width: out_width,
        height: out_height,
        first_frame_only: false,
    })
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

/// Decodes a received PNG, JPEG, WebP or GIF within the limits and re-encodes it,
/// scaled down to at most `max_edge` pixels a side. Blocking: call it off
/// the async executor.
pub fn clean_image(bytes: &[u8], max_edge: u32) -> Result<CleanImage, CleanImageError> {
    if matches!(image::guess_format(bytes), Ok(ImageFormat::Gif)) {
        return clean_gif(bytes, max_edge);
    }
    let (mut image, orientation, first_frame_only) = decode_received(bytes)?;
    if image.width() > max_edge || image.height() > max_edge {
        // The integer box filter, not `resize`: no float frame of the source.
        // Rotating would hold a second frame: it waits for the smaller one.
        image = image.thumbnail(max_edge, max_edge);
    }
    image.apply_orientation(orientation);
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
    fn dimensions_come_from_the_header_and_sixteen_bit_pngs_decode_to_eight_bits() {
        assert_eq!(image_dimensions(&png(30, 20, false)), Some((30, 20)));
        assert_eq!(image_dimensions(&jpeg(7, 5)), Some((7, 5)));
        assert_eq!(image_dimensions(b"not an image"), None);
        let mut deep = Vec::new();
        PngEncoder::new(&mut deep)
            .write_image(&[0x7f; 8 * 6 * 8], 8, 6, ExtendedColorType::Rgba16)
            .unwrap();
        let decoded = decode_png_8bit(&deep).unwrap();
        assert_eq!(decoded.image.color(), image::ColorType::Rgba8);
        let clean = clean_image(&deep, CLEAN_IMAGE_VIEWER_EDGE).unwrap();
        assert_eq!((clean.width, clean.height), (8, 6));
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
        // A GIF header with no frame decodes to nothing.
        assert_eq!(
            clean_image(b"GIF89a\x01\0\x01\0\0\0\0;", CLEAN_IMAGE_VIEWER_EDGE),
            Err(CleanImageError::Malformed)
        );
        for bytes in [b"<svg onload='x()'/>".as_slice(), b"MZ\0\0", b""] {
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

    /// An animated GIF the `image` encoder writes: `frames` frames of
    /// `side` x `side`, the n-th with a delay of (n + 1) * 30 ms, looping `repeat`.
    fn animated_gif(side: u32, frames: u32, repeat: Repeat) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            encoder.set_repeat(repeat).unwrap();
            for index in 0..frames {
                let buffer = RgbaImage::from_fn(side, side, |x, y| {
                    image::Rgba([(x * 40 + index * 60) as u8, (y * 40) as u8, 90, 255])
                });
                let delay = image::Delay::from_numer_denom_ms((index + 1) * 30, 1);
                encoder
                    .encode_frame(Frame::from_parts(buffer, 0, 0, delay))
                    .unwrap();
            }
        }
        bytes
    }

    /// A hand-made GIF: a `canvas` x `canvas` screen and `frames` frames of
    /// one pixel each, which the decoder composes to whole canvases.
    fn tiny_frame_gif(canvas: u16, frames: usize) -> Vec<u8> {
        let pixel = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b";
        let mut bytes = pixel[..19].to_vec();
        bytes[6..8].copy_from_slice(&canvas.to_le_bytes());
        bytes[8..10].copy_from_slice(&canvas.to_le_bytes());
        for _ in 0..frames {
            bytes.extend_from_slice(&pixel[19..pixel.len() - 1]);
        }
        bytes.push(0x3b);
        bytes
    }

    /// The frames' delays and the loop count (`None`: forever).
    fn gif_frames(bytes: &[u8]) -> (Vec<(u32, u32)>, Option<u32>) {
        let decoder = GifDecoder::new(Cursor::new(bytes)).unwrap();
        let loops = match decoder.loop_count() {
            image::metadata::LoopCount::Infinite => None,
            image::metadata::LoopCount::Finite(count) => Some(count.get()),
        };
        let delays = decoder
            .into_frames()
            .map(|frame| frame.unwrap().delay().numer_denom_ms())
            .collect();
        (delays, loops)
    }

    #[test]
    fn an_animated_gif_stays_animated_with_its_frames_delays_and_loops() {
        let source = animated_gif(8, 3, Repeat::Finite(3));
        // Only the delays and the loop count travel: no comment or other extension.
        let mut tagged = source[..source.len() - 1].to_vec();
        tagged.extend_from_slice(b"\x21\xfe\x06secret\0\x3b");
        let clean = clean_image(&tagged, CLEAN_IMAGE_VIEWER_EDGE).unwrap();
        assert_eq!(clean.mime_type, "image/gif");
        assert!(!clean.first_frame_only);
        assert_eq!((clean.width, clean.height), (8, 8));
        assert_ne!(clean.bytes, tagged);
        assert!(!clean.bytes.windows(6).any(|window| window == b"secret"));
        let (delays, loops) = gif_frames(&clean.bytes);
        assert_eq!(delays, gif_frames(&source).0);
        assert_eq!(delays.len(), 3);
        assert_eq!(loops, Some(3));
        // A large animation keeps its frames at the inline edge.
        let clean = clean_image(&animated_gif(64, 2, Repeat::Infinite), 16).unwrap();
        assert_eq!((clean.width, clean.height), (16, 16));
        assert_eq!(gif_frames(&clean.bytes).0.len(), 2);
        assert_eq!(gif_frames(&clean.bytes).1, None);
    }

    #[test]
    fn too_many_frames_or_a_pixel_bomb_becomes_a_still_without_a_panic() {
        let clean =
            clean_image(&tiny_frame_gif(1, GIF_MAX_FRAMES), CLEAN_IMAGE_VIEWER_EDGE).unwrap();
        assert!(clean.mime_type == "image/gif" && !clean.first_frame_only);
        let still = clean_image(
            &tiny_frame_gif(1, GIF_MAX_FRAMES + 1),
            CLEAN_IMAGE_VIEWER_EDGE,
        )
        .unwrap();
        assert!(still.first_frame_only);
        assert_ne!(still.mime_type, "image/gif");
        // Three 16 MP canvases pass the 160 MiB frame budget: the first frame alone shows.
        let bomb = tiny_frame_gif(4096, 3);
        assert!(bomb.len() < 100);
        let still = clean_image(&bomb, CLEAN_IMAGE_INLINE_EDGE).unwrap();
        assert!(still.first_frame_only);
        assert_eq!((still.width, still.height), (1024, 1024));
        // A canvas past 16 MP is not decoded at all.
        assert_eq!(
            clean_image(&tiny_frame_gif(4097, 1), CLEAN_IMAGE_VIEWER_EDGE),
            Err(CleanImageError::TooLarge)
        );
    }

    #[test]
    fn a_truncated_or_disguised_gif_fails_safely() {
        let source = animated_gif(8, 3, Repeat::Infinite);
        assert_eq!(
            clean_image(&source[..20], CLEAN_IMAGE_VIEWER_EDGE),
            Err(CleanImageError::Malformed)
        );
        for cut in [40, source.len() / 2, source.len() - 2] {
            // Whatever decoded before the cut, or nothing: never a panic, never the input.
            if let Ok(clean) = clean_image(&source[..cut], CLEAN_IMAGE_VIEWER_EDGE) {
                assert_ne!(clean.bytes, &source[..cut]);
            }
        }
        // A GIF signature over PNG data, and a PNG signature over GIF data.
        let mut gif_over_png = b"GIF89a".to_vec();
        gif_over_png.extend_from_slice(&png(4, 4, false)[8..]);
        assert!(clean_image(&gif_over_png, CLEAN_IMAGE_VIEWER_EDGE).is_err());
        let mut png_over_gif = b"\x89PNG\r\n\x1a\n".to_vec();
        png_over_gif.extend_from_slice(&source[6..]);
        assert_eq!(
            clean_image(&png_over_gif, CLEAN_IMAGE_VIEWER_EDGE),
            Err(CleanImageError::Malformed)
        );
    }
}
