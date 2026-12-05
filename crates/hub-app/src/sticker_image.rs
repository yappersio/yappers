//! The sticker import pipeline (test round 1, GIFs, design slice D8): a
//! user's picture becomes one canonical WebP a sticker message carries.
//!
//! The source is untrusted input even when the user picked it: it is decoded
//! by the same bounded decoder the received-image path uses
//! ([`crate::clean_image::decode_received`]), so a decompression bomb or an
//! unsupported container is refused before a pixel is allocated. A still
//! image is oriented, fitted inside [`STICKER_MAX_DIMENSION`] without
//! upscaling, and written as a fresh lossless WebP: that re-encoding is what
//! strips EXIF/GPS/XMP/comments and trailing data. Alpha survives, because
//! stickers are usually transparent.
//!
//! An animated WebP keeps its frames: there is no animated WebP encoder in
//! the tree, so it is never re-encoded. Its RIFF container is rebuilt from
//! only the chunks that draw it (`VP8X`, `ANIM`, and each `ANMF` with its
//! `ALPH`/`VP8 `/`VP8L` image), which drops every metadata, colour-profile
//! and unknown chunk and any trailing bytes; then every frame is decoded to
//! prove it draws. It must already fit inside [`STICKER_MAX_DIMENSION`], have
//! at most [`STICKER_MAX_FRAMES`] frames of at least [`STICKER_MIN_FRAME_MS`]
//! each, and loop within [`STICKER_MAX_DURATION_MS`]. An animated GIF, or
//! an animated WebP past those bounds, is converted into one that fits
//! ([`crate::sticker_animation`]); an animated PNG is refused rather than
//! silently losing its animation.
//!
//! The identity is BLAKE3 of the canonical output bytes, so importing the
//! same picture twice is one sticker. The bounds are the wire marker's own
//! ([`hub_core::sticker`]). A received sticker is held to the same rules
//! ([`validate_sticker_bytes`]): an animated one must already be in its
//! canonical form.

use image::{ExtendedColorType, ImageEncoder, codecs::webp::WebPEncoder};

use hub_core::sticker::{
    STICKER_MAX_BYTES, STICKER_MAX_DIMENSION, STICKER_MAX_DURATION_MS, STICKER_MAX_FRAMES,
    STICKER_MIN_FRAME_MS, StickerTitle,
};

use crate::clean_image::{CleanImageError, decode_received, is_gif};

/// The most source bytes a sticker import reads. A picture past this is
/// refused as too large before any decoding starts; the decode itself keeps
/// its own 40 MP and 160 MiB bounds.
pub const STICKER_SOURCE_MAX_BYTES: u64 = 32 * 1024 * 1024;

/// One imported sticker: its canonical bytes and everything its marker
/// carries except provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedSticker {
    pub bytes: Vec<u8>,
    pub title: StickerTitle,
    pub width: u16,
    pub height: u16,
    /// BLAKE3 of `bytes`: the sticker's identity across re-encryptions.
    pub sticker_id: [u8; 32],
}

/// Why a picture is not a sticker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StickerImportError {
    #[error("the image is not a PNG, JPEG or WebP")]
    Invalid,
    #[error("an animated PNG, or an animated WebP past the frame bounds where it must fit")]
    Animated,
    #[error("the sticker is over its byte or pixel bound")]
    TooLarge,
}

