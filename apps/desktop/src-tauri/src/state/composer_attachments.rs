//! Files that join a composer's tray without the picker (test round 1, wave 4, the composer
//! lane): bytes pasted from the clipboard and paths dropped from the operating system. Both end
//! where a pick does, in a selection `attachment_selections.rs` holds for one Space channel or one
//! DM, and the send that consumes it cannot tell them apart. The webview names the target, and the
//! selection a paste or a drop adds to (its token and the generation the composer last saw); with
//! none, the files start one. Every answer is the selection as it stands then, in the shape the
//! picker answers with.
//!
//! - A paste arrives as the command's raw body (its target in a header) and is copied into a file of its own,
//!   `pasted-attachments/<random>/<name>` under the data directory: nothing else is ever written
//!   and nothing outside it is read. The name is made safe as an exported file's is
//!   (`sanitize_export_file_name`), so it can never leave its folder. One paste is bounded by the
//!   attachment content limit ([`hub_app::SCOPED_ATTACHMENT_MAX_FILE_BYTES`]), and a copy starts
//!   only when the volume has room for it beside a headroom (never by a cap on how much a person
//!   may share); the files of one message are bounded by their count. The registry deletes a copy
//!   when its selection lets go of it, a refused paste deletes its own, a paste whose pieces stop
//!   coming goes after [`PASTE_IDLE_LIMIT`] or with its account's state, and the start of a run
//!   deletes what an earlier run left ([`sweep_staged_files`]): no selection outlives a run.
//! - A drop names files where they are, exactly as the picker's pick does, and copies nothing. A
//!   native drop event grants its paths (`DesktopState::grant_dropped_paths`, called from
//!   `lib.rs`); on Windows, a WebView2 File message grants the host-side paths of its real `File`
//!   objects under the page's random drop id (`DesktopState::grant_dropped_paths_for`). The page
//!   never names a path of its own: a granted path can be added once, by its grant, and a drop
//!   that names one the window did not receive is refused. Each path must also be absolute, a
//!   regular file within the content limit, and outside the app's own data directory (the
//!   account's database and keys live there and are never a drop's).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use data_encoding::{BASE64, HEXLOWER};
use hub_core::{
    content::ContentFileName, ids::AccountId, limits::ROOM_ATTACHMENT_REFS, sync::LockExt,
};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::attachment_selections::{
    AttachmentAddError, PickSpaceAttachmentsResponse, SelectedAttachment, SelectionTarget,
    map_attachment_selection_error, parse_channel_id, parse_room_id, random_nonzero_secret,
    release_staged, selected_attachment,
};
use super::scoped_attachments::sanitize_export_file_name;
use super::{DesktopState, DesktopStateError, now_ms, parse_account_id};

/// Under the data directory: one folder per pasted file, each holding the file.
const PASTED_ATTACHMENT_DIRECTORY: &str = "pasted-attachments";

/// Room left on the data volume after a staged copy starts: less than this refuses the paste before
/// a single byte is written (`space_attachment_staging_unavailable`), so a full disk never leaves
/// the app itself without room to work.
const STAGING_FREE_SPACE_HEADROOM_BYTES: u64 = 1024 * 1024 * 1024;

/// How many dropped paths stay granted at once; the oldest is forgotten first.
#[cfg(any(test, feature = "runtime-e2e", all(desktop, feature = "gui")))]
const DROPPED_PATHS_KEPT: usize = 64;

/// How many keyed drops (a Windows WebView2 File message) stay granted at once; the oldest is
/// forgotten first. One drop carries at most one message's files.
#[cfg(any(test, all(windows, feature = "gui")))]
const DROPPED_GRANTS_KEPT: usize = 8;

/// The shape of a drop id the page makes for a WebView2 File message: 32 hex characters.
#[cfg(any(test, all(windows, feature = "gui")))]
pub(crate) fn valid_drop_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The paths the operating system dropped on the window, which a drop may add to a selection. The
/// page hands paths back to the commands, and a path in its hands proves nothing, so a command
/// takes only one the window's drop event granted: the page cannot attach a file the user did
/// not drop. A native drop grants plain paths (`take`); a Windows WebView2 File message grants
/// them under its random drop id (`take_grant`), so only that message's files become usable.
/// Bounded, and independent of the clock: a grant lasts until it is used or forgotten.
#[derive(Default)]
pub(super) struct DroppedPaths {
    kept: VecDeque<PathBuf>,
    #[cfg(any(test, all(windows, feature = "gui")))]
    keyed: VecDeque<(String, Vec<PathBuf>)>,
}

impl DroppedPaths {
    /// Grants `paths`. A path dropped again is granted afresh, at the newest place.
    #[cfg(any(test, feature = "runtime-e2e", all(desktop, feature = "gui")))]
    fn grant(&mut self, paths: &[PathBuf]) {
        for path in paths {
            self.kept.retain(|kept| kept != path);
            self.kept.push_back(path.clone());
            if self.kept.len() > DROPPED_PATHS_KEPT {
                self.kept.pop_front();
            }
        }
    }

    /// Grants `paths` under `drop_id`, replacing an older grant of the same id.
    #[cfg(any(test, all(windows, feature = "gui")))]
    fn grant_keyed(&mut self, drop_id: &str, paths: &[PathBuf]) {
        self.keyed.retain(|(id, _)| id != drop_id);
        self.keyed.push_back((drop_id.to_owned(), paths.to_vec()));
        while self.keyed.len() > DROPPED_GRANTS_KEPT {
            self.keyed.pop_front();
        }
    }

    /// Uses up the grants of every path in `paths`, or, when any of them was not granted, none.
    fn take(&mut self, paths: &[PathBuf]) -> bool {
        if !paths.iter().all(|path| self.kept.contains(path)) {
            return false;
        }
        self.kept.retain(|kept| !paths.contains(kept));
        true
    }

    /// Uses up the grant named `drop_id`, if one is held.
    #[cfg(any(test, all(windows, feature = "gui")))]
    fn take_grant(&mut self, drop_id: &str) -> Option<Vec<PathBuf>> {
        let at = self.keyed.iter().position(|(id, _)| id == drop_id)?;
        self.keyed.remove(at).map(|(_, paths)| paths)
    }
}

/// The selection a paste or a drop adds to: the token the composer holds and the generation it
/// last saw.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttachmentSelectionBase {
    selection_token: String,
    generation: u32,
}

impl AttachmentSelectionBase {
    fn as_pair(&self) -> (&str, u32) {
        (self.selection_token.as_str(), self.generation)
    }
}

/// Whose tray a paste goes to.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum PastedTarget {
    #[serde(rename_all = "camelCase")]
    Space {
        space_id: String,
        channel_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Dm { peer_account_id: String },
}

/// One piece of a paste, named beside its bytes (see [`pasted_header`]). A paste travels in
/// pieces of at most [`PASTED_PIECE_MAX_BYTES`], so no IPC call holds the window or the page for
/// long: the first piece has no `upload` and starts the copy, each later one names the `upload`
/// the first answered with, and the piece that completes `size` adds the file to the tray.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PastedPiece {
    target: PastedTarget,
    base: Option<AttachmentSelectionBase>,
    file_name: String,
    size: u64,
    upload: Option<String>,
}

impl PastedTarget {
    /// The selection this target's tray holds.
    pub(crate) fn selection_target(&self) -> Result<SelectionTarget, DesktopStateError> {
        Ok(match self {
            Self::Space {
                space_id,
                channel_id,
            } => SelectionTarget::SpaceChannel {
                room_id: parse_room_id(space_id)?,
                channel_id: parse_channel_id(channel_id)?,
            },
            Self::Dm { peer_account_id } => SelectionTarget::DirectMessage {
                peer_account_id: parse_account_id(peer_account_id)?,
            },
        })
    }

