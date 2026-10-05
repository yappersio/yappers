use std::collections::{BTreeMap, BTreeSet};

use hub_core::ids::DeliveryId;
use hub_crypto::LocalMessageDirection;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{StoreError, schema};

use super::{
    codec::{decode_conversation_usage, decode_history_cursor, decode_record},
    history::{LogSubject, load_log_meta},
    keys::{
        CONVERSATION_INDEX_KEY_BYTES, CONVERSATION_KEY_BYTES, DELIVERY_INDEX_KEY_BYTES,
        HISTORY_CURSOR_KEY_BYTES, TIMELINE_KEY_BYTES, conversation_index_key, conversation_key,
        decode_conversation_key, decode_delivery_marker, decode_log_row_key,
        decode_log_subject_key, decode_record_key, decode_sequence, delivery_index_key,
        is_log_row_key, record_key, timeline_key,
    },
    model::{
        ConversationUsage, MAX_MESSAGE_ARCHIVE_BYTES, MAX_MESSAGE_ARCHIVE_RECORDS,
        MAX_MESSAGES_PER_CONVERSATION, MESSAGE_ARCHIVE_RETENTION_MS, MessageArchiveStoreError,
    },
    retention::load_global_usage_in_read,
};

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    audit_inner(database).map_err(map_audit_error)
}

fn audit_inner(database: &redb::Database) -> Result<(), MessageArchiveStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let global = load_global_usage_in_read(&read)?;
    let records = read
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .map_err(StoreError::from)?;
    let mut expected_conversations = BTreeMap::new();
    let mut expected_conversation_indexes = BTreeMap::new();
    let mut expected_timeline = BTreeMap::new();
    let mut expected_log_subjects = BTreeSet::new();
    let mut expected_deliveries = BTreeMap::new();
    let mut sequence_times = Vec::new();
    let mut sequences = BTreeSet::new();
    let mut total_records = 0_u64;
    let mut total_bytes = 0_u64;
    for row in records.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let (account_id, archive_seq) = decode_record_key(key.value())?;
        if !sequences.insert(archive_seq) || archive_seq >= global.next_seq {
            return Err(MessageArchiveStoreError::Corrupt(
                "archive sequence allocator is inconsistent",
            ));
        }
        let message = decode_record(account_id, archive_seq, value.value())?;
        let encoded_bytes = u64::try_from(value.value().len())
            .map_err(|_| MessageArchiveStoreError::Corrupt("archive byte count overflow"))?;
        total_records = total_records
            .checked_add(1)
            .ok_or(MessageArchiveStoreError::Corrupt("archive count overflow"))?;
        total_bytes =
            total_bytes
                .checked_add(encoded_bytes)
                .ok_or(MessageArchiveStoreError::Corrupt(
                    "archive byte count overflow",
                ))?;
        if total_records > MAX_MESSAGE_ARCHIVE_RECORDS || total_bytes > MAX_MESSAGE_ARCHIVE_BYTES {
            return Err(MessageArchiveStoreError::Corrupt(
                "archive hard quota is exceeded",
            ));
        }
        let conversation_key = conversation_key(account_id, message.peer_account_id);
        expected_conversations
            .entry(conversation_key)
            .or_insert_with(ConversationUsage::default)
            .add(encoded_bytes)?;
        expected_conversation_indexes.insert(
            conversation_index_key(account_id, message.peer_account_id, archive_seq),
            message.delivery_id,
        );
        expected_timeline.insert(
            timeline_key(
                account_id,
                message.peer_account_id,
                message.created_at_ms,
                archive_seq,
            ),
            message.delivery_id,
        );
        expected_log_subjects.insert(
            LogSubject::Message {
                account_id,
                peer_account_id: message.peer_account_id,
                delivery_id: message.delivery_id,
            }
            .encode(),
        );
        if expected_deliveries
            .insert(
                delivery_index_key(account_id, message.delivery_id),
                archive_seq,
            )
            .is_some()
        {
            return Err(MessageArchiveStoreError::Corrupt(
                "archive delivery id is duplicated",
            ));
        }
        sequence_times.push((archive_seq, message.admitted_at_ms));
    }
    if global.records != total_records || global.bytes != total_bytes {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive global usage does not match records",
        ));
    }
    if global.next_seq == 0
        || sequence_times
            .iter()
            .any(|(_, admitted)| *admitted > global.last_admitted_at_ms)
    {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive allocator metadata is invalid",
        ));
    }
    sequence_times.sort_unstable_by_key(|entry| entry.0);
    if sequence_times.windows(2).any(|pair| pair[0].1 > pair[1].1) {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive admission clock is not monotonic",
        ));
    }
    let cutoff = global
        .last_admitted_at_ms
        .saturating_sub(MESSAGE_ARCHIVE_RETENTION_MS);
    if sequence_times
        .iter()
        .any(|(_, admitted)| *admitted < cutoff)
    {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive retention invariant is violated",
        ));
    }
    if expected_conversations
        .values()
        .any(|usage| usage.records > MAX_MESSAGES_PER_CONVERSATION)
    {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive conversation quota is exceeded",
        ));
    }
    audit_conversation_indexes(&read, &expected_conversation_indexes)?;
    audit_timeline(&read, &expected_timeline)?;
    audit_history_log(&read, &expected_log_subjects)?;
    audit_history_cursors(&read)?;
    audit_delivery_indexes(&read, &expected_deliveries)?;
    audit_conversation_usage(&read, &expected_conversations)?;
    audit_read_cursors(&read, &records)?;
    Ok(())
}

