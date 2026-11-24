//! The archive's usage counters and the removal of one record with every row derived from it.
//! The archive keeps every DM (R-STORE-1): the counters only count, and nothing is removed but
//! what the user removes.

use hub_core::ids::AccountId;
use hub_crypto::{LocalMessageDirection, OsEntropy};
use redb::ReadableTable;

use crate::{StoreError, schema};

use super::{
    attachments::{delivery_attachment_bytes_in_write, remove_attachment_rows_in_write},
    codec::{
        decode_conversation_usage, decode_global_usage, decode_record, encode_conversation_usage,
        encode_global_usage,
    },
    history::{LogSubject, initialize_log_in_write, remove_log_subject_in_write},
    keys::{
        CONVERSATION_KEY_BYTES, conversation_index_key, conversation_index_range, conversation_key,
        decode_conversation_index_key, delivery_index_key, record_key, timeline_key,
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
        .get(GLOBAL_USAGE_KEY)?
        .ok_or(MessageArchiveStoreError::Corrupt(
            "archive global usage row is missing",
        ))?;
    decode_global_usage(value.value())
}

pub(super) fn load_global_usage_in_read(
    read: &redb::ReadTransaction,
) -> Result<GlobalUsage, MessageArchiveStoreError> {
    load_global_usage(&read.open_table(schema::MESSAGE_ARCHIVE_USAGE)?)
}

pub(super) fn load_global_usage_in_write(
    write: &redb::WriteTransaction,
) -> Result<GlobalUsage, MessageArchiveStoreError> {
    load_global_usage(&write.open_table(schema::MESSAGE_ARCHIVE_USAGE)?)
}

pub(super) fn persist_global_usage(
    write: &redb::WriteTransaction,
    usage: GlobalUsage,
) -> Result<(), MessageArchiveStoreError> {
    let encoded = encode_global_usage(usage);
    write
        .open_table(schema::MESSAGE_ARCHIVE_USAGE)?
        .insert(GLOBAL_USAGE_KEY, encoded.as_slice())?;
    Ok(())
}

pub(super) fn load_conversation_usage_in_read(
    read: &redb::ReadTransaction,
    key: [u8; CONVERSATION_KEY_BYTES],
) -> Result<Option<ConversationUsage>, MessageArchiveStoreError> {
    let table = read.open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)?;
    table
        .get(key.as_slice())?
        .map(|value| decode_conversation_usage(value.value()))
        .transpose()
}

pub(super) fn load_conversation_usage_in_write(
    write: &redb::WriteTransaction,
    key: [u8; CONVERSATION_KEY_BYTES],
) -> Result<ConversationUsage, MessageArchiveStoreError> {
    let table = write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)?;
    let value = table.get(key.as_slice())?;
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
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)?;
    if usage.records == 0 {
        table.remove(key.as_slice())?;
    } else {
        let encoded = encode_conversation_usage(usage);
        table.insert(key.as_slice(), encoded.as_slice())?;
    }
    Ok(())
}

