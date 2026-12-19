//! Export of an account's data folder from the startup error screen. When the disk is full or
//! failing, the person must be able to take what is still readable somewhere safe before
//! anything else is tried: the folder is copied, file by file, into a new time-named folder
//! inside one the person picked. Nothing in the source is changed or removed, a file that cannot
//! be read is counted and skipped, and a symbolic link is never followed.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::Serialize;

/// What an export copied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CopyCounts {
    /// Files copied whole.
    pub(crate) copied: u64,
    /// Files (or folders) that could not be read or written and were left out.
    pub(crate) failed: u64,
}

/// Why an export did not start.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ExportError {
    /// The destination lies inside the folder being copied: it would copy itself forever.
    DestinationInsideSource,
    /// The destination folder could not be made.
    DestinationUnwritable,
    /// The data folder to copy is not there.
    SourceMissing,
}

/// Copies the folder `source` into `destination` (made if missing). A failure on one entry is
/// counted and the copy goes on, so a failing disk still gives up what it can.
pub(crate) fn copy_data_folder(
    source: &Path,
    destination: &Path,
) -> Result<CopyCounts, ExportError> {
    let source_real = fs::canonicalize(source).map_err(|_| ExportError::SourceMissing)?;
    fs::create_dir_all(destination).map_err(|_| ExportError::DestinationUnwritable)?;
    let destination_real =
        fs::canonicalize(destination).map_err(|_| ExportError::DestinationUnwritable)?;
    if destination_real.starts_with(&source_real) {
        // Undo the folder made just above, if it is the empty one this call created.
        let _ = fs::remove_dir(destination);
        return Err(ExportError::DestinationInsideSource);
    }
    let mut counts = CopyCounts::default();
    copy_directory(&source_real, &destination_real, &mut counts);
    Ok(counts)
}

fn copy_directory(source: &Path, destination: &Path, counts: &mut CopyCounts) {
    let entries = match fs::read_dir(source) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!(%error, "a data folder could not be listed for export");
            counts.failed += 1;
            return;
        }
    };
    for entry in entries {
        let Ok(entry) = entry else {
            counts.failed += 1;
            continue;
        };
        let Ok(kind) = entry.file_type() else {
            counts.failed += 1;
            continue;
        };
        let target = destination.join(entry.file_name());
        if kind.is_dir() {
            if let Err(error) = fs::create_dir_all(&target) {
                tracing::warn!(%error, "an export folder could not be made");
                counts.failed += 1;
                continue;
            }
            copy_directory(&entry.path(), &target, counts);
        } else if kind.is_file() {
            match copy_file(&entry.path(), &target) {
                Ok(()) => counts.copied += 1,
                Err(error) => {
                    tracing::warn!(%error, "a data file could not be exported");
                    counts.failed += 1;
                    // A half-written copy would look like data; leave nothing of it.
                    let _ = fs::remove_file(&target);
                }
            }
        }
        // A symbolic link or junction is skipped: following it could leave the data folder.
    }
}

fn copy_file(source: &Path, target: &Path) -> io::Result<()> {
    fs::copy(source, target)?;
    // Flushing needs write access on Windows; opening without truncating changes nothing.
    fs::OpenOptions::new().write(true).open(target)?.sync_all()
}

/// The folder inside the picked one that receives the copy.
pub(crate) fn export_target(picked: &Path, stamp: &str) -> PathBuf {
    picked.join(format!("yappers-data-{stamp}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        fs::create_dir_all(dir.path().join("data/accounts/a")).expect("folders");
        fs::write(dir.path().join("data/hub.redb"), b"store").expect("store");
        fs::write(dir.path().join("data/accounts/a/vault"), b"vault").expect("vault");
        fs::create_dir_all(dir.path().join("out")).expect("out");
        dir
    }

    #[test]
    fn the_whole_folder_is_copied_and_the_source_is_untouched() {
        let dir = fixture();
        let target = export_target(&dir.path().join("out"), "20261210-0100");
        let counts = copy_data_folder(&dir.path().join("data"), &target).expect("copy");
        assert_eq!(
            counts,
            CopyCounts {
                copied: 2,
                failed: 0
            }
        );
        assert_eq!(fs::read(target.join("hub.redb")).expect("store"), b"store");
        assert_eq!(
            fs::read(target.join("accounts/a/vault")).expect("vault"),
            b"vault"
        );
        assert!(dir.path().join("data/hub.redb").is_file());
        assert!(dir.path().join("data/accounts/a/vault").is_file());
    }

    #[test]
    fn a_destination_inside_the_data_folder_is_refused() {
        let dir = fixture();
        let inside = dir.path().join("data/accounts/export");
        assert_eq!(
            copy_data_folder(&dir.path().join("data"), &inside),
            Err(ExportError::DestinationInsideSource)
        );
        assert!(!inside.exists());
    }

    #[test]
    fn a_missing_source_is_refused() {
        let dir = fixture();
        assert_eq!(
            copy_data_folder(&dir.path().join("gone"), &dir.path().join("out/x")),
            Err(ExportError::SourceMissing)
        );
    }

    #[test]
    fn the_target_is_named_after_the_stamp() {
        assert_eq!(
            export_target(Path::new("picked"), "s"),
            Path::new("picked").join("yappers-data-s")
        );
    }
}
