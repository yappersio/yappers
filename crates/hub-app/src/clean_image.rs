//! Content disarm for received raster images: a peer's PNG, JPEG or WebP is
//! decoded here, by the memory-safe `image` crate within fixed pixel,
//! dimension and allocation limits, and only a fresh encoding of its pixels
//! reaches a webview. Metadata, trailing data and the original bitstream stay
//! behind; saving the original remains the protected export's job.
//!
//! An animated PNG or WebP keeps its first frame and says so. A GIF keeps its
//! animation (see [`clean_gif`]): a pre-scan reads its frame descriptors, the
//! decoder composes each frame (disposal and blending are its job), and the
//! frames are streamed into a fresh GIF that carries only their delays and the
//! loop count, at an edge chosen so the whole animation fits one output
//! budget. A GIF past the frame count or the composing budget is handed over
//! as its first frame, a still.

use std::{
    collections::VecDeque,
    io::Cursor,
    num::NonZeroU64,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use image::{
    AnimationDecoder, DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageFormat,
    Limits, RgbaImage,
    codecs::{
        gif::GifDecoder,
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
/// A GIF's canvas is composed whole for every frame: at most 16 MP of it.
const GIF_MAX_CANVAS_PIXELS: u64 = 16 * 1024 * 1024;
/// A GIF animates with at most this many frames.
pub const GIF_MAX_FRAMES: usize = 300;
/// The CPU bound: every frame is composed at its full canvas, about 9 ns a
/// pixel in release on the dev PC (i9-13900K). 1024 x 1024 x 200 frames is
/// about 2 s of composing there and some 6-8 s on a mid-range phone; more
/// is a still.
const GIF_MAX_COMPOSED_PIXELS: u64 = 1024 * 1024 * 200;
/// Frames x output pixels: the edge is chosen so the animation fits this.
/// Frames are scaled nearest-neighbour, so a frame of at most 256 colours
/// keeps them and takes the exact palette; only a frame past 256 takes
/// NeuQuant, at about 90 ns an output pixel, which this bounds to about
/// 1.5 s on the dev PC, 5-6 s on a phone, and the output to about one byte a
/// pixel, under the byte cap.
const GIF_MAX_OUTPUT_PIXELS: u64 = 16 * 1024 * 1024;
/// The sanitized-output budget: a fresh GIF always fits one clean-image
/// cache entry, and the webview bridges accept exactly this much
/// (`attachmentImagePreviewsBridge.ts`). It is not the source budget: a
/// delta-coded source of at most 8 MiB re-encodes as whole frames, and
/// ordinary animations measure 7-12 MiB out (640 x 480 x 200: 10.7 MiB).
/// Past it, the GIF is a still.
pub const CLEAN_GIF_OUTPUT_MAX_BYTES: usize = 24 * 1024 * 1024;
/// NeuQuant's sampling step for a frame of more than 256 colours (1 best, 30 fastest).
const GIF_ENCODE_SPEED: i32 = 20;
/// B10: a phone keeps half, as the system ends a background app that holds much memory sooner.
const CACHE_MAX_BYTES: usize = if cfg!(any(target_os = "android", target_os = "ios")) {
    16 * 1024 * 1024
} else {
    32 * 1024 * 1024
};
/// Animated GIF outputs have a lane of their own: ordinary long animations
/// measure 7-12 MiB out (`gif_clean_timings`), so the stills' 32 MiB would
/// hold two and let them evict each other, re-encoding for seconds on every
/// remount. 64 MiB holds five such or two at the 24 MiB cap; with the
/// stills' lane, clean images take at most 96 MiB.
const GIF_CACHE_MAX_BYTES: usize = if cfg!(any(target_os = "android", target_os = "ios")) {
    // Still one GIF at the 24 MiB output cap.
    32 * 1024 * 1024
} else {
    64 * 1024 * 1024
};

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

/// What the pre-scan reads of a GIF without decoding a pixel: its screen,
/// how many frames it has (counting stops one past [`GIF_MAX_FRAMES`]) and
/// the loop count it names, `None` when it names none (it plays once).
struct GifScan {
    width: u32,
    height: u32,
    frames: usize,
    repeat: Option<gif::Repeat>,
}

/// Reads every frame descriptor, skipping the image data, under the decode
/// budget. A frame outside the logical screen is refused; one that does not
/// read ends the frames where it broke.
fn scan_gif(bytes: &[u8]) -> Result<GifScan, CleanImageError> {
    let mut options = gif::DecodeOptions::new();
    options.set_memory_limit(gif::MemoryLimit::Bytes(
        NonZeroU64::new(CLEAN_IMAGE_MAX_DECODE_BYTES).expect("the budget is not zero"),
    ));
    options.skip_frame_decoding(true);
    options.check_frame_consistency(true);
    let mut decoder = options
        .read_info(Cursor::new(bytes))
        .map_err(|_| CleanImageError::Malformed)?;
    let (width, height) = (u32::from(decoder.width()), u32::from(decoder.height()));
    dimensions_allowed(width, height)?;
    if u64::from(width) * u64::from(height) > GIF_MAX_CANVAS_PIXELS {
        return Err(CleanImageError::TooLarge);
    }
    let mut frames = 0;
    while frames <= GIF_MAX_FRAMES {
        match decoder.read_next_frame() {
            Ok(Some(frame)) => {
                let right = u32::from(frame.left) + u32::from(frame.width);
                let bottom = u32::from(frame.top) + u32::from(frame.height);
                if right > width || bottom > height {
                    return Err(CleanImageError::Malformed);
                }
                frames += 1;
            }
            Ok(None) => break,
            // Only the frames before the break are ever decoded.
            Err(_) => break,
        }
    }
    if frames == 0 {
        return Err(CleanImageError::Malformed);
    }
    let repeat = match decoder.repeat() {
        // The decoder's answer for a GIF without a NETSCAPE extension.
        gif::Repeat::Finite(0) => None,
        named => Some(named),
    };
    Ok(GifScan {
        width,
        height,
        frames,
        repeat,
    })
}

/// The output size for `frames` frames of a `width` x `height` canvas:
/// within `max_edge`, and small enough that every frame together stays
/// within `pixel_budget`.
fn gif_output_size(
    width: u32,
    height: u32,
    frames: usize,
    max_edge: u32,
    pixel_budget: u64,
) -> (u32, u32) {
    let canvas = (u64::from(width) * u64::from(height)) as f64;
    let per_frame = pixel_budget as f64 / frames.max(1) as f64;
    let scale = (f64::from(max_edge) / f64::from(width.max(height)))
        .min((per_frame / canvas).sqrt())
        .min(1.0);
    (
        ((f64::from(width) * scale) as u32).clamp(1, width),
        ((f64::from(height) * scale) as u32).clamp(1, height),
    )
}

fn gif_decoder(bytes: &[u8]) -> Result<GifDecoder<Cursor<&[u8]>>, CleanImageError> {
    let mut decoder = GifDecoder::new(Cursor::new(bytes)).map_err(malformed)?;
    decoder
        .set_limits(limits())
        .map_err(|_| CleanImageError::TooLarge)?;
    Ok(decoder)
}

/// Nearest-neighbour scaling by direct index, sampling each output pixel's
/// centre (`(2x + 1) * source / 2w`): `imageops::resize` runs even
/// `Nearest` through its separable float filter, a full-width float pass per
/// frame that cost more than decoding a large animation.
fn sample_nearest(source: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    let (source_width, source_height) = source.dimensions();
    let columns: Vec<u32> = (0..width)
        .map(|x| ((2 * u64::from(x) + 1) * u64::from(source_width) / (2 * u64::from(width))) as u32)
        .collect();
    RgbaImage::from_fn(width, height, |x, y| {
        let row =
            ((2 * u64::from(y) + 1) * u64::from(source_height) / (2 * u64::from(height))) as u32;
        *source.get_pixel(columns[x as usize], row)
    })
}

/// A composed RGBA frame as a GIF frame: a palette built straight from its
/// colours when it has at most 256 (lossless, one pass), NeuQuant past that.
/// Alpha is one bit in a GIF: below half is transparent.
fn gif_frame(pixels: &mut [u8], width: u16, height: u16) -> gif::Frame<'static> {
    for pixel in pixels.chunks_exact_mut(4) {
        pixel[3] = if pixel[3] < 128 { 0 } else { 255 };
    }
    // Open addressing over 1024 slots holds the at most 256 colours.
    const EMPTY: u32 = u32::MAX;
    let mut keys = [EMPTY; 1024];
    let mut slots = [0_u8; 1024];
    let mut palette: Vec<u8> = Vec::with_capacity(256 * 3);
    let mut transparent: Option<u8> = None;
    let mut indices = Vec::with_capacity(pixels.len() / 4);
    let mut fits = true;
    for pixel in pixels.chunks_exact(4) {
        let colours = palette.len() / 3;
        let index = if pixel[3] == 0 {
            match transparent {
                Some(index) => index,
                None if colours < 256 => {
                    palette.extend_from_slice(&[0, 0, 0]);
                    transparent = Some(colours as u8);
                    colours as u8
                }
                None => {
                    fits = false;
                    break;
                }
            }
        } else {
            let key = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], 0]);
            let mut slot = (key.wrapping_mul(0x9e37_79b1) >> 22) as usize;
            loop {
                if keys[slot] == key {
                    break slots[slot];
                }
                if keys[slot] == EMPTY {
                    if colours == 256 {
                        fits = false;
                        break 0;
                    }
                    keys[slot] = key;
                    slots[slot] = colours as u8;
                    palette.extend_from_slice(&pixel[..3]);
                    break colours as u8;
                }
                slot = (slot + 1) & 1023;
            }
        };
        if !fits {
            break;
        }
        indices.push(index);
    }
    if fits {
        gif::Frame::from_palette_pixels(width, height, indices, palette, transparent)
    } else {
        #[cfg(test)]
        NEUQUANT_FRAMES.with(|count| count.set(count.get() + 1));
        gif::Frame::from_rgba_speed(width, height, pixels, GIF_ENCODE_SPEED)
    }
}

