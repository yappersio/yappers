//! Optional device-local mirror consent in this account's data directory.
//! Reading bad preferences never prevents startup. No file fetch or owner conversion runs here;
//! the response reports what the account's mirror runtime holds for each mirrored Space.
//!
//! Consent is saved only for a Space the local member may mirror (its owner, or
//! a holder of `manage_space` or `mirror_space`); asking without that is
//! `scoped_mirror_not_permitted`. When hub-app revokes a mirror because the
//! member lost that standing, its consent is dropped here durably and
//! `scoped-mirror-revoked` tells the webview once
//! ([`spawn_revocation_events`]).
//!
//! Each mirrored Space keeps a storage limit beside its consent (`limitBytes`, `null` for
//! unlimited); a Space newly mirrored, or one saved without the field, gets
//! [`DEFAULT_MIRROR_LIMIT_BYTES`]. Turning a mirror off may also free what it held
//! (`free`, see `ScopedRoomUseCases::free_mirror_on_off`). That choice is saved too
//! (`mirror-frees.json`) before the mirror turns off, so a restart before the cleanup
//! ends still frees; it goes once nothing is held, or when the mirror is turned on again.
use super::scoped_spaces::{
    map_scoped_projection_error, map_scoped_room_error, parse_scoped_room_id, scoped_invalid_input,
    scoped_stale_binding,
};
use super::settings_file::write_settings_file;
use super::{DesktopState, DesktopStateError, LocalDeviceBinding, ScopedErrorKind, encode_id};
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
use tauri::{AppHandle, Emitter, Manager, State};

/// The event a revoked mirror is told by, once per Space.
pub(crate) const SCOPED_MIRROR_REVOKED_EVENT: &str = "scoped-mirror-revoked";

const MAX_MIRROR_SPACES: usize = 256;
const MAX_FILE_BYTES: u64 = (MAX_MIRROR_SPACES * (64 + 16) * 4) as u64;
const MAX_FREES_FILE_BYTES: u64 = (MAX_MIRROR_SPACES * (64 + 4) * 2) as u64;
const GIB: u64 = 1024 * 1024 * 1024;
/// The storage limit a Space newly mirrored gets: 25 GB, as the byte formatter counts them.
const DEFAULT_MIRROR_LIMIT_BYTES: u64 = 25 * GIB;
/// The least limit a user may set: 1 GB.
const MIN_MIRROR_LIMIT_BYTES: u64 = GIB;

