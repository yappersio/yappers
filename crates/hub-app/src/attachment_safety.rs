//! Local inspection and bounded sinks for received attachments. This is not
//! malware detection: the operating system judges saved files.

use image::{ImageDecoder, ImageFormat, ImageReader, Limits};
use std::{
    io::{self, Cursor, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub const ATTACHMENT_SAFETY_PREFIX_BYTES: usize = 64 * 1024;
pub const ATTACHMENT_IMAGE_PREVIEW_MAX_PIXELS: u64 = 40 * 1024 * 1024;
const MAX_IMAGE_DECODE_BYTES: u64 = 160 * 1024 * 1024;

#[derive(Clone, Copy)]
struct ImagePreviewBudget {
    max_dimension: u32,
    max_pixels: u64,
    max_frames: u32,
}

const MANUAL_IMAGE_BUDGET: ImagePreviewBudget = ImagePreviewBudget {
    max_dimension: 32768,
    max_pixels: ATTACHMENT_IMAGE_PREVIEW_MAX_PIXELS,
    max_frames: 512,
};
const INLINE_IMAGE_BUDGET: ImagePreviewBudget = ImagePreviewBudget {
    max_dimension: 1024,
    max_pixels: 4 * 1024 * 1024,
    max_frames: 512,
};

pub const DANGEROUS_ATTACHMENT_EXTENSIONS: &str = "exe msi msp apk apks xapk aab ipa bat cmd ps1 psm1 psd1 vbs vbe js jse mjs cjs py pyw rb pl perl php lua wsf wsh hta sct msc scf application appref-ms appx appxbundle msix msixbundle xll jar scr com cpl dll so dylib desktop lnk url iso img app dmg pkg sh bash zsh fish ksh csh tcsh command workflow scpt applescript docm dotm xlsm xltm xlam xlsb pptm potm ppam ppsm sldm chm reg inf gadget rdp settingcontent-ms library-ms searchconnector-ms search-ms appinstaller diagcab wsc jnlp mht mhtml vhd vhdx msu theme terminal inetloc fileloc webloc mobileconfig action deb rpm";

/// Archive types a newcomer's file is held back for, besides the dangerous
/// list (which already holds the disk images).
const NEWCOMER_ARCHIVE_EXTENSIONS: &str =
    "zip rar 7z tar gz tgz bz2 tbz2 xz txz zst lz lzh lha arj ace cab cpio z";

/// File safety, newcomer rule: whether a newcomer's file is of a kind held
/// back while its author is on probation -- a dangerous or disguised name,
/// an archive, a script page or a program, by the declared name and type
/// before download and by `detected_type`, the authenticated bytes, after.
pub fn newcomer_risky_file(file_name: &str, media_type: &str, detected_type: Option<&str>) -> bool {
    let extension = extension(file_name);
    let declared = media_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    attachment_safety(b"", file_name, "").dangerous
        || NEWCOMER_ARCHIVE_EXTENSIONS
            .split_whitespace()
            .any(|candidate| candidate == extension)
        || expected_type(&extension)
            .is_some_and(|kind| matches!(kind, "archive" | "executable" | "html"))
        || mime_type(&declared).is_some_and(|kind| matches!(kind, "archive" | "html"))
        || [
            "zip",
            "compressed",
            "x-tar",
            "gzip",
            "executable",
            "msdownload",
        ]
        .iter()
        .any(|part| declared.contains(part))
        || detected_type.is_some_and(|kind| matches!(kind, "archive" | "executable" | "html"))
}

/// File safety G10: whether an archive entry named `name` can run a program
/// or is itself an archive -- a dangerous or disguised name, a program, or an
/// archive extension. Office and OpenDocument parts are not archives here.
pub(crate) fn runnable_or_archive_name(name: &str) -> bool {
    let extension = extension(name);
    attachment_safety(b"", name, "").dangerous
        || NEWCOMER_ARCHIVE_EXTENSIONS
            .split_whitespace()
            .any(|candidate| candidate == extension)
        || expected_type(&extension) == Some("executable")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentSafety {
    pub detected_type: &'static str,
    pub dangerous: bool,
    pub mismatch: bool,
    pub preview_allowed: bool,
    pub preview_limit_exceeded: bool,
    /// File safety G10: a zip-family archive lists an entry that can run a
    /// program, a nested archive or an escaping path, or could not be
    /// checked. The prefix alone never knows: the inspection that read the
    /// whole file sets it.
    pub archive_risky: bool,
}

fn extension(name: &str) -> String {
    name.trim_end_matches([' ', '.'])
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default()
}

fn expected_type(extension: &str) -> Option<&'static str> {
    Some(match extension {
        "png" | "apng" => "png",
        "jpg" | "jpeg" | "jpe" | "jfif" => "jpeg",
        "gif" => "gif",
        "webp" => "webp",
        "avif" | "heic" | "heif" | "tif" | "tiff" | "bmp" | "ico" => "unsupported-image",
        "svg" => "svg",
        "html" | "htm" | "xhtml" => "html",
        "mp3" | "wav" | "flac" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "aif" | "aiff" => "audio",
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "ogv" => "video",
        "zip" | "jar" | "docx" | "xlsx" | "pptx" | "docm" | "xlsm" | "pptm" | "odt" | "ods"
        | "odp" => "archive",
        "exe" | "dll" | "scr" | "com" | "cpl" | "lnk" => "executable",
        "txt" | "md" | "csv" | "json" | "xml" | "rs" | "py" | "js" | "ts" | "css" | "sh"
        | "ps1" | "bat" | "cmd" => "text",
        _ => return None,
    })
}

fn mime_type(media_type: &str) -> Option<&'static str> {
    let media_type = media_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    Some(match media_type.as_str() {
        "image/png" | "image/apng" => "png",
        "image/jpeg" => "jpeg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "text/html" | "application/xhtml+xml" => "html",
        "application/zip" => "archive",
        value if value.starts_with("audio/") => "audio",
        value if value.starts_with("video/") => "video",
        value
            if value.starts_with("text/")
                || matches!(
                    value,
                    "application/json" | "application/xml" | "application/javascript"
                ) =>
        {
            "text"
        }
        value if value.starts_with("image/") => "unsupported-image",
        _ => return None,
    })
}

fn type_from_prefix(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff") {
        if !bytes.len().is_multiple_of(2) {
            return "unknown";
        }
        let little = bytes.starts_with(b"\xff\xfe");
        let mut units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| {
                if little {
                    u16::from_le_bytes([pair[0], pair[1]])
                } else {
                    u16::from_be_bytes([pair[0], pair[1]])
                }
            })
            .collect();
        // A fixed prefix can end between a valid surrogate pair; a complete
        // short file with an unmatched surrogate remains malformed.
        if bytes.len() == ATTACHMENT_SAFETY_PREFIX_BYTES
            && units
                .last()
                .is_some_and(|unit| (0xd800..=0xdbff).contains(unit))
        {
            units.pop();
        }
        return String::from_utf16(&units).map_or("unknown", |text| text_type(&text));
    }
    if bytes.starts_with(b"MZ")
        || bytes.starts_with(b"\x7fELF")
        || [
            b"\xfe\xed\xfa\xce".as_slice(),
            b"\xce\xfa\xed\xfe",
            b"\xfe\xed\xfa\xcf",
            b"\xcf\xfa\xed\xfe",
            b"\xca\xfe\xba\xbe",
        ]
        .iter()
        .any(|magic| bytes.starts_with(magic))
        || bytes.starts_with(b"\x4c\0\0\0\x01\x14\x02\0")
        || bytes.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1")
    {
        return "executable";
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "png";
    }
    if bytes.starts_with(b"\xff\xd8\xff") {
        return "jpeg";
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return "gif";
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return "webp";
    }
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        return "archive";
    }
    if bytes.starts_with(b"ID3")
        || bytes.starts_with(b"fLaC")
        || bytes.starts_with(b"OggS")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE"))
        || (bytes.starts_with(b"FORM") && matches!(bytes.get(8..12), Some(b"AIFF" | b"AIFC")))
        || (bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] & 0xe0 == 0xe0)
    {
        return "audio";
    }
    if bytes.get(4..8) == Some(b"ftyp") {
        if matches!(
            bytes.get(8..12),
            Some(
                b"avif"
                    | b"avis"
                    | b"heic"
                    | b"heix"
                    | b"hevc"
                    | b"hevx"
                    | b"heim"
                    | b"heis"
                    | b"hevm"
                    | b"hevs"
                    | b"mif1"
                    | b"msf1"
            )
        ) {
            return "unknown";
        }
        return if matches!(bytes.get(8..12), Some(b"M4A " | b"M4B ")) {
            "audio"
        } else {
            "video"
        };
    }
    if bytes.starts_with(b"\x1aE\xdf\xa3")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"AVI "))
    {
        return "video";
    }
    // A captured prefix can end in a partial UTF-8 code point.
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or("")
        }
        Err(_) => return "unknown",
    };
    text_type(text)
}

