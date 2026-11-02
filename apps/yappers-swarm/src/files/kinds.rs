//! Typed attachment payloads for the bloat scenario (`--bloat`): plain text,
//! JSON and JPEG files of an exact size, generated from a seed, so the same
//! seed gives the same bytes on every machine.
//!
//! - `txt`: lines of seeded pseudo-words (Turkish letters among them), valid
//!   UTF-8, cut on a character boundary and padded with spaces to the size.
//! - `json`: one array of small records, padded with whitespace before its
//!   closing bracket: always valid JSON.
//! - `jpg`: a baseline JPEG of a seeded picture (gradient, noise, blocks),
//!   encoded by the workspace's `image` crate just under the size, then
//!   brought to it with comment (`COM`) segments after the JFIF header: a
//!   decodable image with real pixels for the app's thumbnailer.
//! - anything else: [`super::write_random`]'s random bytes.
//!
//! Text and JSON stream through a 64 KiB buffer; a JPEG is built in memory
//! (at most a 24-megapixel picture).
//!
//! A send strips a photo's metadata first (`strip_photo_metadata`), comments
//! among it, so a JPEG's padding never leaves the sender: its expected hash
//! and size are those of the stripped bytes.

use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

use hub_desktop_lib::swarm_hooks::{PhotoStrip, strip_photo_metadata};
use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};
use sha2::{Digest, Sha256};

use crate::prng::Rng;

const CHUNK: usize = 64 * 1024;
/// The largest picture a JPEG payload encodes; a larger size is padded.
const MAX_PIXELS: f64 = 24_000_000.0;
const JPEG_QUALITY: u8 = 90;
/// A COM segment: marker (2), length (2), up to 65,533 data bytes.
const COM_MAX_DATA: usize = 65_533;
const COM_HEADER: usize = 4;

const SYLLABLES: [&str; 40] = [
    "ka", "de", "mi", "so", "ru", "la", "ne", "ta", "bo", "zi", "an", "er", "is", "on", "ul", "me",
    "ri", "sa", "ko", "te", "yı", "şe", "ğa", "çö", "ül", "ış", "ğu", "öz", "çi", "şu", "pa", "lo",
    "ve", "di", "ga", "fu", "he", "ni", "jo", "ce",
];

/// What [`write_kind`] wrote, as a receiver gets it.
#[derive(Debug)]
pub struct Written {
    /// The SHA-256 (lowercase hex) and length of the bytes the app sends.
    pub sha256: String,
    pub size: u64,
    /// The written file's own SHA-256 when the send changes it (a JPEG's
    /// stripped comments), for diagnostics.
    pub source_sha256: Option<String>,
}

