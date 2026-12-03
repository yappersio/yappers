//! Strict validation for public room-branding image bytes.

use std::io::{BufReader, Cursor};

use hub_core::{
    limits::ROOM_AVATAR_DECODED_ALLOC_BYTES,
    room_metadata::{
        RoomAvatarContentRef, RoomAvatarMediaType, RoomImageBounds, derive_room_branding_blob_hash,
        derive_room_branding_id,
    },
    wire::WireVersion,
};
use image::{ImageDecoder, Limits, codecs::png::PngDecoder};
use zune_core::{colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::JpegDecoder;

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const JPEG_START: &[u8; 2] = b"\xff\xd8";
const JPEG_END: &[u8; 2] = b"\xff\xd9";
const RIFF: &[u8; 4] = b"RIFF";
const WEBP: &[u8; 4] = b"WEBP";
const PNG_OUTPUT_BYTES: usize = ROOM_AVATAR_DECODED_ALLOC_BYTES / 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedRoomAvatar {
    reference: RoomAvatarContentRef,
    encoded: Vec<u8>,
}

impl ValidatedRoomAvatar {
    #[must_use]
    pub const fn reference(&self) -> &RoomAvatarContentRef {
        &self.reference
    }

    #[must_use]
    pub fn encoded(&self) -> &[u8] {
        &self.encoded
    }

    #[must_use]
    pub fn into_parts(self) -> (RoomAvatarContentRef, Vec<u8>) {
        (self.reference, self.encoded)
    }
}

pub fn validate_room_avatar(
    encoded: Vec<u8>,
) -> Result<ValidatedRoomAvatar, RoomAvatarValidationError> {
    validate_room_image(encoded, RoomImageBounds::AVATAR)
}

/// A channel cover's or Space banner's image (2026-11-29 covers): the
/// avatar's checks -- the same chunk and segment allow-list, so no metadata
/// (EXIF, XMP, IPTC, comments, text) and no location leaves the device inside
/// either -- against [`RoomImageBounds::COVER`].
pub fn validate_room_cover(
    encoded: Vec<u8>,
) -> Result<ValidatedRoomAvatar, RoomAvatarValidationError> {
    validate_room_image(encoded, RoomImageBounds::COVER)
}

fn validate_room_image(
    encoded: Vec<u8>,
    bounds: RoomImageBounds,
) -> Result<ValidatedRoomAvatar, RoomAvatarValidationError> {
    if encoded.is_empty() || encoded.len() > bounds.encoded_bytes {
        return Err(RoomAvatarValidationError::EncodedSize);
    }
    let media_type = detect_media_type(&encoded)?;
    let (width, height) = match media_type {
        media_type if media_type == RoomAvatarMediaType::PNG => validate_png(&encoded, bounds)?,
        media_type if media_type == RoomAvatarMediaType::JPEG => validate_jpeg(&encoded, bounds)?,
        _ => return Err(RoomAvatarValidationError::UnsupportedMedia),
    };
    validate_dimensions(width, height, bounds)?;
    let encoded_bytes =
        u32::try_from(encoded.len()).map_err(|_| RoomAvatarValidationError::EncodedSize)?;
    let pixel_width = u16::try_from(width).map_err(|_| RoomAvatarValidationError::Dimensions)?;
    let pixel_height = u16::try_from(height).map_err(|_| RoomAvatarValidationError::Dimensions)?;
    let reference = RoomAvatarContentRef {
        version: WireVersion::new(),
        branding_id: derive_room_branding_id(&encoded),
        blob_hash: derive_room_branding_blob_hash(&encoded),
        encoded_bytes,
        media_type,
        pixel_width,
        pixel_height,
    };
    reference
        .validate_within(bounds)
        .map_err(|_| RoomAvatarValidationError::Dimensions)?;
    Ok(ValidatedRoomAvatar { reference, encoded })
}

fn detect_media_type(encoded: &[u8]) -> Result<RoomAvatarMediaType, RoomAvatarValidationError> {
    if encoded.starts_with(PNG_SIGNATURE) {
        validate_png_container(encoded)?;
        Ok(RoomAvatarMediaType::PNG)
    } else if encoded.starts_with(JPEG_START) {
        validate_jpeg_container(encoded)?;
        Ok(RoomAvatarMediaType::JPEG)
    } else if encoded.len() >= 12 && &encoded[..4] == RIFF && &encoded[8..12] == WEBP {
        validate_webp_container(encoded)?;
        Err(RoomAvatarValidationError::UnsupportedMedia)
    } else {
        Err(RoomAvatarValidationError::UnsupportedMedia)
    }
}

fn validate_png(
    encoded: &[u8],
    bounds: RoomImageBounds,
) -> Result<(u32, u32), RoomAvatarValidationError> {
    if encoded.get(24) == Some(&16) {
        return Err(RoomAvatarValidationError::UnsupportedColor);
    }
    let decoder = PngDecoder::with_limits(
        BufReader::new(Cursor::new(encoded)),
        image_limits(PNG_OUTPUT_BYTES, bounds),
    )
    .map_err(|_| RoomAvatarValidationError::Decode)?;
    if decoder
        .is_apng()
        .map_err(|_| RoomAvatarValidationError::Decode)?
    {
        return Err(RoomAvatarValidationError::Animated);
    }
    decode_image(decoder, PNG_OUTPUT_BYTES, bounds)
}

fn validate_jpeg(
    encoded: &[u8],
    bounds: RoomImageBounds,
) -> Result<(u32, u32), RoomAvatarValidationError> {
    let options = DecoderOptions::default()
        .set_strict_mode(true)
        .set_max_width(usize::from(bounds.max_dimension))
        .set_max_height(usize::from(bounds.max_dimension));
    let mut decoder = JpegDecoder::new_with_options(Cursor::new(encoded), options);
    decoder
        .decode_headers()
        .map_err(|_| RoomAvatarValidationError::Decode)?;
    let (width, height) = decoder
        .dimensions()
        .ok_or(RoomAvatarValidationError::Decode)?;
    if !matches!(
        decoder.input_colorspace(),
        Some(ColorSpace::Luma | ColorSpace::RGB | ColorSpace::YCbCr)
    ) {
        return Err(RoomAvatarValidationError::UnsupportedColor);
    }
    let decoded_bytes = decoder
        .output_buffer_size()
        .ok_or(RoomAvatarValidationError::DecodeAllocation)?;
    if decoded_bytes > ROOM_AVATAR_DECODED_ALLOC_BYTES {
        return Err(RoomAvatarValidationError::DecodeAllocation);
    }
    let mut decoded = vec![0; decoded_bytes];
    decoder
        .decode_into(&mut decoded)
        .map_err(|_| RoomAvatarValidationError::Decode)?;
    let width = u32::try_from(width).map_err(|_| RoomAvatarValidationError::Dimensions)?;
    let height = u32::try_from(height).map_err(|_| RoomAvatarValidationError::Dimensions)?;
    Ok((width, height))
}

fn decode_image<D: ImageDecoder>(
    decoder: D,
    max_output_bytes: usize,
    bounds: RoomImageBounds,
) -> Result<(u32, u32), RoomAvatarValidationError> {
    let dimensions = decoder.dimensions();
    validate_dimensions(dimensions.0, dimensions.1, bounds)?;
    let total_bytes = usize::try_from(decoder.total_bytes())
        .map_err(|_| RoomAvatarValidationError::DecodeAllocation)?;
    if total_bytes > max_output_bytes {
        return Err(RoomAvatarValidationError::DecodeAllocation);
    }
    let mut pixels = vec![0; total_bytes];
    decoder
        .read_image(&mut pixels)
        .map_err(|_| RoomAvatarValidationError::Decode)?;
    Ok(dimensions)
}

fn image_limits(max_alloc: usize, bounds: RoomImageBounds) -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(u32::from(bounds.max_dimension));
    limits.max_image_height = Some(u32::from(bounds.max_dimension));
    limits.max_alloc = Some(max_alloc as u64);
    limits
}

