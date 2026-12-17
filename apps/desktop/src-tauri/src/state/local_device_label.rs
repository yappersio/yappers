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

pub(crate) struct LocalDeviceLabelOverrides {
    path: PathBuf,
    stored: Mutex<StoredDeviceLabelOverrides>,
}

impl LocalDeviceLabelOverrides {
    pub(crate) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(OVERRIDES_FILE);
        let stored = match read_sealed_settings_file::<StoredDeviceLabelOverrides>(&path) {
            Ok(stored) => stored.unwrap_or_default(),
            Err(error) => {
                eprintln!(
                    "Hub desktop device label overrides unreadable; automatic names are used: {error}"
                );
                StoredDeviceLabelOverrides::default()
            }
        };
        Self {
            path,
            stored: Mutex::new(stored),
        }
    }

    /// The explicit name this device generation was given, if the person chose one.
    pub(crate) fn name(&self, device_id: &str, device_generation: u32) -> Option<String> {
        self.stored
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .overrides
            .iter()
            .find(|entry| {
                entry.device_id == device_id && entry.device_generation == device_generation
            })
            .map(|entry| entry.name.clone())
    }

    /// Remembers a chosen name for this exact device generation.
    pub(crate) fn remember(&self, device_id: &str, device_generation: u32, name: &str) {
        let mut stored = self
            .stored
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = stored.overrides.iter_mut().find(|entry| {
            entry.device_id == device_id && entry.device_generation == device_generation
        }) {
            if entry.name == name {
                return;
            }
            entry.name = name.to_owned();
        } else {
            if stored.overrides.len() >= MAX_OVERRIDES {
                stored.overrides.remove(0);
            }
            stored.overrides.push(StoredDeviceLabelOverride {
                device_id: device_id.to_owned(),
                device_generation,
                name: name.to_owned(),
            });
        }
        save(&self.path, &stored);
    }

    /// Forgets the explicit name for this device generation, returning to automatic OS names.
    pub(crate) fn forget(&self, device_id: &str, device_generation: u32) {
        let mut stored = self
            .stored
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let before = stored.overrides.len();
        stored.overrides.retain(|entry| {
            entry.device_id != device_id || entry.device_generation != device_generation
        });
        if stored.overrides.len() != before {
            save(&self.path, &stored);
        }
    }
}

fn save(path: &Path, stored: &StoredDeviceLabelOverrides) {
    if let Err(error) = write_sealed_settings_file(path, stored) {
        eprintln!("Hub desktop device label override was not saved: {error}");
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
        overrides.remember("phone", 1, "Work phone");
        assert_eq!(overrides.name("phone", 1).as_deref(), Some("Work phone"));
        assert_eq!(
            overrides.name("phone", 2),
            None,
            "a new generation starts automatic"
        );
        drop(overrides);
        let reopened = LocalDeviceLabelOverrides::open(directory.path());
        assert_eq!(reopened.name("phone", 1).as_deref(), Some("Work phone"));
        reopened.remember("phone", 1, "Travel phone");
        assert_eq!(reopened.name("phone", 1).as_deref(), Some("Travel phone"));
        reopened.forget("phone", 1);
        assert_eq!(reopened.name("phone", 1), None);
        drop(reopened);
        assert_eq!(
            LocalDeviceLabelOverrides::open(directory.path()).name("phone", 1),
            None
        );
    }
}
