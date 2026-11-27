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
//! document without the current envelope is invalid; there is no pre-version shape.
//!
//! Documents that hold personal data (who was called, which devices and Spaces, backup
//! choices) are sealed at rest (ADR 0066): [`read_sealed_settings_file`] and
//! [`write_sealed_settings_file`] keep the same envelope inside XChaCha20-Poly1305 under the
//! data folder's document key, the file name bound as associated data. Pure settings (voice,
//! screen share, connection privacy, push, relays, link previews, notices) stay plain: they
//! name no one, and the startup reads some before the data key opens.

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
    let Some(version) = file_version(&value) else {
        return Err(SettingsFileError::Parse(
            "settings file has no format version".to_owned(),
        ));
    };
    if version > SETTINGS_FORMAT_VERSION {
        return Err(SettingsFileError::NeedsNewerApp { found: version });
    }
    if version != SETTINGS_FORMAT_VERSION {
        return Err(SettingsFileError::Parse(format!(
            "settings file has unsupported format version {version}"
        )));
    }
    let Some(inner) = value.as_object().and_then(|object| object.get("value")) else {
        return Err(SettingsFileError::Parse(
            "settings file has no value".to_owned(),
        ));
    };
    serde_json::from_value(inner.clone()).map_err(SettingsFileError::from)
}

/// The sealer and the purpose name of the sealed document at `path`: the document key of the
/// folder that holds it (the folder's data-at-rest key) and its file name.
fn sealing(path: &Path) -> io::Result<(hub_crypto::data_at_rest::SealedFiles, String)> {
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no data folder"))?;
    let purpose = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?
        .to_owned();
    let key = hub_store::data_key::for_data_dir(folder).map_err(io::Error::other)?;
    Ok((key.sealed_files(hub_crypto::DataPurpose::JsonDocs), purpose))
}

/// [`read_settings_file`] for a sealed document. A file that does not open (another key, a
/// plain file, damage) is a parse error: the caller starts that document fresh.
pub(crate) fn read_sealed_settings_file<T: DeserializeOwned>(
    path: &Path,
) -> Result<Option<T>, SettingsFileError> {
    read_sealed_settings_file_with_limit(path, u64::MAX)
}

/// [`read_sealed_settings_file`] with a byte limit on the opened document.
pub(crate) fn read_sealed_settings_file_with_limit<T: DeserializeOwned>(
    path: &Path,
    maximum_bytes: u64,
) -> Result<Option<T>, SettingsFileError> {
    let (files, purpose) = sealing(path)?;
    let opened = match files.read(path, &purpose) {
        Ok(Some(opened)) => opened,
        Ok(None) => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            return Err(SettingsFileError::Parse(error.to_string()));
        }
        Err(error) => return Err(SettingsFileError::Io(error)),
    };
    if opened.len() as u64 > maximum_bytes {
        return Err(SettingsFileError::Parse(format!(
            "settings file exceeds {maximum_bytes} bytes"
        )));
    }
    decode_value(serde_json::from_slice(&opened)?).map(Some)
}

/// [`write_settings_file`] for a sealed document. Refuses to replace a sealed document a newer
/// app wrote; one that does not open is replaced.
pub(crate) fn write_sealed_settings_file<T: Serialize>(
    path: &Path,
    setting: &T,
) -> std::io::Result<()> {
    let (files, purpose) = sealing(path)?;
    if let Ok(Some(existing)) = files.read(path, &purpose)
        && let Ok(value) = serde_json::from_slice::<serde_json::Value>(&existing)
        && file_version(&value).is_some_and(|version| version > SETTINGS_FORMAT_VERSION)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{} was written by a newer app", path.display()),
        ));
    }
    let envelope = serde_json::json!({
        "version": SETTINGS_FORMAT_VERSION,
        "value": setting,
    });
    let bytes = zeroize::Zeroizing::new(serde_json::to_vec(&envelope).map_err(io::Error::other)?);
    files.write(path, &purpose, &bytes)?;
    sync_parent(path)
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
    fn a_sealed_document_shows_no_plaintext_and_reads_back() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dm-call-log.json");
        assert_eq!(
            read_sealed_settings_file::<Vec<String>>(&path).unwrap(),
            None
        );
        write_sealed_settings_file(&path, &vec!["peer-account-marker".to_owned()]).unwrap();
        let raw = std::fs::read(&path).unwrap();
        assert!(
            !raw.windows(19)
                .any(|window| window == b"peer-account-marker")
        );
        assert_eq!(
            read_sealed_settings_file::<Vec<String>>(&path).unwrap(),
            Some(vec!["peer-account-marker".to_owned()])
        );
        // Renamed to another document, it does not open.
        let other = directory.path().join("device-book.json");
        std::fs::copy(&path, &other).unwrap();
        assert!(read_sealed_settings_file::<Vec<String>>(&other).is_err());
        // A plain document of an older build is unreadable, and is replaced.
        write_settings_file(&path, &vec!["plain".to_owned()]).unwrap();
        assert!(read_sealed_settings_file::<Vec<String>>(&path).is_err());
        write_sealed_settings_file(&path, &vec!["again".to_owned()]).unwrap();
        assert_eq!(
            read_sealed_settings_file::<Vec<String>>(&path).unwrap(),
            Some(vec!["again".to_owned()])
        );
    }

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
}
