//! 0.0.1 test #75: what this device keeps of the Spaces it is still fetching
//! (`syncing-spaces.json` in the data directory), so a placeholder is never a
//! nameless, dead tile:
//!
//! - the name the account's backup gave each Space (the `space-names`
//!   document a backup carries: every Space's name as the backing-up device
//!   listed it), shown until the Space's own state arrives;
//! - when this device first listed each one as still fetching, which tells
//!   "waiting for an online member" from "could not sync"
//!   ([`syncing_state`]).
//!
//! A Space that arrives drops its entry, as does a Space removed by hand.
//! Reading a bad file never prevents startup: it keeps nothing.
use super::encode_id;
use super::scoped_spaces::parse_scoped_room_id;
use super::settings_file::{read_settings_file, write_settings_file};
use hub_app::ScopedSyncingState;
use hub_core::{ids::RoomId, limits::ROOM_NAME_BYTES};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

/// The most Spaces the file and a backup's `space-names` document hold.
const MAX_SPACES: usize = 4096;

/// How long a Space may wait for a member before it shows as "could not
/// sync": a day since this device first listed it.
const UNREACHABLE_AFTER_MS: u64 = 24 * 60 * 60 * 1000;

/// How a Space being fetched shows: syncing while a member is being reached,
/// waiting for an online member while none is, and could not sync once none
/// was reached for [`UNREACHABLE_AFTER_MS`] since this device first listed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum SyncingStateDto {
    Connecting,
    NoPeerReachable,
    Unreachable,
}

/// [`SyncingStateDto`] of a Space the session runtime reports `state` for,
/// first listed here at `first_listed_ms`, at `now_ms`.
pub(super) fn syncing_state(
    state: ScopedSyncingState,
    first_listed_ms: u64,
    now_ms: u64,
) -> SyncingStateDto {
    match state {
        ScopedSyncingState::Connecting => SyncingStateDto::Connecting,
        ScopedSyncingState::NoPeerReachable
            if now_ms.saturating_sub(first_listed_ms) >= UNREACHABLE_AFTER_MS =>
        {
            SyncingStateDto::Unreachable
        }
        ScopedSyncingState::NoPeerReachable => SyncingStateDto::NoPeerReachable,
    }
}

/// One Space's entry: its name from a backup, and when this device first
/// listed it as still fetching (`None` until it does).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SyncingSpaceEntry {
    name: Option<String>,
    first_listed_ms: Option<u64>,
}

/// What [`DesktopSyncingSpaces::observe`] tells the Space list of one Space.
pub(super) struct SyncingSpaceFacts {
    pub(super) name: Option<String>,
    pub(super) first_listed_ms: u64,
}

pub(super) struct DesktopSyncingSpaces {
    path: PathBuf,
    rooms: Mutex<BTreeMap<RoomId, SyncingSpaceEntry>>,
}

/// A name a backup may carry: not empty, and no longer than a Space name.
fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= ROOM_NAME_BYTES
}

/// The rooms of a map keyed by room id; a bad key or value is left out.
fn parse_rooms<T>(map: BTreeMap<String, T>, keep: impl Fn(&T) -> bool) -> BTreeMap<RoomId, T> {
    map.into_iter()
        .filter_map(|(key, value)| {
            let room = parse_scoped_room_id(&key).ok()?;
            (key == encode_id(room.as_bytes()) && keep(&value)).then_some((room, value))
        })
        .take(MAX_SPACES)
        .collect()
}

