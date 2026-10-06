//! The deferred archive audit (R-STORE-3): every table derived from the records must match
//! them. It runs after open, never fails it, and a failure triggers the rebuild in
//! `super::rebuild`.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::ids::{AccountId, DeliveryId};
use hub_crypto::LocalMessageDirection;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{StoreError, schema};

use super::{
    attachments::{decode_audience_row, is_backfill_key, load_backfill, reverse_row_audience_key},
    codec::{decode_conversation_usage, decode_history_cursor, decode_record},
    history::{LogSubject, load_log_meta},
    keys::{
        CONVERSATION_INDEX_KEY_BYTES, CONVERSATION_KEY_BYTES, DELIVERY_INDEX_KEY_BYTES,
        HISTORY_CURSOR_KEY_BYTES, TIMELINE_KEY_BYTES, conversation_index_key, conversation_key,
        decode_conversation_key, decode_delivery_marker, decode_log_row_key,
        decode_log_subject_key, decode_record_key, decode_sequence, delivery_index_key,
        is_log_row_key, record_key, timeline_key,
    },
    model::{ArchivedMessageBody, ConversationUsage, MessageArchiveStoreError},
    usage::load_global_usage_in_read,
};

pub(crate) fn audit(database: &redb::Database) -> Result<(), MessageArchiveStoreError> {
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
    let mut expected_floors = BTreeMap::new();
    let mut files = BTreeMap::new();
    let mut newest_admission = 0;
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
        if message.direction == LocalMessageDirection::Outgoing {
            let floor = expected_floors.entry(conversation_key).or_insert(0);
            *floor = archive_seq.max(*floor);
        }
        if message.body == ArchivedMessageBody::Attachments {
            files.insert(
                delivery_index_key(account_id, message.delivery_id),
                (message.peer_account_id, message.direction),
            );
        }
        newest_admission = message.admitted_at_ms.max(newest_admission);
    }
    if global.records != total_records || global.bytes != total_bytes {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive global usage does not match records",
        ));
    }
    if global.next_seq == 0 || newest_admission > global.last_admitted_at_ms {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive allocator metadata is invalid",
        ));
    }
    audit_own_floors(&read, &expected_floors)?;
    audit_attachments(&read, &files)?;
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

fn audit_own_floors(
    read: &redb::ReadTransaction,
    expected: &BTreeMap<[u8; CONVERSATION_KEY_BYTES], u64>,
) -> Result<(), MessageArchiveStoreError> {
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_OWN_FLOORS)
        .map_err(StoreError::from)?;
    if table.len().map_err(StoreError::from)? != expected.len() as u64 {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive own floor count mismatch",
        ));
    }
    for row in table.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let key_array: [u8; CONVERSATION_KEY_BYTES] = key
            .value()
            .try_into()
            .map_err(|_| MessageArchiveStoreError::Corrupt("invalid own floor key"))?;
        if expected.get(&key_array) != Some(&value.value()) {
            return Err(MessageArchiveStoreError::Corrupt(
                "archive own floor mismatch",
            ));
        }
    }
    Ok(())
}

/// Every audience row names a DM with files the archive holds, with that DM's peer and
/// direction, and has its reverse row; every reverse row has its audience row. Whether every
/// such DM has its rows is not checked: the DMs a backfill has not opened yet have none.
fn audit_attachments(
    read: &redb::ReadTransaction,
    files: &BTreeMap<[u8; DELIVERY_INDEX_KEY_BYTES], (AccountId, LocalMessageDirection)>,
) -> Result<(), MessageArchiveStoreError> {
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)
        .map_err(StoreError::from)?;
    load_backfill(&table)?;
    let mut audience = BTreeSet::new();
    let mut reverse = BTreeSet::new();
    for row in table.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        if is_backfill_key(key.value()) {
            continue;
        }
        if let Some(mirrored) = reverse_row_audience_key(key.value())? {
            reverse.insert(mirrored);
            continue;
        }
        let row_value = decode_audience_row(key.value(), value.value())?.ok_or(
            MessageArchiveStoreError::Corrupt("archive file audience key is invalid"),
        )?;
        let file = files.get(&delivery_index_key(
            row_value.account_id,
            row_value.audience.delivery_id,
        ));
        if file
            != Some(&(
                row_value.audience.peer_account_id,
                row_value.audience.direction,
            ))
        {
            return Err(MessageArchiveStoreError::Corrupt(
                "archive file audience names no archived DM with files",
            ));
        }
        audience.insert(key.value().to_vec());
    }
    if audience != reverse {
        return Err(MessageArchiveStoreError::Corrupt(
            "archive file audience rows and their reverse rows differ",
        ));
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
