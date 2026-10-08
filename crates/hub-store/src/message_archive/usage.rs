//! The archive's usage counters and the removal of one record with every row derived from it.
//! The archive keeps every DM (R-STORE-1): the counters only count, and nothing is removed but
//! what the user removes.

use hub_core::ids::AccountId;
use hub_crypto::{LocalMessageDirection, OsEntropy};
use redb::ReadableTable;

use crate::{StoreError, schema};

use super::{
    attachments::remove_attachment_rows_in_write,
    codec::{
        decode_conversation_usage, decode_global_usage, decode_record, encode_conversation_usage,
        encode_global_usage,
    },
    history::{LogSubject, initialize_log_in_write, remove_log_subject_in_write},
    keys::{
        CONVERSATION_KEY_BYTES, conversation_index_key, conversation_index_range, conversation_key,
        decode_conversation_index_key, decode_delivery_marker, delivery_index_key, record_key,
        timeline_key,
    },
    model::{
        ArchivedMessage, ConversationUsage, GlobalUsage, MessageArchiveStoreError, RecordMetadata,
    },
};

pub(super) const GLOBAL_USAGE_KEY: &[u8] = b"global";

/// Creates the counters and the history log of a fresh archive.
pub(crate) fn initialize_in_write(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    initialize_log_in_write(write, &mut OsEntropy).map_err(|error| match error {
        MessageArchiveStoreError::Store(error) => error,
        _ => StoreError::Corrupt("message archive history log cannot be created"),
    })?;
    write.open_table(schema::MESSAGE_ARCHIVE_USAGE)?.insert(
        GLOBAL_USAGE_KEY,
        encode_global_usage(GlobalUsage::zero()).as_slice(),
    )?;
    Ok(())
}

pub(super) fn load_global_usage(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<GlobalUsage, MessageArchiveStoreError> {
    // The table also holds the archive repair's progress row (`super::rebuild`).
    let value = table
        .get(GLOBAL_USAGE_KEY)
        .map_err(StoreError::from)?
        .ok_or(MessageArchiveStoreError::Corrupt(
            "archive global usage row is missing",
        ))?;
    decode_global_usage(value.value())
}

pub(super) fn load_global_usage_in_read(
    read: &redb::ReadTransaction,
) -> Result<GlobalUsage, MessageArchiveStoreError> {
    load_global_usage(
        &read
            .open_table(schema::MESSAGE_ARCHIVE_USAGE)
            .map_err(StoreError::from)?,
    )
}

pub(super) fn load_global_usage_in_write(
    write: &redb::WriteTransaction,
) -> Result<GlobalUsage, MessageArchiveStoreError> {
    load_global_usage(
        &write
            .open_table(schema::MESSAGE_ARCHIVE_USAGE)
            .map_err(StoreError::from)?,
    )
}

pub(super) fn persist_global_usage(
    write: &redb::WriteTransaction,
    usage: GlobalUsage,
) -> Result<(), MessageArchiveStoreError> {
    let encoded = encode_global_usage(usage);
    write
        .open_table(schema::MESSAGE_ARCHIVE_USAGE)
        .map_err(StoreError::from)?
        .insert(GLOBAL_USAGE_KEY, encoded.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

pub(super) fn load_conversation_usage_in_read(
    read: &redb::ReadTransaction,
    key: [u8; CONVERSATION_KEY_BYTES],
) -> Result<Option<ConversationUsage>, MessageArchiveStoreError> {
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)
        .map_err(StoreError::from)?;
    table
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_conversation_usage(value.value()))
        .transpose()
}

pub(super) fn load_conversation_usage_in_write(
    write: &redb::WriteTransaction,
    key: [u8; CONVERSATION_KEY_BYTES],
) -> Result<ConversationUsage, MessageArchiveStoreError> {
    let table = write
        .open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)
        .map_err(StoreError::from)?;
    let value = table.get(key.as_slice()).map_err(StoreError::from)?;
    Ok(value
        .map(|value| decode_conversation_usage(value.value()))
        .transpose()?
        .unwrap_or_default())
}

