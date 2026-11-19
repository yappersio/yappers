//! A send's files leave without their metadata: no camera, time or location,
//! no PDF author or XMP, no Office author or editing history, no audio tags
//! (`hub_app::strip_named_attachment_metadata`). A picked file is never
//! changed; a file that carries metadata is sent from a clean copy in a
//! folder of its own beside the content staging, removed when the send is
//! done. Photos, videos and M4A audio have been stripped this way since
//! M11; the module keeps its name for that first walk.
//!
//! The strip fails closed. A file whose metadata cannot be removed -- a
//! HEIC/AVIF/TIFF photo, a PDF or Office package or an audio file whose
//! structure does not add up, one too large to read, or one whose clean copy
//! cannot be written -- refuses the send as
//! `attachment_metadata_unremovable` unless the sender agreed to send it as
//! it is (`allow_unstripped`). The composer asks first
//! ([`DesktopState::attachment_selection_unstrippable`]).

use hub_core::sync::LockExt;
use std::{
    io::Read,
    path::{Path, PathBuf},
};

use data_encoding::HEXLOWER;
use hub_app::AttachmentStrip;

use super::{
    DesktopState, DesktopStateError,
    attachment_selections::{
        SelectedAttachment, map_attachment_selection_error, random_nonzero_secret,
    },
    attachment_thumbnails::{AttachmentThumbnailTarget, THUMBNAIL_WORKERS},
    now_ms,
};

/// Larger files are not read: no camera, document or song this size is sent
/// through a clean copy, and a file whose metadata cannot be checked asks.
const STRIP_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// The paths a send reads its files from, in selection order, and the
/// folder of clean copies, removed on drop.
pub(super) struct OutgoingSources {
    folder: Option<PathBuf>,
    pub(super) paths: Vec<PathBuf>,
}