/// Writes `size` bytes of `kind` from `seed` to `path`. Their length is
/// `size` (a JPEG smaller than its own smallest picture is the one
/// exception); a JPEG's send then strips its padding (see the module doc).
pub fn write_kind(path: &Path, kind: &str, seed: u64, size: u64) -> std::io::Result<Written> {
    let written = |sha256, size| Written {
        sha256,
        size,
        source_sha256: None,
    };
    match kind {
        "txt" | "json" => {
            let file = File::create(path)?;
            let mut writer = BufWriter::with_capacity(CHUNK, file);
            let mut hasher = Sha256::new();
            let mut sink = |bytes: &[u8]| -> std::io::Result<()> {
                hasher.update(bytes);
                writer.write_all(bytes)
            };
            let mut rng = Rng::new(seed);
            if kind == "txt" {
                text(&mut rng, size, &mut sink)?;
            } else {
                json(&mut rng, size, &mut sink)?;
            }
            let file = writer
                .into_inner()
                .map_err(std::io::IntoInnerError::into_error)?;
            file.sync_all()?;
            Ok(written(digest_hex(hasher), size))
        }
        "jpg" | "jpg_exif" => {
            let mut bytes = jpeg(seed, size)?;
            if kind == "jpg_exif" {
                // APP1 with TIFF ImageDescription and an independent privacy canary.
                let mut exif =
                    b"Exif\0\0II*\0\x08\0\0\0\x01\0\x0e\x01\x02\0\x12\0\0\0\x1a\0\0\0\0\0\0\0"
                        .to_vec();
                exif.extend_from_slice(b"SWARM-GPS-PRIVATE\0");
                let length = u16::try_from(exif.len() + 2).map_err(std::io::Error::other)?;
                let mut segment = vec![0xff, 0xe1];
                segment.extend_from_slice(&length.to_be_bytes());
                segment.extend(exif);
                bytes.splice(2..2, segment);
            }
            let mut file = File::create(path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            Ok(match strip_photo_metadata(&bytes) {
                PhotoStrip::Stripped(clean) => Written {
                    sha256: sha256_hex(&clean),
                    size: clean.len() as u64,
                    source_sha256: Some(sha256_hex(&bytes)),
                },
                PhotoStrip::AlreadyClean | PhotoStrip::CannotStrip => {
                    written(sha256_hex(&bytes), bytes.len() as u64)
                }
            })
        }
        _ => Ok(written(super::write_random(path, seed, size)?, size)),
    }
}

/// The media type a file of `kind` names.
#[must_use]
pub fn extension(kind: &str) -> &'static str {
    match kind {
        "txt" => "txt",
        "json" => "json",
        "jpg" => "jpg",
        _ => "bin",
    }
}

fn digest_hex(hasher: Sha256) -> String {
    let bytes: Vec<u8> = hasher.finalize().into_iter().collect();
    crate::hex(&bytes)
}

fn sha256_hex(bytes: &[u8]) -> String {
    digest_hex(Sha256::new_with_prefix(bytes))
}

fn word(rng: &mut Rng, out: &mut String) {
    for _ in 0..rng.range(1, 4) {
        out.push_str(SYLLABLES[rng.index(SYLLABLES.len())]);
    }
}

fn sentence(rng: &mut Rng, out: &mut String) {
    let words = rng.range(4, 14);
    for index in 0..words {
        if index > 0 {
            out.push(' ');
        }
        if rng.chance(0.08) {
            out.push_str(&rng.range(0, 99_999).to_string());
        } else {
            word(rng, out);
        }
    }
    out.push(['.', '.', '.', '!', '?'][rng.index(5)]);
}

/// Seeded prose of exactly `size` bytes.
fn text(
    rng: &mut Rng,
    size: u64,
    sink: &mut impl FnMut(&[u8]) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut remaining = size;
    let mut buffer = String::with_capacity(CHUNK + 256);
    while remaining > 0 {
        buffer.clear();
        let want = usize::try_from(remaining.min(CHUNK as u64)).unwrap_or(CHUNK);
        while buffer.len() < want {
            for _ in 0..rng.range(1, 3) {
                sentence(rng, &mut buffer);
                buffer.push(' ');
            }
            buffer.push('\n');
        }
        if (buffer.len() as u64) <= remaining {
            sink(buffer.as_bytes())?;
            remaining -= buffer.len() as u64;
            continue;
        }
        let limit = usize::try_from(remaining).unwrap_or(usize::MAX);
        let mut cut = limit.min(buffer.len());
        while !buffer.is_char_boundary(cut) {
            cut -= 1;
        }
        sink(&buffer.as_bytes()[..cut])?;
        sink(&vec![b' '; limit - cut])?;
        remaining = 0;
    }
    Ok(())
}