    /// The chat this target names, for the chat-lock check.
    pub(crate) fn chat_lock_target(&self) -> Result<hub_store::ChatLockTarget, DesktopStateError> {
        Ok(match self.selection_target()? {
            SelectionTarget::SpaceChannel { room_id, .. } => {
                hub_store::ChatLockTarget::room(room_id)
            }
            SelectionTarget::DirectMessage { peer_account_id } => {
                hub_store::ChatLockTarget::dm(peer_account_id)
            }
        })
    }
}

impl PastedPiece {
    /// A piece the webxdc bridge stages for `target`: the app's `sendToChat`
    /// file, already bounded by the bridge's own chat-file limit.
    pub(crate) fn webxdc(
        target: PastedTarget,
        file_name: String,
        size: u64,
        upload: Option<String>,
    ) -> Self {
        Self {
            target,
            base: None,
            file_name,
            size,
            upload,
        }
    }

    /// The tray this piece is addressed to; the chat-lock guard refuses a locked one.
    pub(crate) fn target(&self) -> &PastedTarget {
        &self.target
    }
}

/// How a paste stands after a piece: more is wanted, or the tray holds the file.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PasteProgress {
    Partial {
        upload: String,
    },
    #[serde(rename_all = "camelCase")]
    Done {
        selection: PickSpaceAttachmentsResponse,
    },
}

/// The header that names a paste's piece: the base64 of its JSON. The bytes are the command's
/// raw body, so a paste is never text on either side of the IPC.
pub const PASTED_HEADER: &str = "x-yappers-paste";

/// The most bytes one piece of a paste carries (the page sends 512 KiB).
pub(crate) const PASTED_PIECE_MAX_BYTES: usize = 1024 * 1024;

/// How many pastes may be arriving at once; a newer one ends the oldest.
const PENDING_PASTES_KEPT: usize = 4;

/// How long a paste may wait for its next piece. The page sends them back to back, so one that
/// waits this long lost its page.
const PASTE_IDLE_LIMIT: Duration = Duration::from_secs(10 * 60);

/// A file or folder the app made for its own short use, deleted when this drops unless it was
/// kept: on an error, a cancelled call and a closed account alike. Made before the first byte is
/// written, so a write cut short leaves nothing either.
pub(super) struct TemporaryPath(Option<PathBuf>);

impl TemporaryPath {
    pub(super) const fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    /// Writes `bytes` to a new file at `path`. The write is not cut off by a cancelled caller:
    /// one that went on in the background would put the file back after its deletion.
    pub(super) fn write(path: PathBuf, bytes: &[u8]) -> std::io::Result<Self> {
        let temporary = Self::new(path.clone());
        std::fs::write(path, bytes)?;
        Ok(temporary)
    }

    /// The path belongs to something else now.
    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for TemporaryPath {
    fn drop(&mut self) {
        let Some(path) = self.0.take() else {
            return;
        };
        let removed = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(error) = removed
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %path.display(), "a temporary file stayed until the next start");
        }
    }
}

/// The piece a paste's header names; malformed is a refused paste.
pub fn pasted_header(value: Option<&str>) -> Result<PastedPiece, DesktopStateError> {
    let json = value
        .and_then(|value| BASE64.decode(value.as_bytes()).ok())
        .ok_or(DesktopStateError::SpaceAttachmentPasteInvalid)?;
    serde_json::from_slice(&json).map_err(|_| DesktopStateError::SpaceAttachmentPasteInvalid)
}

/// The pastes whose pieces are still arriving, each copied into a file of its own as they come,
/// the one whose last piece came first at the front. Dropped with the state that holds it, and
/// each paste's copy with it.
#[derive(Default)]
pub(super) struct PendingPastes {
    open: VecDeque<(String, PendingPaste)>,
    /// A task ends the pastes that wait too long ([`end_idle_pastes`]).
    watched: bool,
}

struct PendingPaste {
    /// The copy's own folder, deleted with the paste.
    folder: TemporaryPath,
    path: PathBuf,
    size: u64,
    written: u64,
    /// When its last piece came.
    touched_at: Instant,
}

/// Ends each paste that waited [`PASTE_IDLE_LIMIT`] for a piece, until none is open or the state
/// that holds them is gone.
async fn end_idle_pastes(pastes: Weak<Mutex<PendingPastes>>) {
    loop {
        let due = {
            let Some(pastes) = pastes.upgrade() else {
                return;
            };
            let mut pastes = pastes.lock_unpoisoned();
            let now = Instant::now();
            pastes
                .open
                .retain(|(_, paste)| now.duration_since(paste.touched_at) < PASTE_IDLE_LIMIT);
            let Some((_, oldest)) = pastes.open.front() else {
                pastes.watched = false;
                return;
            };
            oldest.touched_at + PASTE_IDLE_LIMIT
        };
        tokio::time::sleep_until(due).await;
    }
}

impl DesktopState {
    /// Deletes every half-arrived paste: the account closes, so no piece follows.
    pub(super) fn end_pending_pastes(&self) {
        self.pending_pastes.lock_unpoisoned().open.clear();
    }