fn text_type(text: &str) -> &'static str {
    if text
        .chars()
        .any(|ch| ch == '\0' || (ch.is_control() && !matches!(ch, '\r' | '\n' | '\t')))
    {
        return "unknown";
    }
    let text = text
        .trim_start_matches('\u{feff}')
        .trim_start()
        .to_ascii_lowercase();
    if text.starts_with("#!") {
        return "executable";
    }
    if text.starts_with("<!doctype html") || text.starts_with("<html") {
        return "html";
    }
    if text.starts_with("<svg") || (text.starts_with("<?xml") && text.contains("<svg")) {
        return "svg";
    }
    "text"
}

fn image_header_is_bounded(bytes: &[u8]) -> (bool, bool) {
    if let Ok(reader) = ImageReader::new(Cursor::new(bytes)).with_guessed_format() {
        let mut reader = reader;
        let mut limits = Limits::default();
        limits.max_alloc = Some(MAX_IMAGE_DECODE_BYTES);
        reader.limits(limits);
        if let Ok((width, height)) = reader.into_dimensions()
            && (u64::from(width) * u64::from(height) > ATTACHMENT_IMAGE_PREVIEW_MAX_PIXELS
                || width > 32768
                || height > 32768)
        {
            return (false, true);
        }
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_IMAGE_DECODE_BYTES);
    limits.max_image_width = Some(32768);
    limits.max_image_height = Some(32768);
    let Ok(mut reader) = ImageReader::new(Cursor::new(bytes)).with_guessed_format() else {
        return (false, false);
    };
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return (false, false);
    }
    reader.limits(limits);
    let Ok(decoder) = reader.into_decoder() else {
        return (false, false);
    };
    let (width, height) = decoder.dimensions();
    (
        width > 0
            && height > 0
            && u64::from(width) * u64::from(height) <= ATTACHMENT_IMAGE_PREVIEW_MAX_PIXELS
            && decoder.total_bytes() <= MAX_IMAGE_DECODE_BYTES,
        decoder.total_bytes() > MAX_IMAGE_DECODE_BYTES,
    )
}

fn dimensions_bounded(width: u32, height: u32, budget: ImagePreviewBudget) -> bool {
    width > 0
        && height > 0
        && width <= budget.max_dimension
        && height <= budget.max_dimension
        && u64::from(width) * u64::from(height) <= budget.max_pixels
}

fn gif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 13 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return None;
    }
    Some((
        u32::from(u16::from_le_bytes([bytes[6], bytes[7]])),
        u32::from(u16::from_le_bytes([bytes[8], bytes[9]])),
    ))
}

