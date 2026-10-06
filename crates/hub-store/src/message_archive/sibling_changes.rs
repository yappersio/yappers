//! Durable effects of authenticated current-sibling history entries (MD5).

use hub_core::{
    dm_history::{DmHistoryDelete, DmHistoryEdit},
    ids::{AccountId, DeliveryId},
    wire::ActivityDirection,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, LocalMessageDirection};
use redb::ReadableTable;

use crate::{StoreError, StoreResult, schema};

use super::{
    changes::{
        ChangeOutcome, EditChange, apply_edit_in_write, prepare_edit, record_in_write,
        tombstone_in_write,
    },
    codec::{CHECKSUM_BYTES, SliceReader, checksum, decode_record},
    history::{LogSubject, append_log_in_write},
    keys::{
        conversation_index_key, conversation_key, decode_conversation_index_key,
        decode_conversation_key, delivery_index_key, record_key, validate_conversation,
    },
    model::{MessageArchiveRepository, MessageArchiveStoreError},
    usage::{
        conversation_records_in_write, durable_write, load_conversation_usage_in_write,
        load_global_usage_in_write, metadata_from_record, persist_conversation_usage,
        persist_global_usage, remove_record_in_write,
    },
};

const COPIED_TOMBSTONE_CONTEXT: &str = "hub.message-archive-copied-tombstone.v1";
const COPIED_TOMBSTONE_BYTES: usize = 2 + AccountId::BYTE_LEN + 8 + CHECKSUM_BYTES;

#[derive(Clone, Copy)]
pub(super) struct CopiedTombstone {
    pub peer_account_id: AccountId,
    pub deleted_at_ms: u64,
}

fn encode_copied_tombstone(tombstone: CopiedTombstone) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(COPIED_TOMBSTONE_BYTES);
    encoded.extend_from_slice(&1_u16.to_be_bytes());
    encoded.extend_from_slice(tombstone.peer_account_id.as_bytes());
    encoded.extend_from_slice(&tombstone.deleted_at_ms.to_be_bytes());
    let digest = checksum(COPIED_TOMBSTONE_CONTEXT, &encoded);
    encoded.extend_from_slice(digest.as_bytes());
    encoded
}

pub(super) fn decode_copied_tombstone(
    encoded: &[u8],
) -> Result<CopiedTombstone, MessageArchiveStoreError> {
    if encoded.len() != COPIED_TOMBSTONE_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let body_len = encoded.len() - CHECKSUM_BYTES;
    if checksum(COPIED_TOMBSTONE_CONTEXT, &encoded[..body_len]).as_bytes() != &encoded[body_len..] {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut reader = SliceReader::new(&encoded[..body_len]);
    if reader.u16()? != 1 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let tombstone = CopiedTombstone {
        peer_account_id: AccountId::from_bytes(reader.array()?),
        deleted_at_ms: reader.u64()?,
    };
    if tombstone.deleted_at_ms == 0 || reader.remaining() != 0 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(tombstone)
}

pub(super) fn copied_tombstone_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    target: DeliveryId,
) -> Result<Option<CopiedTombstone>, MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)
        .map_err(StoreError::from)?
        .get(delivery_index_key(account, target).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_copied_tombstone(value.value()))
        .transpose()
}

pub(super) fn suppressed_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    created_at_ms: u64,
) -> Result<bool, MessageArchiveStoreError> {
    if let Some(tombstone) = copied_tombstone_in_write(write, account, target)? {
        if tombstone.peer_account_id != peer {
            return Err(MessageArchiveStoreError::DeliveryConflict);
        }
        return Ok(true);
    }
    Ok(write
        .open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)
        .map_err(StoreError::from)?
        .get(conversation_key(account, peer).as_slice())
        .map_err(StoreError::from)?
        .is_some_and(|value| created_at_ms <= value.value()))
}

