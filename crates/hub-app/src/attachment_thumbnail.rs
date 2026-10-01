//! Bounded JPEG/PNG thumbnails for attachment selections. Unsupported or
//! oversized images simply keep their ordinary file card.

use std::io::Cursor;

use image::{ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits};

pub const ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_DIMENSION: u32 = 8192;
const MAX_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_THUMBNAIL_EDGE: u32 = 256;
const MAX_THUMBNAIL_BYTES: usize = 320 * 1024;

#[derive(Debug)]
pub struct AttachmentThumbnail {
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    limits
}

/// Produces only a small re-encoded image, never the source's metadata or bytes.
/// Dimensions and pixel count are checked before allocating the decoded image.
pub fn attachment_thumbnail(bytes: &[u8]) -> Option<AttachmentThumbnail> {
    if bytes.is_empty() || bytes.len() > ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let format = reader.format()?;
    if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
        return None;
    }
    reader.limits(limits());
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if width == 0
        || height == 0
        || u64::from(width) * u64::from(height) > MAX_PIXELS
        || decoder.total_bytes() > MAX_DECODE_BYTES
    {
        return None;
    }
    let orientation = decoder.orientation().ok()?;
    drop(decoder);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits());
    let image = reader.decode().ok()?;
    let mut thumbnail = image.thumbnail(
        MAX_THUMBNAIL_EDGE.min(width),
        MAX_THUMBNAIL_EDGE.min(height),
    );
    // Rotate the small image rather than allocating another full-size source.
    thumbnail.apply_orientation(orientation);
    let pixels = thumbnail.to_rgba8();
    let (width, height) = pixels.dimensions();
    let mut png_bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png_bytes)
        .write_image(
            pixels.as_raw(),
            width,
            height,
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    if png_bytes.len() > MAX_THUMBNAIL_BYTES {
        return None;
    }
    Some(AttachmentThumbnail {
        png_bytes,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(
                &vec![73; (width * height * 4) as usize],
                width,
                height,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        bytes
    }

    #[test]
    fn thumbnail_preserves_aspect_and_returns_bounded_reencoded_png() {
        let source = png(1024, 512);
        let thumbnail = attachment_thumbnail(&source).unwrap();
        assert_eq!((thumbnail.width, thumbnail.height), (256, 128));
        assert!(thumbnail.png_bytes.len() <= MAX_THUMBNAIL_BYTES);
        let decoded = image::load_from_memory(&thumbnail.png_bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (256, 128));
        assert_ne!(thumbnail.png_bytes, source);
        let tiny = attachment_thumbnail(&png(2, 3)).unwrap();
        assert_eq!((tiny.width, tiny.height), (2, 3));
    }

    #[test]
    fn thumbnail_accepts_jpeg_and_rejects_unsupported_or_corrupt_bytes() {
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode(&[90; 6 * 4 * 3], 6, 4, image::ExtendedColorType::Rgb8)
            .unwrap();
        assert_eq!(attachment_thumbnail(&jpeg).unwrap().width, 6);
        let mut rotated = jpeg[..2].to_vec();
        // A little-endian EXIF IFD with orientation 6 (rotate 90 degrees).
        rotated.extend_from_slice(&[
            0xff, 0xe1, 0, 34, b'E', b'x', b'i', b'f', 0, 0, b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0,
            0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ]);
        rotated.extend_from_slice(&jpeg[2..]);
        let rotated = attachment_thumbnail(&rotated).unwrap();
        assert_eq!((rotated.width, rotated.height), (4, 6));
        assert!(
            !rotated
                .png_bytes
                .windows(6)
                .any(|window| window == b"Exif\0\0")
        );
        let encoded = png(1, 1);
        for bytes in [b"GIF89a".as_slice(), b"bad image", &encoded[..20]] {
            assert!(attachment_thumbnail(bytes).is_none());
        }
    }

    #[test]
    fn thumbnail_refuses_input_and_pixel_bombs_before_full_decode() {
        assert!(attachment_thumbnail(&vec![0; ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES + 1]).is_none());
        // A valid, highly compressible image is small on disk but exceeds the
        // pixel cap. It must never allocate its full decoded frame in the helper.
        let mut oversized = Vec::new();
        image::codecs::png::PngEncoder::new(&mut oversized)
            .write_image(
                &vec![73; 4097 * 4097 * 3],
                4097,
                4097,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        assert!(oversized.len() < ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES);
        assert!(attachment_thumbnail(&oversized).is_none());
        assert!(attachment_thumbnail(&png(MAX_DIMENSION + 1, 1)).is_none());
    }
}
