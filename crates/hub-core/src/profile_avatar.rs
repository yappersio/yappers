//! Test round 1, T9: what a small profile photo must be -- the image an
//! account's `ProfileSet` carries (`crate::domain::ProfileSmallAvatar`), which
//! its friends see in its profile card (`crate::profile_card`) and the
//! members of its Spaces in its member card
//! (`crate::room_member_profile_card`).
//!
//! A small avatar is one still PNG, WebP or JPEG image of at most
//! [`PROFILE_SMALL_AVATAR_BYTES`] bytes and at most
//! [`PROFILE_SMALL_AVATAR_MAX_DIMENSION`] pixels a side. The frontend crops
//! and compresses it before it is set. [`inspect_small_avatar`] reads the
//! container only: the type from its signature, the pixel size from its
//! header, and that the container is whole, with no trailing byte and no
//! animation. It never decodes pixels; the webview that shows the picture
//! does that.
//!
//! Owner 2026-10-13: a friend request's preview of its sender's photo
//! (`crate::friend::FriendSmallAvatar`) is a small avatar of at most
//! [`FRIEND_SMALL_AVATAR_BYTES`] bytes and
//! [`FRIEND_SMALL_AVATAR_MAX_DIMENSION`] pixels a side, which
//! [`inspect_request_preview`] checks the same way.

use serde::{Deserialize, Serialize};

use crate::{
    codec::CanonicalShapeError,
    ids::ProfilePhotoHash,
    limits::{
        FRIEND_SMALL_AVATAR_BYTES, FRIEND_SMALL_AVATAR_MAX_DIMENSION, PROFILE_SMALL_AVATAR_BYTES,
        PROFILE_SMALL_AVATAR_MAX_DIMENSION,
    },
};

/// An immutable small avatar, named by the BLAKE3 hash of its image bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProfileAvatarBlobRef {
    pub hash: ProfilePhotoHash,
    pub bytes: u64,
}

impl ProfileAvatarBlobRef {
    #[must_use]
    pub fn of(encoded: &[u8]) -> Option<Self> {
        if encoded.is_empty() || encoded.len() > PROFILE_SMALL_AVATAR_BYTES {
            return None;
        }
        Some(Self {
            hash: ProfilePhotoHash::from_bytes(*blake3::hash(encoded).as_bytes()),
            bytes: u64::try_from(encoded.len()).ok()?,
        })
    }

    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.hash.as_bytes().iter().all(|byte| *byte == 0)
            || self.bytes == 0
            || self.bytes > PROFILE_SMALL_AVATAR_BYTES as u64
        {
            return Err(CanonicalShapeError::new(
                "invalid profile avatar blob reference",
            ));
        }
        Ok(())
    }
}

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const JPEG_START: &[u8; 3] = b"\xff\xd8\xff";
const JPEG_END: &[u8; 2] = b"\xff\xd9";
/// The `VP8X` flag of an animated WebP.
const WEBP_ANIMATION_FLAG: u8 = 0x02;

/// A small avatar's image type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmallAvatarMediaType {
    Png,
    Webp,
    Jpeg,
}

impl SmallAvatarMediaType {
    /// The type's MIME string.
    #[must_use]
    pub const fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Webp => "image/webp",
            Self::Jpeg => "image/jpeg",
        }
    }
}

/// What [`inspect_small_avatar`] read of a valid small avatar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmallAvatarImage {
    pub media_type: SmallAvatarMediaType,
    pub pixel_width: u32,
    pub pixel_height: u32,
}

/// Checks that `encoded` is a small avatar (see the module doc) and returns
/// its type and pixel size.
pub fn inspect_small_avatar(encoded: &[u8]) -> Result<SmallAvatarImage, SmallAvatarError> {
    inspect_still_image(
        encoded,
        PROFILE_SMALL_AVATAR_BYTES,
        PROFILE_SMALL_AVATAR_MAX_DIMENSION,
    )
}

/// Checks that `encoded` is a friend request's preview -- a small avatar
/// within the preview's bounds (see the module doc) -- and returns its type
/// and pixel size.
pub fn inspect_request_preview(encoded: &[u8]) -> Result<SmallAvatarImage, SmallAvatarError> {
    inspect_still_image(
        encoded,
        FRIEND_SMALL_AVATAR_BYTES,
        FRIEND_SMALL_AVATAR_MAX_DIMENSION,
    )
}

