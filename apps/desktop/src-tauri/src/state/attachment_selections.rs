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

#[cfg(test)]
#[derive(Clone, Default)]
pub(super) struct DesktopContentTestGates {
    /// Parks a scoped attachment send (`scoped_attachments.rs`) right before
    /// it stages its attachments, with `operations` free (ADR 0055 plan
    /// slice S23d).
    pub(super) before_scoped_attachment_stage: Option<DesktopAsyncContentTestGate>,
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

fn parse_room_id(value: &str) -> Result<RoomId, DesktopStateError> {
    decode_hex_32(value)
        .map(RoomId::from_bytes)
        .ok_or(DesktopStateError::InvalidSpaceId)
}

fn parse_channel_id(value: &str) -> Result<RoomChannelId, DesktopStateError> {
    decode_hex_32(value)
        .map(RoomChannelId::from_bytes)
        .ok_or(DesktopStateError::InvalidSpaceChannelId)
}

#[derive(Clone)]
pub(crate) struct SelectedAttachment {
    pub(crate) source_path: PathBuf,
    pub(crate) file_name: ContentFileName,
    pub(crate) size_bytes: u64,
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
        let token = self.unique_secret()?;
        self.entries.insert(
            token.clone(),
            SelectionEntry {
                binding: SelectionBinding {
                    account_id,
                    session_id,
                    target,
                },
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
            self.entries.remove(token);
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
        entry.files.remove(index);
        entry.generation = generation;
        Ok(Some(AttachmentSelectionSummary {
            token: token.to_owned(),
            files: entry.files.clone(),
            expires_at_ms: entry.expires_at_ms,
            generation,
        }))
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
            self.entries.remove(token);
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
            self.entries.remove(token);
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
                self.entries.remove(token);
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

    fn prune(&mut self, now_ms: u64) {
        self.entries.retain(|_, entry| entry.expires_at_ms > now_ms);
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

fn selected_attachment(path: PathBuf) -> Result<SelectedAttachment, AttachmentSelectionError> {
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
    })
}

fn random_nonzero_secret() -> Result<[u8; 32], AttachmentSelectionError> {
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
}