pub(super) fn persist_conversation_usage(
    write: &redb::WriteTransaction,
    key: [u8; CONVERSATION_KEY_BYTES],
    usage: ConversationUsage,
) -> Result<(), MessageArchiveStoreError> {
    let mut table = write
        .open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)
        .map_err(StoreError::from)?;
    if usage.records == 0 {
        table.remove(key.as_slice()).map_err(StoreError::from)?;
    } else {
        let encoded = encode_conversation_usage(usage);
        table
            .insert(key.as_slice(), encoded.as_slice())
            .map_err(StoreError::from)?;
    }
    Ok(())
}

pub(super) fn conversation_records_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account_id: AccountId,
) -> Result<Vec<RecordMetadata>, MessageArchiveStoreError> {
    let index = write
        .open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)
        .map_err(StoreError::from)?;
    let records = write
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .map_err(StoreError::from)?;
    let (start, end) = conversation_index_range(account_id, peer_account_id);
    let mut found = Vec::new();
    for row in index
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, delivery) = row.map_err(StoreError::from)?;
        let (stored_account, stored_peer, archive_seq) =
            decode_conversation_index_key(key.value())?;
        let delivery_id = decode_delivery_marker(delivery.value())?;
        let record_key = record_key(stored_account, archive_seq);
        let value = records
            .get(record_key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(MessageArchiveStoreError::Corrupt(
                "conversation index record is missing",
            ))?;
        let message = decode_record(stored_account, archive_seq, value.value())?;
        if stored_account != account_id
            || stored_peer != peer_account_id
            || message.peer_account_id != peer_account_id
            || message.delivery_id != delivery_id
        {
            return Err(MessageArchiveStoreError::Corrupt(
                "conversation index does not match its record",
            ));
        }
        found.push(metadata_from_record(
            &message,
            u64::try_from(value.value().len())
                .map_err(|_| MessageArchiveStoreError::Corrupt("archive byte count overflow"))?,
        ));
    }
    Ok(found)
}

