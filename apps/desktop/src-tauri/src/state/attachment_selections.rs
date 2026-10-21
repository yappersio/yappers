//! The attachment picker: the files a user picked for one Space channel or
//! one DM conversation (test round 1, T29h), held as a selection bound to the
//! account, session and that target until a send consumes it or it expires.
//! The `pick_space_attachments`, `remove_space_attachment_selection_file` and
//! `discard_space_attachment_selection` commands build and edit a Space
//! channel's selection through the methods below, and `dm_attachments.rs`'s
//! DM twins a conversation's; `scoped_attachments.rs`'s
//! `scoped_send_attachments` and `dm_attachments.rs`'s `dm_send_attachments`
//! consume one. A selection picked for one target never serves another, and
//! both kinds answer with the same response shapes and error codes.
//!
//! A file can also join a selection without the picker (test round 1, wave 4,
//! the composer lane): `add_files` takes the paths a drop names and the copies
//! `composer_attachments.rs` staged for pasted bytes. A staged copy belongs to
//! the app, so the registry deletes it, and the folder it was staged in, the
//! moment its selection lets go of it: a removal, a discard, a spent send or an
//! expiry. A failed send keeps the selection, and its copies, for a retry.

#[cfg(test)]
use std::sync::Arc;
use std::{collections::BTreeMap, path::PathBuf};

use hub_core::{
    content::{CONTENT_MAX_PLAINTEXT_BYTES, ContentFileName},
    ids::{AccountId, RoomChannelId, RoomId},
    limits::ROOM_ATTACHMENT_REFS,
};
use hub_crypto::{EntropySource, OsEntropy};
use serde::Serialize;

use super::scoped_spaces::decode_hex_32;
use super::{DesktopState, DesktopStateError, now_ms};

const SELECTION_TTL_MS: u64 = 10 * 60 * 1_000;
const MAX_SELECTIONS: usize = 32;
/// The most bytes the copies staged for pasted files may take together, over every selection at
/// once: a paste is for small things, and each copy sits on disk beside the original it came from.
const STAGED_TOTAL_MAX_BYTES: u64 = 128 * 1024 * 1024;

#[cfg(test)]
#[derive(Clone, Default)]
pub(super) struct DesktopContentTestGates {
    /// Parks a scoped attachment send (`scoped_attachments.rs`) right before
    /// it stages its attachments, with `operations` free (ADR 0055 plan
    /// slice S23d).
    pub(super) before_scoped_attachment_stage: Option<DesktopAsyncContentTestGate>,
    /// Parks a scoped attachment send after its commit, with `operations`
    /// free, before it names the pins of what it committed (BE-03).
    pub(super) before_scoped_attachment_finish: Option<DesktopAsyncContentTestGate>,
    /// Parks after the first fetch preflight, before waiting for the network lane.
    pub(super) before_scoped_attachment_network: Option<DesktopAsyncContentTestGate>,
    /// Parks a scoped attachment fetch (`scoped_attachments.rs`) where its
    /// transfer would run: under the `network` lock, inside the cut-off that
    /// shutdown ends.
    pub(super) during_scoped_attachment_fetch: Option<DesktopAsyncContentTestGate>,
    /// The same for a Space avatar fetch (`scoped_space_settings.rs`).
    pub(super) during_scoped_avatar_fetch: Option<DesktopAsyncContentTestGate>,
}

#[cfg(test)]
#[derive(Clone, Default)]
pub(super) struct DesktopAsyncContentTestGate {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

#[cfg(test)]
impl DesktopAsyncContentTestGate {
    pub(super) async fn wait_until_entered(&self) {
        self.entered.notified().await;
    }

    pub(super) fn release(&self) {
        self.release.notify_one();
    }