/// Removes one record and every row derived from it: its indexes, timeline row, history log
/// row, edit overlay with its log row, file audience rows, the mini app instance it carries,
/// and the read cursor or own-message floor that named it. The caller updates the usage counters.
pub(super) fn remove_record_in_write(
    write: &redb::WriteTransaction,
    record: &RecordMetadata,
) -> Result<(), MessageArchiveStoreError> {
    // One physical-removal choke point, so a local clear and the late-block purge take the
    // mini app instance, its updates, history rows and storage row with the DM. The reducers
    // that also call the cascade remove the message index on the first call, making a second
    // one a no-op.
    crate::webxdc_state::delete_for_message_in_write(write, record.account_id, record.delivery_id)?;
    super::local_clear::record_removed(write, record)?;
    super::pins::record_removed(write, record)?;
    if record.direction == LocalMessageDirection::Incoming {
        super::sibling_changes::invalidate_incoming_tip_in_write(
            write,
            conversation_key(record.account_id, record.peer_account_id),
        )?;
    }
    let key = record_key(record.account_id, record.archive_seq);
    let mut records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
    let removed = records
        .remove(key.as_slice())?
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
    let mut conversations = write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)?;
    let conversation_removed = conversations
        .remove(
            conversation_index_key(
                record.account_id,
                record.peer_account_id,
                record.archive_seq,
            )
            .as_slice(),
        )?
        .is_some();
    drop(conversations);
    if !conversation_removed {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive conversation index is missing",
        ));
    }
    let mut deliveries = write.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?;
    let delivery_removed = deliveries
        .remove(delivery_index_key(record.account_id, record.delivery_id).as_slice())?
        .is_some();
    drop(deliveries);
    if !delivery_removed {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive delivery index is missing",
        ));
    }
    let mut timeline = write.open_table(schema::MESSAGE_ARCHIVE_TIMELINE)?;
    let timeline_row = timeline_key(
        record.account_id,
        record.peer_account_id,
        record.created_at_ms,
        record.archive_seq,
    );
    let timeline_removed = timeline.remove(timeline_row.as_slice())?.is_some();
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
    super::polls::remove_target_in_write(
        write,
        record.account_id,
        record.peer_account_id,
        record.delivery_id,
    )?;
    let edited = write
        .open_table(schema::MESSAGE_ARCHIVE_EDITS)?
        .remove(delivery_index_key(record.account_id, record.delivery_id).as_slice())?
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
    let attachment_bytes = if record.direction == LocalMessageDirection::Incoming {
        delivery_attachment_bytes_in_write(write, record.account_id, record.delivery_id)?
    } else {
        0
    };
    remove_attachment_rows_in_write(write, record.account_id, record.delivery_id)?;
    let conversation = conversation_key(record.account_id, record.peer_account_id);
    let mut cursors = write.open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)?;
    let cursor = cursors
        .get(conversation.as_slice())?
        .map(|value| value.value());
    // A surviving cursor still names the incoming record the audit verifies.
    // Only removing that exact record makes the cursor invalid.
    if cursor == Some(record.archive_seq) {
        cursors.remove(conversation.as_slice())?;
    }
    drop(cursors);
    let mut floors = write.open_table(schema::MESSAGE_ARCHIVE_OWN_FLOORS)?;
    let floor = floors
        .get(conversation.as_slice())?
        .map(|value| value.value());
    if floor == Some(record.archive_seq) {
        floors.remove(conversation.as_slice())?;
        drop(floors);
        if let Some(previous) = newest_outgoing_below(
            write,
            record.account_id,
            record.peer_account_id,
            record.archive_seq,
        )? {
            write
                .open_table(schema::MESSAGE_ARCHIVE_OWN_FLOORS)?
                .insert(conversation.as_slice(), previous)?;
        }
    }
    let mut global = load_global_usage_in_write(write)?;
    global.remove(record.encoded_bytes)?;
    persist_global_usage(write, global)?;
    let mut usage = load_conversation_usage_in_write(write, conversation)?;
    usage.remove(record.encoded_bytes)?;
    if record.direction == LocalMessageDirection::Incoming {
        usage.remove_incoming(record.encoded_bytes, attachment_bytes)?;
    }
    persist_conversation_usage(write, conversation, usage)?;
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
    let index = write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)?;
    let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
    let (start, _) = conversation_index_range(account_id, peer_account_id);
    let end = conversation_index_key(account_id, peer_account_id, archive_seq);
    for row in index.range(start.as_slice()..end.as_slice())?.rev() {
        let (key, _) = row?;
        let (stored_account, _, seq) = decode_conversation_index_key(key.value())?;
        let record = records
            .get(record_key(stored_account, seq).as_slice())?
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
        archive_seq: message.archive_seq,
        encoded_bytes,
    }
}
