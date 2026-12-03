//! Copied edits use the shared overlay reducer, with crypto before the writer.
//! Replay rows are captured exactly so a concurrent change requires re-preparation.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::super::changes::{
    self, ChangeOutcome, EditChange, PreparedEdit, apply_edit_in_write, prepare_edit,
};
use super::*;
use crate::Store;
use hub_core::{dm_history::DmHistoryEdit, wire::ActivityDirection};
use hub_crypto::{DeviceKeyBundle, EntropySource};
use redb::ReadableDatabase;

/// Outside-writer preparation with exact replay-row compare-and-set evidence.
pub(crate) struct PreparedCopiedEdit {
    account: AccountId,
    peer: AccountId,
    body: DmHistoryEdit,
    direction: Option<LocalMessageDirection>,
    skipped: bool,
    pending: Option<Vec<u8>>,
    overlay: Option<Vec<u8>>,
    edit: Option<PreparedEdit>,
}

fn hint(body: &DmHistoryEdit) -> Result<Option<LocalMessageDirection>, MessageArchiveStoreError> {
    match body.ext.direction {
        Some(ActivityDirection::SENT) => Ok(Some(LocalMessageDirection::Outgoing)),
        Some(ActivityDirection::RECEIVED) => Ok(Some(LocalMessageDirection::Incoming)),
        Some(_) => Err(MessageArchiveStoreError::InvalidPlaintext),
        None => Ok(None),
    }
}

/// Prepares exact edit replay checks and local encryption outside the shared writer.
pub(crate) fn prepare_copied_edit(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    body: &DmHistoryEdit,
    admitted_at_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<PreparedCopiedEdit, MessageArchiveStoreError> {
    body.validate_shape()
        .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
    validate_conversation(account, peer)?;
    let key = delivery_index_key(account, body.target);
    let db = store.database();
    let read = db.begin_read()?;
    let copied = read
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)?
        .get(key.as_slice())?
        .map(|value| decode_copied_tombstone(value.value()))
        .transpose()?;
    let native = read
        .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?
        .get(key.as_slice())?
        .map(|value| changes::decode_tombstone(value.value()))
        .transpose()?;
    if copied.is_some_and(|row| row.peer_account_id != peer)
        || native.is_some_and(|row| row.peer_account_id != peer)
    {
        return Err(MessageArchiveStoreError::DeliveryConflict);
    }
    if copied.is_some() || native.is_some() {
        return Ok(PreparedCopiedEdit {
            account,
            peer,
            body: body.clone(),
            direction: None,
            skipped: true,
            pending: None,
            overlay: None,
            edit: None,
        });
    }
    drop(read);
    let original = store.message_archive().message(account, body.target)?;
    if original
        .as_ref()
        .is_some_and(|message| message.peer_account_id() != peer)
    {
        return Err(MessageArchiveStoreError::DeliveryConflict);
    }
    let hinted = hint(body)?;
    let direction = original
        .as_ref()
        .map(|message| message.direction())
        .or(hinted)
        .ok_or(MessageArchiveStoreError::CopiedEditNeedsOriginal)?;
    if hinted.is_some_and(|value| value != direction) {
        return Err(MessageArchiveStoreError::DeliveryConflict);
    }
    if direction == LocalMessageDirection::Incoming
        && store.sent_while_blocked(account, peer, body.edited_at_ms)?
    {
        return Ok(PreparedCopiedEdit {
            account,
            peer,
            body: body.clone(),
            direction: Some(direction),
            skipped: true,
            pending: None,
            overlay: None,
            edit: None,
        });
    }
    let db = store.database();
    let read = db.begin_read()?;
    let pending = read.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    let overlays = read.open_table(schema::MESSAGE_ARCHIVE_EDITS)?;
    let replay = changes::copied_edit_is_replay(
        &pending, &overlays, device, account, peer, direction, body,
    )?;
    let pending = pending
        .get(changes::pending_target_key(account, body.target, body.edit_delivery_id).as_slice())?
        .map(|value| value.value().to_vec());
    let overlay = overlays
        .get(delivery_index_key(account, body.target).as_slice())?
        .map(|value| value.value().to_vec());
    drop(overlays);
    drop(read);
    let edit = if replay {
        None
    } else {
        Some(prepare_edit(
            device,
            account,
            EditChange {
                author_account_id: if direction == LocalMessageDirection::Outgoing {
                    account
                } else {
                    peer
                },
                peer_account_id: peer,
                target: body.target,
                edit_delivery_id: body.edit_delivery_id,
                edit_packet_id: body.edit_packet_id,
                edited_at_ms: body.edited_at_ms,
                revision: body.ext.revision.unwrap_or(0),
                text: body.text.as_str(),
            },
            admitted_at_ms,
            entropy,
        )?)
    };
    Ok(PreparedCopiedEdit {
        account,
        peer,
        body: body.clone(),
        direction: Some(direction),
        skipped: false,
        pending,
        overlay,
        edit,
    })
}