/// A still image of at most `max_bytes` bytes and `max_dimension` pixels a
/// side (see the module doc).
fn inspect_still_image(
    encoded: &[u8],
    max_bytes: usize,
    max_dimension: u32,
) -> Result<SmallAvatarImage, SmallAvatarError> {
    if encoded.is_empty() {
        return Err(SmallAvatarError::Empty);
    }
    if encoded.len() > max_bytes {
        return Err(SmallAvatarError::TooLarge);
    }
    let (media_type, (pixel_width, pixel_height)) = if encoded.starts_with(PNG_SIGNATURE) {
        (SmallAvatarMediaType::Png, png_size(encoded)?)
    } else if encoded.len() >= 12 && &encoded[..4] == b"RIFF" && &encoded[8..12] == b"WEBP" {
        (SmallAvatarMediaType::Webp, webp_size(encoded)?)
    } else if encoded.starts_with(JPEG_START) {
        (SmallAvatarMediaType::Jpeg, jpeg_size(encoded)?)
    } else {
        return Err(SmallAvatarError::UnsupportedType);
    };
    let side = 1..=max_dimension;
    if !side.contains(&pixel_width) || !side.contains(&pixel_height) {
        return Err(SmallAvatarError::Dimensions);
    }
    Ok(SmallAvatarImage {
        media_type,
        pixel_width,
        pixel_height,
    })
}

/// Walks a PNG's chunks: `IHDR` first, at least one `IDAT`, no animation
/// chunk, and `IEND` as the last bytes.
fn png_size(encoded: &[u8]) -> Result<(u32, u32), SmallAvatarError> {
    let mut offset = PNG_SIGNATURE.len();
    let mut size = None;
    let mut image_data = false;
    loop {
        let header = encoded
            .get(offset..offset + 8)
            .ok_or(SmallAvatarError::Malformed)?;
        let length = be_u32(&header[..4]).ok_or(SmallAvatarError::Malformed)? as usize;
        let data_start = offset + 8;
        let data = encoded
            .get(data_start..data_start.saturating_add(length))
            .ok_or(SmallAvatarError::Malformed)?;
        // The chunk's data is followed by its four-byte CRC.
        let end = data_start + length + 4;
        if end > encoded.len() {
            return Err(SmallAvatarError::Malformed);
        }
        match &header[4..8] {
            b"IHDR" if size.is_none() && length == 13 => {
                let width = be_u32(&data[..4]).ok_or(SmallAvatarError::Malformed)?;
                let height = be_u32(&data[4..8]).ok_or(SmallAvatarError::Malformed)?;
                size = Some((width, height));
            }
            _ if size.is_none() => return Err(SmallAvatarError::Malformed),
            b"IHDR" => return Err(SmallAvatarError::Malformed),
            b"acTL" | b"fcTL" | b"fdAT" => return Err(SmallAvatarError::Animated),
            b"IDAT" => image_data = true,
            b"IEND" => {
                return match size {
                    Some(size) if length == 0 && end == encoded.len() && image_data => Ok(size),
                    _ => Err(SmallAvatarError::Malformed),
                };
            }
            _ => {}
        }
        offset = end;
    }
}

/// Walks a WebP's RIFF chunks: a `VP8 ` or `VP8L` image alone, or a `VP8X`
/// header first and exactly one of them after it, no animation, and the
/// RIFF size naming the whole file.
fn webp_size(encoded: &[u8]) -> Result<(u32, u32), SmallAvatarError> {
    let riff_size = le_u32(&encoded[4..8]).ok_or(SmallAvatarError::Malformed)? as usize;
    if riff_size.checked_add(8) != Some(encoded.len()) {
        return Err(SmallAvatarError::Malformed);
    }
    let mut offset = 12;
    let mut canvas = None;
    let mut image = None;
    while offset < encoded.len() {
        let header = encoded
            .get(offset..offset + 8)
            .ok_or(SmallAvatarError::Malformed)?;
        let length = le_u32(&header[4..8]).ok_or(SmallAvatarError::Malformed)? as usize;
        let data_start = offset + 8;
        let data = encoded
            .get(data_start..data_start.saturating_add(length))
            .ok_or(SmallAvatarError::Malformed)?;
        // An odd chunk is padded to an even length.
        let end = data_start + length + (length & 1);
        if end > encoded.len() {
            return Err(SmallAvatarError::Malformed);
        }
        let first = offset == 12;
        match &header[..4] {
            b"VP8X" if first => {
                if data.len() < 10 {
                    return Err(SmallAvatarError::Malformed);
                }
                if data[0] & WEBP_ANIMATION_FLAG != 0 {
                    return Err(SmallAvatarError::Animated);
                }
                canvas = Some((le_u24(&data[4..7]) + 1, le_u24(&data[7..10]) + 1));
            }
            b"VP8 " | b"VP8L" if image.is_some() => return Err(SmallAvatarError::Malformed),
            b"VP8 " if first || canvas.is_some() => image = Some(vp8_size(data)?),
            b"VP8L" if first || canvas.is_some() => image = Some(vp8l_size(data)?),
            b"ANIM" | b"ANMF" => return Err(SmallAvatarError::Animated),
            _ if first => return Err(SmallAvatarError::Malformed),
            _ => {}
        }
        offset = end;
    }
    match (canvas, image) {
        (Some(canvas), Some(_)) => Ok(canvas),
        (None, Some(image)) => Ok(image),
        _ => Err(SmallAvatarError::Malformed),
    }
}

