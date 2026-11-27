//! Turning an animated GIF, or an animated WebP past the sticker bounds,
//! into a canonical animated sticker WebP.
//!
//! There is no animated WebP encoder in the tree, so each frame is written
//! as a lossless still WebP by `image`'s encoder and its `VP8L` bitstream is
//! wrapped in an `ANMF` chunk. The animation is fitted inside the sticker
//! bounds ([`hub_core::sticker`]):
//! - frames are scaled to fit inside [`STICKER_MAX_DIMENSION`] (never up);
//! - only the first [`STICKER_MAX_DURATION_MS`] are kept;
//! - frames are merged evenly down to at most [`STICKER_MAX_FRAMES`];
//! - every delay is at least [`STICKER_MIN_FRAME_MS`] (a GIF delay of 10 ms
//!   or less plays as 100 ms, as browsers do);
//! - when the result is over [`STICKER_MAX_BYTES`] it is scaled down again.
//!
//! The source is decoded frame by frame with a pixel bound, so a long or
//! large animation never holds more than one full frame at a time; at most
//! [`MAX_SOURCE_FRAMES`] source frames are read.

use std::io::Cursor;

use image::{
    AnimationDecoder, DynamicImage, ExtendedColorType, Frame, ImageDecoder, ImageEncoder,
    RgbaImage,
    codecs::{gif::GifDecoder, webp::WebPDecoder, webp::WebPEncoder},
    imageops::FilterType,
};

use hub_core::sticker::{
    STICKER_MAX_BYTES, STICKER_MAX_DIMENSION, STICKER_MAX_DURATION_MS, STICKER_MAX_FRAMES,
    STICKER_MIN_FRAME_MS,
};

use crate::sticker_image::StickerImportError;

/// The most pixels one source frame may have.
const MAX_SOURCE_PIXELS: u64 = 4096 * 4096;
/// The most source frames read before the rest is dropped.
const MAX_SOURCE_FRAMES: usize = 600;
/// The smallest edge a too-large animation is scaled down to before giving up.
const MIN_RETRY_EDGE: u32 = 48;

/// One kept frame: its pixels, fitted inside the sticker edge, and how long it shows.
struct KeptFrame {
    pixels: RgbaImage,
    delay_ms: u32,
}

/// How long a source frame shows, as a sticker allows it.
fn frame_delay(frame: &Frame, gif: bool) -> u32 {
    let (numerator, denominator) = frame.delay().numer_denom_ms();
    let ms = if denominator == 0 {
        0
    } else {
        numerator / denominator
    };
    if gif && ms <= 10 {
        100
    } else {
        ms.max(STICKER_MIN_FRAME_MS)
    }
}

/// The frames of the first [`STICKER_MAX_DURATION_MS`], their delays cut so
/// the loop ends there.
fn read_frames<'a>(
    frames: impl Iterator<Item = image::ImageResult<Frame>> + 'a,
    gif: bool,
) -> Result<Vec<KeptFrame>, StickerImportError> {
    let mut kept: Vec<KeptFrame> = Vec::new();
    let mut elapsed = 0_u32;
    for frame in frames.take(MAX_SOURCE_FRAMES) {
        let frame = frame.map_err(|_| StickerImportError::Invalid)?;
        if elapsed >= STICKER_MAX_DURATION_MS {
            break;
        }
        let delay = frame_delay(&frame, gif).min(STICKER_MAX_DURATION_MS - elapsed);
        elapsed += delay;
        // Scaled at once, so only one full-size frame is ever held.
        let pixels = frame.into_buffer();
        let edge = u32::from(STICKER_MAX_DIMENSION);
        let pixels = if pixels.width() > edge || pixels.height() > edge {
            DynamicImage::ImageRgba8(pixels)
                .resize(edge, edge, FilterType::Triangle)
                .to_rgba8()
        } else {
            pixels
        };
        kept.push(KeptFrame {
            pixels,
            delay_ms: delay,
        });
    }
    if kept.is_empty() {
        return Err(StickerImportError::Invalid);
    }
    // A last frame cut under the floor joins the one before it, which
    // keeps the loop inside the cap.
    if kept.len() > 1
        && kept
            .last()
            .is_some_and(|frame| frame.delay_ms < STICKER_MIN_FRAME_MS)
    {
        let last = kept.pop().expect("more than one frame");
        if let Some(previous) = kept.last_mut() {
            previous.delay_ms += last.delay_ms;
        }
    }
    if kept.len() == 1 {
        kept[0].delay_ms = kept[0].delay_ms.max(STICKER_MIN_FRAME_MS);
    }
    Ok(kept)
}

/// Merges frames evenly down to at most [`STICKER_MAX_FRAMES`]: each kept
/// frame shows for the time of the frames it stands for.
fn decimate(frames: Vec<KeptFrame>) -> Vec<KeptFrame> {
    let count = frames.len();
    if count <= STICKER_MAX_FRAMES as usize {
        return frames;
    }
    let buckets = STICKER_MAX_FRAMES as usize;
    let mut merged: Vec<KeptFrame> = Vec::with_capacity(buckets);
    for (index, frame) in frames.into_iter().enumerate() {
        let bucket = index * buckets / count;
        if bucket < merged.len() {
            merged[bucket].delay_ms += frame.delay_ms;
        } else {
            merged.push(frame);
        }
    }
    merged
}

fn le24(value: u32) -> [u8; 3] {
    let bytes = value.to_le_bytes();
    [bytes[0], bytes[1], bytes[2]]
}