    /// Takes one piece of a paste (`bytes`): copies it into the paste's own file and, once the
    /// paste is whole, adds the file to the selection the piece's `base` names for a Space channel
    /// or a DM, or starts one. A refused piece ends the paste and deletes what it had copied.
    pub fn stage_pasted(
        &self,
        piece: PastedPiece,
        bytes: &[u8],
    ) -> Result<PasteProgress, DesktopStateError> {
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::SpaceAuthorityUnavailable)?;
        let target = piece.target.selection_target()?;
        let mut pending = self.take_pending_paste(&piece)?;
        append_piece(&mut pending, bytes)?;
        if pending.written < pending.size {
            let upload = HEXLOWER.encode(
                &random_nonzero_secret()
                    .map_err(|_| DesktopStateError::SpaceAttachmentStagingUnavailable)?[..16],
            );
            let mut open = self
                .pending_pastes
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            if open.open.len() >= PENDING_PASTES_KEPT {
                open.open.pop_front();
            }
            pending.touched_at = Instant::now();
            open.open.push_back((upload.clone(), pending));
            // Every command runs on the runtime; without one the next start sweeps the copy.
            if !open.watched
                && let Ok(runtime) = tokio::runtime::Handle::try_current()
            {
                open.watched = true;
                runtime.spawn(end_idle_pastes(Arc::downgrade(&self.pending_pastes)));
            }
            return Ok(PasteProgress::Partial { upload });
        }
        let name = sanitize_export_file_name(&piece.file_name);
        let staged = SelectedAttachment {
            source_path: pending.path,
            file_name: ContentFileName::new(name)
                .map_err(|_| DesktopStateError::SpaceAttachmentPasteInvalid)?,
            size_bytes: pending.size,
            staged: true,
        };
        // The selection deletes the copy from here on, and a refused addition does at once.
        pending.folder.keep();
        let selection =
            self.join_selection(target, piece.base, account_id, vec![staged], now_ms())?;
        Ok(PasteProgress::Done { selection })
    }

    /// The paste a piece continues, taken out of the open ones, or a new one for a first piece.
    fn take_pending_paste(&self, piece: &PastedPiece) -> Result<PendingPaste, DesktopStateError> {
        admit_paste_size(piece.size)?;
        let name = sanitize_export_file_name(&piece.file_name);
        ContentFileName::new(name.clone())
            .map_err(|_| DesktopStateError::SpaceAttachmentPasteInvalid)?;
        let Some(upload) = &piece.upload else {
            let data_dir = self.app.store().data_dir();
            admit_paste(piece.size, || {
                hub_store::salvage::free_space(data_dir)
                    .map_err(|_| DesktopStateError::SpaceAttachmentStagingUnavailable)
            })?;
            let root = data_dir.join(PASTED_ATTACHMENT_DIRECTORY);
            let (folder, path) = write_staged_file(&root, &name, &[])
                .map_err(|_| DesktopStateError::SpaceAttachmentStagingUnavailable)?;
            return Ok(PendingPaste {
                folder,
                path,
                size: piece.size,
                written: 0,
                touched_at: Instant::now(),
            });
        };
        let mut open = self
            .pending_pastes
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let at = open
            .open
            .iter()
            .position(|(token, _)| token == upload)
            .ok_or(DesktopStateError::SpaceAttachmentPasteInvalid)?;
        let (_, pending) = open.open.remove(at).expect("position is in range");
        // A later piece names the same file and size as the first did.
        if pending.size != piece.size
            || pending.path.file_name() != Some(std::ffi::OsStr::new(&name))
        {
            return Err(DesktopStateError::SpaceAttachmentPasteInvalid);
        }
        Ok(pending)
    }

    /// Forwarding (the message menu's Forward): copies the plaintext of `source`, a file of a
    /// message this device holds, into a staged file of its own beside the pasted ones and adds
    /// it to the selection `base` names for `target`, or starts one. The send that consumes the
    /// selection encrypts the copy afresh under the target's keys, as for any picked file, and
    /// the registry deletes the copy when the selection lets go of it. The copy is read through
    /// the export path, so a file this device has not downloaded, or a newcomer's file still
    /// held back, is refused exactly as its Save is.
    pub async fn stage_forwarded_attachment(
        &self,
        source: super::attachment_thumbnails::StoredAttachmentThumbnailTarget,
        target: PastedTarget,
        base: Option<AttachmentSelectionBase>,
    ) -> Result<PickSpaceAttachmentsResponse, DesktopStateError> {
        use super::attachment_thumbnails::StoredAttachmentThumbnailTarget as Source;
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::SpaceAuthorityUnavailable)?;
        let selection_target = target.selection_target()?;
        let root = self
            .app
            .store()
            .data_dir()
            .join(PASTED_ATTACHMENT_DIRECTORY);
        let folder = new_staging_folder(&root)
            .map_err(|_| DesktopStateError::SpaceAttachmentStagingUnavailable)?;
        let temporary = TemporaryPath::new(folder.clone());
        let exported = match source {
            Source::SpaceChannel {
                space_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
            } => self
                .scoped_export_attachment_with_context(
                    space_id,
                    channel_id,
                    create_operation_id,
                    origin_operation_id,
                    folder.clone(),
                    None,
                )
                .await
                .map(|done| (done.destination, done.file_bytes)),
            Source::DirectMessage {
                peer_account_id,
                delivery_id,
                content_id,
            } => self
                .dm_export_attachment_with_context(
                    peer_account_id,
                    delivery_id,
                    content_id,
                    folder.clone(),
                    None,
                )
                .await
                .map(|done| (done.destination, done.file_bytes)),
        };
        let staged = exported.and_then(|(destination, size_bytes)| {
            let source_path = PathBuf::from(destination);
            let name = source_path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
                .ok_or(DesktopStateError::SpaceAttachmentSourceUnavailable)?;
            Ok(SelectedAttachment {
                source_path,
                file_name: ContentFileName::new(name)
                    .map_err(|_| DesktopStateError::SpaceAttachmentSourceUnavailable)?,
                size_bytes,
                staged: true,
            })
        });
        let staged = staged?;
        temporary.keep();
        self.join_selection(selection_target, base, account_id, vec![staged], now_ms())
    }

    /// Adds the files dropped on the channel of a Space to the selection `base` names, or starts
    /// one. Nothing is copied. `drop_id` names a Windows WebView2 File message's grant; without
    /// it, `paths` must be paths the window's own native drop event granted.
    pub fn add_dropped_space_attachments(
        &self,
        space_id: String,
        channel_id: String,
        base: Option<AttachmentSelectionBase>,
        drop_id: Option<String>,
        paths: Option<Vec<PathBuf>>,
    ) -> Result<PickSpaceAttachmentsResponse, DesktopStateError> {
        let target = SelectionTarget::SpaceChannel {
            room_id: parse_room_id(&space_id)?,
            channel_id: parse_channel_id(&channel_id)?,
        };
        self.add_dropped_attachments(target, base, drop_id, paths)
    }

    /// Records the paths the operating system dropped on the window: the only ones a native drop
    /// may add to a selection. Called for every native drop event the window receives.
    #[cfg(any(test, feature = "runtime-e2e", all(desktop, feature = "gui")))]
    pub fn grant_dropped_paths(&self, paths: &[PathBuf]) {
        // A poisoned lock grants nothing, and the drop then fails cleanly.
        if let Ok(mut granted) = self.dropped_paths.lock() {
            granted.grant(paths);
        }
    }

    /// Records a Windows WebView2 File message's paths under its page-made `drop_id`: only an add
    /// that names that id can use them, once. Answers whether the grant was held.
    #[cfg(any(test, all(windows, feature = "gui")))]
    pub fn grant_dropped_paths_for(&self, drop_id: &str, paths: &[PathBuf]) -> bool {
        if !valid_drop_id(drop_id) || paths.is_empty() || paths.len() > ROOM_ATTACHMENT_REFS {
            return false;
        }
        if let Ok(mut granted) = self.dropped_paths.lock() {
            granted.grant_keyed(drop_id, paths);
            return true;
        }
        false
    }

    /// The DM twin of [`Self::add_dropped_space_attachments`].
    pub fn add_dropped_dm_attachments(
        &self,
        peer_account_id: String,
        base: Option<AttachmentSelectionBase>,
        drop_id: Option<String>,
        paths: Option<Vec<PathBuf>>,
    ) -> Result<PickSpaceAttachmentsResponse, DesktopStateError> {
        let target = SelectionTarget::DirectMessage {
            peer_account_id: parse_account_id(&peer_account_id)?,
        };
        self.add_dropped_attachments(target, base, drop_id, paths)
    }

    fn add_dropped_attachments(
        &self,
        target: SelectionTarget,
        base: Option<AttachmentSelectionBase>,
        drop_id: Option<String>,
        paths: Option<Vec<PathBuf>>,
    ) -> Result<PickSpaceAttachmentsResponse, DesktopStateError> {
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::SpaceAuthorityUnavailable)?;
        let paths = match (drop_id, paths) {
            #[cfg(any(test, all(windows, feature = "gui")))]
            (Some(drop_id), None) if valid_drop_id(&drop_id) => self
                .dropped_paths
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?
                .take_grant(&drop_id)
                .ok_or(DesktopStateError::SpaceAttachmentSourceUnavailable)?,
            (None, Some(paths)) => {
                let granted = self
                    .dropped_paths
                    .lock()
                    .map_err(|_| DesktopStateError::StateUnavailable)?
                    .take(&paths);
                if !granted {
                    return Err(DesktopStateError::SpaceAttachmentSourceUnavailable);
                }
                paths
            }
            _ => return Err(DesktopStateError::SpaceAttachmentSourceUnavailable),
        };
        if paths.is_empty() {
            return Err(DesktopStateError::SpaceAttachmentSourceUnavailable);
        }
        if paths.len() > ROOM_ATTACHMENT_REFS {
            return Err(DesktopStateError::SpaceAttachmentSelectionFull);
        }
        let data_dir = self.app.store().data_dir();
        let files = paths
            .into_iter()
            .map(|path| dropped_attachment(path, data_dir))
            .collect::<Result<Vec<_>, _>>()?;
        self.join_selection(target, base, account_id, files, now_ms())
    }

    /// Puts `files` into the selection `base` names, or a new one. A refused addition releases the
    /// copies staged for it, so a paste that did not land leaves nothing on disk.
    fn join_selection(
        &self,
        target: SelectionTarget,
        base: Option<AttachmentSelectionBase>,
        account_id: AccountId,
        files: Vec<SelectedAttachment>,
        now: u64,
    ) -> Result<PickSpaceAttachmentsResponse, DesktopStateError> {
        let added = self
            .attachment_selections
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)
            .and_then(|mut registry| {
                registry
                    .add_files(
                        base.as_ref().map(AttachmentSelectionBase::as_pair),
                        account_id,
                        self.session_id,
                        target,
                        files.clone(),
                        now,
                    )
                    .map_err(map_add_error)
            });
        match added {
            Ok(summary) => Ok(summary.into()),
            Err(error) => {
                release_staged(&files);
                Err(error)
            }
        }
    }
}