/// One mirrored Space's saved preferences; `limit_bytes` is `None` for unlimited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct MirrorPreference {
    #[serde(default = "default_limit")]
    limit_bytes: Option<u64>,
}
fn default_limit() -> Option<u64> {
    Some(DEFAULT_MIRROR_LIMIT_BYTES)
}
impl Default for MirrorPreference {
    fn default() -> Self {
        Self {
            limit_bytes: default_limit(),
        }
    }
}
/// A limit a user may set: unlimited, or at least [`MIN_MIRROR_LIMIT_BYTES`].
fn valid_limit(limit: Option<u64>) -> bool {
    limit.is_none_or(|limit| limit >= MIN_MIRROR_LIMIT_BYTES)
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
        return Err("mirror preferences exceed the optional file bound".to_owned());
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| error.to_string())
}
/// The Spaces of a saved list of ids; an unreadable file or entry is no free.
fn read_frees(path: &Path) -> BTreeSet<RoomId> {
    match read_bounded::<Vec<String>>(path, MAX_FREES_FILE_BYTES) {
        Ok(ids) => ids
            .unwrap_or_default()
            .iter()
            .filter_map(|key| {
                let room = parse_scoped_room_id(key).ok()?;
                (*room.as_bytes() != [0; 32] && *key == encode_id(room.as_bytes())).then_some(room)
            })
            .take(MAX_MIRROR_SPACES)
            .collect(),
        Err(error) => {
            eprintln!("Desktop mirror frees unreadable; none resumed: {error}");
            BTreeSet::new()
        }
    }
}
pub(super) struct DesktopMirrorSpaces {
    path: PathBuf,
    rooms: Mutex<BTreeMap<RoomId, MirrorPreference>>,
    saved: AtomicBool,
    frees_path: PathBuf,
    /// The mirrors turned off with `free` that may still hold files.
    frees: Mutex<BTreeSet<RoomId>>,
}
impl DesktopMirrorSpaces {
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("mirror-spaces.json");
        let read = read_bounded::<BTreeMap<String, serde_json::Value>>(&path, MAX_FILE_BYTES);
        let saved = read.is_ok();
        let rooms = match read {
            Ok(map) => map
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(key, value)| {
                    // A Space saved with no fields reads as the defaults.
                    let preference = serde_json::from_value::<Option<MirrorPreference>>(value)
                        .ok()?
                        .unwrap_or_default();
                    let room = parse_scoped_room_id(&key).ok()?;
                    (*room.as_bytes() != [0; 32]
                        && key == encode_id(room.as_bytes())
                        && valid_limit(preference.limit_bytes))
                    .then_some((room, preference))
                })
                .take(MAX_MIRROR_SPACES)
                .collect(),
            Err(error) => {
                eprintln!("Desktop mirror preferences unreadable; mirrors off: {error}");
                BTreeMap::new()
            }
        };
        let frees_path = data_dir.join("mirror-frees.json");
        let frees = read_frees(&frees_path);
        Self {
            path,
            rooms: Mutex::new(rooms),
            saved: AtomicBool::new(saved),
            frees_path,
            frees: Mutex::new(frees),
        }
    }
    /// The mirrors turned off with `free` whose files may not all be freed yet.
    fn frees(&self) -> BTreeSet<RoomId> {
        self.frees
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
    /// Adds `room` to the saved frees (`add`) or takes it out; whether the file holds it so.
    /// Nothing changes on disk when the set already is so.
    fn save_free(&self, room: RoomId, add: bool) -> bool {
        let mut frees = self.frees.lock().unwrap_or_else(PoisonError::into_inner);
        if frees.contains(&room) == add {
            return true;
        }
        let mut next = frees.clone();
        if add {
            next.insert(room);
        } else {
            next.remove(&room);
        }
        self.write_frees(&mut frees, next)
    }
    /// Takes out of the saved frees each one `done` says is done.
    fn settle_frees(&self, mut done: impl FnMut(RoomId) -> bool) {
        let mut frees = self.frees.lock().unwrap_or_else(PoisonError::into_inner);
        let next: BTreeSet<RoomId> = frees.iter().copied().filter(|room| !done(*room)).collect();
        if next.len() != frees.len() {
            self.write_frees(&mut frees, next);
        }
    }
    /// Saves `next` and holds it for this run whether or not it was saved; whether it was.
    fn write_frees(&self, frees: &mut BTreeSet<RoomId>, next: BTreeSet<RoomId>) -> bool {
        let ids: Vec<String> = next.iter().map(|room| encode_id(room.as_bytes())).collect();
        let saved = match write_settings_file(&self.frees_path, &ids) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("Desktop mirror free was not saved: {error}");
                false
            }
        };
        *frees = next;
        saved
    }
    pub(super) fn current(&self) -> BTreeSet<RoomId> {
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .copied()
            .collect()
    }
    /// The storage limit of each mirrored Space that has one.
    fn limits(&self) -> BTreeMap<RoomId, u64> {
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter_map(|(room, preference)| preference.limit_bytes.map(|limit| (*room, limit)))
            .collect()
    }
    pub(super) fn export_rooms(&self) -> Result<BTreeSet<RoomId>, ()> {
        let rooms = self.rooms.lock().map_err(|_| ())?;
        if !self.saved.load(Ordering::Acquire) {
            return Err(());
        }
        Ok(rooms.keys().copied().collect())
    }
    /// Turns `room`'s mirror on (a Space already on keeps its limit; a new one gets the
    /// default) or off.
    fn save(&self, room: RoomId, enabled: bool) -> Result<bool, DesktopStateError> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = rooms.clone();
        if enabled {
            next.entry(room).or_default();
        } else {
            next.remove(&room);
        }
        if next.len() > MAX_MIRROR_SPACES {
            return Err(scoped_invalid_input());
        }
        if let Err(error) = write_settings_file(&self.path, &stored(&next)) {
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
    /// Sets the storage limit of `room`, which must be mirrored. A limit not saved still holds
    /// for this run, and the response says it was not saved for a restart.
    fn save_limit(
        &self,
        room: RoomId,
        limit_bytes: Option<u64>,
    ) -> Result<bool, DesktopStateError> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(preference) = rooms.get_mut(&room) else {
            return Err(scoped_invalid_input());
        };
        preference.limit_bytes = limit_bytes;
        if let Err(error) = write_settings_file(&self.path, &stored(&rooms)) {
            eprintln!("Desktop mirror limit was not saved: {error}");
            self.saved.store(false, Ordering::Release);
            return Ok(false);
        }
        self.saved.store(true, Ordering::Release);
        Ok(true)
    }
}
/// The file form of `rooms`: each Space's id to its preferences.
fn stored(rooms: &BTreeMap<RoomId, MirrorPreference>) -> BTreeMap<String, MirrorPreference> {
    rooms
        .iter()
        .map(|(room, preference)| (encode_id(room.as_bytes()), *preference))
        .collect()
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
    /// `None` is unlimited.
    limit_bytes: Option<u64>,
    /// No new file is fetched for the Space: its limit is reached.
    at_limit: bool,
}
/// What `scoped-mirror-revoked` carries: the account whose mirror consent for
/// the Space was dropped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MirrorRevokedEvent {
    account_id: String,
    space_id: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MirrorSpaceInput {
    binding: LocalDeviceBinding,
    space_id: String,
    enabled: bool,
    /// Turning off: also free what the mirror held (see the module doc).
    #[serde(default)]
    free: bool,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MirrorLimitInput {
    binding: LocalDeviceBinding,
    space_id: String,
    /// `None` is unlimited; otherwise at least 1 GB.
    limit_bytes: Option<u64>,
}
impl DesktopState {
    /// The limits first, so a Space's first pass already keeps within its own. A saved free
    /// is noted again before the Spaces are set, so the cleanup a restart resumes already
    /// frees; one whose mirror is on again or holds nothing any more is done.
    pub(super) fn apply_mirror_spaces(&self) {
        let rooms = self.app.scoped_rooms();
        let mirrored = self.mirror_spaces.current();
        self.mirror_spaces.settle_frees(|room| {
            mirrored.contains(&room)
                || rooms
                    .mirror_status(room)
                    .is_ok_and(|status| status.held_bytes == 0)
        });
        for room in self.mirror_spaces.frees() {
            rooms.free_mirror_on_off(room);
        }
        rooms.set_mirror_limits(self.mirror_spaces.limits());
        rooms.set_mirrored_spaces(mirrored);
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
                    limit_bytes: status.limit_bytes,
                    at_limit: status.at_limit,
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
        if *room.as_bytes() == [0; 32] || input.enabled && input.free {
            return Err(scoped_invalid_input());
        }
        let context = self
            .capture_network_operation_context(scoped_stale_binding())
            .await?;
        let _operation = self.operations.lock().await;
        self.require_current_binding(context, &input.binding)?;
        // A one-member page performs the existing current-member guard; then
        // the member needs the standing to mirror. Disabling stale consent
        // remains possible after leaving the Space or losing the standing.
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
                return Err(DesktopStateError::Scoped(
                    ScopedErrorKind::MirrorNotPermitted,
                ));
            }
        }
        // Saved and noted before the mirror turns off, so its first OFF cleanup already
        // frees, also after a restart; turning it on again cancels it first.
        let free_saved = if input.free && self.mirror_spaces.current().contains(&room) {
            let saved = self.mirror_spaces.save_free(room, true);
            self.app.scoped_rooms().free_mirror_on_off(room);
            saved
        } else if input.enabled {
            self.mirror_spaces.save_free(room, false)
        } else {
            true
        };
        let saved = self.mirror_spaces.save(room, input.enabled)? && free_saved;
        self.apply_mirror_spaces();
        Ok(self.mirror_spaces_saved(context, saved))
    }
    /// Turns on the mirrors an imported backup names, behind the settings switch's guards: the
    /// local member is current and may mirror the Space. A Space mirrored already keeps its
    /// limit. Whether every one is on and saved.
    pub(super) async fn restore_mirror_spaces(&self, rooms: Vec<RoomId>) -> bool {
        let _operation = self.operations.lock().await;
        let held = self.mirror_spaces.current();
        let scoped = self.app.scoped_rooms();
        let mut restored = true;
        let mut changed = false;
        for room in rooms.into_iter().filter(|room| !held.contains(room)) {
            let permitted = *room.as_bytes() != [0; 32]
                && scoped.space_members_page(room, None, 1).is_ok()
                && scoped.may_mirror(room).unwrap_or(false);
            if permitted && matches!(self.mirror_spaces.save(room, true), Ok(true)) {
                changed = true;
            } else {
                restored = false;
            }
        }
        if changed {
            self.apply_mirror_spaces();
        }
        restored
    }
    /// Sets a mirrored Space's storage limit; raising it resumes fetching at once.
    async fn set_mirror_limit(
        &self,
        input: MirrorLimitInput,
    ) -> Result<MirrorSpacesResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&input.space_id)?;
        if *room.as_bytes() == [0; 32] || !valid_limit(input.limit_bytes) {
            return Err(scoped_invalid_input());
        }
        let context = self
            .capture_network_operation_context(scoped_stale_binding())
            .await?;
        let _operation = self.operations.lock().await;
        self.require_current_binding(context, &input.binding)?;
        let saved = self.mirror_spaces.save_limit(room, input.limit_bytes)?;
        self.app
            .scoped_rooms()
            .set_mirror_limits(self.mirror_spaces.limits());
        Ok(self.mirror_spaces_saved(context, saved))
    }
    /// A change's caller is still the session it was bound to.
    fn require_current_binding(
        &self,
        context: super::NetworkOperationContext,
        binding: &LocalDeviceBinding,
    ) -> Result<(), DesktopStateError> {
        if !self.network_operation_is_current(context)
            || *binding != LocalDeviceBinding::from_context(context)
            || self
                .app
                .store()
                .local_identity()
                .map_err(|_| DesktopStateError::StateUnavailable)?
                != Some(context.identity)
        {
            return Err(scoped_stale_binding());
        }
        Ok(())
    }
    /// The response to a change that was `saved` or not.
    fn mirror_spaces_saved(
        &self,
        context: super::NetworkOperationContext,
        saved: bool,
    ) -> MirrorSpacesResponse {
        MirrorSpacesResponse {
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
        }
    }
}