/// A lossy `VP8 ` key frame's size: a three-byte frame tag, the start code,
/// then 14-bit width and height.
fn vp8_size(data: &[u8]) -> Result<(u32, u32), SmallAvatarError> {
    if data.len() < 10 || data[0] & 1 != 0 || data[3..6] != [0x9d, 0x01, 0x2a] {
        return Err(SmallAvatarError::Malformed);
    }
    let width = u32::from(u16::from_le_bytes([data[6], data[7]]) & 0x3fff);
    let height = u32::from(u16::from_le_bytes([data[8], data[9]]) & 0x3fff);
    Ok((width, height))
}

/// A lossless `VP8L` image's size: the signature byte, then 14-bit width and
/// height less one and a zero version.
fn vp8l_size(data: &[u8]) -> Result<(u32, u32), SmallAvatarError> {
    if data.len() < 5 || data[0] != 0x2f {
        return Err(SmallAvatarError::Malformed);
    }
    let bits = le_u32(&data[1..5]).ok_or(SmallAvatarError::Malformed)?;
    if bits >> 29 != 0 {
        return Err(SmallAvatarError::Malformed);
    }
    Ok(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
}

/// Walks a JPEG's marker segments up to its frame header, which holds the
/// size; the file must end with the end-of-image marker.
fn jpeg_size(encoded: &[u8]) -> Result<(u32, u32), SmallAvatarError> {
    if !encoded.ends_with(JPEG_END) {
        return Err(SmallAvatarError::Malformed);
    }
    let mut offset = 2;
    loop {
        if encoded.get(offset) != Some(&0xff) {
            return Err(SmallAvatarError::Malformed);
        }
        while encoded.get(offset) == Some(&0xff) {
            offset += 1;
        }
        let marker = *encoded.get(offset).ok_or(SmallAvatarError::Malformed)?;
        offset += 1;
        let length = encoded
            .get(offset..offset + 2)
            .map(|bytes| usize::from(u16::from_be_bytes([bytes[0], bytes[1]])))
            .ok_or(SmallAvatarError::Malformed)?;
        if length < 2 {
            return Err(SmallAvatarError::Malformed);
        }
        let segment = encoded
            .get(offset + 2..offset + length)
            .ok_or(SmallAvatarError::Malformed)?;
        match marker {
            // Start of frame, every coding but the table markers among them.
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                if segment.len() < 5 {
                    return Err(SmallAvatarError::Malformed);
                }
                let height = u16::from_be_bytes([segment[1], segment[2]]);
                let width = u16::from_be_bytes([segment[3], segment[4]]);
                return Ok((u32::from(width), u32::from(height)));
            }
            // A scan, a restart or a second start before any frame header.
            0xda | 0xd0..=0xd9 | 0x00 | 0x01 => return Err(SmallAvatarError::Malformed),
            _ => {}
        }
        offset += length;
    }
}

fn be_u32(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?))
}

fn le_u32(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
}

fn le_u24(bytes: &[u8]) -> u32 {
    u32::from(bytes[0]) | (u32::from(bytes[1]) << 8) | (u32::from(bytes[2]) << 16)
}