/// Turns `bytes`, a user's picture, into the canonical sticker WebP named
/// `title`, which may be empty. Blocking (a real decode and encode): callers run it off the
/// async executor.
pub fn import_sticker(bytes: &[u8], title: &str) -> Result<ImportedSticker, StickerImportError> {
    if bytes.is_empty() || bytes.len() as u64 > STICKER_SOURCE_MAX_BYTES {
        return Err(StickerImportError::TooLarge);
    }
    let animated = if is_gif(bytes) {
        match crate::sticker_animation::gif_to_sticker(bytes)? {
            Some(converted) => Some(converted),
            None => return still_sticker(crate::sticker_animation::gif_first_frame(bytes)?, title),
        }
    } else {
        match canonical_animated_webp(bytes) {
            Ok(found) => found,
            // An animated WebP past the bounds is re-encoded inside them.
            Err(StickerImportError::Animated | StickerImportError::TooLarge) => {
                let rebuilt =
                    rebuild_animated_webp(bytes, false)?.ok_or(StickerImportError::Invalid)?;
                Some(crate::sticker_animation::webp_to_sticker(&rebuilt)?)
            }
            Err(error) => return Err(error),
        }
    };
    if let Some(animated) = animated {
        let canonical = canonical_animated_webp(&animated)?.ok_or(StickerImportError::Invalid)?;
        let (width, height) = check_animated_webp(&canonical)?;
        return Ok(ImportedSticker {
            sticker_id: *blake3::hash(&canonical).as_bytes(),
            bytes: canonical,
            title: StickerTitle::sanitized(title),
            width,
            height,
        });
    }
    let (mut image, orientation, animated) =
        decode_received(bytes).map_err(|error| match error {
            CleanImageError::TooLarge => StickerImportError::TooLarge,
            CleanImageError::Unsupported | CleanImageError::Malformed => {
                StickerImportError::Invalid
            }
        })?;
    if animated {
        return Err(StickerImportError::Animated);
    }
    image.apply_orientation(orientation);
    still_sticker(image, title)
}

/// A still picture as the canonical lossless sticker WebP.
fn still_sticker(
    mut image: image::DynamicImage,
    title: &str,
) -> Result<ImportedSticker, StickerImportError> {
    if image.width() > u32::from(STICKER_MAX_DIMENSION)
        || image.height() > u32::from(STICKER_MAX_DIMENSION)
    {
        // The integer box filter, never an upscale: a smaller picture keeps
        // its own pixels.
        image = image.thumbnail(
            u32::from(STICKER_MAX_DIMENSION),
            u32::from(STICKER_MAX_DIMENSION),
        );
    }
    let mut encoded = Vec::new();
    let pixels = image.to_rgba8();
    WebPEncoder::new_lossless(&mut encoded)
        .write_image(
            pixels.as_raw(),
            image.width(),
            image.height(),
            ExtendedColorType::Rgba8,
        )
        .map_err(|_| StickerImportError::Invalid)?;
    if encoded.len() as u64 > STICKER_MAX_BYTES {
        return Err(StickerImportError::TooLarge);
    }
    let width = u16::try_from(image.width()).map_err(|_| StickerImportError::Invalid)?;
    let height = u16::try_from(image.height()).map_err(|_| StickerImportError::TooLarge)?;
    if width == 0 || height == 0 {
        return Err(StickerImportError::Invalid);
    }
    // Review M10: an empty title stays empty (the UI localizes "Sticker");
    // nothing English or file-derived is broadcast in its place.
    Ok(ImportedSticker {
        sticker_id: *blake3::hash(&encoded).as_bytes(),
        bytes: encoded,
        title: StickerTitle::sanitized(title),
        width,
        height,
    })
}

/// Checks that `bytes` can travel as a sticker without re-encoding them:
/// a still PNG, JPEG or WebP that decodes within the pixel bound, inside
/// [`STICKER_MAX_DIMENSION`], or an animated WebP already in its canonical
/// form within the frame bounds. Used for a received sticker and a pack item
/// whose canonical bytes are already WebP and whose identity its marker
/// carries.
pub fn validate_sticker_bytes(bytes: &[u8]) -> Result<(u16, u16), StickerImportError> {
    if bytes.is_empty() || bytes.len() as u64 > STICKER_MAX_BYTES {
        return Err(StickerImportError::TooLarge);
    }
    if is_gif(bytes) {
        return Err(StickerImportError::Animated);
    }
    if let Some(canonical) = canonical_animated_webp(bytes)? {
        if canonical != bytes {
            return Err(StickerImportError::Invalid);
        }
        return check_animated_webp(bytes);
    }
    // The header names the size before any pixel exists: an oversized sticker is refused without
    // a decode (a few hundred KB of flat PNG would otherwise cost up to 160 MiB).
    if let Some((width, height)) = crate::image_dimensions(bytes)
        && (width > u32::from(STICKER_MAX_DIMENSION) || height > u32::from(STICKER_MAX_DIMENSION))
    {
        return Err(StickerImportError::TooLarge);
    }
    let (image, _, animated) = decode_received(bytes).map_err(|error| match error {
        CleanImageError::TooLarge => StickerImportError::TooLarge,
        CleanImageError::Unsupported | CleanImageError::Malformed => StickerImportError::Invalid,
    })?;
    if animated {
        return Err(StickerImportError::Animated);
    }
    let width = u16::try_from(image.width()).map_err(|_| StickerImportError::TooLarge)?;
    let height = u16::try_from(image.height()).map_err(|_| StickerImportError::TooLarge)?;
    if width == 0 || height == 0 || width > STICKER_MAX_DIMENSION || height > STICKER_MAX_DIMENSION
    {
        return Err(StickerImportError::TooLarge);
    }
    Ok((width, height))
}

