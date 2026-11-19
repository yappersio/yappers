//! Strips a document's or an audio file's metadata before it is sent, the
//! same default the photos and videos already get (`photo_metadata.rs`):
//! a PDF loses its Info dictionary and document XMP, an OOXML or ODF package
//! its author, company and editing history, and an MP3, FLAC, Ogg or M4A its
//! tags. The content stays as it was: pixels, page streams, package parts and
//! audio packets are copied, not re-encoded.
//!
//! A file whose metadata cannot be read safely is [`AttachmentStrip::CannotStrip`]:
//! the sender decides whether it goes as it is. A format with no metadata
//! model of its own is left alone and never asks.

use std::path::Path;

use crate::photo_metadata::{PhotoStrip, is_photo, strip_photo_metadata};

#[path = "attachment_metadata_audio.rs"]
mod audio;
#[path = "attachment_metadata_zip.rs"]
mod package;
#[path = "attachment_metadata_pdf.rs"]
mod pdf;

/// What [`strip_attachment_metadata`] made of a file.
#[derive(Debug, PartialEq, Eq)]
pub enum AttachmentStrip {
    /// The file without its metadata.
    Stripped(Vec<u8>),
    /// No metadata this module knows how to remove: the file goes as it is.
    AlreadyClean,
    /// A document or audio file whose metadata could not be removed: the
    /// sender decides whether it goes as it is.
    CannotStrip,
}