pub(super) fn read_through_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    through: u64,
) -> Result<bool, MessageArchiveStoreError> {
    validate_conversation(account, peer)?;
    if through == 0 {
        return Err(MessageArchiveStoreError::InvalidCursor);
    }
    let key = conversation_key(account, peer);
    let mut table = write
        .open_table(schema::MESSAGE_ARCHIVE_READ_THROUGH_MS)
        .map_err(StoreError::from)?;
    let previous = table
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map_or(0, |value| value.value());
    if through <= previous {
        return Ok(false);
    }
    table
        .insert(key.as_slice(), through)
        .map_err(StoreError::from)?;
    drop(table);
    append_log_in_write(
        write,
        LogSubject::Read {
            account_id: account,
            peer_account_id: peer,
        },
    )?;
    Ok(true)
}

pub(super) fn incoming_prefix_time_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    after_seq: u64,
    through_seq: u64,
) -> Result<u64, MessageArchiveStoreError> {
    let index = write
        .open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)
        .map_err(StoreError::from)?;
    let records = write
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .map_err(StoreError::from)?;
    let start = conversation_index_key(account, peer, after_seq);
    let end = conversation_index_key(account, peer, through_seq);
    let mut through = 0;
    for row in index
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, _) = row.map_err(StoreError::from)?;
        let (_, _, seq) = decode_conversation_index_key(key.value())?;
        if seq <= after_seq {
            continue;
        }
        let record = records
            .get(record_key(account, seq).as_slice())
            .map_err(StoreError::from)?
            .ok_or(MessageArchiveStoreError::Corrupt(
                "incoming read prefix record is missing",
            ))?;
        let message = decode_record(account, seq, record.value())?;
        if message.direction() == LocalMessageDirection::Incoming {
            through = through.max(message.created_at_ms());
        }
    }
    Ok(through)
}

pub(super) fn clear_through_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    through: u64,
) -> Result<(u64, bool), MessageArchiveStoreError> {
    validate_conversation(account, peer)?;
    if through == 0 {
        return Err(MessageArchiveStoreError::InvalidCursor);
    }
    let key = conversation_key(account, peer);
    let mut table = write
        .open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)
        .map_err(StoreError::from)?;
    let previous = table
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map_or(0, |value| value.value());
    if through <= previous {
        return Ok((0, false));
    }
    table
        .insert(key.as_slice(), through)
        .map_err(StoreError::from)?;
    drop(table);
    let mut global = load_global_usage_in_write(write)?;
    let mut usage = load_conversation_usage_in_write(write, key)?;
    let mut removed = 0;
    for record in conversation_records_in_write(write, account, peer)?
        .into_iter()
        .filter(|record| record.created_at_ms <= through)
    {
        remove_record_in_write(write, &record)?;
        global.remove(record.encoded_bytes)?;
        usage.remove(record.encoded_bytes)?;
        removed += 1;
    }
    persist_conversation_usage(write, key, usage)?;
    persist_global_usage(write, global)?;
    append_log_in_write(
        write,
        LogSubject::Clear {
            account_id: account,
            peer_account_id: peer,
        },
    )?;
    Ok((removed, true))
}