fn webp_dimensions(bytes: &[u8], budget: ImagePreviewBudget) -> Option<(u32, u32)> {
    if bytes.len() < 20 || !bytes.starts_with(b"RIFF") || bytes.get(8..12) != Some(b"WEBP") {
        return None;
    }
    let end = u64::from(u32::from_le_bytes(bytes[4..8].try_into().ok()?)).checked_add(8)?;
    if end < 20 {
        return None;
    }
    let mut position = 12_usize;
    let mut canvas = None;
    while position.checked_add(8)? <= bytes.len() {
        let name = &bytes[position..position + 4];
        let length =
            u32::from_le_bytes(bytes[position + 4..position + 8].try_into().ok()?) as usize;
        let start = position + 8;
        let next = start.checked_add(length)?.checked_add(length & 1)?;
        if next as u64 > end {
            return None;
        }
        let payload = bytes.get(start..start + length.min(bytes.len().saturating_sub(start)))?;
        let dimensions = match name {
            b"VP8X" => {
                // Animated WebP has frame/decode lifetime beyond the canvas;
                // keep the file card until a bounded native animation path exists.
                if length != 10
                    || payload.len() < 10
                    || payload[0] & 0xc3 != 0
                    || payload[1..4] != [0, 0, 0]
                {
                    return None;
                }
                let width = 1 + u32::from_le_bytes([payload[4], payload[5], payload[6], 0]);
                let height = 1 + u32::from_le_bytes([payload[7], payload[8], payload[9], 0]);
                if !dimensions_bounded(width, height, budget) {
                    return Some((width, height));
                }
                canvas = Some((width, height));
                None
            }
            b"VP8L" => {
                if length < 5 || payload.len() < 5 || payload[0] != 0x2f {
                    return None;
                }
                let header = u32::from_le_bytes(payload[1..5].try_into().ok()?);
                if header >> 29 != 0 {
                    return None;
                }
                Some((1 + (header & 0x3fff), 1 + ((header >> 14) & 0x3fff)))
            }
            b"VP8 " => {
                if length < 10
                    || payload.len() < 10
                    || payload[0] & 1 != 0
                    || payload[3..6] != [0x9d, 0x01, 0x2a]
                {
                    return None;
                }
                Some((
                    u32::from(u16::from_le_bytes([payload[6], payload[7]]) & 0x3fff),
                    u32::from(u16::from_le_bytes([payload[8], payload[9]]) & 0x3fff),
                ))
            }
            _ => None,
        };
        if let Some(dimensions) = dimensions {
            if canvas.is_some_and(|canvas| canvas != dimensions) {
                return None;
            }
            return Some(dimensions);
        }
        position = next;
    }
    None
}

