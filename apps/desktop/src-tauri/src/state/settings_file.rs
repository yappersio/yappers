//! This machine's settings files in the data directory
//! (`relay-settings.json`, `presence-settings.json`): read whole, and
//! written durably -- a new file staged beside the old one, its bytes on the
//! disk before it is renamed over it, and on unix the directory synced after
//! the rename -- so neither a crash nor a power loss leaves a torn or empty
//! file in its place.
//!
//! Every file carries a format version in a small envelope:
//!
//! ```json
//! {"version":1,"value":{...}}
//! ```
//!
//! A version this build does not read is [`SettingsFileError::NeedsNewerApp`]: the data is
//! good, updating the app reads it, and [`write_settings_file`] refuses to overwrite it. A
//! pre-version file (the shape before this baseline) is read as version 1 once; every later
//! write uses the envelope.

use std::{
    fmt,
    io::{self, Write},
    path::Path,
};

use serde::{Serialize, de::DeserializeOwned};

/// The settings envelope version this build writes and reads.
pub(crate) const SETTINGS_FORMAT_VERSION: u32 = 1;

/// Why a settings file did not read.
#[derive(Debug)]
pub(crate) enum SettingsFileError {
    Io(io::Error),
    Parse(String),
    /// A newer app wrote this file. The data is good; updating the app reads it.
    NeedsNewerApp {
        found: u32,
    },
}

impl fmt::Display for SettingsFileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Parse(error) => formatter.write_str(error),
            Self::NeedsNewerApp { found } => write!(
                formatter,
                "settings file has format version {found}; this build reads {SETTINGS_FORMAT_VERSION}"
            ),
        }
    }
}

impl std::error::Error for SettingsFileError {}

impl From<io::Error> for SettingsFileError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for SettingsFileError {
    fn from(error: serde_json::Error) -> Self {
        Self::Parse(error.to_string())
    }
}

/// What a settings document says about its version, without decoding its value.
fn file_version(value: &serde_json::Value) -> Option<u32> {
    value
        .as_object()?
        .get("version")?
        .as_u64()
        .and_then(|version| u32::try_from(version).ok())
}

/// The setting `path` holds: `None` when the file is missing, an error the
/// caller logs when it does not read or parse.
pub(crate) fn read_settings_file<T: DeserializeOwned>(
    path: &Path,
) -> Result<Option<T>, SettingsFileError> {
    let Some(value) = read_value(path, None)? else {
        return Ok(None);
    };
    decode_value(value).map(Some)
}

/// [`read_settings_file`] with a byte limit, for files whose callers bound the read before
/// parsing.
pub(crate) fn read_settings_file_with_limit<T: DeserializeOwned>(
    path: &Path,
    maximum_bytes: u64,
) -> Result<Option<T>, SettingsFileError> {
    let Some(value) = read_value(path, Some(maximum_bytes))? else {
        return Ok(None);
    };
    decode_value(value).map(Some)
}

fn read_value(
    path: &Path,
    maximum_bytes: Option<u64>,
) -> Result<Option<serde_json::Value>, SettingsFileError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(SettingsFileError::Io(error)),
    };
    if maximum_bytes.is_some_and(|maximum| bytes.len() as u64 > maximum) {
        return Err(SettingsFileError::Parse(format!(
            "settings file exceeds {maximum_bytes:?} bytes"
        )));
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}

fn decode_value<T: DeserializeOwned>(value: serde_json::Value) -> Result<T, SettingsFileError> {
    if let Some(version) = file_version(&value) {
        if version > SETTINGS_FORMAT_VERSION {
            return Err(SettingsFileError::NeedsNewerApp { found: version });
        }
        if version == SETTINGS_FORMAT_VERSION {
            let Some(inner) = value.as_object().and_then(|object| object.get("value")) else {
                // A pre-envelope struct may carry its own `version` field. Read it as the whole
                // document, which is the one-time version-1 legacy shape.
                return serde_json::from_value(value).map_err(SettingsFileError::from);
            };
            return serde_json::from_value(inner.clone()).map_err(SettingsFileError::from);
        }
    }
    // A pre-version document: the one-time version-1 shape.
    serde_json::from_value(value).map_err(SettingsFileError::from)
}

/// Writes `setting` to `path` durably (see the module doc). Refuses to replace a document a
/// newer app wrote.
pub(crate) fn write_settings_file<T: Serialize>(path: &Path, setting: &T) -> std::io::Result<()> {
    refuse_newer_existing(path)?;
    let envelope = serde_json::json!({
        "version": SETTINGS_FORMAT_VERSION,
        "value": setting,
    });
    let bytes = serde_json::to_vec(&envelope).map_err(std::io::Error::other)?;
    let staged = path.with_extension("json.tmp");
    let mut file = std::fs::File::create(&staged)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&staged, path)?;
    sync_parent(path)
}

/// A newer document is never overwritten with defaults or old fields.
fn refuse_newer_existing(path: &Path) -> std::io::Result<()> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let value: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        // Damaged settings are replaced by a complete new document, as before.
        Err(_) => return Ok(()),
    };
    match file_version(&value) {
        Some(version) if version > SETTINGS_FORMAT_VERSION => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "{} has format version {version}; this build reads {SETTINGS_FORMAT_VERSION}",
                path.display()
            ),
        )),
        _ => Ok(()),
    }
}

/// Has the disk hold the rename of `path` too, by syncing its directory.
#[cfg(unix)]
fn sync_parent(path: &Path) -> std::io::Result<()> {
    match path.parent() {
        Some(parent) => std::fs::File::open(parent)?.sync_all(),
        None => Ok(()),
    }
}

/// Windows offers no directory sync through `std`: NTFS journals the rename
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
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"value":[3],"version":1}"#
        );
        let read = read_settings_file::<Vec<u32>>(&path).unwrap();
        assert_eq!(read, Some(vec![3]));
        assert!(!directory.path().join("some-settings.json.tmp").exists());

        std::fs::write(&path, b"[3").unwrap();
        assert!(read_settings_file::<Vec<u32>>(&path).is_err());
    }

    #[test]
    fn a_newer_version_is_reported_and_never_overwritten() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("newer.json");
        let newer = br#"{"version":2,"value":{"future":true}}"#;
        std::fs::write(&path, newer).unwrap();
        assert!(matches!(
            read_settings_file::<Vec<u32>>(&path),
            Err(SettingsFileError::NeedsNewerApp { found: 2 })
        ));
        assert!(write_settings_file(&path, &vec![1_u32]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), newer);
    }

    #[test]
    fn a_pre_version_document_reads_once_as_version_one() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("legacy.json");
        std::fs::write(&path, b"[1,2]").unwrap();
        assert_eq!(
            read_settings_file::<Vec<u32>>(&path).unwrap(),
            Some(vec![1, 2])
        );
    }
}
