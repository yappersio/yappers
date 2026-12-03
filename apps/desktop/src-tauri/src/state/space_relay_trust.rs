//! R7-4 (owner decision 2026-10-25): the relays this device trusts in privacy mode, per
//! Space, a device-local choice in this account's data directory (`space-relay-trust.json`:
//! each trusted Space's id with the relays it pinned when the user trusted it), off for
//! every Space until the user turns it on. hub-app takes the set at start and on every
//! change (`ScopedRoomUseCases::set_relay_trusted_spaces`), and only these relays join the
//! relay choice of a privacy-mode network. Outside privacy mode it changes nothing.
//!
//! Trust names the relays the user saw: turning it on carries the relays the dialog showed,
//! and refuses with `scoped_action_changed` when the Space pins others by then. A relay the
//! admin pins later is not trusted until the user turns trust on again; the response says
//! so (`changed`).
//!
//! Reading a bad file never prevents startup: it trusts no Space. Trust is turned on only
//! by a member who reads the Space's relays; turning it off always works, also after
//! leaving.
use super::scoped_spaces::{map_scoped_room_error, parse_scoped_room_id, scoped_invalid_input};
use super::settings_file::{read_sealed_settings_file, write_sealed_settings_file};
use super::{
    DesktopState, DesktopStateError, ScopedErrorKind, ScopedSpaceRelaysResponse, encode_id,
};
use hub_core::ids::RoomId;
use hub_core::sync::LockExt;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Mutex,
};

const FILE: &str = "space-relay-trust.json";
/// More Spaces than one account may join.
const MAX_TRUSTED_SPACES: usize = 256;
/// More relays than one Space pins.
const MAX_TRUSTED_RELAYS_PER_SPACE: usize = 8;

/// How this device trusts one Space's relays in privacy mode, as the dialog shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopedSpaceRelayTrust {
    Off,
    Trusted,
    /// Trusted once, but the Space pins a relay the user has not trusted since.
    Changed,
}

impl From<hub_app::SpaceRelayTrust> for ScopedSpaceRelayTrust {
    fn from(trust: hub_app::SpaceRelayTrust) -> Self {
        match trust {
            hub_app::SpaceRelayTrust::Off => Self::Off,
            hub_app::SpaceRelayTrust::Trusted => Self::Trusted,
            hub_app::SpaceRelayTrust::Changed => Self::Changed,
        }
    }
}

pub(super) struct DesktopSpaceRelayTrust {
    path: PathBuf,
    /// Each trusted Space with the relays it pinned when trusted, canonical.
    rooms: Mutex<BTreeMap<RoomId, Vec<String>>>,
}

/// The trusted Spaces a stored file holds, keeping the same bounds the open applies.
fn parse_rooms(saved: BTreeMap<String, Vec<String>>) -> BTreeMap<RoomId, Vec<String>> {
    saved
        .into_iter()
        .filter_map(|(key, relays)| {
            let room = parse_scoped_room_id(&key).ok()?;
            let valid = *room.as_bytes() != [0; 32]
                && key == encode_id(room.as_bytes())
                && !relays.is_empty()
                && relays.len() <= MAX_TRUSTED_RELAYS_PER_SPACE;
            valid.then_some((room, relays))
        })
        .take(MAX_TRUSTED_SPACES)
        .collect()
}

impl DesktopSpaceRelayTrust {
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(FILE);
        let rooms = match read_sealed_settings_file::<BTreeMap<String, Vec<String>>>(&path) {
            Ok(saved) => parse_rooms(saved.unwrap_or_default()),
            Err(error) => {
                tracing::warn!(%error, "Space relay trust could not be read; trusting none");
                BTreeMap::new()
            }
        };
        Self {
            path,
            rooms: Mutex::new(rooms),
        }
    }

    /// Imports a salvaged file through its typed reader, refusing one with any invalid entry;
    /// writes through the one save path and makes the rooms current.
    pub(super) fn import_salvaged(&self, from: &Path) -> bool {
        let Ok(Some(saved)) = read_sealed_settings_file::<BTreeMap<String, Vec<String>>>(from)
        else {
            return false;
        };
        if saved.len() > MAX_TRUSTED_SPACES {
            return false;
        }
        let expected = saved.len();
        let rooms = parse_rooms(saved);
        if rooms.len() != expected {
            return false;
        }
        let stored: BTreeMap<String, &Vec<String>> = rooms
            .iter()
            .map(|(room, relays)| (encode_id(room.as_bytes()), relays))
            .collect();
        if write_sealed_settings_file(&self.path, &stored).is_err() {
            return false;
        }
        *self.rooms.lock_unpoisoned() = rooms;
        true
    }

    pub(super) fn current(&self) -> BTreeMap<RoomId, Vec<String>> {
        self.rooms.lock_unpoisoned().clone()
    }

    /// Trusts `room`'s `relays` (canonical), or no longer with `None`. Turning trust off
    /// holds for this run even when the file could not be written; turning it on holds
    /// only once saved.
    fn save(&self, room: RoomId, relays: Option<Vec<String>>) -> Result<(), DesktopStateError> {
        let mut rooms = self.rooms.lock_unpoisoned();
        let mut next = rooms.clone();
        let trusting = relays.is_some();
        match relays {
            Some(relays) => {
                if relays.is_empty() || relays.len() > MAX_TRUSTED_RELAYS_PER_SPACE {
                    return Err(scoped_invalid_input());
                }
                next.insert(room, relays);
            }
            None => {
                next.remove(&room);
            }
        }
        if next == *rooms {
            return Ok(());
        }
        if next.len() > MAX_TRUSTED_SPACES {
            return Err(scoped_invalid_input());
        }
        let stored: BTreeMap<String, &Vec<String>> = next
            .iter()
            .map(|(room, relays)| (encode_id(room.as_bytes()), relays))
            .collect();
        if let Err(error) = write_sealed_settings_file(&self.path, &stored) {
            tracing::warn!(%error, "Space relay trust was not saved");
            if !trusting {
                *rooms = next;
            }
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::StorageUnavailable,
            ));
        }
        *rooms = next;
        Ok(())
    }
}

