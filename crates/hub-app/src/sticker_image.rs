//! The sticker import pipeline (test round 1, GIFs, design slice D8): a
//! user's picture becomes one canonical still WebP a sticker message carries.
//!
//! The source is untrusted input even when the user picked it: it is decoded
//! by the same bounded decoder the received-image path uses
//! ([`crate::clean_image::decode_received`]), so a decompression bomb or an
//! unsupported container is refused before a pixel is allocated. Animated
//! inputs -- GIF, APNG, animated WebP -- are refused rather than silently
//! losing their animation, because 0.0.2 has no animated WebP encoder. The
//! accepted image is oriented, fitted inside
//! [`STICKER_MAX_DIMENSION`] without upscaling, and written as a fresh
//! lossless WebP: that re-encoding is what strips EXIF/GPS/XMP/comments and
//! trailing data. Alpha survives, because stickers are usually transparent.
//!
//! The identity is BLAKE3 of the canonical output bytes, so importing the
//! same picture twice is one sticker. The bounds are the wire marker's own
//! ([`hub_core::sticker`]): at most 320 x 320 and 512 KiB.

use image::{ExtendedColorType, ImageEncoder, codecs::webp::WebPEncoder};

use hub_core::sticker::{STICKER_MAX_BYTES, STICKER_MAX_DIMENSION, StickerTitle};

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
    #[error("the image is not a PNG, JPEG or still WebP")]
    Invalid,
    #[error("animated images are not stickers")]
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
    if is_gif(bytes) {
        return Err(StickerImportError::Animated);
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
/// [`STICKER_MAX_DIMENSION`]. Used for a pack item whose canonical bytes are
/// already WebP and whose identity its marker carries.
pub fn validate_sticker_bytes(bytes: &[u8]) -> Result<(u16, u16), StickerImportError> {
    if bytes.is_empty() || bytes.len() as u64 > STICKER_MAX_BYTES {
        return Err(StickerImportError::TooLarge);
    }
    if is_gif(bytes) {
        return Err(StickerImportError::Animated);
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

#[cfg(test)]
mod tests {
    use image::{DynamicImage, Rgba, RgbaImage, codecs::png::PngEncoder};
    use image::{ExtendedColorType, ImageEncoder};

    use super::{StickerImportError, import_sticker};
    use hub_core::sticker::{STICKER_MAX_BYTES, STICKER_MAX_DIMENSION};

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
    fn a_still_webp_is_accepted_and_a_gif_is_refused() {
        import_sticker(&webp(40, 40), "webp").unwrap();
        let gif = b"GIF89a\x01\0\x01\0\0\0\0;";
        assert_eq!(
            import_sticker(gif, "gif"),
            Err(StickerImportError::Animated)
        );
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
}
