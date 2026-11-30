//! The root marker that makes a slot's page-storage purge crash-safe.
//!
//! A slot wipe destroys the slot's data directory, but the page's own
//! `localStorage` keys and IndexedDB databases live in the one shared WebView
//! profile. The host records each wiped slot here before its directory goes;
//! at boot the page clears those slots' page storage, acknowledges them, and
//! only then binds. A page that dies mid-purge leaves its ids in the file, so
//! the next boot retries. A purge the WebView keeps failing (a damaged profile)
//! must not keep the account from ever opening: each bind the purge refuses is
//! counted with the id, and after [`MAX_BIND_REFUSALS`] the slot's page storage
//! moves to a fresh namespace (its storage epoch rises, `web-storage-epochs.json`)
//! and the account binds there (never-brick D03). The page never reads the old
//! account's keys or databases: they stay where the page could not delete them,
//! under the old namespace no page opens again.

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

/// The root file holding each slot's page-storage epoch (absent: epoch 0).
pub(crate) const WEB_STORAGE_EPOCH_FILE: &str = "web-storage-epochs.json";

/// One purge update at a time: a start sweep, a removal and the page's ack rewrite one file.
static PURGE_LOCK: Mutex<()> = Mutex::new(());

/// Binds a slot's pending purge refuses before the purge is given up and the slot binds.
pub(crate) const MAX_BIND_REFUSALS: u32 = 3;

/// One pending slot and the binds its purge refused so far.
type Entry = (SlotId, u32);

fn purge_path(root: &Path) -> PathBuf {
    root.join(WEB_STORAGE_PURGE_FILE)
}

/// Reads the slots still waiting. A list that cannot be named is no list: the page cannot
/// clear a slot it was not told about, and the next wipe writes a complete one.
pub(crate) fn pending(root: &Path) -> Vec<SlotId> {
    let _held = PURGE_LOCK.lock_unpoisoned();
    match read(root) {
        Ok(entries) => entries.into_iter().map(|(slot, _)| slot).collect(),
        Err(error) => {
            tracing::warn!(%error, "the page storage purge list is unreadable");
            Vec::new()
        }
    }
}

/// The epochs file's entry for every slot it does not name: the floor a rebuilt file starts at.
const EPOCH_FLOOR: &str = "*";

/// The highest epoch this root ever handed out, kept beside the epochs file so a rebuild never
/// reuses one (also within one second, or after the clock was set back).
pub(crate) const WEB_STORAGE_EPOCH_FLOOR_FILE: &str = "web-storage-epoch-floor.json";

/// Fresh epochs this process handed out because the epochs file could not be read, by root and
/// slot: a slot keeps its fresh namespace for the rest of the process.
static FALLBACK_EPOCHS: Mutex<Vec<(PathBuf, SlotId, u32)>> = Mutex::new(Vec::new());
/// The highest fresh epoch this process handed out, for when the floor file cannot be kept.
static PROCESS_FLOOR: Mutex<u32> = Mutex::new(0);

/// An epoch no slot of `root` ever used: above the kept floor, the clock's seconds (above any
/// counted epoch) and every fresh epoch of this process. Recorded as the new floor.
fn fresh_epoch(root: &Path) -> u32 {
    let floor_path = root.join(WEB_STORAGE_EPOCH_FLOOR_FILE);
    let kept = read_settings_file::<u32>(&floor_path)
        .ok()
        .flatten()
        .unwrap_or(0);
    let seconds =
        u32::try_from(hub_core::time::unix_now_ms_saturating() / 1_000).unwrap_or(u32::MAX);
    let mut process = PROCESS_FLOOR.lock_unpoisoned();
    let fresh = kept.max(seconds).max(*process).saturating_add(1);
    *process = fresh;
    if let Err(error) = write_settings_file(&floor_path, &fresh) {
        tracing::warn!(%error, "the page storage epoch floor was not kept");
    }
    fresh
}