impl MessageArchiveRepository<'_> {
    /// Applies an edit only after the caller authenticates a current same-account sibling.
    /// A missing legacy target without the optional direction hint is retried, never guessed.
    pub fn admit_copied_edit(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        peer: AccountId,
        body: &DmHistoryEdit,
        admitted_at_ms: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<bool, MessageArchiveStoreError> {
        body.validate_shape()
            .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
        validate_conversation(account, peer)?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        if let Some(tombstone) = copied_tombstone_in_write(&write, account, body.target)? {
            if tombstone.peer_account_id != peer {
                return Err(MessageArchiveStoreError::DeliveryConflict);
            }
            return Ok(false);
        }
        if let Some(tombstone) = tombstone_in_write(&write, account, body.target)? {
            if tombstone.peer_account_id != peer {
                return Err(MessageArchiveStoreError::DeliveryConflict);
            }
            return Ok(false);
        }
        let original = record_in_write(&write, account, body.target)?;
        if original
            .as_ref()
            .is_some_and(|(message, _)| message.peer_account_id() != peer)
        {
            return Err(MessageArchiveStoreError::DeliveryConflict);
        }
        let hinted = match body.ext.direction {
            Some(ActivityDirection::SENT) => Some(LocalMessageDirection::Outgoing),
            Some(ActivityDirection::RECEIVED) => Some(LocalMessageDirection::Incoming),
            Some(_) => return Err(MessageArchiveStoreError::InvalidPlaintext),
            None => None,
        };
        let direction = original
            .as_ref()
            .map(|(message, _)| message.direction())
            .or(hinted)
            .ok_or(MessageArchiveStoreError::CopiedEditNeedsOriginal)?;
        if hinted.is_some_and(|hint| hint != direction) {
            return Err(MessageArchiveStoreError::DeliveryConflict);
        }
        if super::changes::copied_edit_is_replay_in_write(
            &write, device, account, peer, direction, body,
        )? {
            return Ok(false);
        }
        let prepared = prepare_edit(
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
                text: body.text.as_str(),
            },
            admitted_at_ms,
            entropy,
        )?;
        let outcome = apply_edit_in_write(&write, &prepared)?;
        write.commit().map_err(StoreError::from)?;
        Ok(matches!(
            outcome,
            ChangeOutcome::Applied | ChangeOutcome::Pending
        ))
    }

    /// A trusted sibling's deletion is bound to account/peer/target, even before its original.
    /// The tombstone records no invented message author or direction.
    pub fn admit_copied_delete(
        &self,
        account: AccountId,
        peer: AccountId,
        body: &DmHistoryDelete,
        admitted_at_ms: u64,
    ) -> Result<bool, MessageArchiveStoreError> {
        body.validate_shape()
            .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
        validate_conversation(account, peer)?;
        if admitted_at_ms == 0 {
            return Err(MessageArchiveStoreError::InvalidEnvelope);
        }
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let changed = self.copied_delete_in_write(&write, account, peer, body)?;
        write.commit().map_err(StoreError::from)?;
        Ok(changed)
    }

    /// Commits a sibling tombstone and cancellation of this device's original pending DM
    /// together. The caller still holds the delivery lock against an already-running send.
    pub fn admit_copied_delete_and_cancel_pending(
        &self,
        account: AccountId,
        peer: AccountId,
        body: &DmHistoryDelete,
        admitted_at_ms: u64,
    ) -> Result<(bool, bool), MessageArchiveStoreError> {
        body.validate_shape()
            .map_err(|_| MessageArchiveStoreError::InvalidPlaintext)?;
        validate_conversation(account, peer)?;
        if admitted_at_ms == 0 {
            return Err(MessageArchiveStoreError::InvalidEnvelope);
        }
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let incoming = record_in_write(&write, account, body.target)?
            .is_some_and(|(message, _)| message.direction() == LocalMessageDirection::Incoming)
            || tombstone_in_write(&write, account, body.target)?
                .is_some_and(|tombstone| tombstone.author_account_id == peer);
        let outbox = self.store.outbox();
        let cancelled = if incoming {
            // An incoming target cannot cancel an unrelated own delivery with a colliding id.
            // Route validation also covers terminal metadata before any archive mutation.
            outbox
                .pending_for_route_in_write(&write, account, peer, body.target)
                .map_err(|error| MessageArchiveStoreError::Outbox(Box::new(error)))?;
            false
        } else {
            outbox
                .cancel_pending_for_route_in_write(
                    &write,
                    account,
                    peer,
                    body.target,
                    admitted_at_ms,
                )
                .map_err(|error| MessageArchiveStoreError::Outbox(Box::new(error)))?
        };
        let changed = self.copied_delete_in_write(&write, account, peer, body)?;
        write.commit().map_err(StoreError::from)?;
        Ok((changed, cancelled))
    }

    fn copied_delete_in_write(
        &self,
        write: &redb::WriteTransaction,
        account: AccountId,
        peer: AccountId,
        body: &DmHistoryDelete,
    ) -> Result<bool, MessageArchiveStoreError> {
        if let Some(tombstone) = tombstone_in_write(&write, account, body.target)? {
            if tombstone.peer_account_id != peer {
                return Err(MessageArchiveStoreError::DeliveryConflict);
            }
            return Ok(false);
        }
        let previous = copied_tombstone_in_write(&write, account, body.target)?;
        if let Some(tombstone) = previous {
            if tombstone.peer_account_id != peer {
                return Err(MessageArchiveStoreError::DeliveryConflict);
            }
            if body.deleted_at_ms <= tombstone.deleted_at_ms {
                return Ok(false);
            }
        }
        let mut known_author = None;
        if let Some((message, bytes)) = record_in_write(&write, account, body.target)? {
            if message.peer_account_id() != peer {
                return Err(MessageArchiveStoreError::DeliveryConflict);
            }
            known_author = Some(super::changes::author_of(&message));
            remove_record_in_write(&write, &metadata_from_record(&message, bytes))?;
            let mut global = load_global_usage_in_write(&write)?;
            global.remove(bytes)?;
            persist_global_usage(&write, global)?;
            let key = conversation_key(account, peer);
            let mut usage = load_conversation_usage_in_write(&write, key)?;
            usage.remove(bytes)?;
            persist_conversation_usage(&write, key, usage)?;
        }
        if let Some(author_account_id) = known_author {
            // Preserve an actually known author using the existing native tombstone encoding.
            // This also keeps incoming/outgoing routing context available on later replays.
            super::changes::discard_pending_in_write(write, account, body.target)?;
            super::changes::write_tombstone_in_write(
                write,
                account,
                body.target,
                super::changes::Tombstone {
                    peer_account_id: peer,
                    author_account_id,
                    deleted_at_ms: body.deleted_at_ms,
                },
            )?;
            return Ok(true);
        }
        write
            .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)
            .map_err(StoreError::from)?
            .insert(
                delivery_index_key(account, body.target).as_slice(),
                encode_copied_tombstone(CopiedTombstone {
                    peer_account_id: peer,
                    deleted_at_ms: body.deleted_at_ms,
                })
                .as_slice(),
            )
            .map_err(StoreError::from)?;
        super::changes::discard_pending_in_write(&write, account, body.target)?;
        append_log_in_write(
            &write,
            LogSubject::Delete {
                account_id: account,
                peer_account_id: peer,
                target: body.target,
            },
        )?;
        Ok(true)
    }

    pub fn apply_copied_read(
        &self,
        account: AccountId,
        peer: AccountId,
        through: u64,
    ) -> Result<bool, MessageArchiveStoreError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let changed = read_through_in_write(&write, account, peer, through)?;
        write.commit().map_err(StoreError::from)?;
        Ok(changed)
    }

    pub fn apply_copied_clear(
        &self,
        account: AccountId,
        peer: AccountId,
        through: u64,
    ) -> Result<bool, MessageArchiveStoreError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let (_, changed) = clear_through_in_write(&write, account, peer, through)?;
        write.commit().map_err(StoreError::from)?;
        Ok(changed)
    }
}

