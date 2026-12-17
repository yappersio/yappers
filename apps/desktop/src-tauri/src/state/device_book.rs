//! The account's devices as this machine knows them, beyond what the account's own records say
//! (test round 1, the device panel).
//!
//! The account's records name a device by its ids and status alone. The device panel also shows a
//! name, a platform, when the device was added and when it was last active. None of those is in
//! the account's records, so each comes from what this machine itself saw:
//!
//! - **Name and platform** are this device's own: the host name and the operating system of the
//!   machine, read once as the state opens ([`local_machine`]). Another device's name and
//!   platform sit on that machine alone and nothing carries them between the account's devices,
//!   so here they are unknown (`null`).
//! - **Added** is when this machine saw the device join the account, recorded in
//!   `device-book.json` in the data directory (written durably, `settings_file.rs`): this device
//!   at its first snapshot as a ready account, which follows its creation, its import or its
//!   pairing at once, and a device this machine approved, at the approval. A device the book
//!   lacks (a lost or unreadable book), or that another device added, has no time (`null`).
//! - **Last active** is this device's own, and it is now. Nothing the desktop can read observes
//!   another device's activity, so that is unknown (`null`).
//!
//! - **Removal** (#180) is where a removal this machine started stands while it runs in the
//!   background: waiting for friends' re-syncs before it signs, publishing after it signed, or
//!   failed. It is written durably with the book before the removal answers `pending`, so a quit
//!   during the wait leaves it visible: the next start shows an unfinished removal as failed,
//!   never as a normal active device.
//!
//! The book is a convenience, never fatal: a file that does not read or parse is logged and
//! taken as empty, and a write that fails is logged and kept for this run.

use hub_core::sync::LockExt;
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use serde::{Deserialize, Serialize};

use super::settings_file::{read_sealed_settings_file, write_sealed_settings_file};

/// Where the book persists, in the data directory.
const DEVICE_BOOK_FILE: &str = "device-book.json";

/// The most devices the book keeps; the oldest goes first. An account has a handful.
const MAX_BOOKED_DEVICES: usize = 64;

/// The most removals the book keeps; the oldest goes first. An account has a handful.
const MAX_BOOKED_REMOVALS: usize = 64;

/// The longest host name shown, in characters.
const MAX_HOST_NAME_CHARS: usize = 64;

/// One device this machine saw join the account, and when: `None` for one the book lacked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BookedDevice {
    device_id: String,
    device_generation: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    added_at_ms: Option<u64>,
    /// #34: until when "I still use it" silences the device's unused flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kept_until_ms: Option<u64>,
}

impl BookedDevice {
    fn new(device_id: &str, device_generation: u32) -> Self {
        Self {
            device_id: device_id.to_owned(),
            device_generation,
            added_at_ms: None,
            kept_until_ms: None,
        }
    }
}

/// The book as `device-book.json` holds it (see the module doc).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredDeviceBook {
    devices: Vec<BookedDevice>,
    /// Removals this machine started, with where each stands.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removals: Vec<StoredRemoval>,
}

/// One removal this machine started, as `device-book.json` holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredRemoval {
    device_id: String,
    device_generation: u32,
    state: DeviceRemoval,
}

impl StoredDeviceBook {
    fn find(&self, device_id: &str, device_generation: u32) -> Option<&BookedDevice> {
        self.devices.iter().find(|booked| {
            booked.device_id == device_id && booked.device_generation == device_generation
        })
    }

    fn holds(&self, device_id: &str, device_generation: u32) -> bool {
        self.find(device_id, device_generation).is_some()
    }

    fn removal(&self, device_id: &str, device_generation: u32) -> Option<DeviceRemoval> {
        self.removals
            .iter()
            .find(|removal| {
                removal.device_id == device_id && removal.device_generation == device_generation
            })
            .map(|removal| removal.state)
    }