fn push_chunk(out: &mut Vec<u8>, fourcc: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(fourcc);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        out.push(0);
    }
}

/// The `VP8L` bitstream of one lossless frame.
fn vp8l(frame: &RgbaImage) -> Result<Vec<u8>, StickerImportError> {
    let mut still = Vec::new();
    WebPEncoder::new_lossless(&mut still)
        .write_image(
            frame.as_raw(),
            frame.width(),
            frame.height(),
            ExtendedColorType::Rgba8,
        )
        .map_err(|_| StickerImportError::Invalid)?;
    if still.len() < 20 || &still[12..16] != b"VP8L" {
        return Err(StickerImportError::Invalid);
    }
    let size = u32::from_le_bytes([still[16], still[17], still[18], still[19]]) as usize;
    still
        .get(20..20 + size)
        .map(<[u8]>::to_vec)
        .ok_or(StickerImportError::Invalid)
}

/// The animated WebP of `frames` scaled to fit inside `edge`.
fn encode(frames: &[KeptFrame], edge: u32) -> Result<(Vec<u8>, u32, u32), StickerImportError> {
    let first = &frames[0].pixels;
    let scale = (f64::from(edge) / f64::from(first.width().max(first.height()))).min(1.0);
    let width = ((f64::from(first.width()) * scale).round() as u32).max(1);
    let height = ((f64::from(first.height()) * scale).round() as u32).max(1);
    let mut body = b"WEBP".to_vec();
    let mut vp8x = vec![0x02 | 0x10, 0, 0, 0];
    vp8x.extend_from_slice(&le24(width - 1));
    vp8x.extend_from_slice(&le24(height - 1));
    push_chunk(&mut body, b"VP8X", &vp8x);
    push_chunk(&mut body, b"ANIM", &[0, 0, 0, 0, 0, 0]);
    for frame in frames {
        let pixels = if (frame.pixels.width(), frame.pixels.height()) == (width, height) {
            frame.pixels.clone()
        } else {
            image::imageops::resize(&frame.pixels, width, height, FilterType::Triangle)
        };
        let mut anmf = Vec::new();
        anmf.extend_from_slice(&le24(0));
        anmf.extend_from_slice(&le24(0));
        anmf.extend_from_slice(&le24(width - 1));
        anmf.extend_from_slice(&le24(height - 1));
        anmf.extend_from_slice(&le24(frame.delay_ms));
        // Full-canvas frames: no blending, no disposal.
        anmf.push(0x02);
        push_chunk(&mut anmf, b"VP8L", &vp8l(&pixels)?);
        push_chunk(&mut body, b"ANMF", &anmf);
    }
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    Ok((out, width, height))
}

/// Fits the frames inside the sticker bounds, scaling down until the file
/// is small enough.
fn fit(frames: Vec<KeptFrame>) -> Result<Vec<u8>, StickerImportError> {
    let frames = decimate(frames);
    let mut edge = u32::from(STICKER_MAX_DIMENSION);
    loop {
        let (bytes, _, _) = encode(&frames, edge)?;
        if bytes.len() as u64 <= STICKER_MAX_BYTES {
            return Ok(bytes);
        }
        if edge <= MIN_RETRY_EDGE {
            return Err(StickerImportError::TooLarge);
        }
        edge = (edge * 3 / 4).max(MIN_RETRY_EDGE);
    }
}

fn source_bounds(width: u32, height: u32) -> Result<(), StickerImportError> {
    if width == 0 || height == 0 {
        return Err(StickerImportError::Invalid);
    }
    if u64::from(width) * u64::from(height) > MAX_SOURCE_PIXELS {
        return Err(StickerImportError::TooLarge);
    }
    Ok(())
}

/// An animated GIF as a sticker WebP, or `None` for a GIF of one frame
/// (which imports as a still picture). Blocking.
pub(crate) fn gif_to_sticker(bytes: &[u8]) -> Result<Option<Vec<u8>>, StickerImportError> {
    let decoder = GifDecoder::new(Cursor::new(bytes)).map_err(|_| StickerImportError::Invalid)?;
    let (width, height) = decoder.dimensions();
    source_bounds(width, height)?;
    let frames = read_frames(decoder.into_frames(), true)?;
    if frames.len() == 1 {
        return Ok(None);
    }
    fit(frames).map(Some)
}

/// An animated WebP the bounds refused as it is, re-encoded inside them.
/// Blocking.
pub(crate) fn webp_to_sticker(bytes: &[u8]) -> Result<Vec<u8>, StickerImportError> {
    let decoder = WebPDecoder::new(Cursor::new(bytes)).map_err(|_| StickerImportError::Invalid)?;
    let (width, height) = decoder.dimensions();
    source_bounds(width, height)?;
    fit(read_frames(decoder.into_frames(), false)?)
}

/// The first frame of a one-frame GIF, for the still path.
pub(crate) fn gif_first_frame(bytes: &[u8]) -> Result<DynamicImage, StickerImportError> {
    let decoder = GifDecoder::new(Cursor::new(bytes)).map_err(|_| StickerImportError::Invalid)?;
    let (width, height) = decoder.dimensions();
    source_bounds(width, height)?;
    let frame = decoder
        .into_frames()
        .next()
        .ok_or(StickerImportError::Invalid)?
        .map_err(|_| StickerImportError::Invalid)?;
    Ok(DynamicImage::ImageRgba8(frame.into_buffer()))
}