/// The lower-case extension of `file_name`, if it has one.
fn extension(file_name: &str) -> Option<String> {
    Path::new(file_name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
}

/// Whether the extension names a format whose metadata this module removes.
fn named_format(extension: Option<&str>) -> bool {
    extension.is_some_and(|extension| {
        pdf::is_pdf_name(extension)
            || package::is_ooxml_name(extension)
            || package::is_odf_name(extension)
            || audio::is_audio_name(extension)
    })
}

/// Whether `bytes` or `file_name` says this file may carry metadata this
/// module can remove. A leading `head` (a few bytes) is enough for every
/// format here; a name is used only to refuse a document or audio file whose
/// header is damaged.
pub fn may_carry_metadata(head: &[u8], file_name: &str) -> bool {
    is_photo(head)
        || pdf::is_pdf(head)
        || audio::is_audio(head)
        || named_format(extension(file_name).as_deref())
}

/// `bytes` without its metadata (see [`AttachmentStrip`]). Blocking: call it
/// off the async executor.
pub fn strip_attachment_metadata(bytes: &[u8]) -> AttachmentStrip {
    strip_named_attachment_metadata(bytes, "")
}

/// `bytes` without its metadata, using `file_name` to recognize a document
/// or audio file whose header is damaged: such a file is `CannotStrip`
/// rather than silently sent with whatever metadata it still carries.
pub fn strip_named_attachment_metadata(bytes: &[u8], file_name: &str) -> AttachmentStrip {
    let extension = extension(file_name);
    let extension = extension.as_deref();
    if is_photo(bytes) {
        return photo_strip(strip_photo_metadata(bytes));
    }
    if pdf::is_pdf(bytes) {
        return walked(pdf::strip_pdf(bytes));
    }
    if package::is_zip(bytes) {
        return match package::strip_package(bytes, extension) {
            Some(result) => walked(Some(result)),
            // A zip header with no readable central directory: only a name
            // that promises a document makes it a failed strip.
            None if package::is_document_name(extension) => AttachmentStrip::CannotStrip,
            None => AttachmentStrip::AlreadyClean,
        };
    }
    if audio::is_audio(bytes) {
        return walked(audio::strip_audio(bytes));
    }
    // A damaged document or audio file has no recognizable header; the name
    // still says its metadata cannot be removed.
    if named_format(extension) {
        return AttachmentStrip::CannotStrip;
    }
    AttachmentStrip::AlreadyClean
}

/// Maps the photo and video walk's answer.
fn photo_strip(strip: PhotoStrip) -> AttachmentStrip {
    match strip {
        PhotoStrip::Stripped(clean) => AttachmentStrip::Stripped(clean),
        PhotoStrip::AlreadyClean => AttachmentStrip::AlreadyClean,
        PhotoStrip::CannotStrip => AttachmentStrip::CannotStrip,
    }
}

/// `None` when the walk cannot read the file; `Some(None)` when it found
/// nothing to remove.
fn walked(walk: Option<Option<Vec<u8>>>) -> AttachmentStrip {
    match walk {
        Some(Some(clean)) => AttachmentStrip::Stripped(clean),
        Some(None) => AttachmentStrip::AlreadyClean,
        None => AttachmentStrip::CannotStrip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_m4a_audio_file_loses_its_tags_and_keeps_its_sound() {
        let source = m4a();
        assert!(holds(&source, b"SWARM-AUDIO-AUTHOR"));
        let clean = match strip_named_attachment_metadata(&source, "voice memo.m4a") {
            AttachmentStrip::Stripped(clean) => clean,
            other => panic!("not stripped: {other:?}"),
        };
        assert!(!holds(&clean, b"SWARM-AUDIO-AUTHOR"));
        assert!(!holds(&clean, b"\xa9nam"));
        assert!(holds(&clean, b"the audio frames stay"));
    }

    #[test]
    fn documents_and_audio_with_a_broken_header_are_refused_by_name() {
        for name in [
            "report.pdf",
            "letter.docx",
            "sheet.xlsx",
            "slides.pptx",
            "notes.odt",
            "song.mp3",
            "album.flac",
            "voice.ogg",
            "voice.m4a",
        ] {
            assert_eq!(
                strip_named_attachment_metadata(b"not that format", name),
                AttachmentStrip::CannotStrip,
                "{name}"
            );
            assert!(may_carry_metadata(b"not that format", name), "{name}");
        }
        for name in ["notes.txt", "archive.zip", "photo.unknown", ""] {
            assert_eq!(
                strip_named_attachment_metadata(b"plain text", name),
                AttachmentStrip::AlreadyClean,
                "{name}"
            );
            assert!(!may_carry_metadata(b"plain text", name), "{name}");
        }
    }

    #[test]
    fn a_plain_zip_and_unknown_bytes_go_as_they_are() {
        let mut bytes = Vec::new();
        {
            use std::io::Write as _;
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut bytes));
            zip.start_file("notes.txt", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"plain").unwrap();
            zip.finish().unwrap();
        }
        assert_eq!(
            strip_named_attachment_metadata(&bytes, "archive.zip"),
            AttachmentStrip::AlreadyClean
        );
        assert!(!may_carry_metadata(b"PK\x03\x04", "archive.zip"));
        assert_eq!(
            strip_named_attachment_metadata(&bytes, "unknown"),
            AttachmentStrip::AlreadyClean
        );
    }

    fn bmff_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(body.len() + 8)
            .unwrap()
            .to_be_bytes()
            .to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    fn timed(extra: usize) -> Vec<u8> {
        let mut body = vec![0, 0, 0, 0];
        body.extend_from_slice(&0xd5aa_0001_u32.to_be_bytes());
        body.extend_from_slice(&0xd5aa_0002_u32.to_be_bytes());
        body.extend(std::iter::repeat_n(7, extra));
        body
    }

    /// A small M4A: a track with a title and author in `udta`, its sound in `mdat`.
    fn m4a() -> Vec<u8> {
        let udta = bmff_box(b"udta", &bmff_box(b"\xa9nam", b"SWARM-AUDIO-AUTHOR"));
        let mdia = bmff_box(b"mdia", &bmff_box(b"mdhd", &timed(12)));
        let trak = bmff_box(b"trak", &[bmff_box(b"tkhd", &timed(72)), mdia].concat());
        let moov = bmff_box(
            b"moov",
            &[bmff_box(b"mvhd", &timed(88)), trak, udta].concat(),
        );
        [
            bmff_box(b"ftyp", b"M4A \0\0\x02\0M4A isom"),
            moov,
            bmff_box(b"mdat", b"the audio frames stay"),
        ]
        .concat()
    }

    fn holds(bytes: &[u8], needle: &[u8]) -> bool {
        bytes.windows(needle.len()).any(|window| window == needle)
    }
}
