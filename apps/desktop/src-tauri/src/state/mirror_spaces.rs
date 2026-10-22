//! Optional device-local mirror consent in this account's data directory.
//! Reading bad preferences never prevents startup. No file fetch or owner conversion runs here;
//! the response reports what the account's mirror runtime holds for each mirrored Space.
use super::scoped_spaces::{
    map_scoped_projection_error, parse_scoped_room_id, scoped_invalid_input, scoped_stale_binding,
};
use super::settings_file::write_settings_file;
use super::{DesktopState, DesktopStateError, LocalDeviceBinding, encode_id};
use crate::commands::CommandError;
use hub_core::ids::RoomId;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::State;

const MAX_MIRROR_SPACES: usize = 256;
const MAX_FILE_BYTES: u64 = (MAX_MIRROR_SPACES * (64 + 16) * 4) as u64;
fn read_mirrors(path: &Path) -> Result<Option<BTreeMap<String, serde_json::Value>>, String> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err("mirror preferences exceed the optional file bound".to_owned());
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| error.to_string())
}
pub(super) struct DesktopMirrorSpaces {
    path: PathBuf,
    rooms: Mutex<BTreeSet<RoomId>>,
    saved: AtomicBool,
}
impl DesktopMirrorSpaces {
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("mirror-spaces.json");
        let read = read_mirrors(&path);
        let saved = read.is_ok();
        let rooms = match read {
            Ok(map) => map
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(key, value)| {
                    if !value.is_null() {
                        return None;
                    }
                    let room = parse_scoped_room_id(&key).ok()?;
                    (*room.as_bytes() != [0; 32] && key == encode_id(room.as_bytes()))
                        .then_some(room)
                })
                .take(MAX_MIRROR_SPACES)
                .collect(),
            Err(error) => {
                eprintln!("Desktop mirror preferences unreadable; mirrors off: {error}");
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
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
    pub(super) fn export_rooms(&self) -> Result<BTreeSet<RoomId>, ()> {
        let rooms = self.rooms.lock().map_err(|_| ())?;
        if !self.saved.load(Ordering::Acquire) {
            return Err(());
        }
        Ok(rooms.clone())
    }
    fn save(&self, room: RoomId, enabled: bool) -> Result<bool, DesktopStateError> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = rooms.clone();
        if enabled {
            next.insert(room);
        } else {
            next.remove(&room);
        }
        if next.len() > MAX_MIRROR_SPACES {
            return Err(scoped_invalid_input());
        }
        let stored: BTreeMap<String, ()> = next
            .iter()
            .map(|room| (encode_id(room.as_bytes()), ()))
            .collect();
        if let Err(error) = write_settings_file(&self.path, &stored) {
            eprintln!("Desktop mirror preference was not saved: {error}");
            // Failed enable never opts in. Failed disable stops this run's consent,
            // and the response explicitly says it was not saved for a restart.
            if !enabled {
                rooms.remove(&room);
            }
            self.saved.store(false, Ordering::Release);
            return Ok(false);
        }
        *rooms = next;
        self.saved.store(true, Ordering::Release);
        Ok(true)
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorSpacesResponse {
    binding: LocalDeviceBinding,
    space_ids: Vec<String>,
    saved: bool,
    /// One entry per mirrored Space whose status could be read.
    status: Vec<MirrorSpaceStatus>,
    /// How many times a nearly full disk paused mirror fetching since the app started: the
    /// desktop tells each new one once.
    disk_pauses: u64,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorSpaceStatus {
    space_id: String,
    held_bytes: u64,
    paused_for_disk: bool,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MirrorSpaceInput {
    binding: LocalDeviceBinding,
    space_id: String,
    enabled: bool,
}
impl DesktopState {
    pub(super) fn apply_mirror_spaces(&self) {
        self.app
            .scoped_rooms()
            .set_mirrored_spaces(self.mirror_spaces.current());
    }
    /// At most `MAX_MIRROR_SPACES` counter reads, never a walk of what they hold.
    fn mirror_status(&self) -> Vec<MirrorSpaceStatus> {
        let rooms = self.app.scoped_rooms();
        self.mirror_spaces
            .current()
            .into_iter()
            .filter_map(|room| {
                let status = rooms.mirror_status(room).ok()?;
                Some(MirrorSpaceStatus {
                    space_id: encode_id(room.as_bytes()),
                    held_bytes: status.held_bytes,
                    paused_for_disk: status.paused_for_disk,
                })
            })
            .collect()
    }
    async fn mirror_spaces_response(&self) -> Result<MirrorSpacesResponse, DesktopStateError> {
        let context = self
            .capture_network_operation_context(scoped_stale_binding())
            .await?;
        let _operation = self.operations.lock().await;
        if !self.network_operation_is_current(context) {
            return Err(scoped_stale_binding());
        }
        Ok(MirrorSpacesResponse {
            binding: LocalDeviceBinding::from_context(context),
            space_ids: self
                .mirror_spaces
                .current()
                .iter()
                .map(|room| encode_id(room.as_bytes()))
                .collect(),
            saved: self.mirror_spaces.saved.load(Ordering::Acquire),
            status: self.mirror_status(),
            disk_pauses: self.app.scoped_rooms().mirror_disk_pauses(),
        })
    }
    async fn set_mirror_space(
        &self,
        input: MirrorSpaceInput,
    ) -> Result<MirrorSpacesResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&input.space_id)?;
        if *room.as_bytes() == [0; 32] {
            return Err(scoped_invalid_input());
        }
        let context = self
            .capture_network_operation_context(scoped_stale_binding())
            .await?;
        let _operation = self.operations.lock().await;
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
        // A one-member page performs the existing current-member guard, for any role.
        // Disabling stale consent remains possible after leaving the Space.
        if input.enabled {
            self.app
                .scoped_rooms()
                .space_members_page(room, None, 1)
                .map_err(map_scoped_projection_error)?;
        }
        let saved = self.mirror_spaces.save(room, input.enabled)?;
        self.apply_mirror_spaces();
        Ok(MirrorSpacesResponse {
            binding: LocalDeviceBinding::from_context(context),
            space_ids: self
                .mirror_spaces
                .current()
                .iter()
                .map(|room| encode_id(room.as_bytes()))
                .collect(),
            saved,
            status: self.mirror_status(),
            disk_pauses: self.app.scoped_rooms().mirror_disk_pauses(),
        })
    }
}

#[tauri::command]
pub async fn scoped_mirror_spaces(
    state: State<'_, DesktopState>,
) -> Result<MirrorSpacesResponse, CommandError> {
    state.mirror_spaces_response().await.map_err(Into::into)
}
#[tauri::command]
pub async fn scoped_set_mirror_space(
    request: MirrorSpaceInput,
    state: State<'_, DesktopState>,
) -> Result<MirrorSpacesResponse, CommandError> {
    state.set_mirror_space(request).await.map_err(Into::into)
}
