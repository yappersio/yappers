//! This machine's settings files in the data directory
//! (`relay-settings.json`, `presence-settings.json`): read whole, and
//! written durably -- a new file staged beside the old one, its bytes on the
//! disk before it is renamed over it, and on unix the directory synced after
//! the rename -- so neither a crash nor a power loss leaves a torn or empty
//! file in its place.

use std::{io::Write, path::Path};

use serde::{Serialize, de::DeserializeOwned};

/// The setting `path` holds: `None` when the file is missing, an error the
/// caller logs when it does not read or parse.
pub(super) fn read_settings_file<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| error.to_string())
}

/// Writes `setting` to `path` durably (see the module doc).
pub(super) fn write_settings_file<T: Serialize>(path: &Path, setting: &T) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(setting).map_err(std::io::Error::other)?;
    let staged = path.with_extension("json.tmp");
    let mut file = std::fs::File::create(&staged)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&staged, path)?;
    sync_parent(path)
}

/// Has the disk hold the rename of `path` too, by syncing its directory.
#[cfg(unix)]
fn sync_parent(path: &Path) -> std::io::Result<()> {
    match path.parent() {
        Some(parent) => std::fs::File::open(parent)?.sync_all(),
        None => Ok(()),
    }
}

/// Windows offers no directory sync through `std`; NTFS journals the rename
/// itself (`MOVEFILE_WRITE_THROUGH` would need a crate this app does not
/// depend on).
#[cfg(not(unix))]
fn sync_parent(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_settings_file_is_replaced_whole_and_read_back() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("some-settings.json");
        assert_eq!(read_settings_file::<Vec<u32>>(&path).unwrap(), None);

        write_settings_file(&path, &vec![1_u32, 2]).unwrap();
        write_settings_file(&path, &vec![3_u32]).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[3]");
        let read = read_settings_file::<Vec<u32>>(&path).unwrap();
        assert_eq!(read, Some(vec![3]));
        assert!(!directory.path().join("some-settings.json.tmp").exists());

        std::fs::write(&path, b"[3").unwrap();
        assert!(read_settings_file::<Vec<u32>>(&path).is_err());
    }
}