    /// Adds a device the book does not hold yet, dropping the oldest at the bound; `true` when it
    /// added one.
    fn insert(&mut self, booked: BookedDevice) -> bool {
        if self.holds(&booked.device_id, booked.device_generation) {
            return false;
        }
        if self.devices.len() >= MAX_BOOKED_DEVICES {
            self.devices.remove(0);
        }
        self.devices.push(booked);
        true
    }
}

/// What a device's snapshot shows beyond its ids and status (see the module doc).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DeviceDetails {
    /// The machine's host name, for this device only.
    pub(crate) name: Option<String>,
    /// The operating system (`std::env::consts::OS`), for this device only.
    pub(crate) platform: Option<String>,
    /// When this machine saw the device join the account.
    pub(crate) added_at_ms: Option<u64>,
    /// The last time the device was seen active: now for this device; another's from its
    /// declarations its siblings share (`hub_app::own_devices`).
    pub(crate) last_active_at_ms: Option<u64>,
    /// #34: another device not seen for 14 days, unless "I still use it".
    pub(crate) unused: bool,
    /// #84: on a restored device, another device not seen since this restore, unless "I still use it".
    pub(crate) unseen_since_restore: bool,
    /// #34: another device not seen for 30 days: this device stops dialing it.
    pub(crate) inactive: bool,
    /// #180: where a removal this machine started stands, while it runs.
    pub(crate) removal: Option<DeviceRemoval>,
}

/// #180: a device removal running in the background.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DeviceRemoval {
    /// Friendships resting on the device re-sync first; the removal is not signed yet.
    Removing,
    /// The removal is signed and durable here; the account network is publishing it.
    Publishing,
    /// The removal could not be signed; the device stays on the account.
    Failed,
}

impl DeviceRemoval {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Removing => "removing",
            Self::Publishing => "publishing",
            Self::Failed => "failed",
        }
    }
}

/// This machine's record of the account's devices (see the module doc), held by
/// [`DesktopState`](super::DesktopState).
pub(crate) struct DeviceBook {
    path: PathBuf,
    stored: Mutex<StoredDeviceBook>,
}

impl DeviceBook {
    /// The book read back from `data_dir`. `local`, the ids of this device when the account
    /// exists already, is booked without a time when the book lacks this device (a lost or
    /// unreadable book): when it was added is not known. A removal a quit interrupted shows as
    /// failed, so the device never reads as a normal active one.
    pub(super) fn open(data_dir: &Path, local: Option<(String, u32)>) -> Self {
        let path = data_dir.join(DEVICE_BOOK_FILE);
        let mut stored = match read_sealed_settings_file::<StoredDeviceBook>(&path) {
            Ok(stored) => stored.unwrap_or_default(),
            Err(error) => {
                eprintln!("Hub desktop device book unreadable, its dates are lost: {error}");
                StoredDeviceBook::default()
            }
        };
        let missing = local.is_some_and(|(device_id, device_generation)| {
            stored.insert(BookedDevice::new(&device_id, device_generation))
        });
        // An unfinished removal (waiting for friends, or not published yet) cannot be resumed
        // without the root the person unlocked for it: the next start shows it as failed so the
        // device list offers a retry instead of hiding the removal.
        let mut interrupted = false;
        for removal in &mut stored.removals {
            if removal.state != DeviceRemoval::Failed {
                removal.state = DeviceRemoval::Failed;
                interrupted = true;
            }
        }
        if missing || interrupted {
            save(&path, &stored);
        }
        // Read the machine now, so a snapshot never waits on it.
        local_machine();
        Self {
            path,
            stored: Mutex::new(stored),
        }
    }

