//! A send's photos leave without their metadata (`hub_app::strip_photo_metadata`):
//! no camera, time or location. A picked file is never changed; a photo that
//! carries metadata is sent from a clean copy in a folder of its own beside
//! the content staging, removed when the send is done. Anything else, or a
//! photo that cannot be read, is sent as it is.

use std::{
    io::Read,
    path::{Path, PathBuf},
};

use data_encoding::HEXLOWER;

use super::attachment_selections::{SelectedAttachment, random_nonzero_secret};

/// Larger files are sent as they are: no camera writes a photo this big.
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

fn is_photo(path: &Path) -> Option<u64> {
    let mut file = std::fs::File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > STRIP_MAX_BYTES {
        return None;
    }
    let mut head = [0_u8; 12];
    file.read_exact(&mut head).ok()?;
    let photo = head.starts_with(&[0xff, 0xd8, 0xff])
        || head.starts_with(b"\x89PNG\r\n\x1a\n")
        || (head.starts_with(b"RIFF") && &head[8..12] == b"WEBP");
    photo.then_some(metadata.len())
}

fn clean_sources(files: Vec<PathBuf>, staging: &Path) -> OutgoingSources {
    let mut sources = OutgoingSources {
        folder: None,
        paths: Vec::with_capacity(files.len()),
    };
    for (index, path) in files.into_iter().enumerate() {
        let clean = is_photo(&path)
            .and_then(|_| std::fs::read(&path).ok())
            .and_then(|bytes| hub_app::strip_photo_metadata(&bytes))
            .and_then(|bytes| {
                let folder = match &sources.folder {
                    Some(folder) => folder.clone(),
                    None => {
                        let secret = random_nonzero_secret().ok()?;
                        let folder = staging.join(format!(
                            "outgoing-photos-{}",
                            HEXLOWER.encode(&secret[..16])
                        ));
                        std::fs::create_dir_all(&folder).ok()?;
                        sources.folder = Some(folder.clone());
                        folder
                    }
                };
                let copy = folder.join(index.to_string());
                std::fs::write(&copy, bytes).ok()?;
                Some(copy)
            });
        sources.paths.push(clean.unwrap_or(path));
    }
    sources
}

/// The sources for `files`, photos stripped, off the async executor.
pub(super) async fn outgoing_sources(
    files: &[SelectedAttachment],
    staging: &Path,
) -> OutgoingSources {
    let originals: Vec<PathBuf> = files.iter().map(|file| file.source_path.clone()).collect();
    let staging = staging.to_path_buf();
    let fallback = originals.clone();
    tokio::task::spawn_blocking(move || clean_sources(originals, &staging))
        .await
        .unwrap_or(OutgoingSources {
            folder: None,
            paths: fallback,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_photos_with_metadata_get_a_clean_copy_and_the_copies_go_on_drop() {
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
        let sources = clean_sources(vec![picked.clone(), png.clone(), text.clone()], &staging);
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
}
