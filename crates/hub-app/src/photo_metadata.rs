//! Strips a photo's metadata before it is sent: EXIF (camera, time, GPS),
//! XMP, IPTC, comments, maker notes and embedded extra pictures, from a
//! JPEG, PNG or WebP. The pixels stay as they are, bit for bit, unless the
//! photo asks to be shown rotated or flipped: then that orientation is
//! applied to the pixels first and the photo re-encoded (a JPEG at quality
//! 90; a PNG at 8 bits a channel with alpha, exact for an 8-bit PNG, while a
//! 16-bit one is reduced to 8 bits), so dropping the tag never turns a photo
//! on its side.
//!
//! A photo these walks cannot read is decoded and re-encoded whole, which
//! leaves every piece of metadata behind (a WebP as a lossless WebP). One
//! that cannot be decoded either, and the phone formats nothing here decodes
//! (HEIC/HEIF, AVIF, TIFF, JPEG XL in its container, Canon CR3), are
//! [`PhotoStrip::CannotStrip`]: the sender decides whether it goes as it is.
//! A WebP's orientation tag is dropped without rotating: no camera writes one.
//!
//! A video in an ISO-BMFF file (MP4, MOV, M4V, 3GP) loses its location, its
//! tags and its times in place (`photo_metadata_bmff.rs`, M11); one whose
//! boxes do not add up is [`PhotoStrip::CannotStrip`] too.

use std::io::Cursor;

use image::{
    ExtendedColorType, ImageDecoder, ImageEncoder,
    codecs::{
        jpeg::{JpegDecoder, JpegEncoder},
        png::{CompressionType, FilterType, PngEncoder},
        webp::{WebPDecoder, WebPEncoder},
    },
};

use crate::clean_image::{decode_bounded, decode_png_8bit};

#[path = "photo_metadata_bmff.rs"]
mod bmff;

const JPEG_QUALITY: u8 = 90;

/// What [`strip_photo_metadata`] made of a file.
#[derive(Debug, PartialEq, Eq)]
pub enum PhotoStrip {
    /// The photo without its metadata.
    Stripped(Vec<u8>),
    /// No metadata to strip, or no photo: the file goes as it is.
    AlreadyClean,
    /// A photo whose metadata could not be removed: it may carry its
    /// location, so it is not sent unless the sender agrees.
    CannotStrip,
}

/// Whether `bytes` opens a photo format that can carry a location but has
/// no decoder here: HEIC/HEIF, AVIF, TIFF, JPEG XL in its container (which
/// holds Exif and XMP boxes) or Canon CR3.
pub fn undecodable_photo(bytes: &[u8]) -> bool {
    bytes.starts_with(b"II*\0")
        || bytes.starts_with(b"MM\0*")
        || bytes.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n")
        || (bytes.get(4..8) == Some(b"ftyp")
            && matches!(
                bytes.get(8..12),
                Some(
                    b"heic"
                        | b"heix"
                        | b"hevc"
                        | b"hevx"
                        | b"heim"
                        | b"heis"
                        | b"hevm"
                        | b"hevs"
                        | b"mif1"
                        | b"msf1"
                        | b"avif"
                        | b"avis"
                        | b"crx "
                )
            ))
}

/// Whether `bytes` opens a photo or an ISO-BMFF video: one
/// [`strip_photo_metadata`] cleans, or one of the [`undecodable_photo`]
/// formats.
pub fn is_photo(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xff, 0xd8, 0xff])
        || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || (bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP")
        || undecodable_photo(bytes)
        || bmff::is_bmff(bytes)
}

/// `bytes` without metadata (see [`PhotoStrip`]). Blocking: call it off the
/// async executor.
pub fn strip_photo_metadata(bytes: &[u8]) -> PhotoStrip {
    let (walked, format) = if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        (strip_jpeg(bytes), Format::Jpeg)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        (strip_png(bytes), Format::Png)
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        (strip_webp(bytes), Format::WebP)
    } else if undecodable_photo(bytes) {
        return PhotoStrip::CannotStrip;
    } else if bmff::is_bmff(bytes) {
        return match bmff::strip_bmff(bytes) {
            Some(Some(clean)) => PhotoStrip::Stripped(clean),
            Some(None) => PhotoStrip::AlreadyClean,
            None => PhotoStrip::CannotStrip,
        };
    } else {
        return PhotoStrip::AlreadyClean;
    };
    match walked {
        Some(Some(clean)) => PhotoStrip::Stripped(clean),
        Some(None) => PhotoStrip::AlreadyClean,
        // Unreadable to the walk: a whole re-encode keeps only the pixels.
        None => reencode(bytes, format).map_or(PhotoStrip::CannotStrip, PhotoStrip::Stripped),
    }
}