#[cfg(test)]
thread_local! {
    /// The frames this thread quantized with NeuQuant: the tests read it.
    static NEUQUANT_FRAMES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Streams `scan.frames` composed frames into a fresh GIF of `size`: one
/// composed canvas and one scaled frame at a time. `None` when the output
/// passes [`CLEAN_GIF_OUTPUT_MAX_BYTES`].
fn encode_gif_animation(
    bytes: &[u8],
    scan: &GifScan,
    (width, height): (u32, u32),
) -> Result<Option<CleanImage>, CleanImageError> {
    let narrow = |side: u32| u16::try_from(side).map_err(|_| CleanImageError::TooLarge);
    let mut encoder = gif::Encoder::new(Vec::new(), narrow(width)?, narrow(height)?, &[])
        .map_err(|_| CleanImageError::Malformed)?;
    if let Some(repeat) = scan.repeat {
        encoder
            .set_repeat(repeat)
            .map_err(|_| CleanImageError::Malformed)?;
    }
    let mut written = 0;
    for frame in gif_decoder(bytes)?.into_frames().take(scan.frames) {
        // A frame that does not decode ends the animation where it broke.
        let Ok(frame) = frame else {
            break;
        };
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        let centiseconds = (u64::from(numerator) / u64::from(denominator.max(1)) + 5) / 10;
        let buffer = frame.into_buffer();
        // Nearest-neighbour, not a box filter: averaging makes new colours,
        // which would push almost every scaled frame past 256 and into
        // NeuQuant. Pixel art keeps its look this way too.
        let mut buffer: RgbaImage = if buffer.dimensions() == (width, height) {
            buffer
        } else {
            sample_nearest(&buffer, width, height)
        };
        let mut out = gif_frame(&mut buffer, narrow(width)?, narrow(height)?);
        out.delay = u16::try_from(centiseconds).unwrap_or(u16::MAX);
        // Every frame is the whole composed canvas: clear it before the next,
        // so a transparent pixel never shows the frame before.
        out.dispose = gif::DisposalMethod::Background;
        encoder
            .write_frame(&out)
            .map_err(|_| CleanImageError::Malformed)?;
        written += 1;
        if encoder.get_ref().len() > CLEAN_GIF_OUTPUT_MAX_BYTES {
            return Ok(None);
        }
    }
    if written == 0 {
        return Err(CleanImageError::Malformed);
    }
    let bytes = encoder
        .into_inner()
        .map_err(|_| CleanImageError::Malformed)?;
    if bytes.len() > CLEAN_GIF_OUTPUT_MAX_BYTES {
        return Ok(None);
    }
    Ok(Some(CleanImage {
        bytes,
        mime_type: "image/gif",
        width,
        height,
        first_frame_only: false,
    }))
}

/// A GIF's first frame alone, a still within `max_edge`.
fn gif_still(bytes: &[u8], max_edge: u32) -> Result<CleanImage, CleanImageError> {
    let first = gif_decoder(bytes)?
        .into_frames()
        .next()
        .ok_or(CleanImageError::Malformed)?
        .map_err(malformed)?;
    let mut still = DynamicImage::ImageRgba8(first.into_buffer());
    if still.width() > max_edge || still.height() > max_edge {
        still = still.thumbnail(max_edge, max_edge);
    }
    let (bytes, mime_type) = encode_clean(&still)?;
    Ok(CleanImage {
        bytes,
        mime_type,
        width: still.width(),
        height: still.height(),
        first_frame_only: true,
    })
}

/// A received GIF, written again (see the module doc). The pre-scan checks
/// the screen and every frame's rectangle before a pixel is decoded and
/// counts the frames; past [`GIF_MAX_FRAMES`] or [`GIF_MAX_COMPOSED_PIXELS`]
/// only the first frame is decoded, as a still. Otherwise the whole
/// animation is streamed at the edge [`gif_output_size`] picks, and smaller
/// again should the output pass its byte cap.
fn clean_gif(bytes: &[u8], max_edge: u32) -> Result<CleanImage, CleanImageError> {
    let scan = scan_gif(bytes)?;
    let canvas = u64::from(scan.width) * u64::from(scan.height);
    if scan.frames > GIF_MAX_FRAMES || scan.frames as u64 * canvas > GIF_MAX_COMPOSED_PIXELS {
        return gif_still(bytes, max_edge);
    }
    for budget in [GIF_MAX_OUTPUT_PIXELS, GIF_MAX_OUTPUT_PIXELS / 4] {
        let size = gif_output_size(scan.width, scan.height, scan.frames, max_edge, budget);
        if let Some(clean) = encode_gif_animation(bytes, &scan, size)? {
            return Ok(clean);
        }
    }
    gif_still(bytes, max_edge)
}

/// Whether `bytes` are a GIF: its decode runs longest, so callers give it
/// its own worker.
pub fn is_gif(bytes: &[u8]) -> bool {
    matches!(image::guess_format(bytes), Ok(ImageFormat::Gif))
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
    if is_gif(bytes) {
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
/// [`CACHE_MAX_BYTES`] for stills and failures and [`GIF_CACHE_MAX_BYTES`]
/// for animated GIFs; a failure is remembered as well, so a list of bad
/// images is not decoded again on every render.
#[derive(Default)]
pub struct CleanImageCache {
    #[expect(
        clippy::type_complexity,
        reason = "Two cache lanes retain hash/result entries together with their charged byte totals."
    )]
    lanes: [Mutex<(VecDeque<([u8; 32], CleanImageResult)>, usize)>; 2],
}

fn entry_bytes(result: &CleanImageResult) -> usize {
    64 + result.as_ref().map_or(0, |image| image.bytes.len())
}

const LANE_BUDGETS: [usize; 2] = [CACHE_MAX_BYTES, GIF_CACHE_MAX_BYTES];

fn lane(result: &CleanImageResult) -> usize {
    usize::from(
        result
            .as_ref()
            .is_ok_and(|image| image.mime_type == "image/gif"),
    )
}

impl CleanImageCache {
    /// B10: lets go of every clean image while nothing shows them (the window hidden to the
    /// tray); the next view decodes again.
    pub fn clear(&self) {
        for lane in &self.lanes {
            *lane.lock().unwrap_or_else(PoisonError::into_inner) = Default::default();
        }
    }

    pub fn get(&self, key: &[u8; 32]) -> Option<CleanImageResult> {
        self.lanes.iter().find_map(|lane| {
            let mut guard = lane.lock().unwrap_or_else(PoisonError::into_inner);
            let position = guard.0.iter().position(|(held, _)| held == key)?;
            let entry = guard.0.remove(position)?;
            let result = entry.1.clone();
            guard.0.push_back(entry);
            Some(result)
        })
    }

    pub fn insert(&self, key: [u8; 32], result: CleanImageResult) {
        let size = entry_bytes(&result);
        let chosen = lane(&result);
        let budget = LANE_BUDGETS[chosen];
        if size > budget {
            return;
        }
        for (index, lane) in self.lanes.iter().enumerate() {
            let mut guard = lane.lock().unwrap_or_else(PoisonError::into_inner);
            let (entries, total) = &mut *guard;
            if let Some(position) = entries.iter().position(|(held, _)| *held == key)
                && let Some((_, old)) = entries.remove(position)
            {
                *total -= entry_bytes(&old);
            }
            if index != chosen {
                continue;
            }
            while *total + size > budget {
                let Some((_, old)) = entries.pop_front() else {
                    break;
                };
                *total -= entry_bytes(&old);
            }
            entries.push_back((key, result.clone()));
            *total += size;
        }
    }

    pub fn held_bytes(&self) -> usize {
        self.lanes
            .iter()
            .map(|lane| lane.lock().unwrap_or_else(PoisonError::into_inner).1)
            .sum()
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

    #[test]
    fn long_gifs_have_their_own_lane_so_they_neither_evict_each_other_nor_stills() {
        let cache = CleanImageCache::default();
        let image = |size: usize, mime_type: &'static str| {
            Ok(Arc::new(CleanImage {
                bytes: vec![0; size],
                mime_type,
                width: 1,
                height: 1,
                first_frame_only: false,
            }))
        };
        let key = |n: u8| clean_image_cache_key(&[&[n]]);
        cache.insert(key(1), image(CACHE_MAX_BYTES / 2, "image/png"));
        // Two outputs at the GIF cap, and a long ordinary one beside them.
        cache.insert(key(2), image(CLEAN_GIF_OUTPUT_MAX_BYTES, "image/gif"));
        cache.insert(key(3), image(CLEAN_GIF_OUTPUT_MAX_BYTES, "image/gif"));
        cache.insert(key(4), image(12 * 1024 * 1024, "image/gif"));
        for n in 1..=4 {
            assert!(cache.get(&key(n)).is_some(), "{n}");
        }
        assert!(cache.held_bytes() <= CACHE_MAX_BYTES + GIF_CACHE_MAX_BYTES);
        // A key that turns from a GIF into a failure moves lanes, never held twice.
        cache.insert(key(4), Err(CleanImageError::Malformed));
        assert_eq!(cache.get(&key(4)), Some(Err(CleanImageError::Malformed)));
        assert!(cache.held_bytes() < CACHE_MAX_BYTES + 2 * CLEAN_GIF_OUTPUT_MAX_BYTES + 1024);
    }

    /// An animated GIF the `gif` encoder writes: `frames` frames of `side` x
    /// `side`, the n-th with a delay of (n + 1) * 3 centiseconds, and a
    /// NETSCAPE loop count only when `repeat` names one.
    fn animated_gif(side: u16, frames: u16, repeat: Option<gif::Repeat>) -> Vec<u8> {
        let mut encoder = gif::Encoder::new(Vec::new(), side, side, &[]).unwrap();
        if let Some(repeat) = repeat {
            encoder.set_repeat(repeat).unwrap();
        }
        for index in 0..frames {
            let mut pixels = Vec::new();
            for y in 0..side {
                for x in 0..side {
                    pixels.extend_from_slice(&[
                        (x * 40 + index * 60) as u8,
                        (y * 40) as u8,
                        90,
                        255,
                    ]);
                }
            }
            let mut frame = gif::Frame::from_rgba_speed(side, side, &mut pixels, 10);
            frame.delay = (index + 1) * 3;
            encoder.write_frame(&frame).unwrap();
        }
        encoder.into_inner().unwrap()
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

    /// The frames' delays in centiseconds, the loop count named, and each
    /// frame's disposal, read by the `gif` decoder.
    fn gif_frames(bytes: &[u8]) -> (Vec<u16>, Option<gif::Repeat>, Vec<gif::DisposalMethod>) {
        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        let mut decoder = options.read_info(Cursor::new(bytes)).unwrap();
        let mut delays = Vec::new();
        let mut disposals = Vec::new();
        while let Some(frame) = decoder.read_next_frame().unwrap() {
            delays.push(frame.delay);
            disposals.push(frame.dispose);
        }
        let repeat = match decoder.repeat() {
            gif::Repeat::Finite(0) => None,
            named => Some(named),
        };
        (delays, repeat, disposals)
    }

    #[test]
    fn an_animated_gif_stays_animated_with_its_frames_delays_and_loops() {
        let source = animated_gif(8, 3, Some(gif::Repeat::Finite(3)));
        // Only the delays and the loop count travel: no comment or other extension.
        let mut tagged = source[..source.len() - 1].to_vec();
        tagged.extend_from_slice(b"\x21\xfe\x06secret\0\x3b");
        let clean = clean_image(&tagged, CLEAN_IMAGE_VIEWER_EDGE).unwrap();
        assert_eq!(clean.mime_type, "image/gif");
        assert!(!clean.first_frame_only);
        assert_eq!((clean.width, clean.height), (8, 8));
        assert_ne!(clean.bytes, tagged);
        assert!(!clean.bytes.windows(6).any(|window| window == b"secret"));
        let (delays, repeat, disposals) = gif_frames(&clean.bytes);
        assert_eq!(delays, vec![3, 6, 9]);
        assert_eq!(repeat, Some(gif::Repeat::Finite(3)));
        assert!(
            disposals
                .iter()
                .all(|dispose| *dispose == gif::DisposalMethod::Background)
        );
        // A source that names no loop count plays once and gains none.
        let once = clean_image(&animated_gif(8, 2, None), CLEAN_IMAGE_VIEWER_EDGE).unwrap();
        assert_eq!(gif_frames(&once.bytes).1, None);
        assert!(!once.bytes.windows(8).any(|window| window == b"NETSCAPE"));
        // A large animation keeps its frames at the inline edge.
        let clean = clean_image(&animated_gif(64, 2, Some(gif::Repeat::Infinite)), 16).unwrap();
        assert_eq!((clean.width, clean.height), (16, 16));
        assert_eq!(gif_frames(&clean.bytes).0.len(), 2);
        assert_eq!(gif_frames(&clean.bytes).1, Some(gif::Repeat::Infinite));
    }

    #[test]
    fn ordinary_long_gifs_stay_animated_at_a_smaller_edge_within_the_output_budget() {
        // 200 frames of 640 x 480 pass the old per-canvas budget: now they shrink.
        let (width, height) = gif_output_size(640, 480, 200, 1024, GIF_MAX_OUTPUT_PIXELS);
        assert!(width < 640 && u64::from(width) * u64::from(height) * 200 <= GIF_MAX_OUTPUT_PIXELS);
        assert_eq!(
            gif_output_size(498, 280, 100, 1024, GIF_MAX_OUTPUT_PIXELS),
            (498, 280)
        );
        let (width, height) = gif_output_size(1024, 1024, 300, 4096, GIF_MAX_OUTPUT_PIXELS);
        assert!(u64::from(width) * u64::from(height) * 300 <= GIF_MAX_OUTPUT_PIXELS);
        let clean = clean_image(&tiny_frame_gif(400, 220), CLEAN_IMAGE_VIEWER_EDGE).unwrap();
        assert!(clean.mime_type == "image/gif" && !clean.first_frame_only);
        assert!(clean.width < 400);
        assert!(u64::from(clean.width) * u64::from(clean.height) * 220 <= GIF_MAX_OUTPUT_PIXELS);
        assert_eq!(gif_frames(&clean.bytes).0.len(), 220);
        assert!(clean.bytes.len() <= CLEAN_GIF_OUTPUT_MAX_BYTES);
    }

    #[test]
    fn a_transparent_moving_sprite_does_not_ghost() {
        // A 2 x 2 opaque red sprite moving right over a transparent 8 x 4 canvas,
        // each frame drawn on a cleared canvas (disposal "background").
        let mut encoder = gif::Encoder::new(Vec::new(), 8, 4, &[]).unwrap();
        for step in 0..3_u16 {
            let mut frame =
                gif::Frame::from_palette_pixels(2, 2, vec![0; 4], vec![255, 0, 0], None);
            frame.left = step * 3;
            frame.top = 1;
            frame.dispose = gif::DisposalMethod::Background;
            frame.delay = 5;
            encoder.write_frame(&frame).unwrap();
        }
        let source = encoder.into_inner().unwrap();
        let clean = clean_image(&source, CLEAN_IMAGE_VIEWER_EDGE).unwrap();
        assert_eq!(clean.mime_type, "image/gif");
        // Composed as a browser would draw the clean GIF: each frame alone.
        let frames: Vec<RgbaImage> = gif_decoder(&clean.bytes)
            .unwrap()
            .into_frames()
            .map(|frame| frame.unwrap().into_buffer())
            .collect();
        assert_eq!(frames.len(), 3);
        for (step, frame) in frames.iter().enumerate() {
            for x in 0..8 {
                let inside = (step as u32 * 3..step as u32 * 3 + 2).contains(&x);
                assert_eq!(frame.get_pixel(x, 1)[3] == 255, inside, "step {step} x {x}");
            }
        }
    }

    #[test]
    fn palettes_are_exact_up_to_256_colours() {
        let mut pixels: Vec<u8> = (0..256_u32)
            .flat_map(|index| [index as u8, (255 - index) as u8, 7, 255])
            .collect();
        let frame = gif_frame(&mut pixels.clone(), 16, 16);
        assert_eq!(frame.palette.as_ref().unwrap().len(), 256 * 3);
        assert_eq!(frame.transparent, None);
        // A transparent pixel takes a slot of its own.
        pixels[3] = 0;
        let frame = gif_frame(&mut pixels, 16, 16);
        assert_eq!(frame.palette.as_ref().unwrap().len(), 256 * 3);
        assert_eq!(frame.transparent, Some(0));
    }

    #[test]
    fn nearest_sampling_takes_source_pixels_only_and_spans_the_whole_source() {
        let source = RgbaImage::from_fn(7, 5, |x, y| image::Rgba([x as u8, y as u8, 9, 255]));
        let scaled = sample_nearest(&source, 3, 2);
        assert_eq!(scaled.dimensions(), (3, 2));
        // Each output pixel samples its centre: (2x + 1) * 7 / 6 and (2y + 1) * 5 / 4.
        assert_eq!(scaled.get_pixel(0, 0), source.get_pixel(1, 1));
        assert_eq!(scaled.get_pixel(2, 1), source.get_pixel(5, 3));
        assert_eq!(
            sample_nearest(&source, 1, 1).get_pixel(0, 0),
            source.get_pixel(3, 2)
        );
        // The last column and row stay inside the source, also at its own size.
        assert_eq!(sample_nearest(&source, 7, 5), source);
        assert!(
            scaled
                .pixels()
                .all(|pixel| source.pixels().any(|held| held == pixel))
        );
    }

    #[test]
    fn a_downscaled_256_colour_gif_keeps_an_exact_palette_without_neuquant() {
        // 64 x 64 of 4 x 4 blocks in 256 distinct colours, three frames that shift them.
        let palette: Vec<u8> = (0..256_u32)
            .flat_map(|index| [index as u8, (index * 7) as u8, (255 - index) as u8])
            .collect();
        let mut encoder = gif::Encoder::new(Vec::new(), 64, 64, &palette).unwrap();
        encoder.set_repeat(gif::Repeat::Infinite).unwrap();
        for shift in 0..3_usize {
            let indices: Vec<u8> = (0..64 * 64_usize)
                .map(|at| ((at % 64 / 4 + (at / 64 / 4) * 16 + shift) % 256) as u8)
                .collect();
            let mut frame = gif::Frame::from_indexed_pixels(64, 64, indices, None);
            frame.delay = 5;
            encoder.write_frame(&frame).unwrap();
        }
        let source = encoder.into_inner().unwrap();
        NEUQUANT_FRAMES.with(|count| count.set(0));
        let clean = clean_image(&source, 32).unwrap();
        assert_eq!(NEUQUANT_FRAMES.with(|count| count.get()), 0);
        assert_eq!((clean.width, clean.height), (32, 32));
        assert!(clean.mime_type == "image/gif" && !clean.first_frame_only);
        // Every pixel of every scaled frame is one of the source's own colours.
        let colours: std::collections::HashSet<[u8; 3]> = palette
            .chunks_exact(3)
            .map(|rgb| [rgb[0], rgb[1], rgb[2]])
            .collect();
        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        let mut decoder = options.read_info(Cursor::new(&clean.bytes)).unwrap();
        let mut frames = 0;
        while let Some(frame) = decoder.read_next_frame().unwrap() {
            frames += 1;
            for pixel in frame.buffer.chunks_exact(4) {
                assert!(colours.contains(&[pixel[0], pixel[1], pixel[2]]));
            }
        }
        assert_eq!(frames, 3);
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
        // 16 MP canvases past the composing budget: the first frame alone shows.
        let bomb = tiny_frame_gif(4096, 40);
        assert!(bomb.len() < 1000);
        let still = clean_image(&bomb, CLEAN_IMAGE_INLINE_EDGE).unwrap();
        assert!(still.first_frame_only);
        assert_eq!((still.width, still.height), (1024, 1024));
        // A canvas past 16 MP is not decoded at all.
        assert_eq!(
            clean_image(&tiny_frame_gif(4097, 1), CLEAN_IMAGE_VIEWER_EDGE),
            Err(CleanImageError::TooLarge)
        );
        // A 1 x 1 screen with a 60000 x 60000 frame rectangle is refused before a pixel.
        let mut huge_rect = tiny_frame_gif(1, 1);
        huge_rect[24..28].copy_from_slice(&[0x60, 0xea, 0x60, 0xea]);
        assert_eq!(
            clean_image(&huge_rect, CLEAN_IMAGE_VIEWER_EDGE),
            Err(CleanImageError::Malformed)
        );
    }

    #[test]
    fn a_truncated_or_disguised_gif_fails_safely() {
        let source = animated_gif(8, 3, Some(gif::Repeat::Infinite));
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

    /// Release timings for the review (`cargo test --release -p hub-app
    /// gif_clean_timings -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn gif_clean_timings() {
        fn noisy(width: u16, height: u16, frames: u16, transparent: bool) -> Vec<u8> {
            let mut encoder = gif::Encoder::new(Vec::new(), width, height, &[]).unwrap();
            encoder.set_repeat(gif::Repeat::Infinite).unwrap();
            let mut seed = 0x1234_5678_u32;
            for index in 0..frames {
                let mut pixels = Vec::with_capacity(usize::from(width) * usize::from(height) * 4);
                for y in 0..height {
                    for x in 0..width {
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        let wave = ((x + index * 4) ^ y) as u8;
                        let alpha = if transparent
                            && (x as i32 - (index as i32 * 3 % width as i32)).abs() > 40
                        {
                            0
                        } else {
                            255
                        };
                        pixels.extend_from_slice(&[
                            wave,
                            (seed & 0x3f) as u8 + wave / 2,
                            (y as u8) ^ (index as u8),
                            alpha,
                        ]);
                    }
                }
                let mut frame = gif::Frame::from_rgba_speed(width, height, &mut pixels, 30);
                frame.delay = 4;
                frame.dispose = gif::DisposalMethod::Background;
                encoder.write_frame(&frame).unwrap();
            }
            encoder.into_inner().unwrap()
        }
        for (name, width, height, frames, transparent) in [
            ("498x280x100", 498, 280, 100, false),
            ("640x480x200", 640, 480, 200, false),
            ("800x600x100", 800, 600, 100, false),
            ("1024x1024x200", 1024, 1024, 200, false),
            ("1024x1024x300", 1024, 1024, 300, false),
            ("sticker 512x512x60 transparent", 512, 512, 60, true),
        ] {
            let source = noisy(width, height, frames, transparent);
            for edge in [CLEAN_IMAGE_INLINE_EDGE, CLEAN_IMAGE_VIEWER_EDGE] {
                NEUQUANT_FRAMES.with(|count| count.set(0));
                let started = std::time::Instant::now();
                let clean = clean_image(&source, edge).unwrap();
                println!(
                    "{name} edge {edge}: source {} KiB -> {}x{} {} {} KiB, still {}, {:.2} s, \
                     NeuQuant frames {}",
                    source.len() / 1024,
                    clean.width,
                    clean.height,
                    clean.mime_type,
                    clean.bytes.len() / 1024,
                    clean.first_frame_only,
                    started.elapsed().as_secs_f64(),
                    NEUQUANT_FRAMES.with(|count| count.get())
                );
            }
        }
    }
}