    pub(super) async fn enter(&self) {
        self.entered.notify_one();
        self.release.notified().await;
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickSpaceAttachmentsResponse {
    selection_token: String,
    files: Vec<PickedSpaceAttachment>,
    expires_at_ms: String,
    generation: u32,
}

impl From<AttachmentSelectionSummary> for PickSpaceAttachmentsResponse {
    fn from(selection: AttachmentSelectionSummary) -> Self {
        Self {
            selection_token: selection.token,
            files: selection
                .files
                .into_iter()
                .map(|file| PickedSpaceAttachment {
                    file_name: file.file_name.into_inner(),
                    size_bytes: file.size_bytes.to_string(),
                })
                .collect(),
            expires_at_ms: selection.expires_at_ms.to_string(),
            generation: selection.generation,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PickedSpaceAttachment {
    file_name: String,
    size_bytes: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardSpaceAttachmentSelectionResponse {
    discarded: bool,
}

impl DiscardSpaceAttachmentSelectionResponse {
    pub(super) const fn discarded() -> Self {
        Self { discarded: true }
    }
}

impl DesktopState {
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub fn register_space_attachment_selection(
        &self,
        space_id: String,
        channel_id: String,
        paths: Vec<PathBuf>,
    ) -> Result<PickSpaceAttachmentsResponse, DesktopStateError> {
        let space_id = parse_room_id(&space_id)?;
        let channel_id = parse_channel_id(&channel_id)?;
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::SpaceAuthorityUnavailable)?;
        let now_ms = now_ms()?;
        let selection = self
            .attachment_selections
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?
            .register(
                account_id,
                self.session_id,
                SelectionTarget::SpaceChannel {
                    room_id: space_id,
                    channel_id,
                },
                paths,
                now_ms,
            )
            .map_err(map_attachment_selection_error)?;
        Ok(selection.into())
    }

    pub fn remove_space_attachment_selection_file(
        &self,
        space_id: String,
        channel_id: String,
        selection_token: String,
        attachment_index: u32,
        expected_selection_generation: u32,
    ) -> Result<Option<PickSpaceAttachmentsResponse>, DesktopStateError> {
        let space_id = parse_room_id(&space_id)?;
        let channel_id = parse_channel_id(&channel_id)?;
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::SpaceAuthorityUnavailable)?;
        let selection = self
            .attachment_selections
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?
            .remove_file(
                &selection_token,
                account_id,
                self.session_id,
                SelectionTarget::SpaceChannel {
                    room_id: space_id,
                    channel_id,
                },
                attachment_index,
                expected_selection_generation,
                now_ms()?,
            )
            .map_err(map_attachment_selection_error)?
            .map(Into::into);
        Ok(selection)
    }

    pub fn discard_space_attachment_selection(
        &self,
        space_id: String,
        channel_id: String,
        selection_token: String,
    ) -> Result<DiscardSpaceAttachmentSelectionResponse, DesktopStateError> {
        let space_id = parse_room_id(&space_id)?;
        let channel_id = parse_channel_id(&channel_id)?;
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::SpaceAuthorityUnavailable)?;
        self.attachment_selections
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?
            .discard(
                &selection_token,
                account_id,
                self.session_id,
                SelectionTarget::SpaceChannel {
                    room_id: space_id,
                    channel_id,
                },
                now_ms()?,
            )
            .map_err(map_attachment_selection_error)?;
        Ok(DiscardSpaceAttachmentSelectionResponse::discarded())
    }
}

pub(super) fn map_attachment_selection_error(error: AttachmentSelectionError) -> DesktopStateError {
    match error {
        AttachmentSelectionError::Invalid => DesktopStateError::SpaceAttachmentSelectionInvalid,
        AttachmentSelectionError::Expired => DesktopStateError::SpaceAttachmentSelectionExpired,
        AttachmentSelectionError::InUse => DesktopStateError::SpaceAttachmentSelectionInUse,
        AttachmentSelectionError::Capacity => DesktopStateError::SpaceAttachmentSelectionCapacity,
        AttachmentSelectionError::SourceUnavailable => {
            DesktopStateError::SpaceAttachmentSourceUnavailable
        }
        AttachmentSelectionError::EntropyUnavailable => {
            DesktopStateError::SpaceAttachmentSelectionEntropyUnavailable
        }
    }
}

pub(super) fn parse_room_id(value: &str) -> Result<RoomId, DesktopStateError> {
    decode_hex_32(value)
        .map(RoomId::from_bytes)
        .ok_or(DesktopStateError::InvalidSpaceId)
}

pub(super) fn parse_channel_id(value: &str) -> Result<RoomChannelId, DesktopStateError> {
    decode_hex_32(value)
        .map(RoomChannelId::from_bytes)
        .ok_or(DesktopStateError::InvalidSpaceChannelId)
}

#[derive(Clone)]
pub(crate) struct SelectedAttachment {
    pub(crate) source_path: PathBuf,
    pub(crate) file_name: ContentFileName,
    pub(crate) size_bytes: u64,
    /// The file is a copy the app staged for pasted bytes, in a folder of its own: the registry
    /// deletes it when its selection lets go of it. A picked or dropped file is never deleted.
    pub(crate) staged: bool,
}

#[derive(Clone)]
pub(crate) struct AttachmentSelectionLease {
    pub(crate) token: String,
    pub(crate) files: Vec<SelectedAttachment>,
}

#[derive(Clone)]
pub(crate) struct AttachmentSelectionSummary {
    pub(crate) token: String,
    pub(crate) files: Vec<SelectedAttachment>,
    pub(crate) expires_at_ms: u64,
    pub(crate) generation: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AttachmentSelectionError {
    Invalid,
    Expired,
    InUse,
    Capacity,
    SourceUnavailable,
    EntropyUnavailable,
}

/// Why files could not join a selection (`AttachmentSelectionRegistry::add_files`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AttachmentAddError {
    /// The selection, or the target it is bound to, cannot take files.
    Selection(AttachmentSelectionError),
    /// The selection would hold more files than one message carries.
    TooManyFiles,
    /// The staged copies would take more room than they may.
    StagedTooLarge,
}

impl From<AttachmentSelectionError> for AttachmentAddError {
    fn from(error: AttachmentSelectionError) -> Self {
        Self::Selection(error)
    }
}

/// What a selection is picked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SelectionTarget {
    SpaceChannel {
        room_id: RoomId,
        channel_id: RoomChannelId,
    },
    /// The conversation with one friend (test round 1, T29h).
    DirectMessage { peer_account_id: AccountId },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SelectionBinding {
    account_id: AccountId,
    session_id: u64,
    target: SelectionTarget,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SelectionState {
    Ready,
    InUse,
    DiscardPending,
}

#[derive(Clone)]
struct SelectionEntry {
    binding: SelectionBinding,
    files: Vec<SelectedAttachment>,
    expires_at_ms: u64,
    generation: u32,
    state: SelectionState,
}

#[derive(Default)]
pub(crate) struct AttachmentSelectionRegistry {
    entries: BTreeMap<String, SelectionEntry>,
}

impl AttachmentSelectionRegistry {
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub(crate) fn register(
        &mut self,
        account_id: AccountId,
        session_id: u64,
        target: SelectionTarget,
        paths: Vec<PathBuf>,
        now_ms: u64,
    ) -> Result<AttachmentSelectionSummary, AttachmentSelectionError> {
        self.prune(now_ms);
        if paths.is_empty() || paths.len() > ROOM_ATTACHMENT_REFS {
            return Err(AttachmentSelectionError::Invalid);
        }
        if self.entries.len() >= MAX_SELECTIONS {
            return Err(AttachmentSelectionError::Capacity);
        }
        let expires_at_ms = now_ms
            .checked_add(SELECTION_TTL_MS)
            .ok_or(AttachmentSelectionError::Invalid)?;
        let files = paths
            .into_iter()
            .map(selected_attachment)
            .collect::<Result<Vec<_>, _>>()?;
        let binding = SelectionBinding {
            account_id,
            session_id,
            target,
        };
        self.insert(binding, files, expires_at_ms)
    }

    /// Adds `files` to the selection `base` names -- its token and the generation the composer
    /// last saw -- or, without a `base`, starts a selection of them (test round 1, wave 4: a
    /// pasted or a dropped file joins the tray). The selection's generation moves on, so a
    /// send or a removal must carry the one this answers with, and its time to live starts over.
    /// An error changes nothing: the caller releases the staged files it handed over
    /// (`release_staged`).
    pub(crate) fn add_files(
        &mut self,
        base: Option<(&str, u32)>,
        account_id: AccountId,
        session_id: u64,
        target: SelectionTarget,
        files: Vec<SelectedAttachment>,
        now_ms: u64,
    ) -> Result<AttachmentSelectionSummary, AttachmentAddError> {
        if files.is_empty() {
            return Err(AttachmentSelectionError::Invalid.into());
        }
        let binding = SelectionBinding {
            account_id,
            session_id,
            target,
        };
        let expires_at_ms = now_ms
            .checked_add(SELECTION_TTL_MS)
            .ok_or(AttachmentSelectionError::Invalid)?;
        let Some((token, expected_generation)) = base else {
            self.prune(now_ms);
            if files.len() > ROOM_ATTACHMENT_REFS {
                return Err(AttachmentAddError::TooManyFiles);
            }
            if self.entries.len() >= MAX_SELECTIONS {
                return Err(AttachmentSelectionError::Capacity.into());
            }
            self.check_staged_room(&files)?;
            return Ok(self.insert(binding, files, expires_at_ms)?);
        };
        validate_selection_token(token)?;
        let Some(entry) = self.entries.get(token) else {
            return Err(AttachmentSelectionError::Invalid.into());
        };
        if entry.binding != binding || entry.generation != expected_generation {
            return Err(AttachmentSelectionError::Invalid.into());
        }
        if entry.state != SelectionState::Ready {
            return Err(AttachmentSelectionError::InUse.into());
        }
        if entry.expires_at_ms <= now_ms {
            self.drop_entry(token);
            return Err(AttachmentSelectionError::Expired.into());
        }
        let held = entry.files.len();
        let generation = entry
            .generation
            .checked_add(1)
            .ok_or(AttachmentSelectionError::Invalid)?;
        if held.saturating_add(files.len()) > ROOM_ATTACHMENT_REFS {
            return Err(AttachmentAddError::TooManyFiles);
        }
        self.prune(now_ms);
        self.check_staged_room(&files)?;
        let entry = self
            .entries
            .get_mut(token)
            .expect("selection remains present");
        entry.files.extend(files);
        entry.generation = generation;
        entry.expires_at_ms = expires_at_ms;
        Ok(AttachmentSelectionSummary {
            token: token.to_owned(),
            files: entry.files.clone(),
            expires_at_ms,
            generation,
        })
    }

    /// Stores a new selection of `files`, at generation 0.
    fn insert(
        &mut self,
        binding: SelectionBinding,
        files: Vec<SelectedAttachment>,
        expires_at_ms: u64,
    ) -> Result<AttachmentSelectionSummary, AttachmentSelectionError> {
        let token = self.unique_secret()?;
        self.entries.insert(
            token.clone(),
            SelectionEntry {
                binding,
                files: files.clone(),
                expires_at_ms,
                generation: 0,
                state: SelectionState::Ready,
            },
        );
        Ok(AttachmentSelectionSummary {
            token,
            files,
            expires_at_ms,
            generation: 0,
        })
    }

    /// The bytes the staged copies of every selection take now.
    fn staged_bytes(&self) -> u64 {
        self.entries
            .values()
            .flat_map(|entry| entry.files.iter())
            .filter(|file| file.staged)
            .fold(0_u64, |total, file| total.saturating_add(file.size_bytes))
    }

    /// Whether the staged copies among `additions` fit beside the ones held now.
    fn check_staged_room(
        &self,
        additions: &[SelectedAttachment],
    ) -> Result<(), AttachmentAddError> {
        let added = additions
            .iter()
            .filter(|file| file.staged)
            .fold(0_u64, |total, file| total.saturating_add(file.size_bytes));
        if self.staged_bytes().saturating_add(added) > STAGED_TOTAL_MAX_BYTES {
            return Err(AttachmentAddError::StagedTooLarge);
        }
        Ok(())
    }

    /// Forgets a selection, deleting the copies staged for its pasted files.
    fn drop_entry(&mut self, token: &str) {
        if let Some(entry) = self.entries.remove(token) {
            release_staged(&entry.files);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn remove_file(
        &mut self,
        token: &str,
        account_id: AccountId,
        session_id: u64,
        target: SelectionTarget,
        attachment_index: u32,
        expected_generation: u32,
        now_ms: u64,
    ) -> Result<Option<AttachmentSelectionSummary>, AttachmentSelectionError> {
        validate_selection_token(token)?;
        let binding = SelectionBinding {
            account_id,
            session_id,
            target,
        };
        let Some(entry) = self.entries.get(token) else {
            return Err(AttachmentSelectionError::Invalid);
        };
        if entry.binding != binding || entry.generation != expected_generation {
            return Err(AttachmentSelectionError::Invalid);
        }
        if entry.state != SelectionState::Ready {
            return Err(AttachmentSelectionError::InUse);
        }
        if entry.expires_at_ms <= now_ms {
            return Err(AttachmentSelectionError::Expired);
        }
        let index =
            usize::try_from(attachment_index).map_err(|_| AttachmentSelectionError::Invalid)?;
        if index >= entry.files.len() {
            return Err(AttachmentSelectionError::Invalid);
        }
        if entry.files.len() == 1 {
            self.drop_entry(token);
            return Ok(None);
        }
        let generation = entry
            .generation
            .checked_add(1)
            .ok_or(AttachmentSelectionError::Invalid)?;
        let entry = self
            .entries
            .get_mut(token)
            .expect("selection remains present");
        let removed = entry.files.remove(index);
        entry.generation = generation;
        release_staged(std::slice::from_ref(&removed));
        Ok(Some(AttachmentSelectionSummary {
            token: token.to_owned(),
            files: entry.files.clone(),
            expires_at_ms: entry.expires_at_ms,
            generation,
        }))
    }

    /// Reads one selected file without acquiring or consuming the selection.
    /// In particular, inspecting an expired token never deletes staged files.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn thumbnail_file(
        &self,
        token: &str,
        account_id: AccountId,
        session_id: u64,
        target: SelectionTarget,
        expected_generation: u32,
        attachment_index: u32,
        now_ms: u64,
    ) -> Result<SelectedAttachment, AttachmentSelectionError> {
        validate_selection_token(token)?;
        let binding = SelectionBinding {
            account_id,
            session_id,
            target,
        };
        let entry = self
            .entries
            .get(token)
            .ok_or(AttachmentSelectionError::Invalid)?;
        if entry.binding != binding || entry.generation != expected_generation {
            return Err(AttachmentSelectionError::Invalid);
        }
        if entry.expires_at_ms <= now_ms {
            return Err(AttachmentSelectionError::Expired);
        }
        if entry.state != SelectionState::Ready {
            return Err(AttachmentSelectionError::InUse);
        }
        entry
            .files
            .get(attachment_index as usize)
            .cloned()
            .ok_or(AttachmentSelectionError::Invalid)
    }

    pub(crate) fn acquire(
        &mut self,
        token: &str,
        account_id: AccountId,
        session_id: u64,
        target: SelectionTarget,
        expected_generation: u32,
        now_ms: u64,
    ) -> Result<AttachmentSelectionLease, AttachmentSelectionError> {
        validate_selection_token(token)?;
        let binding = SelectionBinding {
            account_id,
            session_id,
            target,
        };
        let Some(entry) = self.entries.get(token) else {
            return Err(AttachmentSelectionError::Invalid);
        };
        if entry.binding != binding || entry.generation != expected_generation {
            return Err(AttachmentSelectionError::Invalid);
        }
        if entry.state != SelectionState::Ready {
            return Err(AttachmentSelectionError::InUse);
        }
        if entry.expires_at_ms <= now_ms {
            self.drop_entry(token);
            return Err(AttachmentSelectionError::Expired);
        }
        let entry = self
            .entries
            .get_mut(token)
            .expect("selection remains present");
        entry.state = SelectionState::InUse;
        Ok(AttachmentSelectionLease {
            token: token.to_owned(),
            files: entry.files.clone(),
        })
    }

    pub(crate) fn finish(&mut self, token: &str, retain: bool, now_ms: u64) {
        let retain = retain
            && self.entries.get(token).is_some_and(|entry| {
                entry.expires_at_ms > now_ms && entry.state == SelectionState::InUse
            });
        if retain {
            if let Some(entry) = self.entries.get_mut(token) {
                entry.state = SelectionState::Ready;
            }
        } else {
            self.drop_entry(token);
        }
    }

    pub(crate) fn discard(
        &mut self,
        token: &str,
        account_id: AccountId,
        session_id: u64,
        target: SelectionTarget,
        now_ms: u64,
    ) -> Result<(), AttachmentSelectionError> {
        validate_selection_token(token)?;
        self.prune(now_ms);
        let binding = SelectionBinding {
            account_id,
            session_id,
            target,
        };
        let Some(entry) = self.entries.get(token) else {
            return Err(AttachmentSelectionError::Invalid);
        };
        if entry.binding != binding {
            return Err(AttachmentSelectionError::Invalid);
        }
        match entry.state {
            SelectionState::Ready => {
                self.drop_entry(token);
            }
            SelectionState::InUse => {
                self.entries
                    .get_mut(token)
                    .expect("selection remains present")
                    .state = SelectionState::DiscardPending;
            }
            SelectionState::DiscardPending => {}
        }
        Ok(())
    }

    /// Forgets the selections that expired, except one a send is reading: its files must stay
    /// until the send is done, and `finish` lets go of it then.
    fn prune(&mut self, now_ms: u64) {
        let expired: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, entry)| {
                entry.expires_at_ms <= now_ms && entry.state != SelectionState::InUse
            })
            .map(|(token, _)| token.clone())
            .collect();
        for token in expired {
            self.drop_entry(&token);
        }
    }

    fn unique_secret(&self) -> Result<String, AttachmentSelectionError> {
        for _ in 0..4 {
            let secret = random_nonzero_secret()?;
            let token = data_encoding::BASE64URL_NOPAD.encode(&secret);
            if !self.entries.contains_key(&token) {
                return Ok(token);
            }
        }
        Err(AttachmentSelectionError::EntropyUnavailable)
    }
}

/// Deletes the copies the app staged for pasted files (`SelectedAttachment::staged`), each with
/// the folder it was staged in; a picked or dropped file is left alone, and one already gone is
/// no error.
pub(crate) fn release_staged(files: &[SelectedAttachment]) {
    for file in files.iter().filter(|file| file.staged) {
        let _ = std::fs::remove_file(&file.source_path);
        if let Some(folder) = file.source_path.parent() {
            // Only an empty folder goes: it is the file's own, made when the copy was staged.
            let _ = std::fs::remove_dir(folder);
        }
    }
}

/// A file on disk as a selection holds it: a regular file within the content limit, named by its
/// path.
pub(super) fn selected_attachment(
    path: PathBuf,
) -> Result<SelectedAttachment, AttachmentSelectionError> {
    let metadata =
        std::fs::metadata(&path).map_err(|_| AttachmentSelectionError::SourceUnavailable)?;
    if !metadata.is_file() || metadata.len() > CONTENT_MAX_PLAINTEXT_BYTES {
        return Err(AttachmentSelectionError::SourceUnavailable);
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or(AttachmentSelectionError::SourceUnavailable)?;
    let file_name = ContentFileName::new(file_name.to_owned())
        .map_err(|_| AttachmentSelectionError::SourceUnavailable)?;
    Ok(SelectedAttachment {
        source_path: path,
        file_name,
        size_bytes: metadata.len(),
        staged: false,
    })
}

pub(super) fn random_nonzero_secret() -> Result<[u8; 32], AttachmentSelectionError> {
    random_nonzero_secret_with(&mut OsEntropy)
}

fn random_nonzero_secret_with<E: EntropySource>(
    entropy: &mut E,
) -> Result<[u8; 32], AttachmentSelectionError> {
    for _ in 0..4 {
        let mut value = [0_u8; 32];
        entropy
            .fill(&mut value)
            .map_err(|_| AttachmentSelectionError::EntropyUnavailable)?;
        if value != [0; 32] {
            return Ok(value);
        }
    }
    Err(AttachmentSelectionError::EntropyUnavailable)
}

fn validate_selection_token(token: &str) -> Result<[u8; 32], AttachmentSelectionError> {
    if token.len() != 43 {
        return Err(AttachmentSelectionError::Invalid);
    }
    let mut decoded = [0_u8; 32];
    let decoded_len = data_encoding::BASE64URL_NOPAD
        .decode_mut(token.as_bytes(), &mut decoded)
        .map_err(|_| AttachmentSelectionError::Invalid)?;
    if decoded_len != decoded.len() || decoded == [0; 32] {
        return Err(AttachmentSelectionError::Invalid);
    }
    if data_encoding::BASE64URL_NOPAD.encode(&decoded) != token {
        return Err(AttachmentSelectionError::Invalid);
    }
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding() -> (AccountId, u64, SelectionTarget) {
        (
            AccountId::from_bytes([1; 32]),
            7,
            SelectionTarget::SpaceChannel {
                room_id: RoomId::from_bytes([2; 32]),
                channel_id: RoomChannelId::from_bytes([3; 32]),
            },
        )
    }

    fn register_files(
        registry: &mut AttachmentSelectionRegistry,
        names: &[&str],
    ) -> (tempfile::TempDir, AttachmentSelectionSummary) {
        let directory = tempfile::tempdir().unwrap();
        let paths = names
            .iter()
            .map(|name| {
                let path = directory.path().join(name);
                std::fs::write(&path, name.as_bytes()).unwrap();
                path
            })
            .collect();
        let (account, session, target) = binding();
        let selection = registry
            .register(account, session, target, paths, 100)
            .unwrap();
        (directory, selection)
    }

    fn entry_snapshot(
        registry: &AttachmentSelectionRegistry,
        token: &str,
    ) -> (Vec<PathBuf>, u64, u32, SelectionState) {
        let entry = registry.entries.get(token).unwrap();
        (
            entry
                .files
                .iter()
                .map(|file| file.source_path.clone())
                .collect(),
            entry.expires_at_ms,
            entry.generation,
            entry.state,
        )
    }

    #[test]
    fn selection_is_bound_leased_and_consumed() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("note.txt");
        std::fs::write(&source, b"hello").unwrap();
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let selection = registry
            .register(account, session, target, vec![source], 100)
            .unwrap();
        assert_eq!(selection.files[0].file_name.as_str(), "note.txt");
        assert_eq!(selection.files[0].size_bytes, 5);
        assert_eq!(selection.generation, 0);
        assert!(matches!(
            registry.acquire(
                &selection.token,
                account,
                session,
                SelectionTarget::SpaceChannel {
                    room_id: RoomId::from_bytes([2; 32]),
                    channel_id: RoomChannelId::from_bytes([4; 32]),
                },
                0,
                101
            ),
            Err(AttachmentSelectionError::Invalid)
        ));
        let lease = registry
            .acquire(&selection.token, account, session, target, 0, 101)
            .unwrap();
        assert_eq!(lease.token, selection.token);
        assert_eq!(lease.files[0].file_name.as_str(), "note.txt");
        assert!(
            registry
                .acquire(&selection.token, account, session, target, 0, 102)
                .is_err()
        );
        registry.finish(&selection.token, false, 102);
        assert!(
            registry
                .acquire(&selection.token, account, session, target, 0, 103)
                .is_err()
        );
    }

    #[test]
    fn retry_restores_unexpired_selection_and_expiry_consumes_it() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("note.txt");
        std::fs::write(&source, b"hello").unwrap();
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let selection = registry
            .register(account, session, target, vec![source], 100)
            .unwrap();
        registry
            .acquire(&selection.token, account, session, target, 0, 101)
            .unwrap();
        registry.finish(&selection.token, true, 102);
        assert!(
            registry
                .acquire(&selection.token, account, session, target, 0, 103)
                .is_ok()
        );
        registry.finish(&selection.token, true, selection.expires_at_ms);
        assert!(matches!(
            registry.acquire(
                &selection.token,
                account,
                session,
                target,
                0,
                selection.expires_at_ms
            ),
            Err(AttachmentSelectionError::Invalid)
        ));
    }

    #[test]
    fn discard_during_use_prevents_failed_send_from_restoring_selection() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("note.txt");
        std::fs::write(&source, b"hello").unwrap();
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let selection = registry
            .register(account, session, target, vec![source], 100)
            .unwrap();
        registry
            .acquire(&selection.token, account, session, target, 0, 101)
            .unwrap();
        registry
            .discard(&selection.token, account, session, target, 102)
            .unwrap();
        registry.finish(&selection.token, true, 103);
        assert!(matches!(
            registry.acquire(&selection.token, account, session, target, 0, 104),
            Err(AttachmentSelectionError::Invalid)
        ));
    }

    #[test]
    fn remove_file_rejects_wrong_binding_token_generation_and_index_without_mutation() {
        let mut registry = AttachmentSelectionRegistry::default();
        let (_directory, selection) = register_files(&mut registry, &["a", "b", "c"]);
        let (account, session, target) = binding();
        let before = entry_snapshot(&registry, &selection.token);
        let cases = [
            registry.remove_file(
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                account,
                session,
                target,
                0,
                0,
                101,
            ),
            registry.remove_file(
                &selection.token,
                AccountId::from_bytes([9; 32]),
                session,
                target,
                0,
                0,
                101,
            ),
            registry.remove_file(&selection.token, account, session, target, 0, 1, 101),
            registry.remove_file(&selection.token, account, session, target, 3, 0, 101),
        ];
        assert!(
            cases
                .into_iter()
                .all(|result| matches!(result, Err(AttachmentSelectionError::Invalid)))
        );
        assert_eq!(entry_snapshot(&registry, &selection.token), before);
    }

    #[test]
    fn remove_file_preserves_order_and_deletes_final_selection() {
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let (_directory, selection) = register_files(&mut registry, &["a", "b", "c"]);
        let summary = registry
            .remove_file(&selection.token, account, session, target, 1, 0, 101)
            .unwrap()
            .unwrap();
        assert_eq!(summary.generation, 1);
        assert_eq!(
            summary
                .files
                .iter()
                .map(|file| file.file_name.as_str())
                .collect::<Vec<_>>(),
            ["a", "c"]
        );

        let mut registry = AttachmentSelectionRegistry::default();
        let (_directory, selection) = register_files(&mut registry, &["only"]);
        assert!(
            registry
                .remove_file(&selection.token, account, session, target, 0, 0, 101,)
                .unwrap()
                .is_none()
        );
        assert!(!registry.entries.contains_key(&selection.token));
    }

    #[test]
    fn stale_generation_cannot_acquire_selection_for_send() {
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let (_directory, selection) = register_files(&mut registry, &["a", "b"]);
        let current = registry
            .remove_file(&selection.token, account, session, target, 0, 0, 101)
            .unwrap()
            .unwrap();
        let before = entry_snapshot(&registry, &selection.token);
        assert!(matches!(
            registry.acquire(&selection.token, account, session, target, 0, 102),
            Err(AttachmentSelectionError::Invalid)
        ));
        assert_eq!(entry_snapshot(&registry, &selection.token), before);
        assert!(
            registry
                .acquire(
                    &selection.token,
                    account,
                    session,
                    target,
                    current.generation,
                    102,
                )
                .is_ok()
        );
    }

    #[test]
    fn remove_file_rejects_expired_busy_and_overflow_states() {
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let (_directory, expired) = register_files(&mut registry, &["expired"]);
        let before = entry_snapshot(&registry, &expired.token);
        assert!(matches!(
            registry.remove_file(
                &expired.token,
                account,
                session,
                target,
                0,
                0,
                expired.expires_at_ms,
            ),
            Err(AttachmentSelectionError::Expired)
        ));
        assert_eq!(entry_snapshot(&registry, &expired.token), before);

        for state in [SelectionState::InUse, SelectionState::DiscardPending] {
            let mut registry = AttachmentSelectionRegistry::default();
            let (_directory, selection) = register_files(&mut registry, &["a", "b"]);
            registry.entries.get_mut(&selection.token).unwrap().state = state;
            let before = entry_snapshot(&registry, &selection.token);
            assert!(matches!(
                registry.remove_file(
                    &selection.token,
                    account,
                    session,
                    target,
                    0,
                    0,
                    selection.expires_at_ms,
                ),
                Err(AttachmentSelectionError::InUse)
            ));
            assert_eq!(entry_snapshot(&registry, &selection.token), before);
        }

        let mut registry = AttachmentSelectionRegistry::default();
        let (_directory, selection) = register_files(&mut registry, &["a", "b"]);
        registry
            .entries
            .get_mut(&selection.token)
            .unwrap()
            .generation = u32::MAX;
        let before = entry_snapshot(&registry, &selection.token);
        assert!(matches!(
            registry.remove_file(&selection.token, account, session, target, 0, u32::MAX, 101,),
            Err(AttachmentSelectionError::Invalid)
        ));
        assert_eq!(entry_snapshot(&registry, &selection.token), before);
    }

    #[test]
    fn selection_token_validation_is_exact_canonical_and_nonzero() {
        let valid = data_encoding::BASE64URL_NOPAD.encode(&[7; 32]);
        assert_eq!(validate_selection_token(&valid).unwrap(), [7; 32]);
        for invalid in [
            "A".repeat(42),
            "A".repeat(43),
            format!("{}B", "B".repeat(42)),
            format!("{}=", "B".repeat(42)),
            "A".repeat(1_000_000),
        ] {
            assert!(matches!(
                validate_selection_token(&invalid),
                Err(AttachmentSelectionError::Invalid)
            ));
        }
    }

    /// A copy staged for pasted bytes, as `composer_attachments` lays them out: `folder/name`
    /// under `directory`.
    fn staged_copy(directory: &std::path::Path, folder: &str, name: &str) -> SelectedAttachment {
        let folder = directory.join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join(name);
        std::fs::write(&path, name.as_bytes()).unwrap();
        SelectedAttachment {
            source_path: path,
            file_name: ContentFileName::new(name.to_owned()).unwrap(),
            size_bytes: u64::try_from(name.len()).unwrap(),
            staged: true,
        }
    }

    fn file_names(summary: &AttachmentSelectionSummary) -> Vec<&str> {
        summary
            .files
            .iter()
            .map(|file| file.file_name.as_str())
            .collect()
    }

    #[test]
    fn added_files_start_a_selection_and_move_its_generation_on() {
        let directory = tempfile::tempdir().unwrap();
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let first = staged_copy(directory.path(), "a", "one.png");
        let started = registry
            .add_files(None, account, session, target, vec![first], 100)
            .unwrap();
        assert_eq!(started.generation, 0);
        assert_eq!(file_names(&started), ["one.png"]);

        let second = staged_copy(directory.path(), "b", "two.txt");
        let grown = registry
            .add_files(
                Some((started.token.as_str(), 0)),
                account,
                session,
                target,
                vec![second],
                200,
            )
            .unwrap();
        assert_eq!(grown.token, started.token);
        assert_eq!(grown.generation, 1);
        assert_eq!(file_names(&grown), ["one.png", "two.txt"]);
        // Each addition starts the time to live over.
        assert_eq!(grown.expires_at_ms, 200 + SELECTION_TTL_MS);

        // A send needs the generation the addition answered with.
        assert!(matches!(
            registry.acquire(&started.token, account, session, target, 0, 201),
            Err(AttachmentSelectionError::Invalid)
        ));
        assert!(
            registry
                .acquire(&started.token, account, session, target, 1, 201)
                .is_ok()
        );
    }

    #[test]
    fn added_files_are_refused_by_a_stale_view_and_change_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let (_source, selection) = register_files(&mut registry, &["a"]);
        let token = selection.token.as_str();
        let elsewhere = SelectionTarget::SpaceChannel {
            room_id: RoomId::from_bytes([2; 32]),
            channel_id: RoomChannelId::from_bytes([4; 32]),
        };
        let extra = || vec![staged_copy(directory.path(), "x", "extra.txt")];
        let before = entry_snapshot(&registry, token);
        let cases = [
            // A generation the composer no longer holds.
            registry.add_files(Some((token, 1)), account, session, target, extra(), 101),
            // A selection bound to another target, account or session.
            registry.add_files(Some((token, 0)), account, session, elsewhere, extra(), 101),
            registry.add_files(
                Some((token, 0)),
                AccountId::from_bytes([9; 32]),
                session,
                target,
                extra(),
                101,
            ),
            registry.add_files(Some((token, 0)), account, session + 1, target, extra(), 101),
            // A token that names nothing.
            registry.add_files(
                Some(("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", 0)),
                account,
                session,
                target,
                extra(),
                101,
            ),
            // Nothing to add.
            registry.add_files(Some((token, 0)), account, session, target, Vec::new(), 101),
        ];
        assert!(cases.into_iter().all(|result| matches!(
            result,
            Err(AttachmentAddError::Selection(
                AttachmentSelectionError::Invalid
            ))
        )));
        assert_eq!(entry_snapshot(&registry, token), before);

        // A selection a send is reading cannot grow either.
        registry
            .acquire(token, account, session, target, 0, 102)
            .unwrap();
        assert!(matches!(
            registry.add_files(Some((token, 0)), account, session, target, extra(), 103),
            Err(AttachmentAddError::Selection(
                AttachmentSelectionError::InUse
            ))
        ));
        assert_eq!(entry_snapshot(&registry, token).2, 0);
    }