fn be16(bytes: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes(
        bytes.get(at..at + 2)?.try_into().ok()?,
    )))
}

/// The orientation an EXIF block (the TIFF structure after `Exif\0\0`) asks for.
fn exif_orientation(tiff: &[u8]) -> Option<u16> {
    let little = match tiff.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |at: usize| {
        let pair: [u8; 2] = tiff.get(at..at + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        })
    };
    let u32_at = |at: usize| {
        let quad: [u8; 4] = tiff.get(at..at + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(quad)
        } else {
            u32::from_be_bytes(quad)
        })
    };
    let ifd = usize::try_from(u32_at(4)?).ok()?;
    let count = usize::from(u16_at(ifd)?);
    (0..count.min(512)).find_map(|index| {
        let entry = ifd + 2 + index * 12;
        (u16_at(entry)? == 0x0112).then(|| u16_at(entry + 8))?
    })
}

fn rotates(orientation: Option<u16>) -> bool {
    orientation.is_some_and(|value| (2..=8).contains(&value))
}

/// `None` when the walk cannot read `bytes`; `Some(None)` when there is
/// nothing to strip.
fn strip_jpeg(bytes: &[u8]) -> Option<Option<Vec<u8>>> {
    let mut clean = vec![0xff, 0xd8];
    let mut position = 2;
    let mut stripped = false;
    let mut orientation = None;
    loop {
        if bytes.get(position) != Some(&0xff) {
            return None;
        }
        // Fill bytes before a marker.
        while bytes.get(position + 1) == Some(&0xff) {
            position += 1;
        }
        let marker = *bytes.get(position + 1)?;
        match marker {
            0xd9 => {
                clean.extend_from_slice(&[0xff, 0xd9]);
                // Whatever follows the image (a phone's extra pictures) goes too.
                stripped |= position + 2 < bytes.len();
                break;
            }
            0x01 | 0xd0..=0xd7 => {
                clean.extend_from_slice(&[0xff, marker]);
                position += 2;
                continue;
            }
            _ => {}
        }
        let length = be16(bytes, position + 2)?;
        let end = position.checked_add(2 + length)?;
        let segment = bytes.get(position..end)?;
        let payload = segment.get(4..)?;
        let keep = match marker {
            0xe0 => payload.starts_with(b"JFIF\0"),
            0xe1 => {
                if let Some(tiff) = payload.strip_prefix(b"Exif\0\0") {
                    orientation = orientation.or(exif_orientation(tiff));
                }
                false
            }
            0xe2 => payload.starts_with(b"ICC_PROFILE\0"),
            0xee => payload.starts_with(b"Adobe"),
            0xe3..=0xed | 0xef | 0xfe => false,
            _ => true,
        };
        if keep {
            clean.extend_from_slice(segment);
        } else {
            stripped = true;
        }
        position = end;
        if marker == 0xda {
            // Entropy-coded data runs to the next marker that is no stuffed
            // byte and no restart marker.
            let start = position;
            loop {
                let byte = *bytes.get(position)?;
                if byte == 0xff {
                    let next = *bytes.get(position + 1)?;
                    if next != 0 && !(0xd0..=0xd7).contains(&next) {
                        break;
                    }
                    position += 2;
                } else {
                    position += 1;
                }
            }
            clean.extend_from_slice(&bytes[start..position]);
        }
    }
    if rotates(orientation) {
        // Too large to decode here: the metadata still goes, unrotated.
        return Some(Some(reencode(bytes, Format::Jpeg).unwrap_or(clean)));
    }
    Some(stripped.then_some(clean))
}