/// The `VP8X` flag that says a WebP is animated.
const VP8X_ANIMATION: u8 = 0x02;
/// The `VP8X` flag that says a WebP has alpha.
const VP8X_ALPHA: u8 = 0x10;
/// The fixed part of an `ANMF` payload: offset, size, duration and flags.
const ANMF_HEADER_BYTES: usize = 16;

/// One RIFF chunk: its four-character code and payload.
struct Chunk<'a> {
    fourcc: [u8; 4],
    payload: &'a [u8],
}

/// Splits `bytes` into RIFF chunks, each padded to an even length; a chunk
/// that runs past the end is malformed. A missing final pad byte is
/// tolerated; the rebuilt container always writes it.
fn riff_chunks(mut bytes: &[u8]) -> Result<Vec<Chunk<'_>>, StickerImportError> {
    let mut found = Vec::new();
    while !bytes.is_empty() {
        if bytes.len() < 8 {
            return Err(StickerImportError::Invalid);
        }
        let fourcc = [bytes[0], bytes[1], bytes[2], bytes[3]];
        let size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
        let rest = &bytes[8..];
        if size > rest.len() {
            return Err(StickerImportError::Invalid);
        }
        found.push(Chunk {
            fourcc,
            payload: &rest[..size],
        });
        let padded = (size + (size & 1)).min(rest.len());
        bytes = &rest[padded..];
    }
    Ok(found)
}

fn push_chunk(out: &mut Vec<u8>, fourcc: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(fourcc);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    if payload.len() & 1 == 1 {
        out.push(0);
    }
}

fn u24(bytes: &[u8]) -> u32 {
    u32::from(bytes[0]) | (u32::from(bytes[1]) << 8) | (u32::from(bytes[2]) << 16)
}

/// The canonical form of `bytes` when they are an animated WebP, `None` for
/// anything else (a still WebP, a PNG, a JPEG), and an error for an animated
/// WebP that is malformed or past the frame or pixel bounds -- all checked on
/// the container before any pixel is decoded.
fn canonical_animated_webp(bytes: &[u8]) -> Result<Option<Vec<u8>>, StickerImportError> {
    rebuild_animated_webp(bytes, true)
}