/// Deletes every copy an earlier run staged for pasted files, every orphan left in the scoped
/// staging folder (ciphertext temps and stripped photo copies), and this app's own export temp
/// files. No selection or send outlives a run, so none of them is wanted any more; called once as
/// the state opens (D7).
pub(super) fn sweep_staged_files(data_dir: &Path) {
    let _ = std::fs::remove_dir_all(data_dir.join(PASTED_ATTACHMENT_DIRECTORY));
    sweep_staging_directory(
        &data_dir.join(super::scoped_space_settings::SCOPED_CONTENT_STAGING_DIRECTORY),
    );
    sweep_export_temps(data_dir);
}

/// Removes every entry of `directory`: files by literal path, real directories with their
/// contents. A link or junction is removed as a link, never followed; a directory that does not
/// exist is already clean.
fn sweep_staging_directory(directory: &Path) {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            tracing::warn!(%error, path = %directory.display(), "staging could not be swept");
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let removed = match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_file() => std::fs::remove_file(&path),
            Ok(metadata) if metadata.file_type().is_symlink() => std::fs::remove_file(&path),
            Ok(metadata) if metadata.is_dir() => std::fs::remove_dir_all(&path),
            Ok(_) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        };
        if let Err(error) = removed {
            tracing::warn!(%error, path = %path.display(), "an orphaned staging entry stayed");
        }
    }
}

/// Deletes `.hub-export-<pid>-<seconds>-<nonce>.tmp` files a crashed save left in `data_dir`.
/// The shape is this app's own (`save_file_commands.rs`), so a lookalike is never touched.
fn sweep_export_temps(data_dir: &Path) {
    let entries = match std::fs::read_dir(data_dir) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!(%error, "export temp files could not be swept");
            return;
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_str().is_some_and(is_export_temp_name) {
            continue;
        }
        if let Err(error) = std::fs::remove_file(entry.path()) {
            tracing::warn!(%error, "an export temp file stayed");
        }
    }
}

/// The app's own export staging name: `.hub-export-<pid>-<seconds>-<nonce>.tmp`, three groups of
/// digits between the prefix and the suffix.
fn is_export_temp_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(".hub-export-") else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(".tmp") else {
        return false;
    };
    let groups = rest.split('-').collect::<Vec<_>>();
    groups.len() == 3
        && groups
            .iter()
            .all(|group| !group.is_empty() && group.bytes().all(|b| b.is_ascii_digit()))
}

fn map_add_error(error: AttachmentAddError) -> DesktopStateError {
    match error {
        AttachmentAddError::Selection(error) => map_attachment_selection_error(error),
        AttachmentAddError::TooManyFiles => DesktopStateError::SpaceAttachmentSelectionFull,
    }
}

/// Whether `size` may be one staged file: non-empty and no larger than any attachment.
fn admit_paste_size(size: u64) -> Result<(), DesktopStateError> {
    if size == 0 {
        return Err(DesktopStateError::SpaceAttachmentPasteInvalid);
    }
    if size > hub_app::SCOPED_ATTACHMENT_MAX_FILE_BYTES {
        return Err(DesktopStateError::SpaceAttachmentPasteTooLarge);
    }
    Ok(())
}

/// Whether a new staged copy of `size` may start: its size is admitted, and the volume has room
/// for it plus [`STAGING_FREE_SPACE_HEADROOM_BYTES`]. `free_bytes` is the check's one outside
/// input, so a test can refuse the disk without filling it.
fn admit_paste(
    size: u64,
    free_bytes: impl FnOnce() -> Result<u64, DesktopStateError>,
) -> Result<(), DesktopStateError> {
    admit_paste_size(size)?;
    let free = free_bytes()?;
    if free < size.saturating_add(STAGING_FREE_SPACE_HEADROOM_BYTES) {
        return Err(DesktopStateError::SpaceAttachmentStagingUnavailable);
    }
    Ok(())
}