    /// Imports a salvaged book through its typed reader and writer; whether it did. The salvaged
    /// devices are merged into the live ones, so a live date or "I still use it" is never
    /// replaced; a salvaged time fills only a live entry that has none. This device is booked
    /// without a time when the copy lacks it, as the open does. Salvaged removals are left out:
    /// they describe a removal the old machine started, not this one.
    pub(super) fn import_salvaged(&self, from: &Path, local: Option<(String, u32)>) -> bool {
        let Ok(Some(salvaged)) = read_sealed_settings_file::<StoredDeviceBook>(from) else {
            return false;
        };
        let mut stored = self.stored.lock_unpoisoned();
        let mut changed = false;
        for booked in salvaged.devices {
            match stored.devices.iter_mut().find(|live| {
                live.device_id == booked.device_id
                    && live.device_generation == booked.device_generation
            }) {
                Some(live) => {
                    if live.added_at_ms.is_none() && booked.added_at_ms.is_some() {
                        live.added_at_ms = booked.added_at_ms;
                        changed = true;
                    }
                    if live.kept_until_ms.is_none() && booked.kept_until_ms.is_some() {
                        live.kept_until_ms = booked.kept_until_ms;
                        changed = true;
                    }
                }
                None => changed |= stored.insert(booked),
            }
        }
        if let Some((device_id, device_generation)) = local {
            changed |= stored.insert(BookedDevice::new(&device_id, device_generation));
        }
        if changed {
            save(&self.path, &stored);
        }
        true
    }

    /// #180: marks where the removal of each of `devices` stands; `None` clears it. Written to
    /// the book before this returns, so a quit cannot forget a removal that is still running.
    pub(crate) fn set_removal(&self, devices: &[(String, u32)], removal: Option<DeviceRemoval>) {
        let mut stored = self.stored.lock_unpoisoned();
        let mut changed = false;
        for device in devices {
            let before = stored.removals.len();
            stored
                .removals
                .retain(|kept| kept.device_id != device.0 || kept.device_generation != device.1);
            changed |= stored.removals.len() != before;
            if let Some(state) = removal {
                if stored.removals.len() >= MAX_BOOKED_REMOVALS {
                    stored.removals.remove(0);
                }
                stored.removals.push(StoredRemoval {
                    device_id: device.0.clone(),
                    device_generation: device.1,
                    state,
                });
                changed = true;
            }
        }
        if changed {
            save(&self.path, &stored);
        }
    }

    /// #180: where the removal of a device stands, while one runs or after it failed.
    pub(crate) fn removal(&self, device_id: &str, device_generation: u32) -> Option<DeviceRemoval> {
        self.stored
            .lock_unpoisoned()
            .removal(device_id, device_generation)
    }

    /// Records that this machine saw the device join the account at `at_ms`. The first record of a
    /// device stays: a device already booked, with a time or without, is left as it is.
    pub(crate) fn note_added(&self, device_id: &str, device_generation: u32, at_ms: u64) {
        let mut stored = self.stored.lock_unpoisoned();
        let added = stored.insert(BookedDevice {
            added_at_ms: Some(at_ms),
            ..BookedDevice::new(device_id, device_generation)
        });
        if added {
            save(&self.path, &stored);
        }
    }

    /// "I still use it": the device's unused flag stays off until `until_ms`.
    pub(crate) fn keep(&self, device_id: &str, device_generation: u32, until_ms: u64) {
        let mut stored = self.stored.lock_unpoisoned();
        stored.insert(BookedDevice::new(device_id, device_generation));
        if let Some(booked) = stored.devices.iter_mut().find(|booked| {
            booked.device_id == device_id && booked.device_generation == device_generation
        }) {
            booked.kept_until_ms = Some(until_ms);
        }
        save(&self.path, &stored);
    }

    /// Whether "I still use it" silences the device at `now_ms`.
    pub(crate) fn kept(&self, device_id: &str, device_generation: u32, now_ms: u64) -> bool {
        self.stored
            .lock_unpoisoned()
            .find(device_id, device_generation)
            .and_then(|booked| booked.kept_until_ms)
            .is_some_and(|until| until > now_ms)
    }