impl DesktopSyncingSpaces {
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("syncing-spaces.json");
        let rooms = match read_settings_file::<BTreeMap<String, SyncingSpaceEntry>>(&path) {
            Ok(map) => parse_rooms(map.unwrap_or_default(), |entry| {
                entry.name.as_deref().is_none_or(valid_name)
            }),
            Err(error) => {
                eprintln!("Desktop syncing Spaces unreadable; none kept: {error}");
                BTreeMap::new()
            }
        };
        Self {
            path,
            rooms: Mutex::new(rooms),
        }
    }

    /// Saves `rooms`; a failure is logged, and this run keeps them anyway.
    fn save(&self, rooms: &BTreeMap<RoomId, SyncingSpaceEntry>) {
        let stored: BTreeMap<String, &SyncingSpaceEntry> = rooms
            .iter()
            .map(|(room, entry)| (encode_id(room.as_bytes()), entry))
            .collect();
        if let Err(error) = write_settings_file(&self.path, &stored) {
            eprintln!("Desktop syncing Spaces were not saved: {error}");
        }
    }

    /// The Space list saw `syncing` still fetching and `arrived` here at
    /// `now_ms`: a Space newly fetching is first listed now, an arrived one
    /// is forgotten. Returns each fetching Space's facts, in `syncing`'s
    /// order. Writes the file only when something changed.
    pub(super) fn observe(
        &self,
        syncing: &[RoomId],
        arrived: impl IntoIterator<Item = RoomId>,
        now_ms: u64,
    ) -> Vec<SyncingSpaceFacts> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changed = false;
        for room in arrived {
            changed |= rooms.remove(&room).is_some();
        }
        let facts = syncing
            .iter()
            .map(|room| {
                let entry = rooms.entry(*room).or_default();
                let first_listed_ms = *entry.first_listed_ms.get_or_insert_with(|| {
                    changed = true;
                    now_ms
                });
                SyncingSpaceFacts {
                    name: entry.name.clone(),
                    first_listed_ms,
                }
            })
            .collect();
        if changed {
            self.save(&rooms);
        }
        facts
    }

    /// The names a backup restored, by room id; a Space already holding a
    /// name keeps when it was first listed. Whether every name was valid.
    pub(super) fn restore_names(&self, names: BTreeMap<String, String>) -> bool {
        let given = names.len();
        let names = parse_rooms(names, |name| valid_name(name));
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        for (room, name) in &names {
            if rooms.len() >= MAX_SPACES && !rooms.contains_key(room) {
                break;
            }
            rooms.entry(*room).or_default().name = Some(name.clone());
        }
        self.save(&rooms);
        names.len() == given
    }

    /// The names a backup carries: `listed`, each Space here by its own
    /// name, and the backup's name of each Space still fetching that
    /// `listed` does not name.
    pub(super) fn names_for_backup(
        &self,
        listed: impl IntoIterator<Item = (RoomId, String)>,
    ) -> BTreeMap<String, String> {
        let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let mut names: BTreeMap<RoomId, String> = rooms
            .iter()
            .filter_map(|(room, entry)| entry.name.clone().map(|name| (*room, name)))
            .collect();
        names.extend(listed);
        names
            .into_iter()
            .take(MAX_SPACES)
            .map(|(room, name)| (encode_id(room.as_bytes()), name))
            .collect()
    }

    /// `room` was removed by hand: its entry goes.
    pub(super) fn forget(&self, room: RoomId) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if rooms.remove(&room).is_some() {
            self.save(&rooms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(byte: u8) -> RoomId {
        RoomId::from_bytes([byte; 32])
    }

    #[test]
    fn a_space_waits_for_a_member_for_a_day_then_could_not_sync() {
        use ScopedSyncingState::{Connecting, NoPeerReachable};
        assert_eq!(
            syncing_state(Connecting, 0, UNREACHABLE_AFTER_MS * 3),
            SyncingStateDto::Connecting
        );
        assert_eq!(
            syncing_state(NoPeerReachable, 1_000, 1_000 + UNREACHABLE_AFTER_MS - 1),
            SyncingStateDto::NoPeerReachable
        );
        assert_eq!(
            syncing_state(NoPeerReachable, 1_000, 1_000 + UNREACHABLE_AFTER_MS),
            SyncingStateDto::Unreachable
        );
        assert_eq!(
            syncing_state(NoPeerReachable, 5_000, 1_000),
            SyncingStateDto::NoPeerReachable,
            "a clock that went back never counts as waiting"
        );
    }

    #[test]
    fn a_restored_name_shows_until_the_space_arrives_and_survives_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let book = DesktopSyncingSpaces::open(directory.path());
        let names = BTreeMap::from([
            (encode_id(room(1).as_bytes()), "Sifir1".to_owned()),
            ("not-a-room".to_owned(), "Lost".to_owned()),
        ]);
        assert!(!book.restore_names(names), "a bad entry is reported");
        let facts = book.observe(&[room(1), room(2)], std::iter::empty(), 100);
        assert_eq!(facts[0].name.as_deref(), Some("Sifir1"));
        assert_eq!(
            (facts[0].first_listed_ms, facts[1].first_listed_ms),
            (100, 100)
        );
        assert_eq!(facts[1].name, None);

        let reopened = DesktopSyncingSpaces::open(directory.path());
        let facts = reopened.observe(&[room(1)], [room(2)], 900);
        assert_eq!(
            facts[0].first_listed_ms, 100,
            "first listed before the restart"
        );
        assert_eq!(facts[0].name.as_deref(), Some("Sifir1"));
        assert_eq!(
            reopened.names_for_backup([(room(3), "Here".to_owned())]),
            BTreeMap::from([
                (encode_id(room(1).as_bytes()), "Sifir1".to_owned()),
                (encode_id(room(3).as_bytes()), "Here".to_owned()),
            ])
        );

        reopened.observe(&[], [room(1)], 1_000);
        reopened.forget(room(1));
        let reread = DesktopSyncingSpaces::open(directory.path());
        assert!(reread.names_for_backup(std::iter::empty()).is_empty());
    }
}