impl Drop for OutgoingSources {
    fn drop(&mut self) {
        if let Some(folder) = &self.folder {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// What a send does with one picked file.
enum Prepared {
    /// No metadata this device knows how to remove.
    AsIs,
    /// The file without its metadata.
    Clean(Vec<u8>),
    /// A file whose metadata cannot be removed.
    Unstrippable,
}

fn prepare(path: &Path) -> Prepared {
    // An unreadable file is no document here: staging refuses it on its own.
    let Ok(mut file) = std::fs::File::open(path) else {
        return Prepared::AsIs;
    };
    let Ok(metadata) = file.metadata() else {
        return Prepared::AsIs;
    };
    let mut head = Vec::with_capacity(16);
    if !metadata.is_file() || (&mut file).take(16).read_to_end(&mut head).is_err() {
        return Prepared::AsIs;
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if !hub_app::may_carry_metadata(&head, name) {
        return Prepared::AsIs;
    }
    if metadata.len() > STRIP_MAX_BYTES {
        return Prepared::Unstrippable;
    }
    let mut bytes = head;
    if file.read_to_end(&mut bytes).is_err() {
        return Prepared::Unstrippable;
    }
    match hub_app::strip_named_attachment_metadata(&bytes, name) {
        AttachmentStrip::Stripped(clean) => Prepared::Clean(clean),
        AttachmentStrip::AlreadyClean => Prepared::AsIs,
        AttachmentStrip::CannotStrip => Prepared::Unstrippable,
    }
}

/// The indexes of `files` whose metadata cannot be removed.
fn unstrippable(files: &[PathBuf]) -> Vec<u32> {
    (0_u32..)
        .zip(files)
        .filter(|(_, path)| matches!(prepare(path), Prepared::Unstrippable))
        .map(|(index, _)| index)
        .collect()
}

/// The sources for `files`, metadata stripped; `Err` when a file's metadata
/// cannot be removed and `allow_unstripped` is false.
fn clean_sources(
    files: Vec<PathBuf>,
    staging: &Path,
    allow_unstripped: bool,
) -> Result<OutgoingSources, DesktopStateError> {
    let mut sources = OutgoingSources {
        folder: None,
        paths: Vec::with_capacity(files.len()),
    };
    for (index, path) in files.into_iter().enumerate() {
        let written = match prepare(&path) {
            Prepared::AsIs => Some(path.clone()),
            Prepared::Clean(bytes) => write_copy(&mut sources, staging, index, &bytes),
            Prepared::Unstrippable => None,
        };
        match written {
            Some(source) => sources.paths.push(source),
            None if allow_unstripped => sources.paths.push(path),
            None => return Err(DesktopStateError::AttachmentMetadataUnremovable),
        }
    }
    Ok(sources)
}

fn write_copy(
    sources: &mut OutgoingSources,
    staging: &Path,
    index: usize,
    bytes: &[u8],
) -> Option<PathBuf> {
    let folder = match &sources.folder {
        Some(folder) => folder.clone(),
        None => {
            let secret = random_nonzero_secret().ok()?;
            let folder = staging.join(format!("outgoing-clean-{}", HEXLOWER.encode(&secret[..16])));
            std::fs::create_dir_all(&folder).ok()?;
            sources.folder = Some(folder.clone());
            folder
        }
    };
    let copy = folder.join(index.to_string());
    std::fs::write(&copy, bytes).ok()?;
    Some(copy)
}

/// The sources for `files`, metadata stripped, off the async executor. A
/// file that cannot be stripped -- or a strip that could not run at all --
/// refuses the send unless `allow_unstripped`.
pub(super) async fn outgoing_sources(
    files: &[SelectedAttachment],
    staging: &Path,
    allow_unstripped: bool,
) -> Result<OutgoingSources, DesktopStateError> {
    let originals: Vec<PathBuf> = files.iter().map(|file| file.source_path.clone()).collect();
    let staging = staging.to_path_buf();
    let fallback = originals.clone();
    match tokio::task::spawn_blocking(move || clean_sources(originals, &staging, allow_unstripped))
        .await
    {
        Ok(result) => result,
        Err(_) if allow_unstripped => Ok(OutgoingSources {
            folder: None,
            paths: fallback,
        }),
        Err(_) => Err(DesktopStateError::AttachmentMetadataUnremovable),
    }
}

impl DesktopState {
    /// The indexes of the first `file_count` files of a selection whose
    /// metadata cannot be removed, so the composer can ask the sender before
    /// a send that would otherwise be refused. Reads the files without
    /// acquiring or consuming the selection.
    pub(crate) async fn attachment_selection_unstrippable(
        &self,
        target: AttachmentThumbnailTarget,
        selection_token: String,
        generation: u32,
        file_count: u32,
    ) -> Result<Vec<u32>, DesktopStateError> {
        let target = target.resolve()?;
        let account = self
            .event_account_id()
            .ok_or(DesktopStateError::SpaceAuthorityUnavailable)?;
        let now = now_ms()?;
        let paths = {
            let selections = self.attachment_selections.lock_unpoisoned();
            (0..file_count)
                .map(|index| {
                    selections
                        .thumbnail_file(
                            &selection_token,
                            account,
                            self.session_id,
                            target,
                            generation,
                            index,
                            now,
                        )
                        .map(|file| file.source_path)
                })
                .collect::<Result<Vec<_>, _>>()
                .map_err(map_attachment_selection_error)?
        };
        // The thumbnail pool bounds how many of these reads run at once.
        let _permit = THUMBNAIL_WORKERS
            .acquire()
            .await
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        tokio::task::spawn_blocking(move || unstrippable(&paths))
            .await
            .map_err(|_| DesktopStateError::StateUnavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_with_metadata_get_a_clean_copy_and_the_copies_go_on_drop() {
        let directory = tempfile::tempdir().unwrap();
        let staging = directory.path().join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        // A JPEG with a comment, a PNG without any metadata, and a text file.
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xfe, 0, 8];
        jpeg.extend_from_slice(b"secret");
        jpeg.extend_from_slice(&[0xff, 0xd9]);
        let picked = directory.path().join("photo.jpg");
        std::fs::write(&picked, &jpeg).unwrap();
        let png = directory.path().join("icon.png");
        std::fs::write(&png, include_bytes!("../../icons/icon.png")).unwrap();
        let text = directory.path().join("notes.txt");
        std::fs::write(&text, b"plain").unwrap();
        let sources = clean_sources(
            vec![picked.clone(), png.clone(), text.clone()],
            &staging,
            false,
        )
        .unwrap();
        assert_ne!(sources.paths[0], picked);
        assert_eq!(
            std::fs::read(&sources.paths[0]).unwrap(),
            [0xff, 0xd8, 0xff, 0xd9]
        );
        assert_eq!(
            std::fs::read(&picked).unwrap(),
            jpeg,
            "the picked file is untouched"
        );
        assert_eq!(sources.paths[2], text);
        let folder = sources.folder.clone().unwrap();
        assert!(folder.starts_with(&staging));
        drop(sources);
        assert!(!folder.exists());
        assert!(picked.exists() && png.exists() && text.exists());
    }

    #[test]
    fn a_file_whose_metadata_cannot_go_is_never_sent_silently() {
        let directory = tempfile::tempdir().unwrap();
        let staging = directory.path().join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        let heic = directory.path().join("IMG_0001.HEIC");
        std::fs::write(&heic, b"\0\0\0\x18ftypheic\0\0\0\0mif1heic").unwrap();
        let broken = directory.path().join("broken.jpg");
        std::fs::write(&broken, [0xff, 0xd8, 0xff, 0xe1, 0xff, 0xff]).unwrap();
        let broken_pdf = directory.path().join("broken.pdf");
        std::fs::write(&broken_pdf, b"%PDF-1.7\nno xref here").unwrap();
        let text = directory.path().join("notes.txt");
        std::fs::write(&text, b"plain").unwrap();
        let files = vec![
            text.clone(),
            heic.clone(),
            broken.clone(),
            broken_pdf.clone(),
        ];
        assert_eq!(unstrippable(&files), vec![1, 2, 3]);
        assert!(matches!(
            clean_sources(files.clone(), &staging, false),
            Err(DesktopStateError::AttachmentMetadataUnremovable)
        ));
        // Agreed to: they go as they are.
        let sources = clean_sources(files, &staging, true).unwrap();
        assert_eq!(sources.paths, vec![text, heic, broken, broken_pdf]);
    }

    fn zip_parts(parts: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write as _;
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            for (name, data) in parts {
                zip.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(data).unwrap();
            }
            zip.finish().unwrap();
        }
        cursor.into_inner()
    }

    fn docx() -> Vec<u8> {
        zip_parts(&[
            (
                "[Content_Types].xml",
                br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#,
            ),
            (
                "word/document.xml",
                br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>the text stays</w:body></w:document>"#,
            ),
            (
                "docProps/core.xml",
                br#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>SWARM-DOC-AUTHOR</dc:creator></cp:coreProperties>"#,
            ),
        ])
    }

    #[test]
    fn a_renamed_package_asks_instead_of_going_as_is() {
        let directory = tempfile::tempdir().unwrap();
        let renamed = directory.path().join("report.zip");
        std::fs::write(&renamed, docx()).unwrap();
        assert!(matches!(prepare(&renamed), Prepared::Unstrippable));

        let named = directory.path().join("report.docx");
        std::fs::write(&named, docx()).unwrap();
        assert!(matches!(prepare(&named), Prepared::Clean(_)));

        let plain = directory.path().join("archive.zip");
        std::fs::write(&plain, zip_parts(&[("notes.txt", b"plain")])).unwrap();
        assert!(matches!(prepare(&plain), Prepared::AsIs));

        let broken = directory.path().join("broken.zip");
        std::fs::write(&broken, b"PK\x03\x04not a zip").unwrap();
        assert!(matches!(prepare(&broken), Prepared::Unstrippable));
    }

    #[test]
    fn a_file_over_the_strip_bound_asks_without_being_read_whole() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("large.pdf");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(STRIP_MAX_BYTES + 1).unwrap();
        drop(file);
        assert!(matches!(prepare(&path), Prepared::Unstrippable));
    }
}