/// `None` when the walk cannot read `bytes`; `Some(None)` when there is
/// nothing to strip.
fn strip_png(bytes: &[u8]) -> Option<Option<Vec<u8>>> {
    let mut clean = bytes[..8].to_vec();
    let mut position = 8;
    let mut stripped = false;
    let mut orientation = None;
    let mut animated = false;
    while position < bytes.len() {
        let length = usize::try_from(u32::from_be_bytes(
            bytes.get(position..position + 4)?.try_into().ok()?,
        ))
        .ok()?;
        let end = position.checked_add(12)?.checked_add(length)?;
        let chunk = bytes.get(position..end)?;
        let name = &chunk[4..8];
        match name {
            b"tEXt" | b"zTXt" | b"iTXt" | b"tIME" => stripped = true,
            b"eXIf" => {
                orientation = exif_orientation(&chunk[8..8 + length]);
                stripped = true;
            }
            _ => {
                animated |= name == b"acTL";
                clean.extend_from_slice(chunk);
            }
        }
        position = end;
        if name == b"IEND" {
            stripped |= position < bytes.len();
            break;
        }
    }
    if rotates(orientation) && !animated {
        return Some(reencode(bytes, Format::Png).or(stripped.then_some(clean)));
    }
    Some(stripped.then_some(clean))
}

/// `None` when the walk cannot read `bytes`; `Some(None)` when there is
/// nothing to strip.
fn strip_webp(bytes: &[u8]) -> Option<Option<Vec<u8>>> {
    let declared = usize::try_from(u32::from_le_bytes(bytes[4..8].try_into().ok()?)).ok()?;
    let body = bytes.get(12..declared.checked_add(8)?)?;
    let mut clean = Vec::with_capacity(bytes.len());
    clean.extend_from_slice(b"RIFF\0\0\0\0WEBP");
    let mut position = 0;
    let mut stripped = declared + 8 < bytes.len();
    while position < body.len() {
        let name = body.get(position..position + 4)?;
        let length = usize::try_from(u32::from_le_bytes(
            body.get(position + 4..position + 8)?.try_into().ok()?,
        ))
        .ok()?;
        let end = position
            .checked_add(8)?
            .checked_add(length)?
            .checked_add(length & 1)?;
        let chunk = body.get(position..end.min(body.len()))?;
        match name {
            b"EXIF" | b"XMP " => stripped = true,
            b"VP8X" => {
                let mut chunk = chunk.to_vec();
                // The EXIF (0x08) and XMP (0x04) flags go with their chunks.
                if chunk.get(8).is_some_and(|flags| flags & 0x0c != 0) {
                    chunk[8] &= !0x0c;
                    stripped = true;
                }
                clean.extend_from_slice(&chunk);
            }
            _ => clean.extend_from_slice(chunk),
        }
        position = end;
    }
    let size = u32::try_from(clean.len() - 8).ok()?;
    clean[4..8].copy_from_slice(&size.to_le_bytes());
    Some(stripped.then_some(clean))
}

#[derive(Clone, Copy)]
enum Format {
    Jpeg,
    Png,
    WebP,
}