/// Why bytes are no small avatar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SmallAvatarError {
    #[error("small avatar is empty")]
    Empty,
    #[error("small avatar exceeds its byte limit")]
    TooLarge,
    #[error("small avatar is no PNG, WebP or JPEG image")]
    UnsupportedType,
    #[error("small avatar is animated")]
    Animated,
    #[error("small avatar dimensions are out of range")]
    Dimensions,
    #[error("small avatar container is malformed or truncated")]
    Malformed,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG container of `width` x `height` whose `IDAT` holds
    /// `image_bytes` bytes; CRCs are not checked, so they are zero.
    fn png(width: u32, height: u32, image_bytes: usize) -> Vec<u8> {
        let mut encoded = PNG_SIGNATURE.to_vec();
        let mut chunk = |kind: &[u8; 4], data: &[u8]| {
            encoded.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
            encoded.extend_from_slice(kind);
            encoded.extend_from_slice(data);
            encoded.extend_from_slice(&[0; 4]);
        };
        let mut header = width.to_be_bytes().to_vec();
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(b"IHDR", &header);
        chunk(b"IDAT", &vec![0x78; image_bytes]);
        chunk(b"IEND", &[]);
        encoded
    }

    /// A RIFF WebP of `chunks`.
    fn webp(chunks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut body = b"WEBP".to_vec();
        for (kind, data) in chunks {
            body.extend_from_slice(*kind);
            body.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
            body.extend_from_slice(data);
            if data.len() % 2 == 1 {
                body.push(0);
            }
        }
        let mut encoded = b"RIFF".to_vec();
        encoded.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
        encoded.extend_from_slice(&body);
        encoded
    }

    fn vp8(width: u16, height: u16) -> Vec<u8> {
        let mut data = vec![0x10, 0x02, 0x00, 0x9d, 0x01, 0x2a];
        data.extend_from_slice(&width.to_le_bytes());
        data.extend_from_slice(&height.to_le_bytes());
        data.extend_from_slice(&[0; 7]);
        data
    }

    fn vp8l(width: u32, height: u32) -> Vec<u8> {
        let bits = (width - 1) | ((height - 1) << 14);
        let mut data = vec![0x2f];
        data.extend_from_slice(&bits.to_le_bytes());
        data.extend_from_slice(&[0; 4]);
        data
    }

    fn vp8x(flags: u8, width: u32, height: u32) -> Vec<u8> {
        let mut data = vec![flags, 0, 0, 0];
        data.extend_from_slice(&(width - 1).to_le_bytes()[..3]);
        data.extend_from_slice(&(height - 1).to_le_bytes()[..3]);
        data
    }

    /// A baseline JPEG's markers around a frame header of `width` x
    /// `height`; the scan data is not read.
    fn jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut encoded = vec![0xff, 0xd8];
        encoded.extend_from_slice(&[0xff, 0xe0, 0x00, 0x04, 0x4a, 0x46]);
        encoded.extend_from_slice(&[0xff, 0xc0, 0x00, 0x0b, 0x08]);
        encoded.extend_from_slice(&height.to_be_bytes());
        encoded.extend_from_slice(&width.to_be_bytes());
        encoded.extend_from_slice(&[0x01, 0x01, 0x11, 0x00]);
        encoded.extend_from_slice(&[0xff, 0xda, 0x00, 0x02, 0x12, 0x34]);
        encoded.extend_from_slice(JPEG_END);
        encoded
    }

    fn image(media_type: SmallAvatarMediaType, width: u32, height: u32) -> SmallAvatarImage {
        SmallAvatarImage {
            media_type,
            pixel_width: width,
            pixel_height: height,
        }
    }

    #[test]
    fn still_png_webp_and_jpeg_images_are_small_avatars() {
        use SmallAvatarMediaType::{Jpeg, Png, Webp};
        let cases = [
            (png(256, 256, 40), image(Png, 256, 256)),
            (webp(&[(b"VP8 ", vp8(128, 96))]), image(Webp, 128, 96)),
            (webp(&[(b"VP8L", vp8l(64, 512))]), image(Webp, 64, 512)),
            (
                webp(&[
                    (b"VP8X", vp8x(0x10, 200, 100)),
                    (b"ALPH", vec![0; 3]),
                    (b"VP8 ", vp8(200, 100)),
                ]),
                image(Webp, 200, 100),
            ),
            (jpeg(300, 200), image(Jpeg, 300, 200)),
        ];
        for (encoded, expected) in cases {
            assert_eq!(inspect_small_avatar(&encoded), Ok(expected));
        }
        assert_eq!(SmallAvatarMediaType::Webp.mime(), "image/webp");
    }

    #[test]
    fn the_byte_limit_bounds_a_small_avatar() {
        let at_limit = png(16, 16, PROFILE_SMALL_AVATAR_BYTES - 57);
        assert_eq!(at_limit.len(), PROFILE_SMALL_AVATAR_BYTES);
        assert!(inspect_small_avatar(&at_limit).is_ok());
        let over = png(16, 16, PROFILE_SMALL_AVATAR_BYTES - 56);
        assert_eq!(inspect_small_avatar(&over), Err(SmallAvatarError::TooLarge));
        assert_eq!(inspect_small_avatar(&[]), Err(SmallAvatarError::Empty));
    }

    /// Owner 2026-10-13: a request's preview is a small avatar within its
    /// own, smaller bounds; past either it is refused.
    #[test]
    fn a_request_preview_is_bounded_to_a_thumbnail() {
        let side = FRIEND_SMALL_AVATAR_MAX_DIMENSION;
        let at_limit = png(side, side, FRIEND_SMALL_AVATAR_BYTES - 57);
        assert_eq!(at_limit.len(), FRIEND_SMALL_AVATAR_BYTES);
        assert_eq!(
            inspect_request_preview(&at_limit),
            Ok(image(SmallAvatarMediaType::Png, side, side))
        );
        let over = png(16, 16, FRIEND_SMALL_AVATAR_BYTES - 56);
        assert_eq!(
            inspect_request_preview(&over),
            Err(SmallAvatarError::TooLarge)
        );
        assert!(inspect_small_avatar(&over).is_ok());
        for encoded in [
            png(side + 1, 16, 8),
            webp(&[(b"VP8 ", vp8(16, 97))]),
            jpeg(97, 97),
        ] {
            assert_eq!(
                inspect_request_preview(&encoded),
                Err(SmallAvatarError::Dimensions)
            );
            assert!(inspect_small_avatar(&encoded).is_ok());
        }
        assert_eq!(
            inspect_request_preview(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"),
            Err(SmallAvatarError::UnsupportedType)
        );
        assert_eq!(inspect_request_preview(&[]), Err(SmallAvatarError::Empty));
    }

    #[test]
    fn other_types_are_refused() {
        for encoded in [
            b"GIF89a\x01\x00\x01\x00".to_vec(),
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(),
            b"BM\x00\x00".to_vec(),
            vec![0; 64],
        ] {
            assert_eq!(
                inspect_small_avatar(&encoded),
                Err(SmallAvatarError::UnsupportedType)
            );
        }
    }

    #[test]
    fn sizes_outside_one_to_the_maximum_are_refused() {
        let max = PROFILE_SMALL_AVATAR_MAX_DIMENSION;
        assert!(inspect_small_avatar(&png(max, max, 8)).is_ok());
        for encoded in [
            png(max + 1, 16, 8),
            png(16, max + 1, 8),
            png(0, 16, 8),
            webp(&[(b"VP8L", vp8l(max + 1, 1))]),
            jpeg(16, 0),
        ] {
            assert_eq!(
                inspect_small_avatar(&encoded),
                Err(SmallAvatarError::Dimensions)
            );
        }
    }

    #[test]
    fn animations_are_refused() {
        let mut animated_png = png(16, 16, 8);
        // An `acTL` chunk between `IHDR` and `IDAT`.
        animated_png.splice(33..33, [0, 0, 0, 0, b'a', b'c', b'T', b'L', 0, 0, 0, 0]);
        let animated_webp = webp(&[
            (b"VP8X", vp8x(WEBP_ANIMATION_FLAG, 16, 16)),
            (b"ANIM", vec![0; 6]),
        ]);
        let frames_only = webp(&[(b"VP8L", vp8l(16, 16)), (b"ANMF", vec![0; 16])]);
        for encoded in [animated_png, animated_webp, frames_only] {
            assert_eq!(
                inspect_small_avatar(&encoded),
                Err(SmallAvatarError::Animated)
            );
        }
    }

    #[test]
    fn broken_containers_are_refused() {
        let mut trailing = png(16, 16, 8);
        trailing.push(0);
        let mut truncated = png(16, 16, 8);
        truncated.truncate(truncated.len() - 3);
        let mut no_idat = png(16, 16, 8);
        no_idat.drain(33..53);
        let mut long_riff = webp(&[(b"VP8L", vp8l(16, 16))]);
        long_riff.push(0);
        let two_images = webp(&[(b"VP8L", vp8l(16, 16)), (b"VP8L", vp8l(16, 16))]);
        let no_image = webp(&[(b"VP8X", vp8x(0, 16, 16))]);
        let mut bad_start_code = vp8(16, 16);
        bad_start_code[3] = 0;
        let mut no_end = jpeg(16, 16);
        no_end.pop();
        let mut scan_first = vec![0xff, 0xd8, 0xff, 0xda, 0x00, 0x02];
        scan_first.extend_from_slice(JPEG_END);
        for encoded in [
            trailing,
            truncated,
            no_idat,
            PNG_SIGNATURE.to_vec(),
            long_riff,
            two_images,
            no_image,
            webp(&[(b"VP8 ", bad_start_code)]),
            webp(&[(b"EXIF", vec![0; 4])]),
            no_end,
            scan_first,
        ] {
            assert_eq!(
                inspect_small_avatar(&encoded),
                Err(SmallAvatarError::Malformed)
            );
        }
    }
}