/// Adds new tables and copies recoverable legacy read semantics without rewriting old rows.
pub(crate) fn migrate_to_97_in_write(write: &redb::WriteTransaction) -> StoreResult<()> {
    write.open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)?;
    write.open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_READ_THROUGH_MS)?;
    let cursors = write.open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)?;
    let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
    let mut recoverable = Vec::new();
    for row in cursors.iter()? {
        let (key, sequence) = row?;
        let Ok((account, peer)) = decode_conversation_key(key.value()) else {
            continue;
        };
        let Some(value) = records.get(record_key(account, sequence.value()).as_slice())? else {
            continue;
        };
        let Ok(message) = decode_record(account, sequence.value(), value.value()) else {
            continue;
        };
        if message.peer_account_id() == peer
            && message.direction() == LocalMessageDirection::Incoming
        {
            recoverable.push((account, peer, sequence.value()));
        }
    }
    drop(records);
    drop(cursors);
    for (account, peer, seq) in recoverable {
        let through = incoming_prefix_time_in_write(write, account, peer, 0, seq).map_err(
            |error| match error {
                MessageArchiveStoreError::Store(error) => error,
                _ => StoreError::Corrupt("legacy DM read prefix migration failed"),
            },
        )?;
        read_through_in_write(write, account, peer, through).map_err(|error| match error {
            MessageArchiveStoreError::Store(error) => error,
            _ => StoreError::Corrupt("legacy DM read watermark migration failed"),
        })?;
    }
    Ok(())
}