fn json_record(rng: &mut Rng, id: u64, out: &mut String) {
    out.push_str("{\"id\":");
    out.push_str(&id.to_string());
    out.push_str(",\"user\":\"");
    word(rng, out);
    out.push_str("\",\"text\":\"");
    sentence(rng, out);
    out.push_str("\",\"tags\":[");
    for index in 0..rng.range(0, 4) {
        if index > 0 {
            out.push(',');
        }
        out.push('"');
        word(rng, out);
        out.push('"');
    }
    out.push_str("],\"score\":");
    out.push_str(&format!("{}.{:02}", rng.range(0, 9_999), rng.range(0, 99)));
    out.push_str(",\"ok\":");
    out.push_str(if rng.chance(0.5) { "true" } else { "false" });
    out.push('}');
}

/// One JSON array of exactly `size` bytes (`0` for one byte).
fn json(
    rng: &mut Rng,
    size: u64,
    sink: &mut impl FnMut(&[u8]) -> std::io::Result<()>,
) -> std::io::Result<()> {
    match size {
        0 => return Ok(()),
        1 => return sink(b"0"),
        _ => {}
    }
    // Between the brackets.
    let budget = size - 2;
    sink(b"[")?;
    let mut written = 0_u64;
    let mut buffer = String::with_capacity(CHUNK + 512);
    let mut record = String::with_capacity(512);
    let mut id = 0_u64;
    'fill: loop {
        buffer.clear();
        while buffer.len() < CHUNK {
            record.clear();
            if id > 0 {
                record.push_str(",\n");
            }
            json_record(rng, id, &mut record);
            if written + (buffer.len() + record.len()) as u64 > budget {
                sink(buffer.as_bytes())?;
                written += buffer.len() as u64;
                break 'fill;
            }
            buffer.push_str(&record);
            id += 1;
        }
        sink(buffer.as_bytes())?;
        written += buffer.len() as u64;
    }
    let mut gap = budget - written;
    let spaces = vec![b' '; CHUNK];
    while gap > 0 {
        let take = usize::try_from(gap.min(CHUNK as u64)).unwrap_or(CHUNK);
        sink(&spaces[..take])?;
        gap -= take as u64;
    }
    sink(b"]")
}

/// The seeded picture, `width` x `height` RGB.
fn picture(seed: u64, width: u32, height: u32) -> Vec<u8> {
    let mut rng = Rng::new(seed ^ 0x6a70_6567);
    let blocks: Vec<(u32, u32, u32, u32, [u8; 3])> = (0..rng.range(3, 12))
        .map(|_| {
            let x = u32::try_from(rng.below(u64::from(width))).unwrap_or(0);
            let y = u32::try_from(rng.below(u64::from(height))).unwrap_or(0);
            let w = u32::try_from(rng.range(1, u64::from(width / 3 + 1))).unwrap_or(1);
            let h = u32::try_from(rng.range(1, u64::from(height / 3 + 1))).unwrap_or(1);
            let color = rng.next_u64().to_le_bytes();
            (x, y, w, h, [color[0], color[1], color[2]])
        })
        .collect();
    let noise = u8::try_from(rng.range(24, 72)).unwrap_or(48);
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 3);
    for y in 0..height {
        for x in 0..width {
            let mut rgb = [
                u8::try_from(u64::from(x) * 255 / u64::from(width.max(1))).unwrap_or(0),
                u8::try_from(u64::from(y) * 255 / u64::from(height.max(1))).unwrap_or(0),
                u8::try_from((u64::from(x) + u64::from(y)) % 256).unwrap_or(0),
            ];
            for (bx, by, bw, bh, color) in &blocks {
                if x >= *bx && x < bx + bw && y >= *by && y < by + bh {
                    rgb = *color;
                }
            }
            let jitter = rng.next_u64().to_le_bytes();
            for (channel, value) in rgb.iter_mut().enumerate() {
                let offset = jitter[channel] % noise.max(1);
                *value = value.wrapping_add(offset).wrapping_sub(noise / 2);
            }
            pixels.extend_from_slice(&rgb);
        }
    }
    pixels
}