/// Decodes `original` within the limits, applies its orientation and
/// re-encodes it in its own format without metadata, keeping a colour
/// profile a JPEG or PNG carries.
fn reencode(original: &[u8], format: Format) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    match format {
        Format::Jpeg => {
            let mut decoder = JpegDecoder::new(Cursor::new(original)).ok()?;
            let icc = decoder.icc_profile().ok().flatten();
            let (mut image, orientation) = decode_bounded(decoder).ok()?;
            image.apply_orientation(orientation);
            let image = image.to_rgb8();
            let mut encoder = JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY);
            if let Some(icc) = icc {
                let _ = encoder.set_icc_profile(icc);
            }
            encoder
                .write_image(
                    image.as_raw(),
                    image.width(),
                    image.height(),
                    ExtendedColorType::Rgb8,
                )
                .ok()?;
        }
        Format::Png => {
            let decoded = decode_png_8bit(original).ok()?;
            let mut image = decoded.image;
            image.apply_orientation(decoded.orientation);
            let image = image.to_rgba8();
            let mut encoder = PngEncoder::new_with_quality(
                &mut bytes,
                CompressionType::Default,
                FilterType::Adaptive,
            );
            if let Some(icc) = decoded.icc_profile {
                let _ = encoder.set_icc_profile(icc);
            }
            encoder
                .write_image(
                    image.as_raw(),
                    image.width(),
                    image.height(),
                    ExtendedColorType::Rgba8,
                )
                .ok()?;
        }
        Format::WebP => {
            let decoder = WebPDecoder::new(Cursor::new(original)).ok()?;
            let (image, _) = decode_bounded(decoder).ok()?;
            let image = image.to_rgba8();
            WebPEncoder::new_lossless(&mut bytes)
                .write_image(
                    image.as_raw(),
                    image.width(),
                    image.height(),
                    ExtendedColorType::Rgba8,
                )
                .ok()?;
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"GPS 41.0082N 28.9784E";

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let mut pixels = Vec::new();
        for index in 0..width * height {
            pixels.extend_from_slice(&[(index * 7) as u8, (index * 3) as u8, 90]);
        }
        let mut bytes = Vec::new();
        JpegEncoder::new_with_quality(&mut bytes, 95)
            .write_image(&pixels, width, height, ExtendedColorType::Rgb8)
            .unwrap();
        bytes
    }

    /// An `Exif\0\0` APP1 payload: a little-endian IFD0 with the orientation
    /// tag, then the location the test must never find again.
    fn exif(orientation: u16) -> Vec<u8> {
        let mut tiff = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        tiff.extend_from_slice(&orientation.to_le_bytes());
        tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        tiff.extend_from_slice(SECRET);
        tiff
    }

    fn segment(marker: u8, payload: &[u8]) -> Vec<u8> {
        let mut segment = vec![0xff, marker];
        segment.extend_from_slice(&u16::try_from(payload.len() + 2).unwrap().to_be_bytes());
        segment.extend_from_slice(payload);
        segment
    }

    fn with_metadata(source: &[u8], orientation: u16) -> Vec<u8> {
        let mut bytes = source[..2].to_vec();
        bytes.extend(segment(0xe1, &exif(orientation)));
        let mut xmp = b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>".to_vec();
        xmp.extend_from_slice(SECRET);
        bytes.extend(segment(0xe1, &xmp));
        bytes.extend(segment(0xfe, SECRET));
        bytes.extend_from_slice(&source[2..]);
        // A phone's appended second picture, with its own metadata.
        bytes.extend_from_slice(&[0xff, 0xd8]);
        bytes.extend_from_slice(SECRET);
        bytes
    }

    fn holds_secret(bytes: &[u8]) -> bool {
        bytes.windows(SECRET.len()).any(|window| window == SECRET)
            || bytes.windows(4).any(|window| window == b"Exif")
    }

    fn decoded(bytes: &[u8]) -> image::DynamicImage {
        image::load_from_memory(bytes).unwrap()
    }

    #[test]
    fn jpeg_loses_exif_gps_xmp_comments_and_trailers_with_its_pixels_unchanged() {
        let source = jpeg(16, 8);
        let tagged = with_metadata(&source, 1);
        assert!(holds_secret(&tagged));
        let clean = stripped(&tagged);
        assert!(!holds_secret(&clean));
        // Lossless: the very bitstream the encoder wrote.
        assert_eq!(clean, source);
        assert_eq!(decoded(&clean).to_rgb8(), decoded(&source).to_rgb8());
        assert_eq!(
            strip_photo_metadata(&source),
            PhotoStrip::AlreadyClean,
            "nothing to strip"
        );
    }

    #[test]
    fn a_rotated_jpeg_is_turned_upright_before_its_tag_goes() {
        let tagged = with_metadata(&jpeg(16, 8), 6);
        let clean = stripped(&tagged);
        assert!(!holds_secret(&clean));
        let image = decoded(&clean);
        assert_eq!((image.width(), image.height()), (8, 16));
    }

    fn png_chunk(name: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut chunk = u32::try_from(payload.len()).unwrap().to_be_bytes().to_vec();
        chunk.extend_from_slice(name);
        chunk.extend_from_slice(payload);
        let mut crc = !0_u32;
        for byte in &chunk[4..] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320 & 0_u32.wrapping_sub(crc & 1));
            }
        }
        chunk.extend_from_slice(&(!crc).to_be_bytes());
        chunk
    }

    fn png(width: u32, height: u32, orientation: Option<u16>) -> (Vec<u8>, Vec<u8>) {
        let mut source = Vec::new();
        PngEncoder::new(&mut source)
            .write_image(
                &vec![120; (width * height * 3) as usize],
                width,
                height,
                ExtendedColorType::Rgb8,
            )
            .unwrap();
        let mut tagged = source[..33].to_vec();
        let mut text = b"Comment\0".to_vec();
        text.extend_from_slice(SECRET);
        tagged.extend(png_chunk(b"tEXt", &text));
        if let Some(orientation) = orientation {
            tagged.extend(png_chunk(b"eXIf", &exif(orientation)[6..]));
        }
        tagged.extend_from_slice(&source[33..]);
        (source, tagged)
    }

    #[test]
    fn png_loses_text_and_exif_chunks_and_applies_its_orientation() {
        let (source, tagged) = png(6, 4, Some(1));
        let clean = stripped(&tagged);
        assert_eq!(clean, source);
        assert!(!holds_secret(&clean));
        let (_, rotated) = png(6, 4, Some(6));
        let clean = stripped(&rotated);
        assert!(!holds_secret(&clean));
        let image = decoded(&clean);
        assert_eq!((image.width(), image.height()), (4, 6));
    }

    #[test]
    fn webp_loses_its_exif_and_xmp_chunks_and_flags() {
        let image = data_encoding::BASE64
            .decode(b"UklGRh4AAABXRUJQVlA4TBEAAAAvAAAAAAdQoIIUsP+BiOh/AAA=")
            .unwrap();
        let bitstream = &image[12..];
        let mut body = b"VP8X\x0a\0\0\0\x0c\0\0\0\0\0\0\0\0\0".to_vec();
        body.extend_from_slice(bitstream);
        let exif = exif(1);
        body.extend_from_slice(b"EXIF");
        body.extend_from_slice(&u32::try_from(exif.len()).unwrap().to_le_bytes());
        body.extend_from_slice(&exif);
        if exif.len() % 2 == 1 {
            body.push(0);
        }
        let mut tagged = b"RIFF".to_vec();
        tagged.extend_from_slice(&u32::try_from(body.len() + 4).unwrap().to_le_bytes());
        tagged.extend_from_slice(b"WEBP");
        tagged.extend_from_slice(&body);
        let clean = stripped(&tagged);
        assert!(!holds_secret(&clean));
        assert_eq!(clean[20] & 0x0c, 0, "the EXIF and XMP flags are cleared");
        let size = u32::from_le_bytes(clean[4..8].try_into().unwrap()) as usize;
        assert_eq!(size + 8, clean.len());
        assert_eq!(strip_photo_metadata(&image), PhotoStrip::AlreadyClean);
    }

    #[test]
    fn other_files_go_as_they_are_and_unreadable_photos_never_silently() {
        for bytes in [b"GIF89a".as_slice(), b"plain text"] {
            assert_eq!(strip_photo_metadata(bytes), PhotoStrip::AlreadyClean);
        }
        // Unreadable to the walk and to the decoder, or a phone format with
        // no decoder here: the sender is asked.
        for bytes in [
            [0xff, 0xd8, 0xff, 0xe1, 0xff, 0xff].as_slice(),
            b"\x89PNG\r\n\x1a\n\0\0",
            b"\0\0\0\x18ftypheic\0\0\0\0",
            b"\0\0\0\x1cftypavif\0\0\0\0",
            b"II*\0\x08\0\0\0",
            b"\0\0\0\x0cJXL \r\n\x87\n\0\0\0\x14ftypjxl ",
            b"\0\0\0\x18ftypcrx \0\0\0\x01crx isom",
            // A video whose boxes do not add up (M11).
            b"\0\0\0\x14ftypisom\0\0\x02\0isom\xff\xff\xff\xffmoov",
        ] {
            assert_eq!(strip_photo_metadata(bytes), PhotoStrip::CannotStrip);
            assert!(is_photo(bytes));
        }
    }

    #[test]
    fn a_photo_the_walk_cannot_read_is_reencoded_without_its_metadata() {
        // Junk between the segments breaks the walk, not the decoder.
        let mut broken = with_metadata(&jpeg(16, 8), 1);
        broken.truncate(broken.len() - SECRET.len() - 2);
        // Right after the EXIF segment, before the XMP one.
        let at = 2 + 4 + exif(1).len();
        broken.insert(at, 0x00);
        let clean = stripped(&broken);
        assert!(!holds_secret(&clean));
        assert_eq!(decoded(&clean).width(), 16);
    }

    #[test]
    fn a_sixteen_bit_png_is_reduced_to_eight_bits_when_turned_upright() {
        let mut source = Vec::new();
        PngEncoder::new(&mut source)
            .write_image(&[0x40; 6 * 4 * 6], 6, 4, ExtendedColorType::Rgb16)
            .unwrap();
        let mut tagged = source[..33].to_vec();
        tagged.extend(png_chunk(b"eXIf", &exif(6)[6..]));
        tagged.extend_from_slice(&source[33..]);
        let image = decoded(&stripped(&tagged));
        assert_eq!((image.width(), image.height()), (4, 6));
        assert_eq!(image.color(), image::ColorType::Rgba8);
    }

    fn stripped(bytes: &[u8]) -> Vec<u8> {
        match strip_photo_metadata(bytes) {
            PhotoStrip::Stripped(clean) => clean,
            other => panic!("not stripped: {other:?}"),
        }
    }
}