impl DesktopState {
    /// Drops the saved consent of every mirror hub-app revoked since the last
    /// call (the local member may not mirror the Space any more), and returns
    /// one event for each Space this device still held consent for, so each
    /// revocation is told once. Turning it on again is the user's choice.
    pub(crate) async fn take_mirror_revocations(&self) -> Vec<MirrorRevokedEvent> {
        let revoked = self.app.scoped_rooms().take_mirror_revocations();
        if revoked.is_empty() {
            return Vec::new();
        }
        let _operation = self.operations.lock().await;
        let Some(identity) = self.app.store().local_identity().ok().flatten() else {
            return Vec::new();
        };
        let account_id = encode_id(identity.account_id().as_bytes());
        let held = self.mirror_spaces.current();
        let mut events = Vec::new();
        for room in revoked.into_iter().filter(|room| held.contains(room)) {
            // Disabling never exceeds the bound; a failed write still ends
            // this run's consent and is reported by `saved`.
            let _ = self.mirror_spaces.save(room, false);
            events.push(MirrorRevokedEvent {
                account_id: account_id.clone(),
                space_id: encode_id(room.as_bytes()),
            });
        }
        events
    }
}

#[cfg(feature = "swarm-hooks")]
impl DesktopState {
    /// Test-only (the bot swarm's mirror scenario, `swarm_hooks`): what
    /// `scoped_mirror_spaces` answers.
    pub(crate) async fn swarm_mirror_spaces(
        &self,
    ) -> Result<MirrorSpacesResponse, DesktopStateError> {
        self.mirror_spaces_response().await
    }

