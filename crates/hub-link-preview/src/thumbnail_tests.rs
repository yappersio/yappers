//! Thumbnails: a fresh JPEG within the edge and byte bounds, transparency flattened, metadata
//! gone, its own output accepted again and nothing larger than a thumbnail re-encoded.

use super::*;

const MARKER: &[u8] = b"SECRET-METADATA-MARKER";

fn encoded(image: DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut bytes), format)
        .unwrap();
    bytes
}

/// A deterministic noisy RGB image: every pixel from a linear congruential generator.
fn noise(width: u32, height: u32) -> DynamicImage {
    let mut state: u32 = 0x1234_5678;
    let image = image::RgbImage::from_fn(width, height, |_, _| {
        let mut channel = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        image::Rgb([channel(), channel(), channel()])
    });
    DynamicImage::ImageRgb8(image)
}

fn gradient(width: u32, height: u32) -> DynamicImage {
    DynamicImage::ImageRgba8(image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([(x % 256) as u8, (y % 256) as u8, 128, 200])
    }))
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// `png` with a tEXt chunk holding [`MARKER`] after its header chunk.
fn png_with_text(png: &[u8]) -> Vec<u8> {
    // The signature (8) and IHDR (4 length + 4 type + 13 data + 4 CRC).
    let header_end = 8 + 25;
    let mut data = b"Comment\0".to_vec();
    data.extend_from_slice(MARKER);
    let mut chunk = u32::try_from(data.len()).unwrap().to_be_bytes().to_vec();
    let mut typed = b"tEXt".to_vec();
    typed.extend_from_slice(&data);
    chunk.extend_from_slice(&typed);
    chunk.extend_from_slice(&crc32(&typed).to_be_bytes());
    let mut with_text = png[..header_end].to_vec();
    with_text.extend_from_slice(&chunk);
    with_text.extend_from_slice(&png[header_end..]);
    with_text
}

/// `jpeg` with an EXIF APP1 segment (an empty big-endian TIFF directory) followed by
/// [`MARKER`], right after its start of image.
fn jpeg_with_exif(jpeg: &[u8]) -> Vec<u8> {
    let mut payload = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\0\0\0\0\0".to_vec();
    payload.extend_from_slice(MARKER);
    let length = u16::try_from(payload.len() + 2).unwrap();
    let mut with_exif = jpeg[..2].to_vec();
    with_exif.extend_from_slice(&[0xFF, 0xE1]);
    with_exif.extend_from_slice(&length.to_be_bytes());
    with_exif.extend_from_slice(&payload);
    with_exif.extend_from_slice(&jpeg[2..]);
    with_exif
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn assert_thumbnail(bytes: &[u8]) -> DynamicImage {
    assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]));
    assert!(
        bytes.len() <= LINK_PREVIEW_THUMBNAIL_BYTES,
        "{}",
        bytes.len()
    );
    let image = image::load_from_memory_with_format(bytes, ImageFormat::Jpeg).unwrap();
    assert!(image.width().max(image.height()) <= LINK_PREVIEW_THUMBNAIL_EDGE);
    image
}

#[test]
fn a_noisy_photo_becomes_a_small_jpeg_within_both_bounds() {
    let source = encoded(noise(1600, 1200), ImageFormat::Png);
    let thumbnail = encode_thumbnail(&source).unwrap();
    let image = assert_thumbnail(&thumbnail);
    // The aspect ratio stays.
    assert_eq!(image.width() * 3, image.height() * 4);
}

#[test]
fn a_small_image_keeps_its_size_and_its_transparency_turns_light_grey() {
    let thumbnail = encode_thumbnail(&encoded(gradient(120, 80), ImageFormat::Png)).unwrap();
    let image = assert_thumbnail(&thumbnail);
    assert_eq!((image.width(), image.height()), (120, 80));
    assert!(!image.color().has_alpha());
    // Fully transparent red shows the background; half-transparent black, half of it.
    let clear = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        32,
        32,
        image::Rgba([255, 0, 0, 0]),
    ));
    let half = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        32,
        32,
        image::Rgba([0, 0, 0, 128]),
    ));
    for (source, grey) in [(clear, 224_i16), (half, 112)] {
        let thumbnail = encode_thumbnail(&encoded(source, ImageFormat::Png)).unwrap();
        let rgb = assert_thumbnail(&thumbnail).to_rgb8();
        for channel in rgb.get_pixel(16, 16).0 {
            assert!(
                (i16::from(channel) - grey).abs() <= 8,
                "{channel} vs {grey}"
            );
        }
    }
}

#[test]
fn every_source_type_is_taken_and_its_own_output_again() {
    // Blocks of 32 colours, which a GIF keeps exactly.
    let image = DynamicImage::ImageRgba8(image::RgbaImage::from_fn(800, 400, |x, y| {
        image::Rgba([(x / 100 * 32) as u8, (y / 100 * 64) as u8, 90, 255])
    }));
    let rgb = DynamicImage::ImageRgb8(image.to_rgb8());
    for source in [
        encoded(image.clone(), ImageFormat::Png),
        encoded(rgb.clone(), ImageFormat::Jpeg),
        encoded(image.clone(), ImageFormat::Gif),
        encoded(image, ImageFormat::WebP),
    ] {
        let thumbnail = encode_thumbnail(&source).unwrap();
        let decoded = assert_thumbnail(&thumbnail);
        assert_eq!((decoded.width(), decoded.height()), (400, 200));
        let again = assert_thumbnail(&reencode_thumbnail(&thumbnail).unwrap());
        assert_eq!((again.width(), again.height()), (400, 200));
    }
}

#[test]
fn metadata_never_survives() {
    let png = png_with_text(&encoded(gradient(64, 64), ImageFormat::Png));
    assert!(contains(&png, MARKER));
    let thumbnail = encode_thumbnail(&png).unwrap();
    assert!(!contains(&thumbnail, MARKER));

    let jpeg = jpeg_with_exif(&encoded(noise(64, 64), ImageFormat::Jpeg));
    assert!(contains(&jpeg, MARKER));
    let thumbnail = encode_thumbnail(&jpeg).unwrap();
    assert!(!contains(&thumbnail, MARKER));
    assert!(!contains(&thumbnail, b"EXIF") && !contains(&thumbnail, b"Exif"));
}

#[test]
fn anything_else_is_refused() {
    assert_eq!(
        encode_thumbnail(b"<svg xmlns='http://www.w3.org/2000/svg'/>"),
        Err(ThumbnailError::Unsupported)
    );
    assert_eq!(
        encode_thumbnail(b"\x89PNG\r\n\x1a\ntruncated"),
        Err(ThumbnailError::Malformed)
    );
    assert_eq!(encode_thumbnail(b""), Err(ThumbnailError::Unsupported));
}

/// The requester's re-encode never decodes anything larger than a thumbnail, by its declared
/// size: a service that answers a huge image gets no thumbnail.
#[test]
fn a_re_encode_refuses_anything_larger_than_a_thumbnail() {
    for (width, height) in [(401, 10), (10, 401), (1600, 1200)] {
        let source = encoded(gradient(width, height), ImageFormat::Png);
        assert_eq!(reencode_thumbnail(&source), Err(ThumbnailError::TooLarge));
        assert!(encode_thumbnail(&source).is_ok());
    }
    let fits = encoded(gradient(400, 400), ImageFormat::Png);
    assert_thumbnail(&reencode_thumbnail(&fits).unwrap());
}