/// Appends one piece to a paste's copy; more bytes than the paste said it holds refuse it.
fn append_piece(pending: &mut PendingPaste, bytes: &[u8]) -> Result<(), DesktopStateError> {
    use std::io::Write;
    if bytes.is_empty() || bytes.len() > PASTED_PIECE_MAX_BYTES {
        return Err(DesktopStateError::SpaceAttachmentPasteInvalid);
    }
    let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if pending.written.saturating_add(length) > pending.size {
        return Err(DesktopStateError::SpaceAttachmentPasteInvalid);
    }
    std::fs::OpenOptions::new()
        .append(true)
        .open(&pending.path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|_| DesktopStateError::SpaceAttachmentStagingUnavailable)?;
    pending.written += length;
    Ok(())
}
/// A new empty folder under `root` (made on first use), named at random so two staged files
/// of the same name never meet.
fn new_staging_folder(root: &Path) -> std::io::Result<PathBuf> {
    let secret = random_nonzero_secret().map_err(|_| std::io::Error::other("no entropy"))?;
    let folder = root.join(HEXLOWER.encode(&secret[..16]));
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

/// Writes `bytes` to `file_name` in a new folder under `root` (see [`new_staging_folder`]):
/// the folder, which goes with the returned guard, and the file in it. A write that fails leaves
/// nothing behind.
fn write_staged_file(
    root: &Path,
    file_name: &str,
    bytes: &[u8],
) -> std::io::Result<(TemporaryPath, PathBuf)> {
    let folder = new_staging_folder(root)?;
    let path = folder.join(file_name);
    let temporary = TemporaryPath::new(folder);
    std::fs::write(&path, bytes)?;
    Ok((temporary, path))
}

/// A dropped path as a selection holds it: absolute, outside the data directory, and a regular
/// file within the content limit (`selected_attachment`).
fn dropped_attachment(
    path: PathBuf,
    data_dir: &Path,
) -> Result<SelectedAttachment, DesktopStateError> {
    if !path.is_absolute() || is_inside(&path, data_dir) {
        return Err(DesktopStateError::SpaceAttachmentSourceUnavailable);
    }
    selected_attachment(path).map_err(map_attachment_selection_error)
}

/// Whether `path` lies in `folder`, once both are resolved. A path that cannot be resolved is not
/// inside anything: `selected_attachment` refuses it for the same reason.
fn is_inside(path: &Path, folder: &Path) -> bool {
    match (std::fs::canonicalize(path), std::fs::canonicalize(folder)) {
        (Ok(path), Ok(folder)) => path.starts_with(folder),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer() -> String {
        "b".repeat(64)
    }

    fn space_id() -> String {
        "a".repeat(64)
    }

    fn channel_id() -> String {
        "c".repeat(64)
    }

    async fn ready_state() -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        (directory, state)
    }

    fn piece(
        target: PastedTarget,
        base: Option<AttachmentSelectionBase>,
        name: &str,
        size: usize,
        upload: Option<String>,
    ) -> PastedPiece {
        PastedPiece {
            target,
            base,
            file_name: name.to_owned(),
            size: size as u64,
            upload,
        }
    }

    fn space(channel: String) -> PastedTarget {
        PastedTarget::Space {
            space_id: space_id(),
            channel_id: channel,
        }
    }

    /// Sends `bytes` as the page does, in pieces of `PIECE` bytes, and answers with the selection.
    fn paste_to(
        state: &DesktopState,
        target: impl Fn() -> PastedTarget,
        base: Option<AttachmentSelectionBase>,
        name: &str,
        bytes: &[u8],
    ) -> Result<PickSpaceAttachmentsResponse, DesktopStateError> {
        const PIECE: usize = 512 * 1024;
        let mut upload = None;
        let mut base = base;
        for chunk in bytes.chunks(PIECE) {
            let sent = piece(target(), base.take(), name, bytes.len(), upload.take());
            match state.stage_pasted(sent, chunk)? {
                PasteProgress::Partial { upload: next } => upload = Some(next),
                PasteProgress::Done { selection } => return Ok(selection),
            }
        }
        Err(DesktopStateError::SpaceAttachmentPasteInvalid)
    }

    fn paste(
        state: &DesktopState,
        channel: String,
        base: Option<AttachmentSelectionBase>,
        name: &str,
        bytes: &[u8],
    ) -> Result<PickSpaceAttachmentsResponse, DesktopStateError> {
        if bytes.is_empty() {
            return state
                .stage_pasted(piece(space(channel), base, name, 0, None), bytes)
                .map(|_| unreachable!("an empty paste is refused"));
        }
        paste_to(state, || space(channel.clone()), base, name, bytes)
    }

    /// The selection as the composer reads it, and its base for the next addition.
    fn view(
        response: PickSpaceAttachmentsResponse,
    ) -> (serde_json::Value, AttachmentSelectionBase) {
        let value = serde_json::to_value(response).unwrap();
        let base = AttachmentSelectionBase {
            selection_token: value["selectionToken"].as_str().unwrap().to_owned(),
            generation: u32::try_from(value["generation"].as_u64().unwrap()).unwrap(),
        };
        (value, base)
    }

    fn names(view: &serde_json::Value) -> Vec<String> {
        view["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["fileName"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Every file staged under the data directory, as `folder/name` paths.
    fn staged_files(state: &DesktopState) -> Vec<PathBuf> {
        let root = state
            .app
            .store()
            .data_dir()
            .join(PASTED_ATTACHMENT_DIRECTORY);
        let Ok(folders) = std::fs::read_dir(&root) else {
            return Vec::new();
        };
        let mut files = Vec::new();
        for folder in folders {
            for file in std::fs::read_dir(folder.unwrap().path()).unwrap() {
                files.push(file.unwrap().path());
            }
        }
        files.sort();
        files
    }

    #[test]
    fn a_paste_header_names_its_piece_or_the_paste_is_refused() {
        let header = |json: serde_json::Value| BASE64.encode(json.to_string().as_bytes());
        let space = header(serde_json::json!({
            "target": { "kind": "space", "spaceId": space_id(), "channelId": channel_id() },
            "base": { "selectionToken": "t", "generation": 2 }, "fileName": "image.png",
            "size": 9, "upload": null,
        }));
        assert!(matches!(
            pasted_header(Some(&space)),
            Ok(PastedPiece { file_name, base: Some(_), size: 9, upload: None, .. }) if file_name == "image.png"
        ));
        let dm = header(serde_json::json!({
            "target": { "kind": "dm", "peerAccountId": peer() }, "base": null, "fileName": "a.txt",
            "size": 1, "upload": "ab",
        }));
        assert!(matches!(
            pasted_header(Some(&dm)),
            Ok(PastedPiece {
                target: PastedTarget::Dm { .. },
                upload: Some(_),
                ..
            })
        ));
        for refused in [
            None,
            Some("not base64 !".to_owned()),
            Some(header(
                serde_json::json!({ "target": { "kind": "dm", "peerAccountId": peer() } }),
            )),
            Some(header(serde_json::json!({
                "target": { "kind": "dm", "peerAccountId": peer() }, "base": null, "fileName": "a",
                "size": 1, "upload": null, "path": "C:\\x",
            }))),
        ] {
            assert!(matches!(
                pasted_header(refused.as_deref()),
                Err(DesktopStateError::SpaceAttachmentPasteInvalid)
            ));
        }
    }

    #[tokio::test]
    async fn a_paste_arrives_in_pieces_and_a_wrong_piece_ends_it_without_a_trace() {
        let (_directory, state) = ready_state().await;
        // Three pieces make one file, byte for byte.
        let bytes: Vec<u8> = (0..1_300_000_u32)
            .map(|index| (index % 251) as u8)
            .collect();
        let (view, _) = view(paste(&state, channel_id(), None, "photo.jpg", &bytes).unwrap());
        assert_eq!(names(&view), ["photo.jpg"]);
        let staged = staged_files(&state);
        assert_eq!(std::fs::read(&staged[0]).unwrap(), bytes);

        // A piece for an upload nobody started, and one naming another size, are refused; the
        // half-copied paste is deleted.
        let unknown = piece(space(channel_id()), None, "x.png", 4, Some("00".repeat(16)));
        assert!(matches!(
            state.stage_pasted(unknown, b"ab"),
            Err(DesktopStateError::SpaceAttachmentPasteInvalid)
        ));
        let PasteProgress::Partial { upload } = state
            .stage_pasted(piece(space(channel_id()), None, "x.png", 4, None), b"ab")
            .unwrap()
        else {
            panic!("half a paste is partial");
        };
        assert_eq!(staged_files(&state).len(), 2);
        let resized = piece(space(channel_id()), None, "x.png", 5, Some(upload));
        assert!(state.stage_pasted(resized, b"abc").is_err());
        assert_eq!(staged_files(&state).len(), 1);

        let PasteProgress::Partial { upload } = state
            .stage_pasted(
                piece(space(channel_id()), None, "cancel.png", 4, None),
                b"ab",
            )
            .unwrap()
        else {
            panic!("partial upload expected");
        };
        let cancel = piece(space(channel_id()), None, "cancel.png", 4, Some(upload));
        assert!(state.stage_pasted(cancel, &[]).is_err());
        assert_eq!(staged_files(&state).len(), 1);

        // More bytes than the paste said it holds are refused too.
        let PasteProgress::Partial { upload } = state
            .stage_pasted(piece(space(channel_id()), None, "y.png", 3, None), b"ab")
            .unwrap()
        else {
            panic!("half a paste is partial");
        };
        let long = piece(space(channel_id()), None, "y.png", 3, Some(upload));
        assert!(state.stage_pasted(long, b"cd").is_err());
        assert_eq!(staged_files(&state).len(), 1);
    }

    #[tokio::test]
    async fn a_pasted_file_is_staged_in_the_data_directory_and_joins_the_selection() {
        let (_directory, state) = ready_state().await;
        let first = paste(&state, channel_id(), None, "image.png", b"png bytes").unwrap();
        let (first, base) = view(first);
        assert_eq!(names(&first), ["image.png"]);
        assert_eq!(first["files"][0]["sizeBytes"], "9");
        assert_eq!(first["generation"], 0);
        let staged = staged_files(&state);
        assert_eq!(staged.len(), 1);
        assert!(staged[0].starts_with(state.app.store().data_dir()));
        assert_eq!(std::fs::read(&staged[0]).unwrap(), b"png bytes");

        // A second paste of the same name adds a file of its own, and the generation moves on.
        let second = paste(&state, channel_id(), Some(base), "image.png", b"more bytes").unwrap();
        let (second, _) = view(second);
        assert_eq!(names(&second), ["image.png", "image.png"]);
        assert_eq!(second["generation"], 1);
        assert_eq!(second["selectionToken"], first["selectionToken"]);
        assert_eq!(staged_files(&state).len(), 2);
    }

    #[tokio::test]
    async fn a_pasted_file_reaches_a_dm_selection_and_leaves_with_its_discard() {
        let (_directory, state) = ready_state().await;
        let dm = || PastedTarget::Dm {
            peer_account_id: peer(),
        };
        let response = paste_to(&state, dm, None, "message.txt", b"a long text").unwrap();
        let (response, base) = view(response);
        assert_eq!(names(&response), ["message.txt"]);
        assert_eq!(staged_files(&state).len(), 1);

        // The DM's discard is the picker's, and it takes the copy with it.
        state
            .discard_dm_attachment_selection(peer(), base.selection_token)
            .unwrap();
        assert!(staged_files(&state).is_empty());
    }

    #[tokio::test]
    async fn a_selection_bound_to_one_channel_takes_no_paste_for_another() {
        let (_directory, state) = ready_state().await;
        let first = paste(&state, channel_id(), None, "one.txt", b"1").unwrap();
        let (_, base) = view(first);
        let error = paste(&state, "d".repeat(64), Some(base), "two.txt", b"2").unwrap_err();
        assert!(matches!(
            error,
            DesktopStateError::SpaceAttachmentSelectionInvalid
        ));
        // The refused paste left no copy behind; the first one is still there.
        assert_eq!(staged_files(&state).len(), 1);
    }

    #[test]
    fn a_paste_is_admitted_to_the_attachment_bound_and_needs_disk_headroom() {
        let bound = hub_app::SCOPED_ATTACHMENT_MAX_FILE_BYTES;
        assert!(admit_paste(100 * 1024 * 1024, || Ok(4 * 1024 * 1024 * 1024)).is_ok());
        assert!(admit_paste(bound, || Ok(bound + STAGING_FREE_SPACE_HEADROOM_BYTES)).is_ok());
        assert!(matches!(
            admit_paste(bound + 1, || Ok(u64::MAX)),
            Err(DesktopStateError::SpaceAttachmentPasteTooLarge)
        ));
        assert!(matches!(
            admit_paste(0, || Ok(u64::MAX)),
            Err(DesktopStateError::SpaceAttachmentPasteInvalid)
        ));
        assert!(matches!(
            admit_paste(100, || Ok(
                STAGING_FREE_SPACE_HEADROOM_BYTES.saturating_add(99)
            )),
            Err(DesktopStateError::SpaceAttachmentStagingUnavailable)
        ));
        assert!(matches!(
            admit_paste(1, || Err(
                DesktopStateError::SpaceAttachmentStagingUnavailable
            )),
            Err(DesktopStateError::SpaceAttachmentStagingUnavailable)
        ));
    }

    #[test]
    fn the_paste_bound_is_the_attachment_content_bound() {
        // The TS bridge pins the same number (`PASTE_MAX_BYTES`).
        assert_eq!(hub_app::SCOPED_ATTACHMENT_MAX_FILE_BYTES, 4_397_979_401_874);
    }

    /// Starts a paste of four bytes and sends half of it: its upload token.
    fn half_paste(state: &DesktopState, name: &str) -> String {
        let PasteProgress::Partial { upload } = state
            .stage_pasted(piece(space(channel_id()), None, name, 4, None), b"ab")
            .unwrap()
        else {
            panic!("half a paste is partial");
        };
        upload
    }

    /// Lets the tasks woken by the paused clock run.
    async fn run_due_tasks() {
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
    }

    /// Pastes whose page went away are deleted once they waited the limit for a piece, each by
    /// its own last piece, and a later paste is watched again.
    #[tokio::test]
    async fn a_paste_without_progress_is_deleted_after_its_limit() {
        let (_directory, state) = ready_state().await;
        tokio::time::pause();
        half_paste(&state, "gone.png");
        run_due_tasks().await;
        tokio::time::advance(PASTE_IDLE_LIMIT / 2).await;
        half_paste(&state, "later.png");
        assert_eq!(staged_files(&state).len(), 2);
        // A timer fires on the next whole millisecond.
        let tick = Duration::from_millis(1);
        tokio::time::advance(PASTE_IDLE_LIMIT / 2 + tick).await;
        run_due_tasks().await;
        let left = staged_files(&state);
        assert_eq!(left.len(), 1);
        assert!(left[0].ends_with("later.png"));
        tokio::time::advance(PASTE_IDLE_LIMIT / 2 + tick).await;
        run_due_tasks().await;
        assert!(staged_files(&state).is_empty());

        half_paste(&state, "again.png");
        run_due_tasks().await;
        tokio::time::advance(PASTE_IDLE_LIMIT + tick).await;
        run_due_tasks().await;
        assert!(staged_files(&state).is_empty());
    }

    /// Closing the account deletes half-arrived pastes, whether its network is shut down first
    /// or its state is only dropped.
    #[tokio::test]
    async fn closing_the_account_deletes_half_a_paste() {
        let (directory, state) = ready_state().await;
        let pasted = directory.path().join(PASTED_ATTACHMENT_DIRECTORY);
        let folders = || std::fs::read_dir(&pasted).unwrap().count();
        half_paste(&state, "shutdown.png");
        assert_eq!(folders(), 1);
        state.shutdown_network().await;
        assert_eq!(folders(), 0);
        half_paste(&state, "dropped.png");
        assert_eq!(folders(), 1);
        drop(state);
        assert_eq!(folders(), 0);
    }

    /// A mini app's bundle leaves the staging folder when its send is cancelled while the device
    /// unlocks, in a DM and in a Space alike, and when the send is refused.
    #[tokio::test]
    async fn a_cancelled_or_refused_app_send_leaves_no_bundle() {
        let (directory, state) = ready_state().await;
        state.initialize_content_storage().await.unwrap();
        let state = Arc::new(state);
        let staging = directory
            .path()
            .join(super::super::scoped_space_settings::SCOPED_CONTENT_STAGING_DIRECTORY);
        let bundles = || {
            std::fs::read_dir(&staging)
                .unwrap()
                .filter(|entry| {
                    entry
                        .as_ref()
                        .unwrap()
                        .path()
                        .extension()
                        .is_some_and(|extension| extension == "xdc")
                })
                .count()
        };
        let send = |dm: bool| {
            let state = Arc::clone(&state);
            async move {
                let (name, bundle) = ("a.xdc".to_owned(), b"PK a bundle".to_vec());
                if dm {
                    state
                        .dm_send_app(peer(), name, bundle, "App".to_owned(), None, [3; 32])
                        .await
                        .map(|_| ())
                } else {
                    state
                        .scoped_send_app(&space_id(), &channel_id(), name, bundle, None)
                        .await
                        .map(|_| ())
                }
            }
        };
        for dm in [true, false] {
            let gate = super::super::NetworkOperationTestGate::default();
            state.device_unlock_gates.lock().await.before_network = Some(gate.clone());
            let sending = tokio::spawn(send(dm));
            gate.wait_until_entered().await;
            assert_eq!(bundles(), 1, "the bundle waits for the unlock");
            sending.abort();
            assert!(sending.await.unwrap_err().is_cancelled());
            assert_eq!(bundles(), 0, "dm: {dm}");

            state.device_unlock_gates.lock().await.before_network = None;
            assert!(send(dm).await.is_err(), "nobody knows that chat");
            assert_eq!(bundles(), 0, "dm: {dm}");
        }
    }

    #[tokio::test]
    async fn a_write_that_fails_mid_paste_discards_the_partial_copy() {
        let (_directory, state) = ready_state().await;
        let PasteProgress::Partial { upload } = state
            .stage_pasted(
                piece(space(channel_id()), None, "film.mp4", 8, None),
                b"abc",
            )
            .unwrap()
        else {
            panic!("half a paste is partial");
        };
        let staged = staged_files(&state);
        assert_eq!(staged.len(), 1);
        // The next append cannot open the copy any more: the whole partial paste goes.
        std::fs::remove_file(&staged[0]).unwrap();
        let next = piece(space(channel_id()), None, "film.mp4", 8, Some(upload));
        assert!(matches!(
            state.stage_pasted(next, b"def"),
            Err(DesktopStateError::SpaceAttachmentStagingUnavailable)
        ));
        assert!(staged_files(&state).is_empty());
    }

    #[tokio::test]
    async fn a_selection_takes_no_more_pasted_files_than_a_message_carries() {
        let (_directory, state) = ready_state().await;
        let mut base = None;
        for index in 0..ROOM_ATTACHMENT_REFS {
            let response = paste(
                &state,
                channel_id(),
                base.take(),
                &format!("{index}.txt"),
                b"x",
            )
            .unwrap();
            base = Some(view(response).1);
        }
        let error = paste(&state, channel_id(), base.take(), "one-more.txt", b"x").unwrap_err();
        assert!(matches!(
            error,
            DesktopStateError::SpaceAttachmentSelectionFull
        ));
        assert_eq!(staged_files(&state).len(), ROOM_ATTACHMENT_REFS);
    }

    #[test]
    fn a_pasted_name_cannot_leave_its_folder() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join(PASTED_ATTACHMENT_DIRECTORY);
        for name in [
            "..\\..\\evil.txt",
            "../../evil.txt",
            "C:\\Windows\\evil.txt",
            "a/b/c.txt",
            "CON",
            "nul.txt",
            "trailing. ",
            "",
        ] {
            let safe = sanitize_export_file_name(name);
            let (_folder, path) = write_staged_file(&root, &safe, b"bytes").unwrap();
            assert!(path.starts_with(&root), "{name} -> {}", path.display());
            // One folder below the root: a new folder per file, the sanitized name in it.
            assert_eq!(path.parent().unwrap().parent().unwrap(), root.as_path());
            assert_eq!(path.file_name().unwrap().to_str().unwrap(), safe);
            assert!(!safe.contains(['/', '\\', ':']));
        }
    }

    #[test]
    fn two_staged_files_of_one_name_get_folders_of_their_own() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join(PASTED_ATTACHMENT_DIRECTORY);
        let (_first, first) = write_staged_file(&root, "image.png", b"1").unwrap();
        let (_second, second) = write_staged_file(&root, "image.png", b"2").unwrap();
        assert_ne!(first.parent(), second.parent());
        assert_eq!(std::fs::read(first).unwrap(), b"1");
        assert_eq!(std::fs::read(second).unwrap(), b"2");
    }

    #[test]
    fn a_new_run_deletes_what_an_earlier_run_staged() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join(PASTED_ATTACHMENT_DIRECTORY);
        let (folder, path) = write_staged_file(&root, "image.png", b"left behind").unwrap();
        folder.keep();
        std::fs::write(directory.path().join("keep.txt"), b"not staged").unwrap();
        sweep_staged_files(directory.path());
        assert!(!path.exists());
        assert!(!root.exists());
        assert!(directory.path().join("keep.txt").exists());
        // A data directory that never staged anything is no error.
        sweep_staged_files(directory.path());
    }

    /// D7: the open also clears the scoped staging folder (ciphertext temps and stripped photo
    /// copies) and this app's own export temps, and leaves everything else.
    #[test]
    fn a_new_run_deletes_orphaned_scoped_staging_and_export_temps() {
        let directory = tempfile::tempdir().unwrap();
        let staging = directory
            .path()
            .join(super::super::scoped_space_settings::SCOPED_CONTENT_STAGING_DIRECTORY);
        std::fs::create_dir_all(staging.join("outgoing-photos-00112233445566778899aabbccddeeff"))
            .unwrap();
        let ciphertext = staging.join(".tmpciphertext");
        std::fs::write(&ciphertext, b"ciphertext").unwrap();
        let photo = staging
            .join("outgoing-photos-00112233445566778899aabbccddeeff")
            .join("0");
        std::fs::write(&photo, b"clean photo").unwrap();
        let export = directory.path().join(".hub-export-4242-1790000000-7.tmp");
        std::fs::write(&export, b"crashed export").unwrap();
        let lookalike = directory.path().join(".hub-export-report.tmp");
        std::fs::write(&lookalike, b"not ours").unwrap();

        sweep_staged_files(directory.path());

        assert!(!ciphertext.exists());
        assert!(!photo.exists());
        assert!(!export.exists());
        assert!(lookalike.exists());
    }

    #[tokio::test]
    async fn dropped_files_join_the_selection_where_they_are() {
        let (_directory, state) = ready_state().await;
        let outside = tempfile::tempdir().unwrap();
        let report = outside.path().join("report.pdf");
        let photo = outside.path().join("photo.png");
        std::fs::write(&report, b"report").unwrap();
        std::fs::write(&photo, b"photo!").unwrap();

        state.grant_dropped_paths(std::slice::from_ref(&report));
        let first = state
            .add_dropped_space_attachments(
                space_id(),
                channel_id(),
                None,
                None,
                Some(vec![report.clone()]),
            )
            .unwrap();
        let (first, base) = view(first);
        assert_eq!(names(&first), ["report.pdf"]);
        state.grant_dropped_paths(std::slice::from_ref(&photo));
        let second = state
            .add_dropped_space_attachments(
                space_id(),
                channel_id(),
                Some(base),
                None,
                Some(vec![photo]),
            )
            .unwrap();
        let (second, _) = view(second);
        assert_eq!(names(&second), ["report.pdf", "photo.png"]);
        assert_eq!(second["generation"], 1);
        // Nothing was copied, and discarding leaves the originals where they were.
        assert!(staged_files(&state).is_empty());
        state
            .discard_space_attachment_selection(
                space_id(),
                channel_id(),
                second["selectionToken"].as_str().unwrap().to_owned(),
            )
            .unwrap();
        assert!(report.exists());
    }

    #[tokio::test]
    async fn dropped_paths_that_are_no_usable_file_are_refused_whole() {
        let (_directory, state) = ready_state().await;
        let outside = tempfile::tempdir().unwrap();
        let good = outside.path().join("good.txt");
        std::fs::write(&good, b"good").unwrap();
        let inside_app = state.app.store().data_dir().join("account-secret.txt");
        std::fs::write(&inside_app, b"secret").unwrap();
        let dropped = |paths: Vec<PathBuf>| {
            state.grant_dropped_paths(&paths);
            state.add_dropped_dm_attachments(peer(), None, None, Some(paths))
        };
        let refused = |result: Result<PickSpaceAttachmentsResponse, DesktopStateError>| {
            matches!(
                result,
                Err(DesktopStateError::SpaceAttachmentSourceUnavailable)
            )
        };
        // A folder, a file that is not there, a relative path, and the app's own files.
        assert!(refused(dropped(vec![outside.path().to_path_buf()])));
        assert!(refused(dropped(vec![outside.path().join("missing.txt")])));
        assert!(refused(dropped(vec![PathBuf::from("good.txt")])));
        assert!(refused(dropped(vec![inside_app])));
        // One bad path refuses the whole drop, and an empty drop adds nothing.
        assert!(refused(dropped(vec![
            good.clone(),
            outside.path().join("missing.txt")
        ])));
        assert!(refused(dropped(Vec::new())));
        // More paths than a message carries.
        let many = vec![good.clone(); ROOM_ATTACHMENT_REFS + 1];
        assert!(matches!(
            dropped(many),
            Err(DesktopStateError::SpaceAttachmentSelectionFull)
        ));
        // The good one alone is fine.
        assert!(dropped(vec![good]).is_ok());
    }

    #[tokio::test]
    async fn a_page_cannot_name_a_path_the_window_did_not_drop() {
        let (_directory, state) = ready_state().await;
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("id_rsa");
        let dropped = outside.path().join("dropped.txt");
        std::fs::write(&secret, b"private").unwrap();
        std::fs::write(&dropped, b"dropped").unwrap();
        let add =
            |paths: Vec<PathBuf>| state.add_dropped_dm_attachments(peer(), None, None, Some(paths));
        let refused = |result: Result<PickSpaceAttachmentsResponse, DesktopStateError>| {
            matches!(
                result,
                Err(DesktopStateError::SpaceAttachmentSourceUnavailable)
            )
        };

        // Nothing was dropped: an existing, readable file is refused all the same.
        assert!(refused(add(vec![secret.clone()])));

        // A drop grants its own paths only, and one ungranted path refuses the whole addition
        // without using up the grants of the others.
        state.grant_dropped_paths(std::slice::from_ref(&dropped));
        assert!(refused(add(vec![dropped.clone(), secret.clone()])));
        let response = add(vec![dropped.clone()]).unwrap();
        assert_eq!(names(&view(response).0), ["dropped.txt"]);

        // A grant is used once: naming the path again needs another drop.
        assert!(refused(add(vec![dropped.clone()])));
        state.grant_dropped_paths(std::slice::from_ref(&dropped));
        assert!(add(vec![dropped]).is_ok());
        assert!(refused(add(vec![secret])));
    }

    #[tokio::test]
    async fn a_webview2_drop_grant_is_usable_only_by_its_id_once() {
        let (_directory, state) = ready_state().await;
        let outside = tempfile::tempdir().unwrap();
        let path = outside.path().join("film.mp4");
        std::fs::write(&path, b"film").unwrap();
        let refused = |result: Result<PickSpaceAttachmentsResponse, DesktopStateError>| {
            matches!(
                result,
                Err(DesktopStateError::SpaceAttachmentSourceUnavailable)
            )
        };

        let id = "ab".repeat(16);
        state.grant_dropped_paths_for(&id, std::slice::from_ref(&path));
        // A keyed grant is not reachable by the page naming paths, only by its id.
        assert!(refused(state.add_dropped_dm_attachments(
            peer(),
            None,
            None,
            Some(vec![path.clone()]),
        )));
        assert!(refused(state.add_dropped_dm_attachments(
            peer(),
            None,
            Some("cd".repeat(16)),
            None,
        )));
        let response = state
            .add_dropped_dm_attachments(peer(), None, Some(id.clone()), None)
            .unwrap();
        assert_eq!(names(&view(response).0), ["film.mp4"]);
        // Used up: the id cannot add again.
        assert!(refused(state.add_dropped_dm_attachments(
            peer(),
            None,
            Some(id),
            None,
        )));

        // The existing path checks still refuse the app's own data directory under a keyed grant.
        let inside = state.app.store().data_dir().join("account-secret.txt");
        std::fs::write(&inside, b"secret").unwrap();
        let inside_id = "ef".repeat(16);
        state.grant_dropped_paths_for(&inside_id, std::slice::from_ref(&inside));
        assert!(refused(state.add_dropped_dm_attachments(
            peer(),
            None,
            Some(inside_id),
            None,
        )));
    }

    #[tokio::test]
    async fn a_poisoned_dropped_paths_set_refuses_a_stale_grant() {
        let (_directory, state) = ready_state().await;
        let outside = tempfile::tempdir().unwrap();
        let path = outside.path().join("report.pdf");
        std::fs::write(&path, b"report").unwrap();

        // A panic between a grant's insert and its use poisons the set with the
        // path still in it. The grant is stale, so it must never be honoured.
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut granted = state
                .dropped_paths
                .lock()
                .expect("the grant set starts unpoisoned");
            granted.grant(std::slice::from_ref(&path));
            panic!("panic with the path granted");
        }));
        assert!(poisoned.is_err());
        assert!(state.dropped_paths.lock().is_err());

        // Granting again after the poison is refused, and using the stale grant
        // fails closed instead of adding the path.
        state.grant_dropped_paths(std::slice::from_ref(&path));
        let error = state
            .add_dropped_dm_attachments(peer(), None, None, Some(vec![path]))
            .unwrap_err();
        assert!(matches!(error, DesktopStateError::StateUnavailable));
    }

    #[test]
    fn dropped_path_grants_are_bounded_and_forget_the_oldest_first() {
        let mut granted = DroppedPaths::default();
        let path = |index: usize| PathBuf::from(format!("/dropped/{index}.txt"));
        let all: Vec<PathBuf> = (0..DROPPED_PATHS_KEPT + 6).map(path).collect();
        granted.grant(&all);
        assert_eq!(granted.kept.len(), DROPPED_PATHS_KEPT);
        // The six oldest are gone, the newest are all still granted.
        for index in 0..6 {
            assert!(!granted.take(&[path(index)]), "{index}");
        }
        assert!(granted.take(&[path(6), path(DROPPED_PATHS_KEPT + 5)]));
        // Used up: they are not granted a second time.
        assert!(!granted.take(&[path(6)]));
    }

    #[test]
    fn using_dropped_path_grants_is_all_or_nothing() {
        let mut granted = DroppedPaths::default();
        let one = PathBuf::from("/dropped/one.txt");
        let two = PathBuf::from("/dropped/two.txt");
        let other = PathBuf::from("/dropped/other.txt");
        granted.grant(&[one.clone(), two.clone()]);
        assert!(!granted.take(&[one.clone(), other]));
        // The refused use left both grants in place.
        assert!(granted.take(&[two, one]));
        assert!(granted.kept.is_empty());
    }

    #[test]
    fn a_file_dropped_again_is_granted_afresh_at_the_newest_place() {
        let mut granted = DroppedPaths::default();
        let path = |index: usize| PathBuf::from(format!("/dropped/{index}.txt"));
        granted.grant(&[path(0)]);
        let others: Vec<PathBuf> = (1..DROPPED_PATHS_KEPT).map(path).collect();
        granted.grant(&others);
        assert_eq!(granted.kept.len(), DROPPED_PATHS_KEPT);
        // Dropped again, the oldest moves to the newest place, so the next drop pushes out another.
        granted.grant(&[path(0)]);
        granted.grant(&[path(DROPPED_PATHS_KEPT)]);
        assert_eq!(granted.kept.len(), DROPPED_PATHS_KEPT);
        assert!(granted.take(&[path(0)]));
        assert!(!granted.take(&[path(1)]));
    }
}