/// Whether two lists hold the same relay texts, in any order.
fn same_relays(seen: &[String], pinned: &[String]) -> bool {
    let mut seen = seen.to_vec();
    let mut pinned = pinned.to_vec();
    seen.sort_unstable();
    pinned.sort_unstable();
    seen == pinned
}

impl DesktopState {
    /// Hands the trusted relays to hub-app, which wakes the relay plan on a change.
    pub(super) fn apply_space_relay_trust(&self) {
        self.app
            .scoped_rooms()
            .set_relay_trusted_spaces(self.space_relay_trust.current());
    }

    /// How this device trusts `room`'s relays now, against what it pins now.
    pub(super) fn space_relay_trust_of(
        &self,
        room: RoomId,
    ) -> Result<ScopedSpaceRelayTrust, DesktopStateError> {
        self.app
            .scoped_rooms()
            .space_relay_trust(room)
            .map(ScopedSpaceRelayTrust::from)
            .map_err(map_scoped_room_error)
    }

    /// Trusts the relays the dialog showed for the Space `space_id` (`relays`, as
    /// `scoped_space_relays` answered them) in privacy mode, or no longer; answers its
    /// relays and the trust now. Turning trust on needs the member to read the Space's
    /// relays, and refuses with `scoped_action_changed` once the Space pins others.
    pub async fn scoped_set_space_relay_trust(
        &self,
        space_id: String,
        relays: Vec<String>,
        trusted: bool,
    ) -> Result<ScopedSpaceRelaysResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&space_id)?;
        if *room.as_bytes() == [0; 32] {
            return Err(scoped_invalid_input());
        }
        let _operation = self.operations.write().await;
        self.ready_account()?;
        let rooms = self.app.scoped_rooms();
        if trusted {
            let pinned = rooms.space_relays(room).map_err(map_scoped_room_error)?;
            if pinned.is_empty() {
                return Err(scoped_invalid_input());
            }
            if !same_relays(&relays, &pinned) {
                return Err(DesktopStateError::Scoped(ScopedErrorKind::ActionChanged));
            }
            // The very pins compared above, never a second read that could differ.
            let canonical = hub_app::canonical_space_relays(&pinned);
            if canonical.is_empty() {
                return Err(scoped_invalid_input());
            }
            self.space_relay_trust.save(room, Some(canonical))?;
            self.apply_space_relay_trust();
            return Ok(ScopedSpaceRelaysResponse::new(
                pinned,
                self.space_relay_trust_of(room)?,
            ));
        }
        let was_trusted = self.space_relay_trust.current().contains_key(&room);
        self.space_relay_trust.save(room, None)?;
        self.apply_space_relay_trust();
        // After leaving, the Space's relays are no longer readable: none, and no trust.
        let pinned = rooms.space_relays(room).unwrap_or_default();
        drop(_operation);
        // A privacy-mode endpoint keeps the relay path it holds to each peer for as long as it
        // runs, and dials that peer over it again, whatever the trusted set says now (rank 56):
        // the network starts again on a fresh endpoint, whose dials see only trusted relays.
        if was_trusted {
            let _ = self.rebind_privacy_network("space_relay_untrusted").await;
        }
        Ok(ScopedSpaceRelaysResponse::new(
            pinned,
            ScopedSpaceRelayTrust::Off,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(byte: u8) -> RoomId {
        RoomId::from_bytes([byte; 32])
    }

    fn relays(urls: &[&str]) -> Vec<String> {
        urls.iter().map(|url| (*url).to_owned()).collect()
    }

    #[test]
    fn trust_is_off_by_default_saved_per_space_with_its_relays_and_survives_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let trust = DesktopSpaceRelayTrust::open(dir.path());
        assert!(trust.current().is_empty());
        trust
            .save(room(1), Some(relays(&["https://one.example/"])))
            .unwrap();
        trust
            .save(room(2), Some(relays(&["https://two.example/"])))
            .unwrap();
        trust.save(room(1), None).unwrap();
        let expected = BTreeMap::from([(room(2), relays(&["https://two.example/"]))]);
        assert_eq!(trust.current(), expected);
        assert_eq!(DesktopSpaceRelayTrust::open(dir.path()).current(), expected);
        assert!(trust.save(room(3), Some(Vec::new())).is_err());
    }

    #[test]
    fn an_unreadable_file_trusts_no_space() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), b"{not json").unwrap();
        assert!(
            DesktopSpaceRelayTrust::open(dir.path())
                .current()
                .is_empty()
        );
        let saved = BTreeMap::from([
            (encode_id(&[0; 32]), relays(&["https://zero.example/"])),
            ("not an id".to_owned(), relays(&["https://bad.example/"])),
            (encode_id(&[4; 32]), Vec::new()),
        ]);
        std::fs::write(dir.path().join(FILE), serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(
            DesktopSpaceRelayTrust::open(dir.path())
                .current()
                .is_empty()
        );
    }

    #[test]
    fn trust_matches_the_relays_seen_in_any_order() {
        let pinned = relays(&["https://a.example", "https://b.example"]);
        assert!(same_relays(
            &relays(&["https://b.example", "https://a.example"]),
            &pinned
        ));
        assert!(!same_relays(&relays(&["https://a.example"]), &pinned));
        assert!(!same_relays(
            &relays(&["https://a.example", "https://c.example"]),
            &pinned
        ));
    }
}
