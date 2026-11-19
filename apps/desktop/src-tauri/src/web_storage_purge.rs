//! The root marker that makes a slot's page-storage purge crash-safe.
//!
//! A slot wipe destroys the slot's data directory, but the page's own
//! `localStorage` keys and IndexedDB databases live in the one shared WebView
//! profile. The host records each wiped slot here before its directory goes;
//! at boot the page clears those slots' page storage, acknowledges them, and
//! only then binds. A page that dies mid-purge leaves its ids in the file, so
//! the next boot retries.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
};

use hub_core::sync::LockExt;

use crate::account_slots::SlotId;
use crate::state::settings_file::{SettingsFileError, read_settings_file, write_settings_file};

/// The root file holding the slots whose page storage a wipe still owes.
pub(crate) const WEB_STORAGE_PURGE_FILE: &str = "web-storage-purge.json";

/// One purge update at a time: a start sweep, a removal and the page's ack rewrite one file.
static PURGE_LOCK: Mutex<()> = Mutex::new(());

fn purge_path(root: &Path) -> PathBuf {
    root.join(WEB_STORAGE_PURGE_FILE)
}

/// Reads the slots still waiting. A list that cannot be named is no list: the page cannot
/// clear a slot it was not told about, and the next wipe writes a complete one.
pub(crate) fn pending(root: &Path) -> Vec<SlotId> {
    let _held = PURGE_LOCK.lock_unpoisoned();
    match read(root) {
        Ok(slots) => slots,
        Err(error) => {
            tracing::warn!(%error, "the page storage purge list is unreadable");
            Vec::new()
        }
    }
}

/// Records that `slot`'s page storage must go. A damaged list is replaced: only its ids
/// could name a purge, and they are gone. A newer file is refused by the writer.
pub(crate) fn mark(root: &Path, slot: &SlotId) -> io::Result<()> {
    let _held = PURGE_LOCK.lock_unpoisoned();
    let mut slots = read_for_update(root)?;
    if slots.iter().any(|pending| pending == slot) {
        return Ok(());
    }
    slots.push(slot.clone());
    write(root, &slots)
}

/// Removes an id this process marked but never wiped: the account stays, so its page storage
/// must stay too.
pub(crate) fn discard(root: &Path, slot: &SlotId) -> io::Result<()> {
    let _held = PURGE_LOCK.lock_unpoisoned();
    let mut slots = read_for_update(root)?;
    let before = slots.len();
    slots.retain(|pending| pending != slot);
    if slots.len() == before {
        return Ok(());
    }
    if slots.is_empty() {
        remove_list(root)
    } else {
        write(root, &slots)
    }
}

/// Removes the ids the page cleared. Every other id stays pending for the next boot.
pub(crate) fn acknowledge(root: &Path, slots: &[SlotId]) -> io::Result<()> {
    let _held = PURGE_LOCK.lock_unpoisoned();
    let mut pending = read(root)?;
    let before = pending.len();
    pending.retain(|pending| !slots.contains(pending));
    if pending.len() == before {
        return Ok(());
    }
    if pending.is_empty() {
        remove_list(root)
    } else {
        write(root, &pending)
    }
}

fn read(root: &Path) -> io::Result<Vec<SlotId>> {
    let path = purge_path(root);
    let values = match read_settings_file::<Vec<String>>(&path) {
        Ok(Some(values)) => values,
        Ok(None) => return Ok(Vec::new()),
        Err(SettingsFileError::NeedsNewerApp { found }) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} has format version {found}", path.display()),
            ));
        }
        Err(SettingsFileError::Parse(error)) => {
            return Err(io::Error::new(io::ErrorKind::InvalidData, error));
        }
        Err(SettingsFileError::Io(error)) => return Err(error),
    };
    let mut slots: Vec<SlotId> = Vec::new();
    for value in values {
        if let Ok(slot) = SlotId::parse(&value)
            && !slots.contains(&slot)
        {
            slots.push(slot);
        }
    }
    Ok(slots)
}

/// A damaged list cannot name any purge, so the next mark starts a complete one.
fn read_for_update(root: &Path) -> io::Result<Vec<SlotId>> {
    match read(root) {
        Ok(slots) => Ok(slots),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            tracing::warn!(%error, "the page storage purge list is damaged; it is replaced");
            Ok(Vec::new())
        }
        Err(error) => Err(error),
    }
}

fn write(root: &Path, slots: &[SlotId]) -> io::Result<()> {
    let values = slots.iter().map(SlotId::as_str).collect::<Vec<&str>>();
    write_settings_file(&purge_path(root), &values)
}

fn remove_list(root: &Path) -> io::Result<()> {
    match fs::remove_file(purge_path(root)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(value: &str) -> SlotId {
        SlotId::parse(value).unwrap()
    }

    #[test]
    fn an_acknowledgement_removes_only_its_ids() {
        let root = tempfile::tempdir().unwrap();
        let a = slot("0123456789abcdef");
        let b = slot("fedcba9876543210");
        mark(root.path(), &a).unwrap();
        mark(root.path(), &b).unwrap();
        mark(root.path(), &a).unwrap();
        assert_eq!(pending(root.path()), vec![a.clone(), b.clone()]);

        acknowledge(root.path(), std::slice::from_ref(&a)).unwrap();

        assert_eq!(pending(root.path()), vec![b.clone()]);
        acknowledge(root.path(), &[b]).unwrap();
        assert!(pending(root.path()).is_empty());
        assert!(!purge_path(root.path()).exists());
    }

    #[test]
    fn a_discarded_mark_leaves_an_empty_list_and_a_damaged_one_is_replaced() {
        let root = tempfile::tempdir().unwrap();
        let a = slot("0123456789abcdef");
        mark(root.path(), &a).unwrap();
        discard(root.path(), &a).unwrap();
        assert!(pending(root.path()).is_empty());
        assert!(!purge_path(root.path()).exists());

        fs::write(purge_path(root.path()), b"[\"not-a-slot\"").unwrap();
        mark(root.path(), &a).unwrap();
        assert_eq!(pending(root.path()), vec![a]);
    }
}