fn validate_dimensions(
    width: u32,
    height: u32,
    bounds: RoomImageBounds,
) -> Result<(), RoomAvatarValidationError> {
    if !(1..=u32::from(bounds.max_dimension)).contains(&width)
        || !(1..=u32::from(bounds.max_dimension)).contains(&height)
        || width
            .checked_mul(height)
            .is_none_or(|pixels| pixels > bounds.max_pixels)
    {
        return Err(RoomAvatarValidationError::Dimensions);
    }
    Ok(())
}

/// The PNG chunks an avatar or cover may carry: the image itself and how to
/// show its colours. Anything else -- EXIF, text, ICC profiles, private
/// chunks -- is refused, so no metadata travels inside a Space image.
const PNG_ALLOWED_CHUNKS: [&[u8; 4]; 9] = [
    b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"pHYs",
];

fn validate_png_container(encoded: &[u8]) -> Result<(), RoomAvatarValidationError> {
    let mut offset = PNG_SIGNATURE.len();
    let mut saw_ihdr = false;
    while offset < encoded.len() {
        let header_end = offset
            .checked_add(8)
            .ok_or(RoomAvatarValidationError::TrailingData)?;
        let header = encoded
            .get(offset..header_end)
            .ok_or(RoomAvatarValidationError::TrailingData)?;
        let length = usize::try_from(u32::from_be_bytes(
            header[..4]
                .try_into()
                .map_err(|_| RoomAvatarValidationError::TrailingData)?,
        ))
        .map_err(|_| RoomAvatarValidationError::TrailingData)?;
        let chunk_type = &header[4..8];
        let chunk_end = header_end
            .checked_add(length)
            .and_then(|end| end.checked_add(4))
            .ok_or(RoomAvatarValidationError::TrailingData)?;
        if chunk_end > encoded.len() {
            return Err(RoomAvatarValidationError::TrailingData);
        }
        if !saw_ihdr {
            if chunk_type != b"IHDR" || length != 13 {
                return Err(RoomAvatarValidationError::Decode);
            }
            saw_ihdr = true;
        }
        if chunk_type == b"acTL" {
            return Err(RoomAvatarValidationError::Animated);
        }
        if !PNG_ALLOWED_CHUNKS
            .iter()
            .any(|allowed| allowed.as_slice() == chunk_type)
        {
            return Err(RoomAvatarValidationError::Metadata);
        }
        if chunk_type == b"IEND" {
            if length != 0 || chunk_end != encoded.len() {
                return Err(RoomAvatarValidationError::TrailingData);
            }
            return Ok(());
        }
        offset = chunk_end;
    }
    Err(RoomAvatarValidationError::TrailingData)
}

