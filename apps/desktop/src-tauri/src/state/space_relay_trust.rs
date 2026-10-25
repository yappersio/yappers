//! R7-4 (owner decision 2026-10-25): the Spaces whose own relays this device trusts in
//! privacy mode, a device-local choice in this account's data directory
//! (`space-relay-trust.json`, the trusted Spaces' ids), off for every Space until the user
//! turns it on. hub-app takes the set at start and on every change
//! (`ScopedRoomUseCases::set_relay_trusted_spaces`), and only these Spaces' pins join the
//! relay choice of a privacy-mode network. Outside privacy mode it changes nothing.
//!
//! Reading a bad file never prevents startup: it trusts no Space. A Space is trusted only
//! while its member reads its relays; turning trust off always works, also after leaving.
use super::scoped_spaces::{map_scoped_room_error, parse_scoped_room_id, scoped_invalid_input};
use super::settings_file::{read_settings_file, write_settings_file};
use super::{DesktopState, DesktopStateError, ScopedSpaceRelaysResponse, encode_id};
use hub_core::ids::RoomId;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

const FILE: &str = "space-relay-trust.json";
/// More Spaces than one account may join.
const MAX_TRUSTED_SPACES: usize = 256;

pub(super) struct DesktopSpaceRelayTrust {
    path: PathBuf,
    rooms: Mutex<BTreeSet<RoomId>>,
}

impl DesktopSpaceRelayTrust {
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(FILE);
        let rooms = match read_settings_file::<Vec<String>>(&path) {
            Ok(ids) => ids
                .unwrap_or_default()
                .iter()
                .filter_map(|key| {
                    let room = parse_scoped_room_id(key).ok()?;
                    (*room.as_bytes() != [0; 32] && *key == encode_id(room.as_bytes()))
                        .then_some(room)
                })
                .take(MAX_TRUSTED_SPACES)
                .collect(),
            Err(error) => {
                tracing::warn!(%error, "Space relay trust could not be read; trusting none");
                BTreeSet::new()
            }
        };
        Self {
            path,
            rooms: Mutex::new(rooms),
        }
    }

    pub(super) fn current(&self) -> BTreeSet<RoomId> {
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn contains(&self, room: RoomId) -> bool {
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&room)
    }

    /// Trusts `room`'s relays or no longer. Turning trust off holds for this run even when
    /// the file could not be written; turning it on holds only once saved.
    fn save(&self, room: RoomId, trusted: bool) -> Result<(), DesktopStateError> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = rooms.clone();
        if trusted {
            next.insert(room);
        } else {
            next.remove(&room);
        }
        if next == *rooms {
            return Ok(());
        }
        if next.len() > MAX_TRUSTED_SPACES {
            return Err(scoped_invalid_input());
        }
        let ids: Vec<String> = next.iter().map(|room| encode_id(room.as_bytes())).collect();
        if let Err(error) = write_settings_file(&self.path, &ids) {
            tracing::warn!(%error, "Space relay trust was not saved");
            if !trusted {
                *rooms = next;
            }
            return Err(DesktopStateError::Scoped(
                super::ScopedErrorKind::StorageUnavailable,
            ));
        }
        *rooms = next;
        Ok(())
    }
}

impl DesktopState {
    /// Hands the trusted Spaces to hub-app, which wakes the relay plan on a change.
    pub(super) fn apply_space_relay_trust(&self) {
        self.app
            .scoped_rooms()
            .set_relay_trusted_spaces(self.space_relay_trust.current());
    }

    /// Whether this device trusts `room`'s relays in privacy mode.
    pub(super) fn space_relay_trusted(&self, room: RoomId) -> bool {
        self.space_relay_trust.contains(room)
    }

    /// Trusts the relays of the Space `space_id` in privacy mode, or no longer; answers its
    /// relays and the saved choice. Turning trust on needs the member to read the Space's
    /// relays, as the settings row does.
    pub async fn scoped_set_space_relay_trust(
        &self,
        space_id: String,
        trusted: bool,
    ) -> Result<ScopedSpaceRelaysResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&space_id)?;
        if *room.as_bytes() == [0; 32] {
            return Err(scoped_invalid_input());
        }
        let _operation = self.operations.lock().await;
        self.ready_account()?;
        let relays = self.app.scoped_rooms().space_relays(room);
        let relays = match relays {
            Ok(relays) => relays,
            Err(_) if !trusted => Vec::new(),
            Err(error) => return Err(map_scoped_room_error(error)),
        };
        self.space_relay_trust.save(room, trusted)?;
        self.apply_space_relay_trust();
        Ok(ScopedSpaceRelaysResponse::new(
            relays,
            self.space_relay_trusted(room),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(byte: u8) -> RoomId {
        RoomId::from_bytes([byte; 32])
    }

    #[test]
    fn trust_is_off_by_default_saved_per_space_and_survives_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let trust = DesktopSpaceRelayTrust::open(dir.path());
        assert!(trust.current().is_empty());
        trust.save(room(1), true).unwrap();
        trust.save(room(2), true).unwrap();
        trust.save(room(1), false).unwrap();
        assert_eq!(trust.current(), [room(2)].into());
        assert_eq!(
            DesktopSpaceRelayTrust::open(dir.path()).current(),
            [room(2)].into()
        );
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
        let zero = vec![encode_id(&[0; 32]), "not an id".to_owned()];
        std::fs::write(dir.path().join(FILE), serde_json::to_vec(&zero).unwrap()).unwrap();
        assert!(
            DesktopSpaceRelayTrust::open(dir.path())
                .current()
                .is_empty()
        );
    }
}