/// Records `epoch` as handed out: the floor never falls below it.
fn note_issued(root: &Path, epoch: u32) {
    let floor_path = root.join(WEB_STORAGE_EPOCH_FLOOR_FILE);
    let kept = read_settings_file::<u32>(&floor_path)
        .ok()
        .flatten()
        .unwrap_or(0);
    if epoch > kept
        && let Err(error) = write_settings_file(&floor_path, &epoch)
    {
        tracing::warn!(%error, "the page storage epoch floor was not kept");
    }
}

/// The page-storage epoch of `slot`: the namespace its keys and databases live under. It never
/// falls back to the old namespace and never keeps the account from opening: a damaged file is
/// rebuilt with a floor no slot ever used, and a file that cannot be read at all gives the slot
/// a fresh epoch for the rest of the process.
pub(crate) fn epoch(root: &Path, slot: &SlotId) -> u32 {
    let _held = PURGE_LOCK.lock_unpoisoned();
    match read_epochs(root) {
        Ok(epochs) => epoch_of(&epochs, slot),
        Err(error) => fallback_epoch(root, slot, &error),
    }
}

/// The slot's fresh epoch while the epochs file cannot be read: one per slot per process.
fn fallback_epoch(root: &Path, slot: &SlotId, error: &io::Error) -> u32 {
    let mut fallbacks = FALLBACK_EPOCHS.lock_unpoisoned();
    if let Some((_, _, epoch)) = fallbacks
        .iter()
        .find(|(held_root, held, _)| held_root == root && held == slot)
    {
        return *epoch;
    }
    let fresh = fresh_epoch(root);
    tracing::warn!(%error, epoch = fresh, "the page storage epochs are unreadable; a fresh namespace");
    fallbacks.push((root.to_path_buf(), slot.clone(), fresh));
    fresh
}

fn epoch_of(epochs: &[(String, u32)], slot: &SlotId) -> u32 {
    let entry = |name: &str| {
        epochs
            .iter()
            .find(|(held, _)| held == name)
            .map(|(_, epoch)| *epoch)
    };
    entry(slot.as_str())
        .or_else(|| entry(EPOCH_FLOOR))
        .unwrap_or(0)
}

fn read_epochs(root: &Path) -> io::Result<Vec<(String, u32)>> {
    let path = root.join(WEB_STORAGE_EPOCH_FILE);
    match read_settings_file::<Vec<(String, u32)>>(&path) {
        Ok(epochs) => Ok(epochs.unwrap_or_default()),
        Err(SettingsFileError::Parse(error)) => {
            let floor = fresh_epoch(root);
            tracing::warn!(%error, floor, "the page storage epochs were damaged; every slot moves on");
            let rebuilt = vec![(EPOCH_FLOOR.to_owned(), floor)];
            write_settings_file(&path, &rebuilt)?;
            Ok(rebuilt)
        }
        Err(SettingsFileError::Io(error)) => Err(error),
        Err(error @ SettingsFileError::NeedsNewerApp { .. }) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            error.to_string(),
        )),
    }
}

/// Moves `slot` to its next page-storage epoch; while the epochs file cannot be read, to a
/// fresh epoch for the rest of the process.
fn bump_epoch(root: &Path, slot: &SlotId) -> u32 {
    let written = read_epochs(root).and_then(|mut epochs| {
        let next = epoch_of(&epochs, slot).saturating_add(1);
        epochs.retain(|(held, _)| held != slot.as_str());
        epochs.push((slot.as_str().to_owned(), next));
        write_settings_file(&root.join(WEB_STORAGE_EPOCH_FILE), &epochs)?;
        note_issued(root, next);
        Ok(next)
    });
    match written {
        Ok(next) => next,
        Err(error) => {
            let fresh = fresh_epoch(root);
            tracing::warn!(%error, epoch = fresh, "the page storage epochs are unwritable; a fresh namespace");
            let mut fallbacks = FALLBACK_EPOCHS.lock_unpoisoned();
            fallbacks.retain(|(held_root, held, _)| !(held_root == root && held == slot));
            fallbacks.push((root.to_path_buf(), slot.clone(), fresh));
            fresh
        }
    }
}