/// Removes one record and every row derived from it: its indexes, timeline row, history log
/// row, edit overlay with its log row, file audience rows, and the read cursor or own-message
/// floor that named it. The caller updates the usage counters.
pub(super) fn remove_record_in_write(
    write: &redb::WriteTransaction,
    record: &RecordMetadata,
) -> Result<(), MessageArchiveStoreError> {
    if record.direction == LocalMessageDirection::Incoming {
        super::sibling_changes::invalidate_incoming_tip_in_write(
            write,
            conversation_key(record.account_id, record.peer_account_id),
        )?;
    }
    let key = record_key(record.account_id, record.archive_seq);
    let mut records = write
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .map_err(StoreError::from)?;
    let removed = records
        .remove(key.as_slice())
        .map_err(StoreError::from)?
        .ok_or(MessageArchiveStoreError::Corrupt(
            "archive record selected for removal is missing",
        ))?;
    if u64::try_from(removed.value().len()).ok() != Some(record.encoded_bytes) {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive record byte usage does not match",
        ));
    }
    drop(removed);
    drop(records);
    let mut conversations = write
        .open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)
        .map_err(StoreError::from)?;
    let conversation_removed = conversations
        .remove(
            conversation_index_key(
                record.account_id,
                record.peer_account_id,
                record.archive_seq,
            )
            .as_slice(),
        )
        .map_err(StoreError::from)?
        .is_some();
    drop(conversations);
    if !conversation_removed {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive conversation index is missing",
        ));
    }
    let mut deliveries = write
        .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)
        .map_err(StoreError::from)?;
    let delivery_removed = deliveries
        .remove(delivery_index_key(record.account_id, record.delivery_id).as_slice())
        .map_err(StoreError::from)?
        .is_some();
    drop(deliveries);
    if !delivery_removed {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive delivery index is missing",
        ));
    }
    let mut timeline = write
        .open_table(schema::MESSAGE_ARCHIVE_TIMELINE)
        .map_err(StoreError::from)?;
    let timeline_row = timeline_key(
        record.account_id,
        record.peer_account_id,
        record.created_at_ms,
        record.archive_seq,
    );
    let timeline_removed = timeline
        .remove(timeline_row.as_slice())
        .map_err(StoreError::from)?
        .is_some();
    drop(timeline);
    if !timeline_removed {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive timeline row is missing",
        ));
    }
    remove_log_subject_in_write(
        write,
        LogSubject::Message {
            account_id: record.account_id,
            peer_account_id: record.peer_account_id,
            delivery_id: record.delivery_id,
        },
    )?;
    super::reactions::remove_target_in_write(
        write,
        record.account_id,
        record.peer_account_id,
        record.delivery_id,
    )?;
    let edited = write
        .open_table(schema::MESSAGE_ARCHIVE_EDITS)
        .map_err(StoreError::from)?
        .remove(delivery_index_key(record.account_id, record.delivery_id).as_slice())
        .map_err(StoreError::from)?
        .is_some();
    if edited {
        remove_log_subject_in_write(
            write,
            LogSubject::Edit {
                account_id: record.account_id,
                peer_account_id: record.peer_account_id,
                target: record.delivery_id,
            },
        )?;
    }
    remove_attachment_rows_in_write(write, record.account_id, record.delivery_id)?;
    let conversation = conversation_key(record.account_id, record.peer_account_id);
    let mut cursors = write
        .open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)
        .map_err(StoreError::from)?;
    let cursor = cursors
        .get(conversation.as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value());
    // A surviving cursor still names the incoming record the audit verifies.
    // Only removing that exact record makes the cursor invalid.
    if cursor == Some(record.archive_seq) {
        cursors
            .remove(conversation.as_slice())
            .map_err(StoreError::from)?;
    }
    drop(cursors);
    let mut floors = write
        .open_table(schema::MESSAGE_ARCHIVE_OWN_FLOORS)
        .map_err(StoreError::from)?;
    let floor = floors
        .get(conversation.as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value());
    if floor == Some(record.archive_seq) {
        floors
            .remove(conversation.as_slice())
            .map_err(StoreError::from)?;
        drop(floors);
        if let Some(previous) = newest_outgoing_below(
            write,
            record.account_id,
            record.peer_account_id,
            record.archive_seq,
        )? {
            write
                .open_table(schema::MESSAGE_ARCHIVE_OWN_FLOORS)
                .map_err(StoreError::from)?
                .insert(conversation.as_slice(), previous)
                .map_err(StoreError::from)?;
        }
    }
    Ok(())
}

/// The newest own message of a conversation archived before `archive_seq`. Walks back only
/// over the received messages after it, and only when its floor was removed.
fn newest_outgoing_below(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account_id: AccountId,
    archive_seq: u64,
) -> Result<Option<u64>, MessageArchiveStoreError> {
    let index = write
        .open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)
        .map_err(StoreError::from)?;
    let records = write
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .map_err(StoreError::from)?;
    let (start, _) = conversation_index_range(account_id, peer_account_id);
    let end = conversation_index_key(account_id, peer_account_id, archive_seq);
    for row in index
        .range(start.as_slice()..end.as_slice())
        .map_err(StoreError::from)?
        .rev()
    {
        let (key, _) = row.map_err(StoreError::from)?;
        let (stored_account, _, seq) = decode_conversation_index_key(key.value())?;
        let record = records
            .get(record_key(stored_account, seq).as_slice())
            .map_err(StoreError::from)?
            .ok_or(MessageArchiveStoreError::Corrupt(
                "conversation index record is missing",
            ))?;
        if decode_record(stored_account, seq, record.value())?.direction
            == LocalMessageDirection::Outgoing
        {
            return Ok(Some(seq));
        }
    }
    Ok(None)
}

pub(super) fn metadata_from_record(
    message: &ArchivedMessage,
    encoded_bytes: u64,
) -> RecordMetadata {
    RecordMetadata {
        account_id: message.account_id,
        peer_account_id: message.peer_account_id,
        delivery_id: message.delivery_id,
        direction: message.direction,
        created_at_ms: message.created_at_ms,
        admitted_at_ms: message.admitted_at_ms,
        archive_seq: message.archive_seq,
        encoded_bytes,
    }
}

pub(super) fn durable_write(
    write: &mut redb::WriteTransaction,
) -> Result<(), MessageArchiveStoreError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}