/// Rechecks direction, block history and captured replay rows, then reuses the overlay reducer.
pub(crate) fn apply_copied_edit_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedCopiedEdit,
) -> Result<bool, MessageArchiveStoreError> {
    let PreparedCopiedEdit {
        account,
        peer,
        body,
        direction,
        ..
    } = prepared;
    if let Some(tombstone) = copied_tombstone_in_write(write, *account, body.target)? {
        return if tombstone.peer_account_id == *peer {
            Ok(false)
        } else {
            Err(MessageArchiveStoreError::DeliveryConflict)
        };
    }
    if let Some(tombstone) = tombstone_in_write(write, *account, body.target)? {
        return if tombstone.peer_account_id == *peer {
            Ok(false)
        } else {
            Err(MessageArchiveStoreError::DeliveryConflict)
        };
    }
    let original = record_in_write(write, *account, body.target)?;
    if original
        .as_ref()
        .is_some_and(|(message, _)| message.peer_account_id() != *peer)
    {
        return Err(MessageArchiveStoreError::DeliveryConflict);
    }
    let current = original
        .as_ref()
        .map(|(message, _)| message.direction())
        .or(hint(body)?)
        .ok_or(MessageArchiveStoreError::CopiedEditNeedsOriginal)?;
    if Some(current) != *direction {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    }
    if current == LocalMessageDirection::Incoming
        && crate::account_blocks::sent_while_blocked_in_write(
            write,
            *account,
            *peer,
            body.edited_at_ms,
        )?
    {
        return Ok(false);
    }
    if prepared.skipped {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    }
    let pending = write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)?
        .get(changes::pending_target_key(*account, body.target, body.edit_delivery_id).as_slice())?
        .map(|value| value.value().to_vec());
    let overlay = write
        .open_table(schema::MESSAGE_ARCHIVE_EDITS)?
        .get(delivery_index_key(*account, body.target).as_slice())?
        .map(|value| value.value().to_vec());
    if pending != prepared.pending || overlay != prepared.overlay {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    }
    let Some(edit) = &prepared.edit else {
        return Ok(false);
    };
    Ok(matches!(
        apply_edit_in_write(write, edit)?,
        ChangeOutcome::Applied | ChangeOutcome::Pending
    ))
}

impl MessageArchiveRepository<'_> {
    /// Admits an authenticated sibling edit through the shared preparation and writer effect.
    pub fn admit_copied_edit(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        peer: AccountId,
        body: &DmHistoryEdit,
        admitted_at_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<bool, MessageArchiveStoreError> {
        for attempt in 0..super::super::admission::MAX_COPIED_PREPARED_ATTEMPTS {
            let prepared = prepare_copied_edit(
                self.store,
                device,
                account,
                peer,
                body,
                admitted_at_ms,
                entropy,
            )?;
            let write = crate::durable_write(&self.store.database())?;
            let changed = match apply_copied_edit_in_write(&write, &prepared) {
                Err(MessageArchiveStoreError::PreparedStateChanged)
                    if attempt + 1 < super::super::admission::MAX_COPIED_PREPARED_ATTEMPTS =>
                {
                    drop(write);
                    continue;
                }
                result => result?,
            };
            write.commit()?;
            return Ok(changed);
        }
        Err(MessageArchiveStoreError::PreparedStateChanged)
    }
}