fn encode(seed: u64, width: u32, height: u32) -> std::io::Result<Vec<u8>> {
    let pixels = picture(seed, width, height);
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode(&pixels, width, height, ExtendedColorType::Rgb8)
        .map_err(std::io::Error::other)?;
    Ok(out)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn dimensions(pixels: f64) -> (u32, u32) {
    let pixels = pixels.clamp(64.0, MAX_PIXELS);
    let width = (pixels * 4.0 / 3.0).sqrt().max(8.0) as u32;
    let height = (pixels / f64::from(width)).max(8.0) as u32;
    (width, height)
}

/// A JPEG of exactly `size` bytes when the smallest picture fits (it does
/// from about 1 KB on).
#[allow(clippy::cast_precision_loss)]
fn jpeg(seed: u64, size: u64) -> std::io::Result<Vec<u8>> {
    let target = size as f64 * 0.9;
    let mut bytes_per_pixel = 1.5_f64;
    let mut encoded = Vec::new();
    for _ in 0..6 {
        let (width, height) = dimensions(target / bytes_per_pixel);
        encoded = encode(seed, width, height)?;
        let fits = encoded.len() as u64 + COM_HEADER as u64 <= size;
        let smallest = width <= 8 && height <= 8;
        let largest = f64::from(width) * f64::from(height) >= MAX_PIXELS * 0.98;
        if fits || smallest {
            break;
        }
        bytes_per_pixel = encoded.len() as f64 / (f64::from(width) * f64::from(height)) * 1.1;
        if largest {
            bytes_per_pixel *= 1.5;
        }
    }
    if (encoded.len() as u64) + COM_HEADER as u64 > size {
        return Ok(encoded);
    }
    let gap = usize::try_from(size).unwrap_or(usize::MAX) - encoded.len();
    Ok(pad(encoded, gap, seed))
}

/// `encoded` with `gap` bytes of COM segments after its JFIF header (`gap`
/// is 0 or at least [`COM_HEADER`]).
fn pad(encoded: Vec<u8>, mut gap: usize, seed: u64) -> Vec<u8> {
    if gap == 0 {
        return encoded;
    }
    let mut at = 2;
    if encoded.len() > 6 && encoded[2] == 0xff && encoded[3] == 0xe0 {
        at = 4 + usize::from(u16::from_be_bytes([encoded[4], encoded[5]]));
    }
    let mut rng = Rng::new(seed ^ 0x636f_6d6d);
    let mut out = Vec::with_capacity(encoded.len() + gap);
    out.extend_from_slice(&encoded[..at]);
    while gap > 0 {
        let mut data = (gap - COM_HEADER).min(COM_MAX_DATA);
        let rest = gap - COM_HEADER - data;
        if rest > 0 && rest < COM_HEADER {
            // Leave room for one more whole segment.
            data -= COM_HEADER - rest;
        }
        let length = u16::try_from(data + 2).unwrap_or(u16::MAX);
        out.extend_from_slice(&[0xff, 0xfe]);
        out.extend_from_slice(&length.to_be_bytes());
        out.extend((0..data).map(|_| b'a' + u8::try_from(rng.below(26)).unwrap_or(0)));
        gap -= COM_HEADER + data;
    }
    out.extend_from_slice(&encoded[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let directory =
            std::env::temp_dir().join(format!("yappers-swarm-kinds-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn text_and_json_are_exact_valid_and_seeded() {
        let directory = scratch("text");
        for size in [1_u64, 2, 3, 100, 1_024, 65_535, 65_536, 200_003] {
            for kind in ["txt", "json"] {
                let path = directory.join(format!("{size}.{kind}"));
                let written = write_kind(&path, kind, 7, size).unwrap();
                let bytes = std::fs::read(&path).unwrap();
                assert_eq!(bytes.len() as u64, size, "{kind} {size}");
                assert_eq!(written.size, size);
                assert!(std::str::from_utf8(&bytes).is_ok(), "{kind} {size}");
                if kind == "json" {
                    serde_json::from_slice::<serde_json::Value>(&bytes)
                        .unwrap_or_else(|error| panic!("json {size}: {error}"));
                }
                let again = write_kind(&path, kind, 7, size).unwrap();
                assert_eq!(again.sha256, written.sha256);
            }
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn jpegs_decode_and_hit_their_size() {
        let directory = scratch("jpeg");
        for (seed, size) in [
            (1_u64, 1_024_u64),
            (2, 5_000),
            (3, 70_000),
            (4, 300_000),
            (5, 1_500_000),
        ] {
            let path = directory.join(format!("{seed}.jpg"));
            let written = write_kind(&path, "jpg", seed, size).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(bytes.len() as u64, size, "seed {seed}");
            let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
                .unwrap_or_else(|error| panic!("seed {seed}: {error}"));
            assert!(decoded.width() >= 8 && decoded.height() >= 8);
            let again = write_kind(&path, "jpg", seed, size).unwrap();
            assert_eq!(again.sha256, written.sha256);
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn expected_hashes_are_of_the_bytes_a_send_carries() {
        let directory = scratch("sent");
        for (kind, seed, size) in [
            ("txt", 1_u64, 70_000_u64),
            ("json", 2, 70_000),
            ("jpg", 3, 5_000),
            ("jpg", 4, 300_000),
        ] {
            let path = directory.join(format!("{seed}.{kind}"));
            let written = write_kind(&path, kind, seed, size).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let sent = match strip_photo_metadata(&bytes) {
                PhotoStrip::Stripped(clean) => clean,
                PhotoStrip::AlreadyClean => bytes.clone(),
                PhotoStrip::CannotStrip => panic!("{kind} {seed}: a send refuses it"),
            };
            assert_eq!(written.sha256, sha256_hex(&sent), "{kind} {seed}");
            assert_eq!(written.size, sent.len() as u64, "{kind} {seed}");
            if kind == "jpg" {
                assert!(sent.len() < bytes.len(), "seed {seed}: the padding goes");
                assert_eq!(written.source_sha256, Some(sha256_hex(&bytes)));
                image::load_from_memory_with_format(&sent, image::ImageFormat::Jpeg)
                    .unwrap_or_else(|error| panic!("seed {seed}: {error}"));
            } else {
                assert_eq!(sent, bytes, "{kind}: sent as written");
                assert_eq!(written.source_sha256, None);
            }
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn padding_never_leaves_a_partial_segment() {
        for gap in [
            4_usize, 5, 7, 65_536, 65_537, 65_538, 65_540, 65_541, 131_074, 131_075,
        ] {
            let base = vec![0xff, 0xd8, 0xff, 0xd9];
            let out = pad(base.clone(), gap, 1);
            assert_eq!(out.len(), base.len() + gap, "gap {gap}");
            let mut at = 2;
            while out[at] == 0xff && out[at + 1] == 0xfe {
                at += 2 + usize::from(u16::from_be_bytes([out[at + 2], out[at + 3]]));
            }
            assert_eq!(&out[at..], &[0xff, 0xd9], "gap {gap}");
        }
    }
}

/// Independent received-file oracle: decode pixels and reject the seeded private metadata.
pub fn sanitized_photo(bytes: &[u8]) -> bool {
    image::load_from_memory(bytes).is_ok()
        && !bytes.windows(6).any(|w| w == b"Exif\0\0")
        && !bytes.windows(17).any(|w| w == b"SWARM-GPS-PRIVATE")
}
#[cfg(test)]
mod privacy_fixture_tests {
    use super::*;
    #[test]
    fn photo_oracle_rejects_private_metadata_and_corrupt_images() {
        assert!(!sanitized_photo(b"not an image"));
        let clean = jpeg(7, 4096).unwrap();
        assert!(sanitized_photo(&clean));
        let mut leaking = clean;
        leaking.extend_from_slice(b"Exif\0\0SWARM-GPS-PRIVATE");
        assert!(!sanitized_photo(&leaking));
    }
}