    /// What the snapshot shows of a device beyond its ids and status, at `now_ms`.
    pub(crate) fn details(
        &self,
        device_id: &str,
        device_generation: u32,
        is_local: bool,
        now_ms: u64,
    ) -> DeviceDetails {
        let stored = self.stored.lock_unpoisoned();
        let added_at_ms = stored
            .find(device_id, device_generation)
            .and_then(|booked| booked.added_at_ms);
        if !is_local {
            return DeviceDetails {
                added_at_ms,
                removal: stored.removal(device_id, device_generation),
                ..DeviceDetails::default()
            };
        }
        drop(stored);
        let machine = local_machine();
        DeviceDetails {
            name: machine.name.clone(),
            platform: Some(machine.platform.to_owned()),
            added_at_ms,
            last_active_at_ms: Some(now_ms),
            ..DeviceDetails::default()
        }
    }
}

/// Persists `stored`. A failure is logged and changes nothing else: the dates are a convenience.
fn save(path: &Path, stored: &StoredDeviceBook) {
    if let Err(error) = write_sealed_settings_file(path, stored) {
        eprintln!("Hub desktop device book was not saved: {error}");
    }
}

/// This machine's name and platform, for its declarations to its siblings (#34/#81). A machine
/// without a readable host name uses its platform as a nonempty name fallback.
pub(crate) fn local_label() -> (String, &'static str) {
    let machine = local_machine();
    (
        device_name_or_platform(machine.name.clone(), machine.platform),
        machine.platform,
    )
}

/// A nonempty device name: the cleaned host name when there is one, else the platform name, else
/// a last-resort word so startup, pairing and reset never declare an empty name.
fn device_name_or_platform(host_name: Option<String>, platform: &str) -> String {
    host_name
        .and_then(|raw| clean_host_name(&raw))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| {
            let platform = platform.trim();
            if platform.is_empty() {
                "Device".to_owned()
            } else {
                platform.to_owned()
            }
        })
}

/// The machine this app runs on.
struct LocalMachine {
    platform: &'static str,
    name: Option<String>,
}

/// The machine, read once: its operating system and its host name.
fn local_machine() -> &'static LocalMachine {
    static MACHINE: OnceLock<LocalMachine> = OnceLock::new();
    MACHINE.get_or_init(|| LocalMachine {
        platform: std::env::consts::OS,
        name: system_host_name().and_then(|raw| clean_host_name(&raw)),
    })
}

/// `raw` without control characters, trimmed and cut at [`MAX_HOST_NAME_CHARS`] characters;
/// `None` when nothing is left.
fn clean_host_name(raw: &str) -> Option<String> {
    let printable: String = raw
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    let name: String = printable.trim().chars().take(MAX_HOST_NAME_CHARS).collect();
    let name = name.trim_end().to_owned();
    (!name.is_empty()).then_some(name)
}

/// The host name the system gives: Windows names the computer in `COMPUTERNAME`.
#[cfg(windows)]
fn system_host_name() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}

/// The host name the system gives: macOS keeps the name a person gave the Mac
/// (`scutil --get ComputerName`, "Caner's MacBook Pro") apart from its network name.
#[cfg(target_os = "macos")]
fn system_host_name() -> Option<String> {
    command_output("scutil", &["--get", "ComputerName"]).or_else(|| command_output("hostname", &[]))
}

/// The output of `program`, when it ran and succeeded.
#[cfg(target_os = "macos")]
fn command_output(program: &str, arguments: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program)
        .args(arguments)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The host name the system gives: the kernel's, then the file that sets it, then the shell's.
#[cfg(all(unix, not(target_os = "macos")))]
fn system_host_name() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .or_else(|_| std::fs::read_to_string("/etc/hostname"))
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
}