    /// Test-only: `scoped_set_mirror_space` for `space_id`, bound to this
    /// device's current session as the settings switch binds it.
    pub(crate) async fn swarm_set_mirror_space(
        &self,
        space_id: String,
        enabled: bool,
    ) -> Result<MirrorSpacesResponse, DesktopStateError> {
        let binding = self.mirror_spaces_response().await?.binding;
        self.set_mirror_space(MirrorSpaceInput {
            binding,
            space_id,
            enabled,
            free: false,
        })
        .await
    }

    /// Test-only: whether hub-app mirrors `space_id` now (`is_mirrored`).
    pub(crate) fn swarm_is_mirrored(&self, space_id: &str) -> Result<bool, DesktopStateError> {
        let room = parse_scoped_room_id(space_id)?;
        Ok(self.app.scoped_rooms().is_mirrored(room))
    }

    /// Test-only: hub-app's revocation watch, which
    /// [`spawn_revocation_events`] follows.
    pub(crate) fn swarm_subscribe_mirror_revocations(&self) -> tokio::sync::watch::Receiver<u64> {
        self.app.scoped_rooms().subscribe_mirror_revocations()
    }
}

/// Starts the task that turns hub-app's mirror revocations into dropped
/// consent and the `scoped-mirror-revoked` event (see the module doc); it
/// ends once hub-app's revocation watch is gone.
pub(crate) fn spawn_revocation_events(app: AppHandle) {
    let mut revocations = app
        .state::<DesktopState>()
        .app
        .scoped_rooms()
        .subscribe_mirror_revocations();
    tauri::async_runtime::spawn(async move {
        loop {
            let events = app.state::<DesktopState>().take_mirror_revocations().await;
            for event in &events {
                let _ = app.emit(SCOPED_MIRROR_REVOKED_EVENT, event);
            }
            if revocations.changed().await.is_err() {
                return;
            }
        }
    });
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
#[tauri::command]
pub async fn scoped_set_mirror_limit(
    request: MirrorLimitInput,
    state: State<'_, DesktopState>,
) -> Result<MirrorSpacesResponse, CommandError> {
    state.set_mirror_limit(request).await.map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use hub_core::{
        room_scope::{
            RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind,
            derive_room_scope_generation_id, derive_room_scope_id,
        },
        room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
        room_scoped_operation::SignedRoomScopedOperation,
        wire::WireVersion,
    };

    use super::*;
    use crate::state::{now_ms, scoped_spaces::parse_scoped_account_id};

    /// The harness of `scoped_roles.rs`, copied rather than shared like every
    /// sibling test module's: a fresh account, no network. The returned
    /// directory owns the vault/store files and must outlive `state`.
    async fn ready_state() -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        (directory, state)
    }

    fn account_id_of(state: &DesktopState) -> String {
        let snapshot = serde_json::to_value(state.snapshot().unwrap()).unwrap();
        snapshot["account"]["accountId"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn space_scope_operations(
        state: &DesktopState,
        room_id: RoomId,
    ) -> Vec<SignedRoomScopedOperation> {
        let scope_id = derive_room_scope_id(&RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::SPACE_GOVERNANCE,
            room_id,
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        })
        .unwrap();
        let (frontier, _pages) = build_room_scope_frontier(scope_id, &[]).unwrap();
        let generation_id = derive_room_scope_generation_id(&RoomScopeGenerationIdBody {
            version: WireVersion::new(),
            scope_id,
            frontier_commitment: derive_room_scope_frontier_commitment(&frontier).unwrap(),
        })
        .unwrap();
        state
            .app
            .store()
            .room_scoped_admission_operations(scope_id, generation_id, u64::MAX)
            .unwrap()
    }

    /// Carries the whole Space scope of `from` to `to`, as a session would.
    fn import_space_scope(from: &DesktopState, to: &DesktopState, space_id: &str) {
        let room_id = parse_scoped_room_id(space_id).unwrap();
        let report = to
            .app
            .scoped_rooms()
            .import_operations(room_id, space_scope_operations(from, room_id), Vec::new())
            .unwrap();
        assert!(report.rejected.is_empty(), "{report:?}");
    }

    /// A Space `owner` made with `member` joined, with no network.
    async fn space_with_member(owner: &DesktopState, member: &DesktopState) -> String {
        let created = owner
            .scoped_create_space("Mirror Space".to_owned())
            .await
            .unwrap();
        let space_id = serde_json::to_value(created).unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();
        let room_id = parse_scoped_room_id(&space_id).unwrap();
        let owner_rooms = owner.app.scoped_rooms();
        let member_rooms = member.app.scoped_rooms();
        let owner_authority = owner_rooms.local_account_authority(room_id).unwrap();
        let member_authority = member_rooms.local_account_authority(room_id).unwrap();
        member_rooms.register_account_authority(owner_authority);
        owner_rooms.register_account_authority(member_authority);

        let member_account_id = parse_scoped_account_id(&account_id_of(member)).unwrap();
        let owner_device = owner
            .app
            .unlock_local_device_platform_user()
            .await
            .expect("unlock the owner's device");
        let invited = owner_rooms.invite(
            owner_device.signing_device(),
            room_id,
            member_account_id,
            now_ms().unwrap(),
        );
        owner_device.lock();
        let ticket = invited.unwrap();
        import_space_scope(owner, member, &space_id);

        let device = member
            .app
            .unlock_local_device_platform_user()
            .await
            .unwrap();
        let now = now_ms().unwrap();
        let joined = member_rooms
            .request_join(device.signing_device(), &ticket, now)
            .and_then(|request| {
                member_rooms.accept_join(device.signing_device(), &ticket, request, now)
            });
        device.lock();
        let acceptance = joined.unwrap();
        let report = owner_rooms
            .import_operations(room_id, vec![acceptance.clone()], Vec::new())
            .unwrap();
        assert!(
            report.admitted.contains(&acceptance.unsigned.operation_id),
            "{report:?}"
        );
        space_id
    }

    /// Asks `state` to turn mirroring of `space_id` on or off, bound to its
    /// current session.
    async fn set(
        state: &DesktopState,
        space_id: &str,
        enabled: bool,
    ) -> Result<MirrorSpacesResponse, DesktopStateError> {
        let binding = state.mirror_spaces_response().await.unwrap().binding;
        state
            .set_mirror_space(MirrorSpaceInput {
                binding,
                space_id: space_id.to_owned(),
                enabled,
                free: false,
            })
            .await
    }

    /// Asks `state` to set the storage limit of the mirror of `space_id`.
    async fn set_limit(
        state: &DesktopState,
        space_id: &str,
        limit_bytes: Option<u64>,
    ) -> Result<MirrorSpacesResponse, DesktopStateError> {
        let binding = state.mirror_spaces_response().await.unwrap().binding;
        state
            .set_mirror_limit(MirrorLimitInput {
                binding,
                space_id: space_id.to_owned(),
                limit_bytes,
            })
            .await
    }

    /// What the mirror preferences file of `state` holds, read as at a restart.
    fn reopened_limits(state: &DesktopState) -> (BTreeSet<RoomId>, BTreeMap<RoomId, u64>) {
        let reopened = DesktopMirrorSpaces::open(state.app.store().data_dir());
        (reopened.current(), reopened.limits())
    }

    /// A role `owner` defines in `space_id` with `bits` alone, assigned to
    /// `member`, and carried to the device of `member`. Returns the role id.
    async fn give_role(
        owner: &DesktopState,
        member: &DesktopState,
        space_id: &str,
        bits: &[&str],
    ) -> String {
        let defined = owner
            .scoped_define_role(
                space_id.to_owned(),
                "Keepers".to_owned(),
                bits.iter().map(|bit| (*bit).to_owned()).collect(),
                None,
                None,
                false,
            )
            .await
            .unwrap();
        let role_id = serde_json::to_value(defined).unwrap()["roleId"]
            .as_str()
            .unwrap()
            .to_owned();
        owner
            .scoped_assign_role(space_id.to_owned(), role_id.clone(), account_id_of(member))
            .await
            .unwrap();
        import_space_scope(owner, member, space_id);
        role_id
    }

    #[track_caller]
    fn assert_not_permitted<T: std::fmt::Debug>(result: Result<T, DesktopStateError>) {
        match result {
            Err(DesktopStateError::Scoped(ScopedErrorKind::MirrorNotPermitted)) => {}
            other => panic!("expected scoped_mirror_not_permitted, got {other:?}"),
        }
    }

    /// The owner may mirror; a plain member is refused with the stable code
    /// and saves nothing; MIRROR_SPACE and MANAGE_SPACE each let a member
    /// mirror.
    #[tokio::test]
    async fn only_a_member_who_may_mirror_saves_mirror_consent() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let (_manager_directory, manager) = ready_state().await;
        let space_id = space_with_member(&owner, &member).await;
        let room = parse_scoped_room_id(&space_id).unwrap();

        let saved = set(&owner, &space_id, true).await.unwrap();
        assert!(saved.saved);
        assert_eq!(saved.space_ids, vec![space_id.clone()]);
        assert!(owner.app.scoped_rooms().is_mirrored(room));

        assert_eq!(
            ScopedErrorKind::MirrorNotPermitted.code(),
            "scoped_mirror_not_permitted"
        );
        assert_not_permitted(set(&member, &space_id, true).await);
        assert!(member.mirror_spaces.current().is_empty());
        assert!(!member.app.scoped_rooms().is_mirrored(room));
        // Turning it off needs no standing.
        assert!(set(&member, &space_id, false).await.unwrap().saved);

        give_role(&owner, &member, &space_id, &["mirror_space"]).await;
        let saved = set(&member, &space_id, true).await.unwrap();
        assert_eq!(saved.space_ids, vec![space_id.clone()]);
        assert!(member.app.scoped_rooms().is_mirrored(room));

        let second = space_with_member(&owner, &manager).await;
        let second_room = parse_scoped_room_id(&second).unwrap();
        assert_not_permitted(set(&manager, &second, true).await);
        give_role(&owner, &manager, &second, &["manage_space"]).await;
        set(&manager, &second, true).await.unwrap();
        assert!(manager.app.scoped_rooms().is_mirrored(second_room));
    }

    /// A Space newly mirrored gets the 25 GB default, here and in hub-app, and keeps it, a
    /// custom limit or unlimited across a restart; a limit below 1 GB or for a Space not
    /// mirrored is refused, and an entry saved without the field reads as the default.
    #[tokio::test]
    async fn a_new_mirror_gets_the_default_limit_and_its_limit_survives_a_restart() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let space_id = space_with_member(&owner, &member).await;
        let room = parse_scoped_room_id(&space_id).unwrap();
        assert!(matches!(
            set_limit(&owner, &space_id, Some(10 * GIB)).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));

        let saved = set(&owner, &space_id, true).await.unwrap();
        assert_eq!(saved.status.len(), 1);
        assert_eq!(
            saved.status[0].limit_bytes,
            Some(DEFAULT_MIRROR_LIMIT_BYTES)
        );
        assert!(!saved.status[0].at_limit);
        assert_eq!(
            owner
                .app
                .scoped_rooms()
                .mirror_status(room)
                .unwrap()
                .limit_bytes,
            Some(DEFAULT_MIRROR_LIMIT_BYTES)
        );
        assert_eq!(
            reopened_limits(&owner),
            (
                BTreeSet::from([room]),
                BTreeMap::from([(room, DEFAULT_MIRROR_LIMIT_BYTES)])
            )
        );

        let custom = set_limit(&owner, &space_id, Some(7 * GIB)).await.unwrap();
        assert!(custom.saved);
        assert_eq!(custom.status[0].limit_bytes, Some(7 * GIB));
        assert_eq!(reopened_limits(&owner).1, BTreeMap::from([(room, 7 * GIB)]));
        // Turning it on again keeps the limit it has.
        set(&owner, &space_id, true).await.unwrap();
        assert_eq!(reopened_limits(&owner).1, BTreeMap::from([(room, 7 * GIB)]));

        let unlimited = set_limit(&owner, &space_id, None).await.unwrap();
        assert_eq!(unlimited.status[0].limit_bytes, None);
        assert_eq!(
            owner
                .app
                .scoped_rooms()
                .mirror_status(room)
                .unwrap()
                .limit_bytes,
            None
        );
        assert_eq!(
            reopened_limits(&owner),
            (BTreeSet::from([room]), BTreeMap::new())
        );
        for refused in [Some(0), Some(GIB - 1)] {
            assert!(matches!(
                set_limit(&owner, &space_id, refused).await,
                Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
            ));
        }

        // Off forgets the limit; on again starts from the default.
        set(&owner, &space_id, false).await.unwrap();
        assert_eq!(reopened_limits(&owner), (BTreeSet::new(), BTreeMap::new()));
        set(&owner, &space_id, true).await.unwrap();
        assert_eq!(
            reopened_limits(&owner).1,
            BTreeMap::from([(room, DEFAULT_MIRROR_LIMIT_BYTES)])
        );

        // Saved with no fields, a Space reads as the default.
        let path = owner.app.store().data_dir().join("mirror-spaces.json");
        std::fs::write(&path, format!("{{\"{space_id}\":null}}")).unwrap();
        assert_eq!(
            reopened_limits(&owner),
            (
                BTreeSet::from([room]),
                BTreeMap::from([(room, DEFAULT_MIRROR_LIMIT_BYTES)])
            )
        );
        std::fs::write(&path, format!("{{\"{space_id}\":{{}}}}")).unwrap();
        assert_eq!(
            reopened_limits(&owner).1,
            BTreeMap::from([(room, DEFAULT_MIRROR_LIMIT_BYTES)])
        );
    }

    /// A free is saved across a restart until it is done or cancelled: turning the mirror on
    /// again cancels it durably, and a free whose mirror holds nothing any more is done and
    /// goes, here at once since nothing was fetched.
    #[tokio::test]
    async fn a_saved_free_lasts_until_it_is_done_or_cancelled() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let space_id = space_with_member(&owner, &member).await;
        let room = parse_scoped_room_id(&space_id).unwrap();
        let reopened_frees =
            |state: &DesktopState| DesktopMirrorSpaces::open(state.app.store().data_dir()).frees();
        set(&owner, &space_id, true).await.unwrap();
        let binding = owner.mirror_spaces_response().await.unwrap().binding;
        let off = owner
            .set_mirror_space(MirrorSpaceInput {
                binding,
                space_id: space_id.clone(),
                enabled: false,
                free: true,
            })
            .await
            .unwrap();
        assert!(off.saved);
        assert!(!owner.app.scoped_rooms().is_mirrored(room));
        assert_eq!(reopened_frees(&owner), BTreeSet::new(), "nothing was held");

        // A free left by an app closed before its cleanup ended is read at the next start.
        assert!(owner.mirror_spaces.save_free(room, true));
        assert_eq!(reopened_frees(&owner), BTreeSet::from([room]));
        set(&owner, &space_id, true).await.unwrap();
        assert_eq!(
            reopened_frees(&owner),
            BTreeSet::new(),
            "turning it on again cancels the free"
        );

        set(&owner, &space_id, false).await.unwrap();
        assert!(owner.mirror_spaces.save_free(room, true));
        owner.apply_mirror_spaces();
        assert_eq!(
            reopened_frees(&owner),
            BTreeSet::new(),
            "a mirror holding nothing is freed"
        );
    }

    /// Freeing is only for turning a mirror off.
    #[tokio::test]
    async fn freeing_while_turning_a_mirror_on_is_refused() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let space_id = space_with_member(&owner, &member).await;
        let binding = owner.mirror_spaces_response().await.unwrap().binding;
        assert!(matches!(
            owner
                .set_mirror_space(MirrorSpaceInput {
                    binding,
                    space_id: space_id.clone(),
                    enabled: true,
                    free: true,
                })
                .await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
        ));
        assert!(owner.mirror_spaces.current().is_empty());
    }

    /// A member whose role stops allowing it loses its mirror at once: the
    /// switch goes off, the saved consent goes durably, the revocation is
    /// told once, and getting the role back turns nothing on again.
    #[tokio::test]
    async fn losing_the_standing_drops_saved_consent_and_tells_it_once() {
        let (_owner_directory, owner) = ready_state().await;
        let (_member_directory, member) = ready_state().await;
        let space_id = space_with_member(&owner, &member).await;
        let room = parse_scoped_room_id(&space_id).unwrap();
        let role_id = give_role(&owner, &member, &space_id, &["mirror_space"]).await;
        set(&member, &space_id, true).await.unwrap();
        assert!(member.app.scoped_rooms().is_mirrored(room));
        assert!(member.take_mirror_revocations().await.is_empty());

        owner
            .scoped_unassign_role(space_id.clone(), role_id.clone(), account_id_of(&member))
            .await
            .unwrap();
        import_space_scope(&owner, &member, &space_id);
        assert!(!member.app.scoped_rooms().is_mirrored(room));
        assert!(member.app.scoped_rooms().mirrored_spaces().is_empty());

        assert_eq!(
            member.take_mirror_revocations().await,
            vec![MirrorRevokedEvent {
                account_id: account_id_of(&member),
                space_id: space_id.clone(),
            }]
        );
        assert!(member.mirror_spaces.current().is_empty());
        assert!(
            DesktopMirrorSpaces::open(member.app.store().data_dir())
                .current()
                .is_empty(),
            "the consent is gone from the saved preferences too"
        );
        assert!(member.take_mirror_revocations().await.is_empty());

        owner
            .scoped_assign_role(space_id.clone(), role_id, account_id_of(&member))
            .await
            .unwrap();
        import_space_scope(&owner, &member, &space_id);
        assert!(member.mirror_spaces.current().is_empty());
        assert!(!member.app.scoped_rooms().is_mirrored(room));
    }
}