    #[test]
    fn added_files_may_not_outnumber_what_a_message_carries() {
        let directory = tempfile::tempdir().unwrap();
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let copies = |count: usize| {
            (0..count)
                .map(|index| {
                    staged_copy(
                        directory.path(),
                        &format!("f{index}"),
                        &format!("{index}.txt"),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert!(matches!(
            registry.add_files(
                None,
                account,
                session,
                target,
                copies(ROOM_ATTACHMENT_REFS + 1),
                100
            ),
            Err(AttachmentAddError::TooManyFiles)
        ));
        let full = registry
            .add_files(
                None,
                account,
                session,
                target,
                copies(ROOM_ATTACHMENT_REFS),
                100,
            )
            .unwrap();
        let before = entry_snapshot(&registry, &full.token);
        assert!(matches!(
            registry.add_files(
                Some((full.token.as_str(), 0)),
                account,
                session,
                target,
                vec![staged_copy(directory.path(), "one-more", "extra.txt")],
                101
            ),
            Err(AttachmentAddError::TooManyFiles)
        ));
        assert_eq!(entry_snapshot(&registry, &full.token), before);
    }

    #[test]
    fn the_staged_copies_of_all_selections_share_a_bound() {
        let directory = tempfile::tempdir().unwrap();
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let mut large = staged_copy(directory.path(), "large", "large.bin");
        large.size_bytes = STAGED_TOTAL_MAX_BYTES;
        registry
            .add_files(None, account, session, target, vec![large], 100)
            .unwrap();
        let small = staged_copy(directory.path(), "small", "small.txt");
        assert!(matches!(
            registry.add_files(None, account, session, target, vec![small], 100),
            Err(AttachmentAddError::StagedTooLarge)
        ));
        // A file the app did not stage takes no room from its copies.
        let mut dropped = staged_copy(directory.path(), "dropped", "dropped.txt");
        dropped.staged = false;
        assert!(
            registry
                .add_files(None, account, session, target, vec![dropped], 100)
                .is_ok()
        );
    }

    #[test]
    fn staged_copies_are_deleted_when_their_selection_lets_go_of_them() {
        let directory = tempfile::tempdir().unwrap();
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let exists = |folder: &str, name: &str| directory.path().join(folder).join(name).exists();

        // Removing one file deletes its copy and its folder, and only that one.
        let pair = vec![
            staged_copy(directory.path(), "a", "one.png"),
            staged_copy(directory.path(), "b", "two.png"),
        ];
        let started = registry
            .add_files(None, account, session, target, pair, 100)
            .unwrap();
        registry
            .remove_file(&started.token, account, session, target, 0, 0, 101)
            .unwrap();
        assert!(!exists("a", "one.png"));
        assert!(!directory.path().join("a").exists());
        assert!(exists("b", "two.png"));
        // The last file goes with the selection.
        registry
            .remove_file(&started.token, account, session, target, 0, 1, 102)
            .unwrap();
        assert!(!directory.path().join("b").exists());

        // A discard.
        let copy = staged_copy(directory.path(), "c", "three.png");
        let started = registry
            .add_files(None, account, session, target, vec![copy], 103)
            .unwrap();
        registry
            .discard(&started.token, account, session, target, 104)
            .unwrap();
        assert!(!directory.path().join("c").exists());

        // A spent send: the copies stay while it reads them.
        let copy = staged_copy(directory.path(), "d", "four.png");
        let started = registry
            .add_files(None, account, session, target, vec![copy], 105)
            .unwrap();
        registry
            .acquire(&started.token, account, session, target, 0, 106)
            .unwrap();
        assert!(exists("d", "four.png"));
        registry.finish(&started.token, false, 107);
        assert!(!directory.path().join("d").exists());
    }

    #[test]
    fn a_failed_send_keeps_the_staged_copies_for_a_retry() {
        let directory = tempfile::tempdir().unwrap();
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let copy = staged_copy(directory.path(), "a", "one.png");
        let started = registry
            .add_files(None, account, session, target, vec![copy], 100)
            .unwrap();
        registry
            .acquire(&started.token, account, session, target, 0, 101)
            .unwrap();
        registry.finish(&started.token, true, 102);
        assert!(directory.path().join("a").join("one.png").exists());
        registry
            .acquire(&started.token, account, session, target, 0, 103)
            .unwrap();
        registry.finish(&started.token, false, 104);
        assert!(!directory.path().join("a").exists());
    }

    #[test]
    fn an_expired_selection_takes_its_staged_copies_with_it() {
        let directory = tempfile::tempdir().unwrap();
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let copy = staged_copy(directory.path(), "a", "one.png");
        let started = registry
            .add_files(None, account, session, target, vec![copy], 100)
            .unwrap();
        // The next selection made after it expired forgets it.
        let copy = staged_copy(directory.path(), "b", "two.png");
        registry
            .add_files(
                None,
                account,
                session,
                target,
                vec![copy],
                started.expires_at_ms,
            )
            .unwrap();
        assert!(!directory.path().join("a").exists());
        assert!(directory.path().join("b").join("two.png").exists());

        // Asked to grow when it expired, a selection says so and goes.
        let copy = staged_copy(directory.path(), "c", "three.png");
        let older = registry
            .add_files(None, account, session, target, vec![copy], 200)
            .unwrap();
        let copy = staged_copy(directory.path(), "d", "four.png");
        assert!(matches!(
            registry.add_files(
                Some((older.token.as_str(), 0)),
                account,
                session,
                target,
                vec![copy],
                older.expires_at_ms
            ),
            Err(AttachmentAddError::Selection(
                AttachmentSelectionError::Expired
            ))
        ));
        assert!(!directory.path().join("c").exists());
    }

    #[test]
    fn a_selection_a_send_reads_keeps_its_copies_past_its_expiry_until_the_send_is_done() {
        let directory = tempfile::tempdir().unwrap();
        let (account, session, target) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let copy = staged_copy(directory.path(), "a", "one.png");
        let started = registry
            .add_files(None, account, session, target, vec![copy], 100)
            .unwrap();
        registry
            .acquire(&started.token, account, session, target, 0, 101)
            .unwrap();
        // Another selection, made after the expiry, does not pull the files from under the send.
        let copy = staged_copy(directory.path(), "b", "two.png");
        registry
            .add_files(
                None,
                account,
                session,
                target,
                vec![copy],
                started.expires_at_ms,
            )
            .unwrap();
        assert!(directory.path().join("a").join("one.png").exists());
        registry.finish(&started.token, false, started.expires_at_ms + 1);
        assert!(!directory.path().join("a").exists());
    }
}