/// Test-only: sets `slot`'s epoch to `epoch` in the file and the floor.
#[cfg(test)]
fn bump_epoch_for_test(root: &Path, slot: &SlotId, epoch: u32) {
    let mut epochs = read_epochs(root).unwrap();
    epochs.retain(|(held, _)| held != slot.as_str());
    epochs.push((slot.as_str().to_owned(), epoch));
    write_settings_file(&root.join(WEB_STORAGE_EPOCH_FILE), &epochs).unwrap();
    note_issued(root, epoch);
}

/// Counts one bind the pending purge of `slot` refused. Answers whether the bind stays
/// refused: after [`MAX_BIND_REFUSALS`] the purge is given up (the page could not delete
/// the storage), the slot moves to a fresh storage epoch, the id leaves the list and the
/// slot binds under the new namespace.
pub(crate) fn refuse_bind(root: &Path, slot: &SlotId) -> io::Result<bool> {
    let _held = PURGE_LOCK.lock_unpoisoned();
    let mut entries = read(root)?;
    let Some(index) = entries.iter().position(|(pending, _)| pending == slot) else {
        return Ok(false);
    };
    let refusals = entries[index].1.saturating_add(1);
    if refusals >= MAX_BIND_REFUSALS {
        tracing::warn!(
            slot = slot.as_str(),
            "the page could not clear this slot's storage; it moves to a fresh namespace"
        );
        bump_epoch(root, slot);
        entries.remove(index);
        store(root, &entries)?;
        return Ok(false);
    }
    entries[index].1 = refusals;
    write(root, &entries)?;
    Ok(true)
}

/// Records that `slot`'s page storage must go. A damaged list is replaced: only its ids
/// could name a purge, and they are gone. A newer file is refused by the writer.
pub(crate) fn mark(root: &Path, slot: &SlotId) -> io::Result<()> {
    let _held = PURGE_LOCK.lock_unpoisoned();
    let mut entries = read_for_update(root)?;
    if entries.iter().any(|(pending, _)| pending == slot) {
        return Ok(());
    }
    entries.push((slot.clone(), 0));
    write(root, &entries)
}

/// Removes an id this process marked but never wiped: the account stays, so its page storage
/// must stay too.
pub(crate) fn discard(root: &Path, slot: &SlotId) -> io::Result<()> {
    let _held = PURGE_LOCK.lock_unpoisoned();
    let mut entries = read_for_update(root)?;
    let before = entries.len();
    entries.retain(|(pending, _)| pending != slot);
    if entries.len() == before {
        return Ok(());
    }
    store(root, &entries)
}

/// Removes the ids the page cleared. Every other id stays pending for the next boot.
pub(crate) fn acknowledge(root: &Path, slots: &[SlotId]) -> io::Result<()> {
    let _held = PURGE_LOCK.lock_unpoisoned();
    let mut entries = read(root)?;
    let before = entries.len();
    entries.retain(|(pending, _)| !slots.contains(pending));
    if entries.len() == before {
        return Ok(());
    }
    store(root, &entries)
}

fn read(root: &Path) -> io::Result<Vec<Entry>> {
    let path = purge_path(root);
    let values = match read_settings_file::<Vec<(String, u32)>>(&path) {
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
    let mut entries: Vec<Entry> = Vec::new();
    for (value, refusals) in values {
        if let Ok(slot) = SlotId::parse(&value)
            && !entries.iter().any(|(pending, _)| *pending == slot)
        {
            entries.push((slot, refusals));
        }
    }
    Ok(entries)
}

/// A damaged list cannot name any purge, so the next mark starts a complete one.
fn read_for_update(root: &Path) -> io::Result<Vec<Entry>> {
    match read(root) {
        Ok(slots) => Ok(slots),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            tracing::warn!(%error, "the page storage purge list is damaged; it is replaced");
            Ok(Vec::new())
        }
        Err(error) => Err(error),
    }
}

