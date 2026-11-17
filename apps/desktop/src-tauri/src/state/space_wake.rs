//! Device-local Space-waker consent (#170), one saved choice per Space.
//! A saved choice is only a switch; the Space's governance still decides who
//! may wake, and the running waker runtime stops the moment that standing is
//! lost. Reading a bad file never prevents startup: the choices go and the
//! response says they were not saved.
use super::scoped_spaces::{
    map_scoped_projection_error, map_scoped_room_error, parse_scoped_room_id, scoped_invalid_input,
    scoped_stale_binding,
};
use super::settings_file::write_settings_file;
use super::{DesktopState, DesktopStateError, LocalDeviceBinding, ScopedErrorKind, encode_id};
use crate::commands::CommandError;
use hub_core::ids::RoomId;
use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::State;

const MAX_WAKER_SPACES: usize = 256;
const MAX_FILE_BYTES: u64 = (MAX_WAKER_SPACES * (64 + 4) * 2) as u64;

/// The saved Spaces whose sleeping members this device wakes.
pub(super) struct DesktopSpaceWakers {
    path: PathBuf,
    rooms: Mutex<BTreeSet<RoomId>>,
    saved: AtomicBool,
}
impl DesktopSpaceWakers {
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("space-wake-wakers.json");
        let read = read_bounded::<Vec<String>>(&path, MAX_FILE_BYTES);
        let saved = read.is_ok();
        let rooms = match read {
            Ok(ids) => ids
                .unwrap_or_default()
                .iter()
                .take(MAX_WAKER_SPACES)
                .filter_map(|key| {
                    let room = parse_scoped_room_id(key).ok()?;
                    (*room.as_bytes() != [0; 32] && *key == encode_id(room.as_bytes()))
                        .then_some(room)
                })
                .collect(),
            Err(error) => {
                eprintln!("Desktop Space wake choices unreadable; waking off: {error}");
                BTreeSet::new()
            }
        };
        Self {
            path,
            rooms: Mutex::new(rooms),
            saved: AtomicBool::new(saved),
        }
    }
    pub(super) fn current(&self) -> BTreeSet<RoomId> {
        self.rooms.lock_unpoisoned().clone()
    }
    fn save(&self, rooms: BTreeSet<RoomId>) -> bool {
        let ids: Vec<String> = rooms
            .iter()
            .map(|room| encode_id(room.as_bytes()))
            .collect();
        let saved = match write_settings_file(&self.path, &ids) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("Desktop Space wake choices were not saved: {error}");
                false
            }
        };
        *self.rooms.lock_unpoisoned() = rooms;
        self.saved.store(saved, Ordering::Release);
        saved
    }
}

/// The JSON in `path`, at most `bound` bytes; `None` when there is no file.
fn read_bounded<T: serde::de::DeserializeOwned>(
    path: &Path,
    bound: u64,
) -> Result<Option<T>, String> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(bound + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > bound {
        return Err("Space wake choices exceed the optional file bound".to_owned());
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| error.to_string())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceWakersResponse {
    binding: LocalDeviceBinding,
    /// Spaces this device chose to wake, ascending.
    space_ids: Vec<String>,
    saved: bool,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetSpaceWakerInput {
    binding: LocalDeviceBinding,
    space_id: String,
    enabled: bool,
}

impl DesktopState {
    /// Applies the saved choices to hub-app; called once at startup.
    pub(super) fn apply_space_wake_wakers(&self) {
        self.app
            .scoped_rooms()
            .set_waker_spaces(self.space_wake_wakers.current());
    }
    async fn space_wakers_response(&self) -> Result<SpaceWakersResponse, DesktopStateError> {
        let context = self
            .capture_network_operation_context(scoped_stale_binding())
            .await?;
        let _operation = self.operations.write().await;
        if !self.network_operation_is_current(context) {
            return Err(scoped_stale_binding());
        }
        Ok(self.space_wakers_saved(context))
    }
    fn space_wakers_saved(&self, context: super::NetworkOperationContext) -> SpaceWakersResponse {
        SpaceWakersResponse {
            binding: LocalDeviceBinding::from_context(context),
            space_ids: self
                .space_wake_wakers
                .current()
                .iter()
                .map(|room| encode_id(room.as_bytes()))
                .collect(),
            saved: self.space_wake_wakers.saved.load(Ordering::Acquire),
        }
    }
    /// Turns this device's waker choice for one Space on or off. The same
    /// standing as the mirror is needed, since it is the same trust decision.
    async fn set_space_waker(
        &self,
        input: SetSpaceWakerInput,
    ) -> Result<SpaceWakersResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&input.space_id)?;
        if *room.as_bytes() == [0; 32] {
            return Err(scoped_invalid_input());
        }
        let context = self
            .capture_network_operation_context(scoped_stale_binding())
            .await?;
        let _operation = self.operations.write().await;
        if !self.network_operation_is_current(context)
            || input.binding != LocalDeviceBinding::from_context(context)
            || self
                .app
                .store()
                .local_identity()
                .map_err(|_| DesktopStateError::StateUnavailable)?
                != Some(context.identity)
        {
            return Err(scoped_stale_binding());
        }
        if input.enabled {
            self.app
                .scoped_rooms()
                .space_members_page(room, None, 1)
                .map_err(map_scoped_projection_error)?;
            if !self
                .app
                .scoped_rooms()
                .may_mirror(room)
                .map_err(map_scoped_room_error)?
            {
                return Err(DesktopStateError::Scoped(ScopedErrorKind::WakeNotPermitted));
            }
        }
        let mut rooms = self.space_wake_wakers.current();
        if input.enabled {
            if rooms.len() >= MAX_WAKER_SPACES && !rooms.contains(&room) {
                return Err(scoped_invalid_input());
            }
            rooms.insert(room);
        } else {
            rooms.remove(&room);
        }
        let saved = self.space_wake_wakers.save(rooms);
        self.apply_space_wake_wakers();
        Ok(self.space_wakers_saved(context).with_saved(saved))
    }
}

impl SpaceWakersResponse {
    fn with_saved(mut self, saved: bool) -> Self {
        self.saved = saved;
        self
    }
}

#[tauri::command]
pub async fn scoped_space_wake_wakers(
    state: State<'_, DesktopState>,
) -> Result<SpaceWakersResponse, CommandError> {
    state.space_wakers_response().await.map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_set_space_wake_waker(
    request: SetSpaceWakerInput,
    state: State<'_, DesktopState>,
) -> Result<SpaceWakersResponse, CommandError> {
    state.set_space_waker(request).await.map_err(Into::into)
}
