use std::{collections::BTreeMap, path::PathBuf};

use hub_core::{
    content::{CONTENT_MAX_PLAINTEXT_BYTES, ContentFileName},
    ids::{AccountId, RoomChannelId, RoomId},
    limits::ROOM_ATTACHMENT_REFS,
};
use hub_crypto::{EntropySource, OsEntropy};

const SELECTION_TTL_MS: u64 = 10 * 60 * 1_000;
const MAX_SELECTIONS: usize = 32;

#[derive(Clone)]
pub(crate) struct SelectedAttachment {
    pub(crate) source_path: PathBuf,
    pub(crate) file_name: ContentFileName,
    pub(crate) size_bytes: u64,
}

#[derive(Clone)]
pub(crate) struct AttachmentSelectionLease {
    pub(crate) token: String,
    pub(crate) idempotency_key: [u8; 32],
    pub(crate) files: Vec<SelectedAttachment>,
}

#[derive(Clone)]
pub(crate) struct AttachmentSelectionSummary {
    pub(crate) token: String,
    pub(crate) files: Vec<SelectedAttachment>,
    pub(crate) expires_at_ms: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AttachmentSelectionError {
    Invalid,
    Expired,
    Capacity,
    SourceUnavailable,
    EntropyUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SelectionBinding {
    account_id: AccountId,
    session_id: u64,
    room_id: RoomId,
    channel_id: RoomChannelId,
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
    idempotency_key: [u8; 32],
    files: Vec<SelectedAttachment>,
    expires_at_ms: u64,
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
        room_id: RoomId,
        channel_id: RoomChannelId,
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
        let idempotency_key = random_nonzero_secret()?;
        self.entries.insert(
            token.clone(),
            SelectionEntry {
                binding: SelectionBinding {
                    account_id,
                    session_id,
                    room_id,
                    channel_id,
                },
                idempotency_key,
                files: files.clone(),
                expires_at_ms,
                state: SelectionState::Ready,
            },
        );
        Ok(AttachmentSelectionSummary {
            token,
            files,
            expires_at_ms,
        })
    }

    pub(crate) fn acquire(
        &mut self,
        token: &str,
        account_id: AccountId,
        session_id: u64,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<AttachmentSelectionLease, AttachmentSelectionError> {
        let binding = SelectionBinding {
            account_id,
            session_id,
            room_id,
            channel_id,
        };
        let Some(entry) = self.entries.get(token) else {
            return Err(AttachmentSelectionError::Invalid);
        };
        if entry.expires_at_ms <= now_ms {
            self.entries.remove(token);
            return Err(AttachmentSelectionError::Expired);
        }
        if entry.binding != binding || entry.state != SelectionState::Ready {
            return Err(AttachmentSelectionError::Invalid);
        }
        let entry = self
            .entries
            .get_mut(token)
            .expect("selection remains present");
        entry.state = SelectionState::InUse;
        Ok(AttachmentSelectionLease {
            token: token.to_owned(),
            idempotency_key: entry.idempotency_key,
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
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(), AttachmentSelectionError> {
        self.prune(now_ms);
        let binding = SelectionBinding {
            account_id,
            session_id,
            room_id,
            channel_id,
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
    for _ in 0..4 {
        let mut value = [0_u8; 32];
        OsEntropy
            .fill(&mut value)
            .map_err(|_| AttachmentSelectionError::EntropyUnavailable)?;
        if value != [0; 32] {
            return Ok(value);
        }
    }
    Err(AttachmentSelectionError::EntropyUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding() -> (AccountId, u64, RoomId, RoomChannelId) {
        (
            AccountId::from_bytes([1; 32]),
            7,
            RoomId::from_bytes([2; 32]),
            RoomChannelId::from_bytes([3; 32]),
        )
    }

    #[test]
    fn selection_is_bound_leased_and_consumed() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("note.txt");
        std::fs::write(&source, b"hello").unwrap();
        let (account, session, room, channel) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let selection = registry
            .register(account, session, room, channel, vec![source], 100)
            .unwrap();
        assert_eq!(selection.files[0].file_name.as_str(), "note.txt");
        assert_eq!(selection.files[0].size_bytes, 5);
        assert!(matches!(
            registry.acquire(
                &selection.token,
                account,
                session,
                room,
                RoomChannelId::from_bytes([4; 32]),
                101
            ),
            Err(AttachmentSelectionError::Invalid)
        ));
        let lease = registry
            .acquire(&selection.token, account, session, room, channel, 101)
            .unwrap();
        assert_ne!(lease.idempotency_key, [0; 32]);
        assert!(
            registry
                .acquire(&selection.token, account, session, room, channel, 102)
                .is_err()
        );
        registry.finish(&selection.token, false, 102);
        assert!(
            registry
                .acquire(&selection.token, account, session, room, channel, 103)
                .is_err()
        );
    }

    #[test]
    fn retry_restores_unexpired_selection_and_expiry_consumes_it() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("note.txt");
        std::fs::write(&source, b"hello").unwrap();
        let (account, session, room, channel) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let selection = registry
            .register(account, session, room, channel, vec![source], 100)
            .unwrap();
        registry
            .acquire(&selection.token, account, session, room, channel, 101)
            .unwrap();
        registry.finish(&selection.token, true, 102);
        assert!(
            registry
                .acquire(&selection.token, account, session, room, channel, 103)
                .is_ok()
        );
        registry.finish(&selection.token, true, selection.expires_at_ms);
        assert!(matches!(
            registry.acquire(
                &selection.token,
                account,
                session,
                room,
                channel,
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
        let (account, session, room, channel) = binding();
        let mut registry = AttachmentSelectionRegistry::default();
        let selection = registry
            .register(account, session, room, channel, vec![source], 100)
            .unwrap();
        registry
            .acquire(&selection.token, account, session, room, channel, 101)
            .unwrap();
        registry
            .discard(&selection.token, account, session, room, channel, 102)
            .unwrap();
        registry.finish(&selection.token, true, 103);
        assert!(matches!(
            registry.acquire(&selection.token, account, session, room, channel, 104),
            Err(AttachmentSelectionError::Invalid)
        ));
    }
}