/// [`canonical_animated_webp`]; with `strict` false the frame, time, pixel
/// and byte bounds are not enforced, for an import that re-encodes the
/// animation inside them ([`crate::sticker_animation::webp_to_sticker`]).
fn rebuild_animated_webp(
    bytes: &[u8],
    strict: bool,
) -> Result<Option<Vec<u8>>, StickerImportError> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return Ok(None);
    }
    let declared = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let body = bytes
        .get(12..declared.saturating_add(8).max(12))
        .ok_or(StickerImportError::Invalid)?;
    let chunks = riff_chunks(body)?;
    let Some(header) = chunks.first().filter(|chunk| &chunk.fourcc == b"VP8X") else {
        return Ok(None);
    };
    if header.payload.len() != 10 {
        return Err(StickerImportError::Invalid);
    }
    let flags = header.payload[0];
    if flags & VP8X_ANIMATION == 0 {
        return Ok(None);
    }
    let width = u24(&header.payload[4..7]) + 1;
    let height = u24(&header.payload[7..10]) + 1;
    if strict
        && (width > u32::from(STICKER_MAX_DIMENSION) || height > u32::from(STICKER_MAX_DIMENSION))
    {
        return Err(StickerImportError::TooLarge);
    }
    let mut vp8x = header.payload.to_vec();
    vp8x[0] = flags & (VP8X_ANIMATION | VP8X_ALPHA);
    vp8x[1..4].fill(0);
    let mut anim = None;
    let mut frames = Vec::new();
    let (mut count, mut duration) = (0_u32, 0_u32);
    for chunk in &chunks[1..] {
        match &chunk.fourcc {
            b"ANIM" if anim.is_none() && frames.is_empty() => {
                if chunk.payload.len() != 6 {
                    return Err(StickerImportError::Invalid);
                }
                anim = Some(chunk.payload);
            }
            b"ANMF" => {
                if chunk.payload.len() < ANMF_HEADER_BYTES {
                    return Err(StickerImportError::Invalid);
                }
                count += 1;
                let delay = u24(&chunk.payload[12..15]);
                duration = duration.saturating_add(delay);
                if strict
                    && (count > STICKER_MAX_FRAMES
                        || delay < STICKER_MIN_FRAME_MS
                        || duration > STICKER_MAX_DURATION_MS)
                {
                    return Err(StickerImportError::Animated);
                }
                let mut frame = chunk.payload[..ANMF_HEADER_BYTES].to_vec();
                // Only the blending and disposal bits of the flags byte.
                frame[15] &= 0x03;
                let mut image = false;
                for part in riff_chunks(&chunk.payload[ANMF_HEADER_BYTES..])? {
                    match &part.fourcc {
                        b"ALPH" if !image => push_chunk(&mut frame, b"ALPH", part.payload),
                        b"VP8 " | b"VP8L" if !image => {
                            push_chunk(&mut frame, &part.fourcc, part.payload);
                            image = true;
                        }
                        b"ALPH" | b"VP8 " | b"VP8L" => return Err(StickerImportError::Invalid),
                        // An unknown frame chunk draws nothing.
                        _ => {}
                    }
                }
                if !image {
                    return Err(StickerImportError::Invalid);
                }
                frames.push(frame);
            }
            b"ANIM" | b"VP8 " | b"VP8L" | b"ALPH" | b"VP8X" => {
                return Err(StickerImportError::Invalid);
            }
            // ICCP, EXIF, XMP and unknown chunks: metadata, dropped.
            _ => {}
        }
    }
    let Some(anim) = anim else {
        return Err(StickerImportError::Invalid);
    };
    if frames.is_empty() {
        return Err(StickerImportError::Invalid);
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(b"RIFF\0\0\0\0WEBP");
    push_chunk(&mut out, b"VP8X", &vp8x);
    push_chunk(&mut out, b"ANIM", anim);
    for frame in &frames {
        push_chunk(&mut out, b"ANMF", frame);
    }
    let riff = u32::try_from(out.len() - 8).map_err(|_| StickerImportError::TooLarge)?;
    out[4..8].copy_from_slice(&riff.to_le_bytes());
    if strict && out.len() as u64 > STICKER_MAX_BYTES {
        return Err(StickerImportError::TooLarge);
    }
    Ok(Some(out))
}

/// Decodes every frame of the canonical animated WebP `bytes`, which
/// [`canonical_animated_webp`] has already bounded, and answers its canvas
/// size: a frame that does not decode or leaves the canvas is malformed.
fn check_animated_webp(bytes: &[u8]) -> Result<(u16, u16), StickerImportError> {
    use image::{AnimationDecoder, ImageDecoder, codecs::webp::WebPDecoder};

    let decoder =
        WebPDecoder::new(std::io::Cursor::new(bytes)).map_err(|_| StickerImportError::Invalid)?;
    if !decoder.has_animation() {
        return Err(StickerImportError::Invalid);
    }
    let (width, height) = decoder.dimensions();
    let width = u16::try_from(width).map_err(|_| StickerImportError::TooLarge)?;
    let height = u16::try_from(height).map_err(|_| StickerImportError::TooLarge)?;
    if width == 0 || height == 0 || width > STICKER_MAX_DIMENSION || height > STICKER_MAX_DIMENSION
    {
        return Err(StickerImportError::TooLarge);
    }
    let mut decoded = 0_u32;
    for frame in decoder.into_frames() {
        frame.map_err(|_| StickerImportError::Invalid)?;
        decoded += 1;
        if decoded > STICKER_MAX_FRAMES {
            return Err(StickerImportError::Animated);
        }
    }
    if decoded == 0 {
        return Err(StickerImportError::Invalid);
    }
    Ok((width, height))
}

#[cfg(test)]
mod tests {
    use image::{DynamicImage, Rgba, RgbaImage, codecs::png::PngEncoder};
    use image::{ExtendedColorType, ImageEncoder};

    use image::AnimationDecoder;