fn validate_webp_container(encoded: &[u8]) -> Result<(), RoomAvatarValidationError> {
    let riff_size = u64::from(u32::from_le_bytes(
        encoded[4..8]
            .try_into()
            .map_err(|_| RoomAvatarValidationError::TrailingData)?,
    ));
    if riff_size
        .checked_add(8)
        .is_none_or(|total| total != encoded.len() as u64)
    {
        return Err(RoomAvatarValidationError::TrailingData);
    }
    Ok(())
}

/// Whether a JPEG segment before the end of the image may stand in an avatar
/// or cover: the frame (SOFn), its tables (DHT, DQT, DRI), the scan header
/// (SOS), a JFIF APP0 and an Adobe APP14. Anything else -- EXIF and XMP
/// (APP1), ICC (APP2), IPTC (APP13), comments, a JFXX thumbnail -- is refused.
fn jpeg_segment_allowed(marker: u8, payload: &[u8]) -> bool {
    match marker {
        0xc4 | 0xda | 0xdb | 0xdd => true,
        0xc0..=0xcf => !matches!(marker, 0xc8 | 0xcc),
        0xe0 => payload.starts_with(b"JFIF\0"),
        0xee => payload.starts_with(b"Adobe"),
        _ => false,
    }
}

fn validate_jpeg_container(encoded: &[u8]) -> Result<(), RoomAvatarValidationError> {
    if !encoded.starts_with(JPEG_START) || !encoded.ends_with(JPEG_END) {
        return Err(RoomAvatarValidationError::TrailingData);
    }
    let mut offset = JPEG_START.len();
    let mut in_scan = false;
    while offset < encoded.len() {
        if !in_scan {
            if encoded.get(offset) != Some(&0xff) {
                return Err(RoomAvatarValidationError::TrailingData);
            }
            while encoded.get(offset) == Some(&0xff) {
                offset += 1;
            }
            let marker = *encoded
                .get(offset)
                .ok_or(RoomAvatarValidationError::TrailingData)?;
            offset += 1;
            match marker {
                0xd9 => {
                    return (offset == encoded.len())
                        .then_some(())
                        .ok_or(RoomAvatarValidationError::TrailingData);
                }
                0xd8 | 0x00 | 0x01 | 0xd0..=0xd7 => {
                    return Err(RoomAvatarValidationError::TrailingData);
                }
                _ => {
                    let length_end = offset
                        .checked_add(2)
                        .ok_or(RoomAvatarValidationError::TrailingData)?;
                    let length_bytes = encoded
                        .get(offset..length_end)
                        .ok_or(RoomAvatarValidationError::TrailingData)?;
                    let length = usize::from(u16::from_be_bytes(
                        length_bytes
                            .try_into()
                            .map_err(|_| RoomAvatarValidationError::TrailingData)?,
                    ));
                    if length < 2 {
                        return Err(RoomAvatarValidationError::TrailingData);
                    }
                    let payload = encoded
                        .get(length_end..offset.saturating_add(length))
                        .ok_or(RoomAvatarValidationError::TrailingData)?;
                    if !jpeg_segment_allowed(marker, payload) {
                        return Err(RoomAvatarValidationError::Metadata);
                    }
                    offset = offset
                        .checked_add(length)
                        .ok_or(RoomAvatarValidationError::TrailingData)?;
                    if offset > encoded.len() {
                        return Err(RoomAvatarValidationError::TrailingData);
                    }
                    in_scan = marker == 0xda;
                }
            }
        } else {
            while offset < encoded.len() {
                if encoded[offset] != 0xff {
                    offset += 1;
                    continue;
                }
                let marker_start = offset;
                while encoded.get(offset) == Some(&0xff) {
                    offset += 1;
                }
                let marker = *encoded
                    .get(offset)
                    .ok_or(RoomAvatarValidationError::TrailingData)?;
                offset += 1;
                match marker {
                    0x00 | 0xd0..=0xd7 => continue,
                    0xd9 => {
                        return (offset == encoded.len())
                            .then_some(())
                            .ok_or(RoomAvatarValidationError::TrailingData);
                    }
                    _ => {
                        offset = marker_start;
                        in_scan = false;
                        break;
                    }
                }
            }
        }
    }
    Err(RoomAvatarValidationError::TrailingData)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomAvatarValidationError {
    #[error("room avatar encoded size is invalid")]
    EncodedSize,
    #[error("room avatar media type is unsupported")]
    UnsupportedMedia,
    #[error("room avatar color variant is unsupported")]
    UnsupportedColor,
    #[error("room avatar dimensions are invalid")]
    Dimensions,
    #[error("room avatar decoded allocation exceeds its limit")]
    DecodeAllocation,
    #[error("room avatar is animated")]
    Animated,
    #[error("room avatar has trailing or incomplete encoded data")]
    TrailingData,
    #[error("room avatar cannot be completely decoded")]
    Decode,
    /// A chunk or segment outside the allow-list (`PNG_ALLOWED_CHUNKS`,
    /// `jpeg_segment_allowed`): metadata, a profile or a private part.
    #[error("room image carries a chunk or segment outside the allow-list")]
    Metadata,
}

#[cfg(test)]
mod tests {
    use image::{
        ExtendedColorType, ImageEncoder,
        codecs::{jpeg::JpegEncoder, png::PngEncoder},
    };

    use super::{RoomAvatarValidationError, validate_room_avatar, validate_room_cover};

    // 2026-11-30 review: avatar and cover take only the allow-listed parts --
    // an ICC APP2 segment, a JFXX APP0 and a private PNG chunk are refused,
    // while JFIF, Adobe, sRGB and pHYs pass.
    #[test]
    fn only_allow_listed_chunks_and_segments_pass() {
        let mut app2 = jpeg(4, 4);
        app2.splice(2..2, [0xff, 0xe2, 0, 6, b'I', b'C', b'C', 0]);
        let mut jfxx = jpeg(4, 4);
        jfxx.splice(2..2, [0xff, 0xe0, 0, 7, b'J', b'F', b'X', b'X', 0]);
        let mut adobe = jpeg(4, 4);
        adobe.splice(
            2..2,
            [
                0xff, 0xee, 0, 14, b'A', b'd', b'o', b'b', b'e', 0, 100, 0, 0, 0, 0, 1,
            ],
        );
        let private = png_with_chunk(*b"prVt", &[1, 2, 3]);
        for refused in [app2, jfxx, private] {
            assert_eq!(
                validate_room_avatar(refused.clone()),
                Err(RoomAvatarValidationError::Metadata)
            );
            assert_eq!(
                validate_room_cover(refused),
                Err(RoomAvatarValidationError::Metadata)
            );
        }
        for kept in [
            adobe,
            jpeg(4, 4),
            png_with_chunk(*b"sRGB", &[0]),
            png_with_chunk(*b"pHYs", &[0, 0, 0, 1, 0, 0, 0, 1, 0]),
        ] {
            assert!(validate_room_avatar(kept.clone()).is_ok());
            assert!(validate_room_cover(kept).is_ok());
        }
    }

    /// A 4x4 PNG with one more ancillary chunk before its image data, its
    /// CRC computed so the decoder takes it.
    fn png_with_chunk(kind: [u8; 4], data: &[u8]) -> Vec<u8> {
        let mut encoded = png(4, 4);
        let idat = encoded.windows(4).position(|w| w == b"IDAT").expect("IDAT") - 4;
        let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
        chunk.extend(kind);
        chunk.extend(data);
        let mut crc_input = kind.to_vec();
        crc_input.extend(data);
        chunk.extend(crc32(&crc_input).to_be_bytes());
        encoded.splice(idat..idat, chunk);
        encoded
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffff_u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    // 2026-11-29 covers: a 1600x400 cover passes; past the bounds, or with
    // EXIF or a PNG text chunk, it does not; the avatar keeps its own bounds.
    #[test]
    fn a_cover_takes_its_own_bounds_and_no_metadata() {
        let wide = jpeg(1600, 400);
        let validated = validate_room_cover(wide.clone()).expect("cover");
        assert_eq!(validated.reference().pixel_width, 1600);
        assert!(validate_room_avatar(wide).is_err());
        assert!(validate_room_cover(png(1601, 10)).is_err());
        assert_eq!(
            validate_room_cover(png(1600, 401)),
            Err(RoomAvatarValidationError::Dimensions)
        );

        let mut exif = jpeg(4, 4);
        // An APP1 segment right after SOI: FF E1, length 8, "Exif" and two zeros.
        exif.splice(2..2, [0xff, 0xe1, 0, 8, b'E', b'x', b'i', b'f', 0, 0]);
        assert_eq!(
            validate_room_avatar(exif.clone()),
            Err(RoomAvatarValidationError::Metadata)
        );
        assert_eq!(
            validate_room_cover(exif),
            Err(RoomAvatarValidationError::Metadata)
        );

        let mut text = png(4, 4);
        let idat = text.windows(4).position(|w| w == b"IDAT").expect("IDAT") - 4;
        // A one-byte tEXt chunk; the container walk does not check its CRC.
        text.splice(
            idat..idat,
            [0, 0, 0, 1, b't', b'E', b'X', b't', b'a', 0, 0, 0, 0],
        );
        assert_eq!(
            validate_room_cover(text),
            Err(RoomAvatarValidationError::Metadata)
        );
    }

    #[test]
    fn validates_supported_static_formats_and_derives_exact_refs() {
        for encoded in [png(2, 3), jpeg(2, 3)] {
            let validated = validate_room_avatar(encoded.clone()).expect("validate avatar");
            assert_eq!(validated.encoded(), encoded);
            assert_eq!(validated.reference().encoded_bytes, encoded.len() as u32);
            assert_eq!(validated.reference().pixel_width, 2);
            assert_eq!(validated.reference().pixel_height, 3);
        }
    }

    #[test]
    fn rejects_trailing_truncated_animated_and_oversized_images() {
        for mut encoded in [png(2, 3), jpeg(2, 3)] {
            encoded.push(0);
            assert_eq!(
                validate_room_avatar(encoded),
                Err(RoomAvatarValidationError::TrailingData)
            );
        }

        let mut truncated = png(2, 3);
        truncated.pop();
        assert_eq!(
            validate_room_avatar(truncated),
            Err(RoomAvatarValidationError::TrailingData)
        );

        let mut animated = png(2, 3);
        let idat = animated
            .windows(4)
            .position(|window| window == b"IDAT")
            .expect("png IDAT");
        let chunk_start = idat - 4;
        animated.splice(
            chunk_start..chunk_start,
            [
                0, 0, 0, 8, b'a', b'c', b'T', b'L', 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
        );
        assert_eq!(
            validate_room_avatar(animated),
            Err(RoomAvatarValidationError::Animated)
        );

        assert_eq!(
            validate_room_avatar(png(1025, 1)),
            Err(RoomAvatarValidationError::Decode)
        );
        assert_eq!(
            validate_room_avatar(png16(2, 3)),
            Err(RoomAvatarValidationError::UnsupportedColor)
        );
        assert_eq!(
            validate_room_avatar(webp_container()),
            Err(RoomAvatarValidationError::UnsupportedMedia)
        );
        assert_eq!(
            validate_room_avatar(vec![0; hub_core::limits::ROOM_AVATAR_ENCODED_BYTES + 1]),
            Err(RoomAvatarValidationError::EncodedSize)
        );
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut encoded = Vec::new();
        PngEncoder::new(&mut encoded)
            .write_image(
                &vec![0; (width * height * 4) as usize],
                width,
                height,
                ExtendedColorType::Rgba8,
            )
            .expect("encode png");
        encoded
    }

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let mut encoded = Vec::new();
        JpegEncoder::new(&mut encoded)
            .encode(
                &vec![0; (width * height * 3) as usize],
                width,
                height,
                ExtendedColorType::Rgb8,
            )
            .expect("encode jpeg");
        encoded
    }

    fn png16(width: u32, height: u32) -> Vec<u8> {
        let mut encoded = Vec::new();
        PngEncoder::new(&mut encoded)
            .write_image(
                &vec![0; (width * height * 8) as usize],
                width,
                height,
                ExtendedColorType::Rgba16,
            )
            .expect("encode 16-bit png");
        encoded
    }

    fn webp_container() -> Vec<u8> {
        let mut encoded = b"RIFF".to_vec();
        encoded.extend_from_slice(&4_u32.to_le_bytes());
        encoded.extend_from_slice(b"WEBP");
        encoded
    }
}