fn write(root: &Path, entries: &[Entry]) -> io::Result<()> {
    let values = entries
        .iter()
        .map(|(slot, refusals)| (slot.as_str(), *refusals))
        .collect::<Vec<(&str, u32)>>();
    write_settings_file(&purge_path(root), &values)
}

/// Writes `entries`, or removes the file when none is left.
fn store(root: &Path, entries: &[Entry]) -> io::Result<()> {
    if entries.is_empty() {
        remove_list(root)
    } else {
        write(root, entries)
    }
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

    /// D03 (never-brick): a purge the page can never finish refuses only a bounded number
    /// of binds, then the slot binds and the id leaves the list.
    /// Re-review: an epochs file that cannot be read (a folder in its place, no permission)
    /// still opens the account, in a namespace it never used, the same one for the rest of the
    /// process; it never falls back to the old namespace.
    #[test]
    fn an_unreadable_epochs_file_opens_a_fresh_namespace() {
        let root = tempfile::tempdir().unwrap();
        let a = slot("0123456789abcdef");
        let now_seconds = u32::try_from(hub_core::time::unix_now_ms_saturating() / 1_000).unwrap();
        fs::create_dir(root.path().join(WEB_STORAGE_EPOCH_FILE)).unwrap();
        let fresh = epoch(root.path(), &a);
        assert!(
            fresh > now_seconds,
            "above every epoch the slot can have used"
        );
        assert_eq!(epoch(root.path(), &a), fresh, "stable within the process");
        // A purge that keeps failing still gives up and binds.
        mark(root.path(), &a).unwrap();
        for _ in 1..MAX_BIND_REFUSALS {
            assert!(refuse_bind(root.path(), &a).unwrap());
        }
        assert!(!refuse_bind(root.path(), &a).unwrap());
        assert!(epoch(root.path(), &a) > fresh, "the give-up moves on again");
    }

    /// Re-review: rebuilding a damaged file never reuses an epoch, also within one second or
    /// after the clock is set back.
    #[test]
    fn a_rebuilt_epochs_file_never_reuses_an_epoch() {
        let root = tempfile::tempdir().unwrap();
        let a = slot("0123456789abcdef");
        let path = root.path().join(WEB_STORAGE_EPOCH_FILE);
        fs::write(&path, b"{ torn").unwrap();
        let first = epoch(root.path(), &a);
        fs::write(&path, b"{ torn again").unwrap();
        let second = epoch(root.path(), &a);
        assert!(
            second > first,
            "a second rebuild in the same second moves on"
        );
        // An epoch far above the clock (as a clock set back would leave) is never reused.
        let far =
            u32::try_from(hub_core::time::unix_now_ms_saturating() / 1_000).unwrap() + 1_000_000;
        bump_epoch_for_test(root.path(), &a, far);
        fs::write(&path, b"{ torn once more").unwrap();
        assert!(epoch(root.path(), &a) > far);
    }

    #[test]
    fn a_purge_that_keeps_failing_stops_refusing_the_bind() {
        let root = tempfile::tempdir().unwrap();
        let a = slot("0123456789abcdef");
        let b = slot("fedcba9876543210");
        mark(root.path(), &a).unwrap();
        mark(root.path(), &b).unwrap();
        for _ in 1..MAX_BIND_REFUSALS {
            assert!(refuse_bind(root.path(), &a).unwrap());
        }
        assert_eq!(epoch(root.path(), &a), 0);
        assert!(!refuse_bind(root.path(), &a).unwrap(), "given up");
        assert_eq!(
            pending(root.path()),
            vec![b.clone()],
            "only the other id stays"
        );
        assert_eq!(
            epoch(root.path(), &a),
            1,
            "a fresh namespace, never the old data"
        );
        assert_eq!(epoch(root.path(), &b), 0);
        assert!(!refuse_bind(root.path(), &a).unwrap());
    }
}
