//! Explicit device-name overrides remembered locally per device generation.
//!
//! Automatic names come from the machine's current host name at every start; only a name the
//! person chose is kept here (in the data directory through the existing sealed settings-file
//! mechanism, so no existing store or signed record changes). A reset forgets the entry, and a
//! new device generation starts without one.
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use serde::{Deserialize, Serialize};

use super::settings_file::{read_sealed_settings_file, write_sealed_settings_file};

/// Where the overrides persist, in the data directory.
const OVERRIDES_FILE: &str = "device-label-overrides.json";
/// The most overrides kept; an account has a handful of devices and generations.
const MAX_OVERRIDES: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredDeviceLabelOverride {
    device_id: String,
    device_generation: u32,
    name: String,
}

/// The overrides as `device-label-overrides.json` holds them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredDeviceLabelOverrides {
    overrides: Vec<StoredDeviceLabelOverride>,
}

struct LocalDeviceLabelState {
    stored: StoredDeviceLabelOverrides,
    /// The settings file exists but could not be read (as opposed to being absent).
    unreadable: bool,
}

pub(crate) struct LocalDeviceLabelOverrides {
    path: PathBuf,
    state: Mutex<LocalDeviceLabelState>,
}

impl LocalDeviceLabelOverrides {
    pub(crate) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(OVERRIDES_FILE);
        let (stored, unreadable) =
            match read_sealed_settings_file::<StoredDeviceLabelOverrides>(&path) {
                Ok(stored) => (stored.unwrap_or_default(), false),
                Err(error) => {
                    eprintln!(
                        "Hub desktop device label overrides unreadable; the signed device name is kept: {error}"
                    );
                    (StoredDeviceLabelOverrides::default(), true)
                }
            };
        Self {
            path,
            state: Mutex::new(LocalDeviceLabelState { stored, unreadable }),
        }
    }

    /// Whether the override file exists but could not be read at startup.
    pub(crate) fn is_unreadable(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unreadable
    }

    /// The explicit name this device generation was given, if the person chose one.
    pub(crate) fn name(&self, device_id: &str, device_generation: u32) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .stored
            .overrides
            .iter()
            .find(|entry| {
                entry.device_id == device_id && entry.device_generation == device_generation
            })
            .map(|entry| entry.name.clone())
    }

    /// Remembers a chosen name for this exact device generation. The in-memory name changes only
    /// after the sealed settings file is written, so a failed write stays retryable.
    pub(crate) fn remember(
        &self,
        device_id: &str,
        device_generation: u32,
        name: &str,
    ) -> std::io::Result<()> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.unreadable
            && state.stored.overrides.iter().any(|entry| {
                entry.device_id == device_id
                    && entry.device_generation == device_generation
                    && entry.name == name
            })
        {
            return Ok(());
        }
        let mut next = state.stored.clone();
        if let Some(entry) = next.overrides.iter_mut().find(|entry| {
            entry.device_id == device_id && entry.device_generation == device_generation
        }) {
            entry.name = name.to_owned();
        } else {
            if next.overrides.len() >= MAX_OVERRIDES {
                next.overrides.remove(0);
            }
            next.overrides.push(StoredDeviceLabelOverride {
                device_id: device_id.to_owned(),
                device_generation,
                name: name.to_owned(),
            });
        }
        write_sealed_settings_file(&self.path, &next)?;
        state.stored = next;
        state.unreadable = false;
        Ok(())
    }

    /// Forgets the explicit name for this device generation, returning to automatic OS names.
    /// The file is written before memory changes; a failed write leaves the old name retryable.
    pub(crate) fn forget(&self, device_id: &str, device_generation: u32) -> std::io::Result<()> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = state.stored.clone();
        let before = next.overrides.len();
        next.overrides.retain(|entry| {
            entry.device_id != device_id || entry.device_generation != device_generation
        });
        if !state.unreadable && next.overrides.len() == before {
            return Ok(());
        }
        write_sealed_settings_file(&self.path, &next)?;
        state.stored = next;
        state.unreadable = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_override_is_remembered_per_device_generation_and_survives_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let overrides = LocalDeviceLabelOverrides::open(directory.path());
        assert_eq!(overrides.name("phone", 1), None);
        overrides.remember("phone", 1, "Work phone").unwrap();
        assert_eq!(overrides.name("phone", 1).as_deref(), Some("Work phone"));
        assert_eq!(
            overrides.name("phone", 2),
            None,
            "a new generation starts automatic"
        );
        drop(overrides);
        let reopened = LocalDeviceLabelOverrides::open(directory.path());
        assert_eq!(reopened.name("phone", 1).as_deref(), Some("Work phone"));
        reopened.remember("phone", 1, "Travel phone").unwrap();
        assert_eq!(reopened.name("phone", 1).as_deref(), Some("Travel phone"));
        reopened.forget("phone", 1).unwrap();
        assert_eq!(reopened.name("phone", 1), None);
        drop(reopened);
        assert_eq!(
            LocalDeviceLabelOverrides::open(directory.path()).name("phone", 1),
            None
        );
    }

    #[test]
    fn a_failed_write_keeps_the_old_name_and_a_same_name_retry_persists_it() {
        let directory = tempfile::tempdir().unwrap();
        let overrides = LocalDeviceLabelOverrides::open(directory.path());
        overrides.remember("phone", 1, "Work phone").unwrap();
        let path = directory.path().join(OVERRIDES_FILE);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(overrides.remember("phone", 1, "Travel phone").is_err());
        assert_eq!(
            overrides.name("phone", 1).as_deref(),
            Some("Work phone"),
            "a failed write leaves the saved override in place"
        );
        assert!(overrides.remember("phone", 1, "Travel phone").is_err());
        std::fs::remove_dir(&path).unwrap();
        overrides.remember("phone", 1, "Travel phone").unwrap();
        assert_eq!(
            overrides.name("phone", 1).as_deref(),
            Some("Travel phone"),
            "retrying the same value after a failure writes it"
        );
        drop(overrides);
        assert_eq!(
            LocalDeviceLabelOverrides::open(directory.path())
                .name("phone", 1)
                .as_deref(),
            Some("Travel phone")
        );
    }

    #[test]
    fn an_unreadable_file_is_not_an_absent_one_and_a_write_repairs_it() {
        let directory = tempfile::tempdir().unwrap();
        let missing = LocalDeviceLabelOverrides::open(directory.path());
        assert!(!missing.is_unreadable());
        assert_eq!(missing.name("phone", 1), None);

        std::fs::write(
            directory.path().join(OVERRIDES_FILE),
            b"not a sealed settings document",
        )
        .unwrap();
        let unreadable = LocalDeviceLabelOverrides::open(directory.path());
        assert!(unreadable.is_unreadable());
        assert_eq!(unreadable.name("phone", 1), None);
        unreadable.forget("phone", 1).unwrap();
        assert!(!unreadable.is_unreadable());
    }
}