    use super::{StickerImportError, import_sticker, validate_sticker_bytes};
    use hub_core::sticker::{
        STICKER_MAX_BYTES, STICKER_MAX_DIMENSION, STICKER_MAX_DURATION_MS, STICKER_MAX_FRAMES,
        STICKER_MIN_FRAME_MS,
    };

    fn png(width: u32, height: u32, alpha: bool) -> Vec<u8> {
        let image = if alpha {
            let mut image = RgbaImage::new(width, height);
            for (x, y, pixel) in image.enumerate_pixels_mut() {
                *pixel = Rgba([x as u8, y as u8, 0x40, (x + y) as u8]);
            }
            DynamicImage::ImageRgba8(image)
        } else {
            let mut image = image::RgbImage::new(width, height);
            for (x, y, pixel) in image.enumerate_pixels_mut() {
                *pixel = image::Rgb([x as u8, y as u8, 0x40]);
            }
            DynamicImage::ImageRgb8(image)
        };
        let mut bytes = Vec::new();
        let pixels = image.to_rgba8();
        PngEncoder::new(&mut bytes)
            .write_image(pixels.as_raw(), width, height, ExtendedColorType::Rgba8)
            .unwrap();
        bytes
    }

    fn webp(width: u32, height: u32) -> Vec<u8> {
        let mut image = RgbaImage::new(width, height);
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            *pixel = Rgba([x as u8, y as u8, 0x40, 0xff]);
        }
        let mut bytes = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut bytes)
            .write_image(image.as_raw(), width, height, ExtendedColorType::Rgba8)
            .unwrap();
        bytes
    }

    #[test]
    fn a_large_picture_fits_the_sticker_bounds_with_its_aspect_ratio() {
        let source = png(640, 320, true);
        let sticker = import_sticker(&source, "wave\n").unwrap();
        assert_eq!(
            (sticker.width, sticker.height),
            (STICKER_MAX_DIMENSION, STICKER_MAX_DIMENSION / 2)
        );
        assert!(sticker.bytes.len() as u64 <= STICKER_MAX_BYTES);
        assert_eq!(sticker.title.as_str(), "wave ");
        assert_eq!(sticker.sticker_id, *blake3::hash(&sticker.bytes).as_bytes());
        // A second import of the same pixels is the same identity.
        assert_eq!(
            import_sticker(&source, "other").unwrap().sticker_id,
            sticker.sticker_id
        );
    }

    #[test]
    fn a_small_picture_is_not_upscaled() {
        let sticker = import_sticker(&png(80, 40, true), "small").unwrap();
        assert_eq!((sticker.width, sticker.height), (80, 40));
    }

    #[test]
    fn alpha_survives_the_webp_reencode() {
        let sticker = import_sticker(&png(16, 16, true), "alpha").unwrap();
        let decoded = image::load_from_memory(&sticker.bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(1, 1).0[3], 2);
    }

    #[test]
    fn a_still_webp_is_accepted_and_a_broken_gif_is_refused() {
        import_sticker(&webp(40, 40), "webp").unwrap();
        let gif = b"GIF89a\x01\0\x01\0\0\0\0;";
        assert_eq!(import_sticker(gif, "gif"), Err(StickerImportError::Invalid));
    }

    #[test]
    fn html_svg_and_polyglots_are_refused_before_decoding() {
        for source in [
            b"<html><script>alert(1)</script></html>".as_slice(),
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>".as_slice(),
            b"\x89PNG\r\n\x1a\n<html>".as_slice(),
        ] {
            assert_eq!(
                import_sticker(source, "bad"),
                Err(StickerImportError::Invalid)
            );
        }
    }

    #[test]
    fn a_small_file_declaring_huge_dimensions_is_refused_by_the_pixel_bound() {
        // A PNG header asking for 100000 x 100000 has no pixel data; the
        // bounded decoder refuses the dimensions before it reads one.
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend_from_slice(&100_000_u32.to_be_bytes());
        bytes.extend_from_slice(&100_000_u32.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
        bytes.extend_from_slice(&[0; 4]);
        assert!(matches!(
            import_sticker(&bytes, "bomb"),
            Err(StickerImportError::TooLarge | StickerImportError::Invalid)
        ));
    }

    /// The `VP8L` payload of a lossless still WebP of `side` x `side` in
    /// colour `shade`, for an animation frame.
    fn vp8l_frame(side: u32, shade: u8) -> Vec<u8> {
        let mut image = RgbaImage::new(side, side);
        for pixel in image.pixels_mut() {
            *pixel = Rgba([shade, 0x40, 0x80, 0xff]);
        }
        let mut still = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut still)
            .write_image(image.as_raw(), side, side, ExtendedColorType::Rgba8)
            .unwrap();
        assert_eq!(&still[12..16], b"VP8L");
        let size = u32::from_le_bytes(still[16..20].try_into().unwrap()) as usize;
        still[20..20 + size].to_vec()
    }

    fn chunk(out: &mut Vec<u8>, fourcc: &[u8; 4], payload: &[u8]) {
        out.extend_from_slice(fourcc);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        if payload.len() % 2 == 1 {
            out.push(0);
        }
    }

    fn le24(value: u32) -> [u8; 3] {
        let bytes = value.to_le_bytes();
        [bytes[0], bytes[1], bytes[2]]
    }

    /// An animated WebP of `frames` full-canvas lossless frames of `delay`
    /// ms each, with `extra` chunks (metadata) after the `ANIM` chunk.
    fn animated_webp(side: u32, frames: u32, delay: u32, extra: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = b"WEBP".to_vec();
        let mut vp8x = vec![0x02 | 0x10 | 0x08, 0, 0, 0];
        vp8x.extend_from_slice(&le24(side - 1));
        vp8x.extend_from_slice(&le24(side - 1));
        chunk(&mut body, b"VP8X", &vp8x);
        chunk(&mut body, b"ANIM", &[0, 0, 0, 0, 0, 0]);
        for (fourcc, payload) in extra {
            chunk(&mut body, fourcc, payload);
        }
        for index in 0..frames {
            let mut frame = Vec::new();
            frame.extend_from_slice(&le24(0));
            frame.extend_from_slice(&le24(0));
            frame.extend_from_slice(&le24(side - 1));
            frame.extend_from_slice(&le24(side - 1));
            frame.extend_from_slice(&le24(delay));
            frame.push(0x02);
            chunk(&mut frame, b"VP8L", &vp8l_frame(side, (index * 40) as u8));
            chunk(&mut body, b"ANMF", &frame);
        }
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn an_animated_webp_keeps_its_frames_and_loses_its_metadata() {
        let source = animated_webp(48, 4, 100, &[(b"EXIF", b"GPS here"), (b"XMP ", b"<x/>")]);
        let sticker = import_sticker(&source, "dance").unwrap();
        assert_eq!((sticker.width, sticker.height), (48, 48));
        assert!(!sticker.bytes.windows(4).any(|window| window == b"EXIF"));
        assert!(!sticker.bytes.windows(8).any(|window| window == b"GPS here"));
        assert_eq!(sticker.sticker_id, *blake3::hash(&sticker.bytes).as_bytes());
        // The canonical form is a fixed point and travels as it is.
        assert_eq!(
            import_sticker(&sticker.bytes, "dance").unwrap().bytes,
            sticker.bytes
        );
        assert_eq!(validate_sticker_bytes(&sticker.bytes), Ok((48, 48)));
        // Every frame survived.
        let frames = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&sticker.bytes))
            .unwrap()
            .into_frames()
            .count();
        assert_eq!(frames, 4);
    }

    #[test]
    fn a_received_animated_webp_must_already_be_canonical() {
        let source = animated_webp(32, 2, 100, &[(b"EXIF", b"meta")]);
        assert_eq!(
            validate_sticker_bytes(&source),
            Err(StickerImportError::Invalid)
        );
    }

    #[test]
    fn an_animated_webp_past_the_bounds_is_refused_received_and_fitted_on_import() {
        for source in [
            animated_webp(16, STICKER_MAX_FRAMES + 1, STICKER_MIN_FRAME_MS, &[]),
            animated_webp(16, 2, STICKER_MIN_FRAME_MS - 1, &[]),
            animated_webp(16, 4, STICKER_MAX_DURATION_MS / 3, &[]),
        ] {
            assert_eq!(
                validate_sticker_bytes(&source),
                Err(StickerImportError::Animated)
            );
            let fitted = import_sticker(&source, "long").unwrap();
            assert_within_bounds(&fitted.bytes);
        }
        let wide = animated_webp(u32::from(STICKER_MAX_DIMENSION) + 1, 2, 100, &[]);
        let fitted = import_sticker(&wide, "wide").unwrap();
        assert!(fitted.width <= STICKER_MAX_DIMENSION);
        assert_within_bounds(&fitted.bytes);
    }

    /// The frames and loop of an animated sticker, and that it travels as it is.
    fn assert_within_bounds(bytes: &[u8]) {
        assert!(validate_sticker_bytes(bytes).is_ok());
        assert_eq!(import_sticker(bytes, "again").unwrap().bytes, bytes);
        let frames: Vec<_> = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes))
            .unwrap()
            .into_frames()
            .map(|frame| frame.unwrap().delay().numer_denom_ms())
            .collect();
        assert!(frames.len() <= STICKER_MAX_FRAMES as usize);
        let total: u32 = frames
            .iter()
            .map(|(numerator, denominator)| numerator / denominator)
            .sum();
        assert!(total <= STICKER_MAX_DURATION_MS, "{total} ms");
        assert!(
            frames
                .iter()
                .all(|(numerator, denominator)| numerator / denominator >= STICKER_MIN_FRAME_MS)
        );
    }

    /// An animated GIF of `frames` frames of `side` x `side`, each shown for
    /// `delay` centiseconds.
    fn animated_gif(side: u16, frames: u16, delay: u16) -> Vec<u8> {
        let mut encoder = gif::Encoder::new(Vec::new(), side, side, &[]).unwrap();
        encoder.set_repeat(gif::Repeat::Infinite).unwrap();
        for index in 0..frames {
            let mut pixels = Vec::new();
            for y in 0..side {
                for x in 0..side {
                    pixels.extend_from_slice(&[(x + index * 7) as u8, y as u8, 90, 255]);
                }
            }
            let mut frame = gif::Frame::from_rgba_speed(side, side, &mut pixels, 10);
            frame.delay = delay;
            encoder.write_frame(&frame).unwrap();
        }
        encoder.into_inner().unwrap()
    }

    #[test]
    fn an_animated_gif_becomes_an_animated_sticker_within_the_bounds() {
        let sticker = import_sticker(&animated_gif(64, 5, 10), "gif").unwrap();
        assert_eq!((sticker.width, sticker.height), (64, 64));
        assert_within_bounds(&sticker.bytes);
        // Long, fast and large: cut to 3 s, merged to 60 frames, the zero
        // delay played as 100 ms, scaled inside 320 px.
        let long = import_sticker(&animated_gif(400, 120, 0), "long").unwrap();
        assert!(long.width <= STICKER_MAX_DIMENSION && long.height <= STICKER_MAX_DIMENSION);
        assert_within_bounds(&long.bytes);
        let many = import_sticker(&animated_gif(16, 200, 2), "many").unwrap();
        assert_within_bounds(&many.bytes);
    }

    #[test]
    fn a_one_frame_gif_becomes_a_still_sticker() {
        let sticker = import_sticker(&animated_gif(24, 1, 10), "still").unwrap();
        assert_eq!(&sticker.bytes[12..16], b"VP8L");
        assert_eq!((sticker.width, sticker.height), (24, 24));
    }

    #[test]
    fn a_truncated_animated_webp_is_refused() {
        let source = animated_webp(32, 3, 100, &[]);
        let cut = &source[..source.len() - 10];
        assert_eq!(import_sticker(cut, "cut"), Err(StickerImportError::Invalid));
        // A frame whose image is not a VP8L bitstream decodes to nothing.
        let mut broken = animated_webp(32, 1, 100, &[]);
        let at = broken
            .windows(4)
            .position(|window| window == b"VP8L")
            .unwrap();
        broken[at + 8] = 0x00;
        assert_eq!(
            import_sticker(&broken, "broken"),
            Err(StickerImportError::Invalid)
        );
    }

    /// MEDIA-L3: the header names an oversized sticker; it is refused before any decode (a PNG cut
    /// after its header cannot be decoded, so only the header check can answer `TooLarge`).
    #[test]
    fn an_oversized_sticker_is_refused_from_its_header() {
        let mut full = Vec::new();
        PngEncoder::new(&mut full)
            .write_image(
                &vec![0_u8; 5_000 * 5_000 * 3],
                5_000,
                5_000,
                ExtendedColorType::Rgb8,
            )
            .unwrap();
        assert_eq!(
            validate_sticker_bytes(&full[..64]),
            Err(StickerImportError::TooLarge)
        );
    }
}