/// A platform with none of those has no host name to read.
#[cfg(not(any(windows, unix)))]
fn system_host_name() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL_ID: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
    const OTHER_ID: &str = "3fa9c2b1d0e43fa9c2b1d0e43fa9c2b1d0e43fa9c2b1d0e43fa9c2b1d0e4aaaa";

    fn ids(device_id: &str, device_generation: u32) -> Option<(String, u32)> {
        Some((device_id.to_owned(), device_generation))
    }

    /// When the book says the device was added, however it is shown.
    fn added_at(book: &DeviceBook, device_id: &str, device_generation: u32) -> Option<u64> {
        book.details(device_id, device_generation, false, 1)
            .added_at_ms
    }

    #[test]
    fn a_time_is_kept_across_restarts_and_the_first_one_stays() {
        let directory = tempfile::tempdir().unwrap();
        let book = DeviceBook::open(directory.path(), None);
        book.note_added(OTHER_ID, 2, 1_000);
        book.note_added(OTHER_ID, 2, 9_000);
        assert_eq!(added_at(&book, OTHER_ID, 2), Some(1_000));
        drop(book);

        let reopened = DeviceBook::open(directory.path(), None);
        assert_eq!(added_at(&reopened, OTHER_ID, 2), Some(1_000));
        // Another key version of the same device is another device, with no time of its own.
        assert_eq!(added_at(&reopened, OTHER_ID, 3), None);
    }

    #[test]
    fn a_salvaged_book_is_merged_and_never_replaces_a_live_entry() {
        let directory = tempfile::tempdir().unwrap();
        let book = DeviceBook::open(directory.path(), None);
        book.note_added(OTHER_ID, 1, 1_000);
        book.set_removal(&[(OTHER_ID.to_owned(), 1)], Some(DeviceRemoval::Failed));
        let salvaged_path = directory.path().join("salvaged-device-book.json");
        write_sealed_settings_file(
            &salvaged_path,
            &StoredDeviceBook {
                devices: vec![
                    BookedDevice {
                        device_id: OTHER_ID.to_owned(),
                        device_generation: 1,
                        added_at_ms: Some(9_000),
                        kept_until_ms: Some(8_000),
                    },
                    BookedDevice {
                        device_id: "new-device".to_owned(),
                        device_generation: 2,
                        added_at_ms: Some(2_000),
                        kept_until_ms: None,
                    },
                ],
                removals: Vec::new(),
            },
        )
        .unwrap();

        assert!(book.import_salvaged(&salvaged_path, None));

        assert_eq!(
            added_at(&book, OTHER_ID, 1),
            Some(1_000),
            "the live date stays"
        );
        assert!(
            book.kept(OTHER_ID, 1, 2_000,),
            "the salvaged keep fills the live entry"
        );
        assert_eq!(added_at(&book, "new-device", 2), Some(2_000));
        assert_eq!(
            book.removal(OTHER_ID, 1),
            Some(DeviceRemoval::Failed),
            "a live removal is kept"
        );
    }

    #[test]
    fn i_still_use_it_silences_a_device_for_thirty_days() {
        let directory = tempfile::tempdir().unwrap();
        let book = DeviceBook::open(directory.path(), None);
        let now = 10_000;
        let until = now + 30 * 24 * 60 * 60 * 1_000;
        book.keep(OTHER_ID, 1, until);
        assert!(book.kept(OTHER_ID, 1, now));
        assert!(book.kept(OTHER_ID, 1, until - 1));
        assert!(!book.kept(OTHER_ID, 1, until));
        drop(book);
        let reopened = DeviceBook::open(directory.path(), None);
        assert!(
            reopened.kept(OTHER_ID, 1, now + 1),
            "the keep is remembered across restarts"
        );
    }

    #[test]
    fn a_device_the_book_lacks_has_no_time_and_keeps_none() {
        let directory = tempfile::tempdir().unwrap();
        let book = DeviceBook::open(directory.path(), ids(LOCAL_ID, 1));
        assert_eq!(added_at(&book, LOCAL_ID, 1), None);
        // Its first ready snapshot after a lost book must not stamp it as new.
        book.note_added(LOCAL_ID, 1, 7_000);
        assert_eq!(added_at(&book, LOCAL_ID, 1), None);
        drop(book);

        let reopened = DeviceBook::open(directory.path(), ids(LOCAL_ID, 1));
        assert_eq!(added_at(&reopened, LOCAL_ID, 1), None);
    }

    #[test]
    fn a_device_created_after_the_book_is_stamped_at_its_first_ready_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        // No account existed as the state opened.
        let book = DeviceBook::open(directory.path(), None);
        assert_eq!(added_at(&book, LOCAL_ID, 1), None);
        book.note_added(LOCAL_ID, 1, 4_000);
        assert_eq!(added_at(&book, LOCAL_ID, 1), Some(4_000));
    }

    #[test]
    fn this_device_reports_its_machine_and_now_and_another_only_what_was_booked() {
        let directory = tempfile::tempdir().unwrap();
        let book = DeviceBook::open(directory.path(), None);
        book.note_added(LOCAL_ID, 1, 1_000);
        book.note_added(OTHER_ID, 1, 2_000);

        let local = book.details(LOCAL_ID, 1, true, 50_000);
        assert_eq!(local.platform.as_deref(), Some(std::env::consts::OS));
        assert_eq!(local.name, local_machine().name);
        assert_eq!(local.added_at_ms, Some(1_000));
        assert_eq!(local.last_active_at_ms, Some(50_000));

        let other = book.details(OTHER_ID, 1, false, 50_000);
        assert_eq!(
            other,
            DeviceDetails {
                name: None,
                platform: None,
                added_at_ms: Some(2_000),
                last_active_at_ms: None,
                ..DeviceDetails::default()
            }
        );
        assert_eq!(
            book.details("unknown", 1, false, 50_000),
            DeviceDetails::default()
        );
    }

    #[test]
    fn a_book_that_does_not_read_is_taken_as_empty_and_replaced() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join(DEVICE_BOOK_FILE), b"{ not json").unwrap();
        let book = DeviceBook::open(directory.path(), ids(LOCAL_ID, 1));
        assert_eq!(added_at(&book, OTHER_ID, 1), None);
        book.note_added(OTHER_ID, 1, 3_000);

        let reopened = DeviceBook::open(directory.path(), None);
        assert_eq!(added_at(&reopened, OTHER_ID, 1), Some(3_000));
    }

    #[test]
    fn the_book_is_bounded_and_forgets_the_oldest_device_first() {
        let directory = tempfile::tempdir().unwrap();
        let book = DeviceBook::open(directory.path(), None);
        for index in 0..(MAX_BOOKED_DEVICES as u32 + 5) {
            book.note_added(&format!("device-{index}"), 1, u64::from(index) + 1);
        }
        let booked = book.stored.lock().unwrap().devices.len();
        assert_eq!(booked, MAX_BOOKED_DEVICES);
        assert_eq!(added_at(&book, "device-0", 1), None);
        assert_eq!(added_at(&book, "device-4", 1), None);
        assert_eq!(added_at(&book, "device-5", 1), Some(6));
        let newest = format!("device-{}", MAX_BOOKED_DEVICES + 4);
        assert!(added_at(&book, &newest, 1).is_some());
    }

    #[test]
    fn a_pending_removal_is_kept_across_a_restart_as_failed() {
        let directory = tempfile::tempdir().unwrap();
        let book = DeviceBook::open(directory.path(), None);
        book.set_removal(&[(OTHER_ID.to_owned(), 2)], Some(DeviceRemoval::Removing));
        assert_eq!(
            book.removal(OTHER_ID, 2),
            Some(DeviceRemoval::Removing),
            "the intent is durable before the removal answers pending"
        );
        drop(book);

        let reopened = DeviceBook::open(directory.path(), None);
        assert_eq!(reopened.removal(OTHER_ID, 2), Some(DeviceRemoval::Failed));
    }

    #[test]
    fn a_failed_removal_is_kept_until_it_is_cleared() {
        let directory = tempfile::tempdir().unwrap();
        let book = DeviceBook::open(directory.path(), None);
        book.set_removal(&[(OTHER_ID.to_owned(), 2)], Some(DeviceRemoval::Failed));
        drop(book);

        let reopened = DeviceBook::open(directory.path(), None);
        assert_eq!(reopened.removal(OTHER_ID, 2), Some(DeviceRemoval::Failed));

        reopened.set_removal(&[(OTHER_ID.to_owned(), 2)], None);
        drop(reopened);
        let cleared = DeviceBook::open(directory.path(), None);
        assert_eq!(cleared.removal(OTHER_ID, 2), None);
    }

    #[test]
    fn a_signed_but_unpublished_removal_also_reports_failed_after_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let book = DeviceBook::open(directory.path(), None);
        book.set_removal(&[(OTHER_ID.to_owned(), 2)], Some(DeviceRemoval::Publishing));
        drop(book);

        let reopened = DeviceBook::open(directory.path(), None);
        assert_eq!(reopened.removal(OTHER_ID, 2), Some(DeviceRemoval::Failed));
    }

    #[test]
    fn the_removal_book_is_bounded_and_forgets_the_oldest_first() {
        let directory = tempfile::tempdir().unwrap();
        let book = DeviceBook::open(directory.path(), None);
        for index in 0..(MAX_BOOKED_REMOVALS as u32 + 5) {
            book.set_removal(
                &[(format!("device-{index}"), 1)],
                Some(DeviceRemoval::Failed),
            );
        }
        assert_eq!(
            book.stored.lock().unwrap().removals.len(),
            MAX_BOOKED_REMOVALS
        );
        assert_eq!(book.removal("device-0", 1), None);
        assert_eq!(book.removal("device-4", 1), None);
        assert_eq!(book.removal("device-5", 1), Some(DeviceRemoval::Failed));
    }

    #[test]
    fn a_host_name_is_printable_trimmed_and_bounded() {
        let caner = Some("CANER-PC".to_owned());
        assert_eq!(clean_host_name("  CANER-PC\r\n"), caner);
        assert_eq!(
            clean_host_name("Caner\u{7}'s\tMac\u{0}Book"),
            Some("Caner'sMacBook".to_owned())
        );
        assert_eq!(
            clean_host_name("Caner'in Bilgisayari"),
            Some("Caner'in Bilgisayari".to_owned())
        );
        assert_eq!(clean_host_name(" \t\r\n"), None);
        assert_eq!(clean_host_name(""), None);

        let long = "x".repeat(MAX_HOST_NAME_CHARS * 3);
        let cut_long = clean_host_name(&long).unwrap();
        assert_eq!(cut_long.chars().count(), MAX_HOST_NAME_CHARS);
        // Cut on a character, never inside one, and without trailing space.
        let wide = format!("{}\u{1F5A5}  tail", "y".repeat(MAX_HOST_NAME_CHARS - 2));
        let cut = clean_host_name(&wide).unwrap();
        assert!(cut.chars().count() <= MAX_HOST_NAME_CHARS);
        assert!(!cut.ends_with(' '));
    }

    #[test]
    fn a_missing_host_name_falls_back_to_a_nonempty_platform_name() {
        assert_eq!(
            device_name_or_platform(Some("  CANER-PC ".to_owned()), "windows"),
            "CANER-PC"
        );
        assert_eq!(device_name_or_platform(None, "android"), "android");
        assert_eq!(
            device_name_or_platform(Some(" \t\r\n".to_owned()), "linux"),
            "linux"
        );
        assert_eq!(device_name_or_platform(None, "  "), "Device");
    }

    #[test]
    fn this_machine_reports_a_bounded_printable_name_when_it_has_one() {
        if let Some(name) = &local_machine().name {
            assert!(!name.is_empty());
            assert!(name.chars().count() <= MAX_HOST_NAME_CHARS);
            assert!(name.chars().all(|character| !character.is_control()));
        }
        assert_eq!(local_machine().platform, std::env::consts::OS);
    }
}