fn audit_conversation_indexes(
    read: &redb::ReadTransaction,
    expected: &BTreeMap<[u8; CONVERSATION_INDEX_KEY_BYTES], DeliveryId>,
) -> Result<(), MessageArchiveStoreError> {
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)
        .map_err(StoreError::from)?;
    if table.len().map_err(StoreError::from)? != expected.len() as u64 {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive conversation index count mismatch",
        ));
    }
    for row in table.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let key_array: [u8; CONVERSATION_INDEX_KEY_BYTES] = key
            .value()
            .try_into()
            .map_err(|_| MessageArchiveStoreError::Corrupt("invalid conversation index key"))?;
        if expected.get(&key_array) != Some(&decode_delivery_marker(value.value())?) {
            return Err(MessageArchiveStoreError::Corrupt(
                "archive conversation index mismatch",
            ));
        }
    }
    Ok(())
}

fn audit_timeline(
    read: &redb::ReadTransaction,
    expected: &BTreeMap<[u8; TIMELINE_KEY_BYTES], DeliveryId>,
) -> Result<(), MessageArchiveStoreError> {
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_TIMELINE)
        .map_err(StoreError::from)?;
    if table.len().map_err(StoreError::from)? != expected.len() as u64 {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive timeline count mismatch",
        ));
    }
    for row in table.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let key_array: [u8; TIMELINE_KEY_BYTES] = key
            .value()
            .try_into()
            .map_err(|_| MessageArchiveStoreError::Corrupt("invalid timeline key"))?;
        if expected.get(&key_array) != Some(&decode_delivery_marker(value.value())?) {
            return Err(MessageArchiveStoreError::Corrupt(
                "archive timeline mismatch",
            ));
        }
    }
    Ok(())
}

/// The history log holds one row per subject under a sequence its allocator handed out, the
/// subject index names exactly those rows, and every archived DM has its row.
fn audit_history_log(
    read: &redb::ReadTransaction,
    expected_messages: &BTreeSet<Vec<u8>>,
) -> Result<(), MessageArchiveStoreError> {
    let meta_table = read
        .open_table(schema::MESSAGE_ARCHIVE_LOG_META)
        .map_err(StoreError::from)?;
    if meta_table.len().map_err(StoreError::from)? != 1 {
        return Err(MessageArchiveStoreError::Corrupt(
            "history log metadata row count is invalid",
        ));
    }
    let meta = load_log_meta(&meta_table)?;
    let log = read
        .open_table(schema::MESSAGE_ARCHIVE_LOG)
        .map_err(StoreError::from)?;
    let mut rows = BTreeMap::new();
    let mut subjects = BTreeMap::new();
    for row in log.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        if is_log_row_key(key.value()) {
            let history_seq = decode_log_row_key(key.value())?;
            if history_seq >= meta.next_seq {
                return Err(MessageArchiveStoreError::Corrupt(
                    "history log row is past its allocator",
                ));
            }
            let subject = LogSubject::decode(value.value())?;
            let known = match subject {
                LogSubject::Message { .. } => expected_messages.contains(value.value()),
            };
            if !known || rows.insert(value.value().to_vec(), history_seq).is_some() {
                return Err(MessageArchiveStoreError::Corrupt(
                    "history log row names no archived subject or repeats one",
                ));
            }
        } else {
            let subject = decode_log_subject_key(key.value())?;
            LogSubject::decode(subject)?;
            subjects.insert(subject.to_vec(), decode_sequence(value.value())?);
        }
    }
    if rows != subjects || rows.len() != expected_messages.len() {
        return Err(MessageArchiveStoreError::Corrupt(
            "history log does not match the archive",
        ));
    }
    Ok(())
}