fn gif_frames_bounded(bytes: &[u8], budget: ImagePreviewBudget) -> bool {
    let Some((width, height)) = gif_dimensions(bytes) else {
        return false;
    };
    if !dimensions_bounded(width, height, budget) {
        return false;
    }
    let mut position = 13_usize;
    if bytes[10] & 0x80 != 0 {
        position += 3 * (1 << (usize::from(bytes[10] & 7) + 1));
    }
    let mut pixels = 0_u64;
    let mut frames = 0_u32;
    let skip_blocks = |position: &mut usize| -> bool {
        loop {
            let Some(length) = bytes.get(*position).copied() else {
                return false;
            };
            *position += 1;
            if length == 0 {
                return true;
            }
            *position += usize::from(length);
            if *position > bytes.len() {
                return false;
            }
        }
    };
    loop {
        match bytes.get(position).copied() {
            Some(0x3b) => return frames > 0,
            Some(0x21) => {
                if position + 2 > bytes.len() {
                    return false;
                }
                position += 2;
                if !skip_blocks(&mut position) {
                    return false;
                }
            }
            Some(0x2c) => {
                let Some(frame) = bytes.get(position + 1..position + 10) else {
                    return false;
                };
                let number =
                    |offset| u32::from(u16::from_le_bytes([frame[offset], frame[offset + 1]]));
                let (left, top, frame_width, frame_height) =
                    (number(0), number(2), number(4), number(6));
                if frame_width == 0
                    || frame_height == 0
                    || left + frame_width > width
                    || top + frame_height > height
                {
                    return false;
                }
                pixels += u64::from(width) * u64::from(height);
                if pixels > budget.max_pixels {
                    return false;
                }
                frames += 1;
                if frames > budget.max_frames {
                    return false;
                }
                position += 10;
                if frame[8] & 0x80 != 0 {
                    position += 3 * (1 << (usize::from(frame[8] & 7) + 1));
                }
                if !matches!(bytes.get(position), Some(2..=8)) {
                    return false;
                }
                position += 1;
                if !skip_blocks(&mut position) {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

fn png_frames_bounded(bytes: &[u8]) -> bool {
    if !image_header_is_bounded(bytes).0 || bytes.len() < 33 {
        return false;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    let mut position = 8_usize;
    let mut declared_frames = None;
    let mut frames = 0_u32;
    let mut pixels = 0_u64;
    let mut image_started = false;
    while position + 12 <= bytes.len() {
        let length = u32::from_be_bytes(bytes[position..position + 4].try_into().unwrap()) as usize;
        let Some(end) = position
            .checked_add(length)
            .and_then(|end| end.checked_add(12))
        else {
            return false;
        };
        if end > bytes.len() {
            return false;
        }
        let name = &bytes[position + 4..position + 8];
        let payload = &bytes[position + 8..end - 4];
        match name {
            b"acTL" => {
                if payload.len() != 8 || declared_frames.is_some() || image_started {
                    return false;
                }
                let count = u32::from_be_bytes(payload[..4].try_into().unwrap());
                if count == 0 || count > 512 {
                    return false;
                }
                declared_frames = Some(count);
            }
            b"fcTL" => {
                if payload.len() != 26 || declared_frames.is_none() {
                    return false;
                }
                let number =
                    |offset| u32::from_be_bytes(payload[offset..offset + 4].try_into().unwrap());
                let (frame_width, frame_height, left, top) =
                    (number(4), number(8), number(12), number(16));
                if frame_width == 0
                    || frame_height == 0
                    || u64::from(left) + u64::from(frame_width) > u64::from(width)
                    || u64::from(top) + u64::from(frame_height) > u64::from(height)
                {
                    return false;
                }
                frames += 1;
                pixels += u64::from(width) * u64::from(height);
                if pixels > ATTACHMENT_IMAGE_PREVIEW_MAX_PIXELS || frames > 512 {
                    return false;
                }
            }
            b"IDAT" => {
                if !image_started && frames == 0 {
                    pixels += u64::from(width) * u64::from(height);
                }
                image_started = true;
            }
            b"IEND" => {
                return payload.is_empty()
                    && image_started
                    && pixels <= ATTACHMENT_IMAGE_PREVIEW_MAX_PIXELS
                    && declared_frames.is_none_or(|declared| declared == frames);
            }
            _ => {}
        }
        position = end;
    }
    false
}

fn webp_chunks_bounded(bytes: &[u8], budget: ImagePreviewBudget) -> bool {
    let Some((width, height)) = webp_dimensions(bytes, budget) else {
        return false;
    };
    if !dimensions_bounded(width, height, budget)
        || u64::from(u32::from_le_bytes(bytes[4..8].try_into().unwrap())) + 8 != bytes.len() as u64
    {
        return false;
    }
    let mut position = 12_usize;
    let mut images = 0_u32;
    let mut extended = false;
    while position + 8 <= bytes.len() {
        let name = &bytes[position..position + 4];
        let length =
            u32::from_le_bytes(bytes[position + 4..position + 8].try_into().unwrap()) as usize;
        let Some(end) = position
            .checked_add(8)
            .and_then(|end| end.checked_add(length))
            .and_then(|end| end.checked_add(length & 1))
        else {
            return false;
        };
        if end > bytes.len() {
            return false;
        }
        match name {
            b"VP8X" => {
                if extended || position != 12 {
                    return false;
                }
                extended = true;
            }
            b"VP8 " | b"VP8L" => {
                images += 1;
                if images > 1 {
                    return false;
                }
            }
            b"ANIM" | b"ANMF" => return false,
            _ => {}
        }
        position = end;
    }
    images == 1 && position == bytes.len()
}

/// The full viewer checks all GIF/APNG frames and WebP chunks before
/// exposing original image bytes. It uses the already authenticated buffer.
pub fn attachment_preview_image_is_bounded(bytes: &[u8]) -> bool {
    match type_from_prefix(bytes) {
        "gif" => gif_frames_bounded(bytes, MANUAL_IMAGE_BUDGET),
        "webp" => webp_chunks_bounded(bytes, MANUAL_IMAGE_BUDGET),
        "png" => png_frames_bounded(bytes),
        "jpeg" => image_header_is_bounded(bytes).0,
        _ => false,
    }
}

/// Original GIF/static WebP bytes may reach automatic image decoding only
/// after the full framing and tighter composed-pixel budget pass. PNG/JPEG
/// keep the existing re-encoded thumbnail path.
pub fn attachment_inline_image_is_bounded(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > crate::ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES {
        return false;
    }
    match type_from_prefix(bytes) {
        "gif" => gif_frames_bounded(bytes, INLINE_IMAGE_BUDGET),
        "webp" => webp_chunks_bounded(bytes, INLINE_IMAGE_BUDGET),
        _ => false,
    }
}

/// Only the prefix is needed for type sniffing and bounded native image headers.
/// Unknown image codecs fail closed rather than trusting a browser to allocate.
pub fn attachment_safety(prefix: &[u8], file_name: &str, media_type: &str) -> AttachmentSafety {
    let detected_type = type_from_prefix(prefix);
    let extension = extension(file_name);
    let disguised_name = file_name.chars().any(|ch| ch.is_control() || matches!(ch, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'));
    let dangerous = detected_type == "executable"
        || detected_type == "html"
        || disguised_name
        || DANGEROUS_ATTACHMENT_EXTENSIONS
            .split_whitespace()
            .any(|candidate| candidate == extension);
    let shared_av_container = prefix.starts_with(b"OggS")
        || prefix.starts_with(b"\x1aE\xdf\xa3")
        || prefix.get(4..8) == Some(b"ftyp");
    let equivalent = |expected: &str| {
        expected == detected_type
            || (expected == "unsupported-image" && detected_type == "unknown")
            || (expected == "text" && matches!(detected_type, "html" | "svg"))
            || (shared_av_container
                && matches!(detected_type, "audio" | "video")
                && matches!(expected, "audio" | "video"))
    };
    let mismatch = expected_type(&extension).is_some_and(|expected| !equivalent(expected))
        || mime_type(media_type).is_some_and(|expected| !equivalent(expected));
    let (image_allowed, preview_limit_exceeded) = match detected_type {
        "png" | "jpeg" => image_header_is_bounded(prefix),
        "gif" | "webp" => {
            let dimensions = if detected_type == "gif" {
                gif_dimensions(prefix)
            } else {
                webp_dimensions(prefix, MANUAL_IMAGE_BUDGET)
            };
            (
                dimensions.is_some_and(|(width, height)| {
                    dimensions_bounded(width, height, MANUAL_IMAGE_BUDGET)
                }),
                dimensions.is_some_and(|(width, height)| {
                    u64::from(width) * u64::from(height) > ATTACHMENT_IMAGE_PREVIEW_MAX_PIXELS
                }),
            )
        }
        _ => (false, false),
    };
    let preview_allowed = detected_type != "executable"
        && !mismatch
        && match detected_type {
            "png" | "jpeg" | "gif" | "webp" => image_allowed,
            "audio" | "video" | "text" | "html" | "svg" => true,
            _ => false,
        };
    AttachmentSafety {
        detected_type,
        dangerous,
        mismatch,
        preview_allowed,
        preview_limit_exceeded,
        archive_risky: false,
    }
}

/// Keeps a fixed prefix, but authenticates the rest without retaining it --
/// except, for a zip-family archive, its last
/// [`crate::archive_scan::ARCHIVE_SCAN_TAIL_BYTES`], where its entry names
/// are (G10).
pub(crate) struct AttachmentPrefixSink {
    pub(crate) bytes: Vec<u8>,
    cancelled: Arc<AtomicBool>,
    file_bytes: u64,
    /// `None` until the prefix shows whether this is an archive, then
    /// `Some(None)` for anything else.
    archive_tail: Option<Option<Vec<u8>>>,
}

impl AttachmentPrefixSink {
    pub(crate) fn new(cancelled: Arc<AtomicBool>) -> Self {
        Self {
            bytes: Vec::with_capacity(ATTACHMENT_SAFETY_PREFIX_BYTES),
            cancelled,
            file_bytes: 0,
            archive_tail: None,
        }
    }

    /// Whether the authenticated file is a zip-family archive listing risky
    /// entries (or one that could not be checked). Call after the whole file
    /// was written.
    pub(crate) fn archive_risky(&self) -> bool {
        match &self.archive_tail {
            Some(Some(tail)) => {
                crate::archive_scan::archive_tail_has_risky_entries(tail, self.file_bytes)
            }
            _ => false,
        }
    }
}

impl Write for AttachmentPrefixSink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "attachment inspection cancelled",
            ));
        }
        let held = bytes
            .len()
            .min(ATTACHMENT_SAFETY_PREFIX_BYTES - self.bytes.len());
        self.bytes.extend_from_slice(&bytes[..held]);
        self.file_bytes += bytes.len() as u64;
        const TAIL: usize = crate::archive_scan::ARCHIVE_SCAN_TAIL_BYTES;
        match &mut self.archive_tail {
            None if self.bytes.len() >= 4 => {
                self.archive_tail =
                    Some(crate::archive_scan::is_zip_family(&self.bytes).then(|| {
                        let mut tail = self.bytes.clone();
                        tail.extend_from_slice(&bytes[held..]);
                        tail
                    }));
            }
            Some(Some(tail)) => tail.extend_from_slice(bytes),
            _ => {}
        }
        if let Some(Some(tail)) = &mut self.archive_tail
            && tail.len() > 2 * TAIL
        {
            tail.drain(..tail.len() - TAIL);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub type AttachmentExportProtection = Box<dyn FnOnce(&Path, &Path) -> io::Result<()> + Send>;

pub(crate) fn publish_attachment(
    staging: tempfile::NamedTempFile,
    destination: &Path,
    protect: AttachmentExportProtection,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    staging.as_file().sync_all()?;
    if cancelled.load(Ordering::Acquire) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "attachment export cancelled",
        ));
    }
    protect(staging.path(), destination)?;
    // OS policy/antivirus may block for a while. A cancelled content operation
    // must never publish its plaintext when that call eventually returns.
    if cancelled.load(Ordering::Acquire) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "attachment export cancelled",
        ));
    }
    staging
        .persist_noclobber(destination)
        .map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageEncoder;

    #[test]
    fn newcomer_rule_holds_dangerous_names_archives_and_risky_detected_bytes() {
        for (name, media_type) in [
            ("setup.exe", "application/octet-stream"),
            ("photo.jpg.scr", "image/jpeg"),
            ("photo\u{202e}gpj.exe", "image/jpeg"),
            ("bundle.zip", "application/octet-stream"),
            ("bundle.7z", "application/octet-stream"),
            ("files.tar.gz", "application/gzip"),
            ("disk.iso", "application/octet-stream"),
            ("page.html", "text/html"),
            ("report.docm", "application/octet-stream"),
            ("archive", "application/zip"),
            ("archive", "application/x-7z-compressed"),
        ] {
            assert!(newcomer_risky_file(name, media_type, None), "{name}");
        }
        for (name, media_type) in [
            ("photo.jpg", "image/jpeg"),
            ("notes.txt", "text/plain"),
            ("song.mp3", "audio/mpeg"),
            ("report.pdf", "application/pdf"),
        ] {
            assert!(!newcomer_risky_file(name, media_type, None), "{name}");
            assert!(
                !newcomer_risky_file(name, media_type, Some("text")),
                "{name}"
            );
            // A harmless name over a program's or an archive's bytes is held once downloaded.
            for detected in ["executable", "archive", "html"] {
                assert!(
                    newcomer_risky_file(name, media_type, Some(detected)),
                    "{name} {detected}"
                );
            }
        }
    }

    #[test]
    fn disguised_executables_and_macro_names_are_never_previewed() {
        for prefix in [b"MZ\0\0".as_slice(), b"\x7fELF", b"#! /bin/sh\n"] {
            let safety = attachment_safety(prefix, "photo.png", "image/png");
            assert!(safety.dangerous && safety.mismatch && !safety.preview_allowed);
        }
        for suffix in DANGEROUS_ATTACHMENT_EXTENSIONS.split_whitespace() {
            assert!(
                attachment_safety(
                    b"ordinary text",
                    &format!("photo.jpg.{suffix}"),
                    "text/plain"
                )
                .dangerous
            );
        }
        assert!(
            !attachment_safety(b"PK\x03\x04", "document.docx", "application/octet-stream")
                .dangerous
        );
        for name in [
            "photo.png.exe.",
            "photo.png.exe.  ",
            "photo.png.EXE ",
            "photo\u{202e}gnp.exe",
            "photo.exe\u{200b}",
        ] {
            assert!(
                attachment_safety(b"ordinary text", name, "text/plain").dangerous,
                "{name}"
            );
        }
    }

    #[test]
    fn real_type_and_native_image_bounds_guard_full_previews() {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[42; 24], 3, 2, image::ExtendedColorType::Rgba8)
            .unwrap();
        assert!(attachment_safety(&png, "photo.png", "image/png").preview_allowed);
        assert!(attachment_safety(&png, "photo.jpg", "image/jpeg").mismatch);
        assert!(!attachment_safety(b"\x89PNG\r\n\x1a\n", "photo.png", "image/png").preview_allowed);
        assert!(!attachment_safety(b"not an image", "photo.png", "image/png").preview_allowed);
        // A valid enormous IHDR/CRC: reject before a browser receives the image.
        png[16..20].copy_from_slice(&10000_u32.to_be_bytes());
        png[20..24].copy_from_slice(&10000_u32.to_be_bytes());
        let mut crc = !0_u32;
        for byte in &png[12..29] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320 & 0_u32.wrapping_sub(crc & 1));
            }
        }
        png[29..33].copy_from_slice(&(!crc).to_be_bytes());
        assert!(!attachment_safety(&png, "photo.png", "image/png").preview_allowed);
        assert!(attachment_safety(&png, "photo.png", "image/png").preview_limit_exceeded);
        assert_eq!(
            attachment_safety(
                b"<!doctype html><script>bad()</script>",
                "index.html",
                "text/html"
            )
            .detected_type,
            "html"
        );
        assert_eq!(
            attachment_safety(b"<svg onload='bad()'/>", "icon.svg", "image/svg+xml").detected_type,
            "svg"
        );
        assert!(
            !attachment_safety(b"\0binary", "file.bin", "application/octet-stream").preview_allowed
        );
    }

    #[test]
    fn prefix_sink_is_bounded_and_observes_cancellation() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut sink = AttachmentPrefixSink::new(Arc::clone(&cancelled));
        for _ in 0..100 {
            sink.write_all(&[13; 8192]).unwrap();
        }
        assert_eq!(sink.bytes.len(), ATTACHMENT_SAFETY_PREFIX_BYTES);
        cancelled.store(true, Ordering::Release);
        assert_eq!(
            sink.write(&[1]).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
    }

    #[test]
    fn prefix_sink_keeps_only_an_archives_tail_and_finds_its_risky_entries() {
        let filler = vec![9_u8; 3 * 1024 * 1024];
        let risky = crate::archive_scan::tests::zip(&[("big.bin", &filler), ("run.exe", b"MZ")]);
        let clean = crate::archive_scan::tests::zip(&[("big.bin", &filler), ("a.txt", b"a")]);
        for (file, expected) in [(&risky, true), (&clean, false)] {
            let mut sink = AttachmentPrefixSink::new(Arc::new(AtomicBool::new(false)));
            // Odd chunk sizes, the first shorter than a signature.
            sink.write_all(&file[..3]).unwrap();
            for chunk in file[3..].chunks(70_001) {
                sink.write_all(chunk).unwrap();
            }
            assert_eq!(sink.archive_risky(), expected);
            assert_eq!(sink.bytes.len(), ATTACHMENT_SAFETY_PREFIX_BYTES);
            let Some(Some(tail)) = &sink.archive_tail else {
                panic!("an archive keeps its tail")
            };
            assert!(tail.len() <= 2 * crate::archive_scan::ARCHIVE_SCAN_TAIL_BYTES);
        }
        let mut text = AttachmentPrefixSink::new(Arc::new(AtomicBool::new(false)));
        text.write_all(&filler).unwrap();
        assert!(!text.archive_risky());
        assert!(matches!(text.archive_tail, Some(None)));
    }

    #[test]
    fn bom_utf16_text_is_safe_but_malformed_or_executable_names_still_warn() {
        for little in [true, false] {
            let mut bytes = if little {
                vec![0xff, 0xfe]
            } else {
                vec![0xfe, 0xff]
            };
            for unit in "safe Unicode text\n\u{00e7}\u{1f642}".encode_utf16() {
                bytes.extend_from_slice(&if little {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
            let safety = attachment_safety(&bytes, "notes.txt", "text/plain");
            assert_eq!(safety.detected_type, "text");
            assert!(safety.preview_allowed && !safety.mismatch);
            assert!(attachment_safety(&bytes, "notes.ps1", "text/plain").dangerous);
            bytes.push(0);
            assert!(!attachment_safety(&bytes, "notes.txt", "text/plain").preview_allowed);
        }
    }

    #[test]
    fn gif_and_webp_headers_reject_giant_corrupt_or_unbounded_animation_previews() {
        let gif = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b";
        assert!(attachment_safety(gif, "pixel.gif", "image/gif").preview_allowed);
        assert!(attachment_preview_image_is_bounded(gif));
        let mut oversized = gif.to_vec();
        oversized[6..10].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);
        assert!(attachment_safety(&oversized, "pixel.gif", "image/gif").preview_limit_exceeded);
        let mut oversized_frame = gif.to_vec();
        oversized_frame[24..28].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);
        assert!(!attachment_preview_image_is_bounded(&oversized_frame));
        assert!(!attachment_preview_image_is_bounded(&gif[..gif.len() - 1]));
        let webp = |width: u32, height: u32| {
            let mut payload = vec![0x2f];
            payload.extend_from_slice(&((width - 1) | ((height - 1) << 14)).to_le_bytes());
            let mut bytes = b"RIFF".to_vec();
            bytes.extend_from_slice(&18_u32.to_le_bytes());
            bytes.extend_from_slice(b"WEBPVP8L");
            bytes.extend_from_slice(&5_u32.to_le_bytes());
            bytes.extend_from_slice(&payload);
            bytes.push(0);
            bytes
        };
        let valid_header = webp(2, 3);
        assert_eq!(
            webp_dimensions(&valid_header, MANUAL_IMAGE_BUDGET),
            Some((2, 3))
        );
        assert!(attachment_safety(&valid_header, "pixel.webp", "image/webp").preview_allowed);
        assert!(attachment_preview_image_is_bounded(&valid_header));
        assert!(
            attachment_safety(&webp(10000, 10000), "large.webp", "image/webp")
                .preview_limit_exceeded
        );
        let mut corrupt = valid_header.clone();
        corrupt[20] = 0;
        assert!(!attachment_safety(&corrupt, "bad.webp", "image/webp").preview_allowed);
        assert!(!attachment_preview_image_is_bounded(
            &valid_header[..valid_header.len() - 1]
        ));
        let mut animated = b"RIFF".to_vec();
        animated.extend_from_slice(&22_u32.to_le_bytes());
        animated.extend_from_slice(b"WEBPVP8X");
        animated.extend_from_slice(&10_u32.to_le_bytes());
        animated.extend_from_slice(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert!(!attachment_safety(&animated, "animated.webp", "image/webp").preview_allowed);
    }

    #[test]
    fn protection_failure_drops_staging_and_keeps_existing_destination() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("received.txt");
        std::fs::write(&destination, b"existing").unwrap();
        let mut staged = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
        staged.write_all(b"received").unwrap();
        let staged_path = staged.path().to_path_buf();
        let result = publish_attachment(
            staged,
            &destination,
            Box::new(|path, intended| {
                assert_eq!(std::fs::read(path).unwrap(), b"received");
                assert_eq!(intended.file_name().unwrap(), "received.txt");
                Err(io::Error::other("protection refused"))
            }),
            &AtomicBool::new(false),
        );
        assert!(result.is_err());
        assert!(!staged_path.exists());
        assert_eq!(std::fs::read(destination).unwrap(), b"existing");
    }

    #[test]
    fn cancellation_during_protection_prevents_publication_and_keeps_old_file() {
        for exists in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let destination = directory.path().join("received.txt");
            if exists {
                std::fs::write(&destination, b"existing").unwrap();
            }
            let mut staging = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
            staging.write_all(b"received").unwrap();
            let staging_path = staging.path().to_path_buf();
            let cancelled = Arc::new(AtomicBool::new(false));
            let from_hook = Arc::clone(&cancelled);
            let result = publish_attachment(
                staging,
                &destination,
                Box::new(move |staged, _| {
                    assert_eq!(std::fs::read(staged).unwrap(), b"received");
                    from_hook.store(true, Ordering::Release);
                    Ok(())
                }),
                &cancelled,
            );
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
            assert!(!staging_path.exists());
            if exists {
                assert_eq!(std::fs::read(destination).unwrap(), b"existing");
            } else {
                assert!(!destination.exists());
            }
        }
    }

    #[test]
    fn shared_audio_video_containers_do_not_create_unproved_mismatch_warnings() {
        for (bytes, name, media_type) in [
            (b"OggS\0container".as_slice(), "clip.ogv", "video/ogg"),
            (
                b"\x1aE\xdf\xa3container".as_slice(),
                "sound.weba",
                "audio/webm",
            ),
            (b"\0\0\0\x18ftypisom".as_slice(), "sound.m4a", "audio/mp4"),
        ] {
            let safety = attachment_safety(bytes, name, media_type);
            assert!(!safety.mismatch && safety.preview_allowed, "{name}");
        }
        assert!(attachment_safety(b"OggS\0container", "photo.png", "image/png").mismatch);
    }

    #[test]
    fn arabic_bidi_mark_removed_by_export_basename_still_warns_as_dangerous() {
        for name in [
            "photo.e\u{061c}xe",
            "photo.exe\u{061c}",
            "photo\u{061c}.exe",
        ] {
            assert!(attachment_safety(b"ordinary text", name, "text/plain").dangerous);
        }
    }

    #[test]
    fn unsupported_heic_and_avif_photos_fall_back_without_unproved_mismatch_warnings() {
        for brand in [
            b"avif", b"avis", b"heic", b"heix", b"hevc", b"hevx", b"heim", b"heis", b"hevm",
            b"hevs", b"mif1", b"msf1",
        ] {
            let mut bytes = b"\0\0\0\x18ftyp".to_vec();
            bytes.extend_from_slice(brand);
            bytes.extend_from_slice(&[0; 4]);
            bytes.extend_from_slice(brand);
            bytes.extend_from_slice(b"mif1");
            let avif = matches!(brand, b"avif" | b"avis");
            let (name, media_type) = if avif {
                ("photo.avif", "image/avif")
            } else {
                ("photo.heic", "image/heic")
            };
            let safety = attachment_safety(&bytes, name, media_type);
            assert_eq!(safety.detected_type, "unknown");
            assert!(!safety.dangerous && !safety.mismatch && !safety.preview_allowed);
            assert!(attachment_safety(&bytes, "photo.png", "image/png").mismatch);
        }
        assert!(!attachment_safety(b"\0unsupported codec", "photo.tiff", "image/tiff").mismatch);
        assert!(attachment_safety(b"MZ\0\0", "photo.heic", "image/heic").mismatch);
    }

    #[test]
    fn full_webp_refuses_later_duplicate_bitstreams_and_hidden_animation() {
        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&18_u32.to_le_bytes());
        webp.extend_from_slice(b"WEBPVP8L\x05\0\0\0\x2f\0\0\0\0\0");
        assert!(attachment_preview_image_is_bounded(&webp));
        for chunk in [
            b"VP8L\x05\0\0\0\x2f\xff\xff\xff\x0f\0".as_slice(),
            b"ANMF\0\0\0\0".as_slice(),
            b"ANIM\0\0\0\0".as_slice(),
            b"VP8X\x0a\0\0\0\0\0\0\0\0\0\0\0\0\0".as_slice(),
        ] {
            let mut hidden = webp.clone();
            hidden.extend_from_slice(chunk);
            let length = (hidden.len() - 8) as u32;
            hidden[4..8].copy_from_slice(&length.to_le_bytes());
            assert!(!attachment_preview_image_is_bounded(&hidden));
        }
    }

    fn png_chunk(name: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut chunk = (payload.len() as u32).to_be_bytes().to_vec();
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

    fn apng(width: u32, height: u32, frame_count: u32) -> Vec<u8> {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                &vec![0; (width * height) as usize],
                width,
                height,
                image::ExtendedColorType::L8,
            )
            .unwrap();
        let mut compressed = Vec::new();
        let mut position = 33;
        while position + 12 <= png.len() {
            let length =
                u32::from_be_bytes(png[position..position + 4].try_into().unwrap()) as usize;
            if &png[position + 4..position + 8] == b"IDAT" {
                compressed.extend_from_slice(&png[position + 8..position + 8 + length]);
            }
            position += length + 12;
        }
        let mut bytes = png[..33].to_vec();
        let mut animation = frame_count.to_be_bytes().to_vec();
        animation.extend_from_slice(&0_u32.to_be_bytes());
        bytes.extend(png_chunk(b"acTL", &animation));
        let mut sequence = 0_u32;
        for frame in 0..frame_count {
            let mut control = sequence.to_be_bytes().to_vec();
            sequence += 1;
            control.extend_from_slice(&width.to_be_bytes());
            control.extend_from_slice(&height.to_be_bytes());
            control.extend_from_slice(&[0; 14]);
            bytes.extend(png_chunk(b"fcTL", &control));
            if frame == 0 {
                bytes.extend(png_chunk(b"IDAT", &compressed));
            } else {
                let mut data = sequence.to_be_bytes().to_vec();
                sequence += 1;
                data.extend_from_slice(&compressed);
                bytes.extend(png_chunk(b"fdAT", &data));
            }
        }
        bytes.extend(png_chunk(b"IEND", &[]));
        bytes
    }

    #[test]
    fn apng_full_preview_bounds_later_frames_and_aggregate_decoded_pixels() {
        let valid = apng(2, 1, 2);
        assert!(attachment_preview_image_is_bounded(&valid));
        let mut hidden = valid.clone();
        let offset = hidden
            .windows(4)
            .enumerate()
            .filter(|(_, name)| *name == b"fcTL")
            .nth(1)
            .unwrap()
            .0;
        let mut control = hidden[offset + 4..offset + 30].to_vec();
        control[4..8].copy_from_slice(&65000_u32.to_be_bytes());
        hidden.splice(offset - 4..offset + 34, png_chunk(b"fcTL", &control));
        assert!(!attachment_preview_image_is_bounded(&hidden));
        assert!(attachment_preview_image_is_bounded(&apng(4000, 4000, 2)));
        assert!(!attachment_preview_image_is_bounded(&apng(4000, 4000, 3)));
    }

    #[test]
    fn animation_budget_counts_full_canvas_for_tiny_delta_frames() {
        let gif = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b";
        let mut large_canvas = gif[..19].to_vec();
        large_canvas[6..8].copy_from_slice(&4000_u16.to_le_bytes());
        large_canvas[8..10].copy_from_slice(&4000_u16.to_le_bytes());
        for _ in 0..2 {
            large_canvas.extend_from_slice(&gif[19..gif.len() - 1]);
        }
        large_canvas.push(0x3b);
        assert!(attachment_preview_image_is_bounded(&large_canvas));
        large_canvas.pop();
        large_canvas.extend_from_slice(&gif[19..]);
        assert!(
            !attachment_preview_image_is_bounded(&large_canvas),
            "three1px delta frames still compose three16MP canvases"
        );
    }

    fn inline_gif(canvas: u16, frames: usize) -> Vec<u8> {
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

    #[test]
    fn inline_gif_budget_preserves_animation_and_keeps_the_larger_manual_budget() {
        assert!(attachment_inline_image_is_bounded(&inline_gif(1, 2)));
        assert!(attachment_inline_image_is_bounded(&inline_gif(512, 16)));
        let above_inline = inline_gif(512, 17);
        assert!(!attachment_inline_image_is_bounded(&above_inline));
        assert!(attachment_preview_image_is_bounded(&above_inline));
        assert!(!attachment_inline_image_is_bounded(&inline_gif(1025, 1)));
        assert!(attachment_preview_image_is_bounded(&inline_gif(1025, 1)));
        assert!(attachment_inline_image_is_bounded(&inline_gif(1, 512)));
        assert!(!attachment_inline_image_is_bounded(&inline_gif(1, 513)));
        assert!(!attachment_inline_image_is_bounded(&inline_gif(1, 2)[..28]));
        let mut hidden_frame = inline_gif(1, 2);
        hidden_frame[24..28].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);
        assert!(!attachment_inline_image_is_bounded(&hidden_frame));
    }

    #[test]
    fn inline_static_webp_and_encoded_size_are_checked_before_browser_decode() {
        // A real 1x1 lossless image generated with the already installed Pillow,
        // not just a header. No Rust codec feature or dependency was added.
        let webp = data_encoding::BASE64
            .decode(b"UklGRh4AAABXRUJQVlA4TBEAAAAvAAAAAAdQoIIUsP+BiOh/AAA=")
            .unwrap();
        assert!(attachment_inline_image_is_bounded(&webp));
        let mut oversized = webp.clone();
        oversized[21..25].copy_from_slice(&1024_u32.to_le_bytes());
        assert!(!attachment_inline_image_is_bounded(&oversized));
        assert!(attachment_preview_image_is_bounded(&oversized));
        let mut hidden_animation = webp.clone();
        hidden_animation.extend_from_slice(b"ANMF\0\0\0\0");
        let size = (hidden_animation.len() - 8) as u32;
        hidden_animation[4..8].copy_from_slice(&size.to_le_bytes());
        assert!(!attachment_inline_image_is_bounded(&hidden_animation));
        assert!(!attachment_inline_image_is_bounded(&webp[..webp.len() - 1]));
        assert!(!attachment_inline_image_is_bounded(&vec![
            0;
            crate::ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES
                + 1
        ]));
        assert!(!attachment_inline_image_is_bounded(b"not an image"));
        assert!(!attachment_inline_image_is_bounded(include_bytes!(
            "../../../apps/desktop/src-tauri/icons/icon.png"
        )));
    }
}