fn audit_history_cursors(read: &redb::ReadTransaction) -> Result<(), MessageArchiveStoreError> {
    let cursors = read
        .open_table(schema::MESSAGE_ARCHIVE_CURSORS)
        .map_err(StoreError::from)?;
    for row in cursors.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        if key.value().len() != HISTORY_CURSOR_KEY_BYTES {
            return Err(MessageArchiveStoreError::Corrupt(
                "invalid history cursor key",
            ));
        }
        decode_history_cursor(value.value())?;
    }
    Ok(())
}

fn audit_delivery_indexes(
    read: &redb::ReadTransaction,
    expected: &BTreeMap<[u8; DELIVERY_INDEX_KEY_BYTES], u64>,
) -> Result<(), MessageArchiveStoreError> {
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)
        .map_err(StoreError::from)?;
    if table.len().map_err(StoreError::from)? != expected.len() as u64 {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive delivery index count mismatch",
        ));
    }
    for row in table.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let key_array: [u8; DELIVERY_INDEX_KEY_BYTES] = key
            .value()
            .try_into()
            .map_err(|_| MessageArchiveStoreError::Corrupt("invalid delivery index key"))?;
        if expected.get(&key_array) != Some(&decode_sequence(value.value())?) {
            return Err(MessageArchiveStoreError::Corrupt(
                "archive delivery index mismatch",
            ));
        }
    }
    Ok(())
}

fn audit_conversation_usage(
    read: &redb::ReadTransaction,
    expected: &BTreeMap<[u8; CONVERSATION_KEY_BYTES], ConversationUsage>,
) -> Result<(), MessageArchiveStoreError> {
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)
        .map_err(StoreError::from)?;
    if table.len().map_err(StoreError::from)? != expected.len() as u64 {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive conversation usage count mismatch",
        ));
    }
    for row in table.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let key_array: [u8; CONVERSATION_KEY_BYTES] = key
            .value()
            .try_into()
            .map_err(|_| MessageArchiveStoreError::Corrupt("invalid conversation usage key"))?;
        if expected.get(&key_array) != Some(&decode_conversation_usage(value.value())?) {
            return Err(MessageArchiveStoreError::Corrupt(
                "archive conversation usage mismatch",
            ));
        }
    }
    Ok(())
}

fn audit_read_cursors(
    read: &redb::ReadTransaction,
    records: &redb::ReadOnlyTable<&[u8], &[u8]>,
) -> Result<(), MessageArchiveStoreError> {
    let cursors = read
        .open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)
        .map_err(StoreError::from)?;
    for row in cursors.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let (account_id, peer_account_id) = decode_conversation_key(key.value())?;
        let archive_seq = value.value();
        if archive_seq == 0 {
            return Err(MessageArchiveStoreError::Corrupt(
                "archive read cursor is zero",
            ));
        }
        let key = record_key(account_id, archive_seq);
        let record = records
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(MessageArchiveStoreError::Corrupt(
                "archive read cursor record is missing",
            ))?;
        let message = decode_record(account_id, archive_seq, record.value())?;
        if message.peer_account_id != peer_account_id
            || message.direction != LocalMessageDirection::Incoming
        {
            return Err(MessageArchiveStoreError::Corrupt(
                "archive read cursor does not select an incoming message",
            ));
        }
    }
    Ok(())
}

fn map_audit_error(error: MessageArchiveStoreError) -> StoreError {
    match error {
        MessageArchiveStoreError::Store(error) => error,
        _ => StoreError::Corrupt("message archive audit failed"),
    }
}
