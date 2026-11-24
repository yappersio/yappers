//! The deferred archive audit (R-STORE-3): every table derived from the records must match
//! them. It runs after open, never fails it, and a failure triggers `super::repair`.
//!
//! The audit streams (R-STORE-7): it walks the conversation index one conversation at a time
//! and checks each message against its record and derived rows by point reads, holding one
//! conversation's counters at a time. Every derived table then must hold exactly as many rows as
//! the walk found, which with the point checks proves both directions.

use hub_crypto::LocalMessageDirection;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{StoreError, schema};

use super::{
    attachments::{
        audience_row_reverse_key, decode_audience_row, is_backfill_key, load_backfill,
        reverse_row_audience_key,
    },
    changes::{decode_change_key, decode_edit, decode_tombstone, pending_row_is_paired},
    codec::{decode_conversation_usage, decode_history_cursor, decode_record},
    history::{LogSubject, load_log_meta},
    keys::{
        CONVERSATION_KEY_BYTES, HISTORY_CURSOR_KEY_BYTES, conversation_key,
        decode_conversation_index_key, decode_conversation_key, decode_delivery_marker,
        decode_log_row_key, decode_log_subject_key, decode_sequence, delivery_index_key,
        is_log_row_key, log_row_key, log_subject_key, record_key, timeline_key,
    },
    model::{ArchivedMessageBody, ConversationUsage, MessageArchiveStoreError},
    usage::load_global_usage_in_read,
};

#[cfg(test)]
thread_local! {
    static PEAK_HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The most per-message or per-conversation entries any audit on this thread held at once.
#[cfg(test)]
pub(super) fn peak_held_entries() -> usize {
    PEAK_HELD.with(std::cell::Cell::get)
}

fn note_held(_entries: usize) {
    #[cfg(test)]
    PEAK_HELD.with(|peak| peak.set(peak.get().max(_entries)));
}

fn corrupt(reason: &'static str) -> MessageArchiveStoreError {
    MessageArchiveStoreError::Corrupt(reason)
}

/// One conversation's counters while the walk is inside it.
struct Conversation {
    key: [u8; CONVERSATION_KEY_BYTES],
    usage: ConversationUsage,
    floor: Option<u64>,
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), MessageArchiveStoreError> {
    #[cfg(test)]
    if FAIL_AUDIT.with(std::cell::Cell::get) {
        return Err(corrupt("injected archive audit failure"));
    }
    let read = database.begin_read()?;
    let global = load_global_usage_in_read(&read)?;
    let open = |table| read.open_table(table).map_err(StoreError::from);
    let records = open(schema::MESSAGE_ARCHIVE_RECORDS)?;
    let index = open(schema::MESSAGE_ARCHIVE_CONVERSATIONS)?;
    let deliveries = open(schema::MESSAGE_ARCHIVE_DELIVERIES)?;
    let timeline = open(schema::MESSAGE_ARCHIVE_TIMELINE)?;
    let usage = open(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)?;
    let log = open(schema::MESSAGE_ARCHIVE_LOG)?;
    let floors = read.open_table(schema::MESSAGE_ARCHIVE_OWN_FLOORS)?;
    let meta = load_log_meta(&open(schema::MESSAGE_ARCHIVE_LOG_META)?)?;

    let mut messages = 0_u64;
    let mut bytes = 0_u64;
    let mut newest_admission = 0;
    let mut conversations = 0_u64;
    let mut with_floor = 0_u64;
    let mut current: Option<Conversation> = None;
    let mut finish = |done: Conversation| -> Result<(), MessageArchiveStoreError> {
        let stored = usage
            .get(done.key.as_slice())?
            .map(|value| decode_conversation_usage(value.value()))
            .transpose()?;
        // The declared-file byte counter follows the file index, which has its own repair; the
        // archive audit judges the record counters it can rebuild alone.
        if stored.is_none_or(|stored| {
            stored.records != done.usage.records
                || stored.bytes != done.usage.bytes
                || stored.incoming_records != done.usage.incoming_records
                || stored.incoming_bytes != done.usage.incoming_bytes
        }) {
            return Err(corrupt("archive conversation usage mismatch"));
        }
        let floor = floors.get(done.key.as_slice())?.map(|value| value.value());
        if floor != done.floor {
            return Err(corrupt("archive own floor mismatch"));
        }
        conversations += 1;
        with_floor += u64::from(done.floor.is_some());
        Ok(())
    };
    for row in index.iter()? {
        let (key, value) = row?;
        let (account_id, peer_account_id, archive_seq) =
            decode_conversation_index_key(key.value())?;
        let delivery_id = decode_delivery_marker(value.value())?;
        if archive_seq >= global.next_seq {
            return Err(corrupt("archive sequence allocator is inconsistent"));
        }
        let record = records
            .get(record_key(account_id, archive_seq).as_slice())?
            .ok_or(corrupt("conversation index record is missing"))?;
        let message = decode_record(account_id, archive_seq, record.value())?;
        let encoded_bytes = record.value().len() as u64;
        if message.peer_account_id != peer_account_id || message.delivery_id != delivery_id {
            return Err(corrupt("archive conversation index mismatch"));
        }
        let indexed = deliveries
            .get(delivery_index_key(account_id, delivery_id).as_slice())?
            .map(|value| decode_sequence(value.value()))
            .transpose()?;
        if indexed != Some(archive_seq) {
            return Err(corrupt("archive delivery index mismatch"));
        }
        let placed = timeline
            .get(
                timeline_key(
                    account_id,
                    peer_account_id,
                    message.created_at_ms,
                    archive_seq,
                )
                .as_slice(),
            )?
            .map(|value| decode_delivery_marker(value.value()))
            .transpose()?;
        if placed != Some(delivery_id) {
            return Err(corrupt("archive timeline mismatch"));
        }
        let subject = LogSubject::Message {
            account_id,
            peer_account_id,
            delivery_id,
        }
        .encode();
        let history_seq = log
            .get(log_subject_key(&subject).as_slice())?
            .map(|value| decode_sequence(value.value()))
            .transpose()?
            .ok_or(corrupt("history log has no row for an archived DM"))?;
        let logged = log
            .get(log_row_key(history_seq).as_slice())?
            .is_some_and(|value| value.value() == subject.as_slice());
        if !logged || history_seq >= meta.next_seq {
            return Err(corrupt("history log row does not match its subject"));
        }
        let conversation = conversation_key(account_id, peer_account_id);
        if current
            .as_ref()
            .is_none_or(|walking| walking.key != conversation)
        {
            if let Some(done) = current.take() {
                finish(done)?;
            }
            current = Some(Conversation {
                key: conversation,
                usage: ConversationUsage::default(),
                floor: None,
            });
        }
        note_held(usize::from(current.is_some()));
        let walking = current
            .as_mut()
            .ok_or(corrupt("archive audit lost its conversation"))?;
        walking.usage.add(encoded_bytes)?;
        if message.direction == LocalMessageDirection::Incoming {
            walking.usage.incoming_records = walking
                .usage
                .incoming_records
                .checked_add(1)
                .ok_or(corrupt("archive conversation usage overflow"))?;
            walking.usage.incoming_bytes = walking
                .usage
                .incoming_bytes
                .checked_add(encoded_bytes)
                .ok_or(corrupt("archive conversation usage overflow"))?;
        }
        if message.direction == LocalMessageDirection::Outgoing {
            walking.floor = Some(archive_seq);
        }
        messages += 1;
        bytes = bytes
            .checked_add(encoded_bytes)
            .ok_or(corrupt("archive byte count overflow"))?;
        newest_admission = message.admitted_at_ms.max(newest_admission);
    }
    if let Some(done) = current.take() {
        finish(done)?;
    }
    let count = |table: &redb::ReadOnlyTable<&[u8], &[u8]>| table.len().map_err(StoreError::from);
    if count(&records)? != messages
        || count(&deliveries)? != messages
        || count(&timeline)? != messages
    {
        return Err(corrupt("archive derived row count mismatch"));
    }
    if count(&usage)? != conversations || floors.len()? != with_floor {
        return Err(corrupt("archive conversation row count mismatch"));
    }
    if global.records != messages || global.bytes != bytes {
        return Err(corrupt("archive global usage does not match records"));
    }
    if global.next_seq == 0 || newest_admission > global.last_admitted_at_ms {
        return Err(corrupt("archive allocator metadata is invalid"));
    }
    let changes = audit_changes(&read, &records, &deliveries, &log, meta.next_seq)?;
    let sibling_subjects = audit_sibling_subjects(&read, &deliveries, &log, meta.next_seq)?;
    let reactions = read.open_table(schema::MESSAGE_ARCHIVE_REACTIONS)?;
    for row in reactions.iter()? {
        let (key, value) = row?;
        super::reactions::structural_subject(key.value(), value.value())?;
        audit_subject(
            &log,
            super::reactions::log_subject(key.value())?,
            meta.next_seq,
        )?;
    }
    let poll_subjects = super::polls::audit_polls(&read).map_err(|error| match error {
        MessageArchiveStoreError::InvalidRecord => corrupt("poll row is not valid target evidence"),
        error => error,
    })?;
    let pins = read.open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?;
    for row in pins.iter()? {
        let (key, value) = row?;
        let (account_id, peer_account_id, target) = super::pins::decode_key(key.value())?;
        super::pins::decode(key.value(), value.value())?;
        audit_subject(
            &log,
            LogSubject::Pin {
                account_id,
                peer_account_id,
                target,
            },
            meta.next_seq,
        )?;
    }
    let standalone_subjects = audit_standalone_subjects(&log, meta.next_seq)?;
    audit_log_counts(
        &log,
        messages
            + changes
            + sibling_subjects
            + reactions.len()?
            + pins.len()?
            + standalone_subjects
            + poll_subjects,
        meta.next_seq,
    )?;
    audit_attachments(&read)?;
    audit_history_cursors(&read)?;
    audit_read_cursors(&read, &records)?;
    super::copied_tombstones::audit_index(&read)?;
    super::reactions::audit_reactions(&read)?;
    Ok(())
}

#[cfg(test)]
thread_local! {
    static FAIL_AUDIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes every audit on this thread fail, as a failure no repair fixes would.
#[cfg(test)]
pub(super) fn fail_audits(fail: bool) {
    FAIL_AUDIT.with(|cell| cell.set(fail));
}

/// Every edit overlay belongs to an archived DM, written as that DM by its author, and every
/// tombstone to a delivery the archive does not hold, each with its history log row; every
/// pending row decodes and has its twin in the other key space (P-MULTI-DEVICE-DM, D4). Returns
/// how many log rows the overlays and tombstones hold.
fn audit_changes(
    read: &redb::ReadTransaction,
    records: &redb::ReadOnlyTable<&[u8], &[u8]>,
    deliveries: &redb::ReadOnlyTable<&[u8], &[u8]>,
    log: &redb::ReadOnlyTable<&[u8], &[u8]>,
    next_seq: u64,
) -> Result<u64, MessageArchiveStoreError> {
    let mut subjects = 0_u64;
    let edits = read.open_table(schema::MESSAGE_ARCHIVE_EDITS)?;
    for row in edits.iter()? {
        let (key, value) = row?;
        let (account_id, target) = decode_change_key(key.value())?;
        let edit = decode_edit(account_id, target, value.value())?;
        let archive_seq = deliveries
            .get(key.value())?
            .map(|value| decode_sequence(value.value()))
            .transpose()?
            .ok_or(corrupt("edit overlay names no archived DM"))?;
        let record = records
            .get(record_key(account_id, archive_seq).as_slice())?
            .ok_or(corrupt("delivery index record is missing"))?;
        let message = decode_record(account_id, archive_seq, record.value())?;
        if message.peer_account_id != edit.peer_account_id()
            || message.direction != edit.direction()
        {
            return Err(corrupt("edit overlay does not match its DM"));
        }
        audit_subject(
            log,
            LogSubject::Edit {
                account_id,
                peer_account_id: edit.peer_account_id(),
                target,
            },
            next_seq,
        )?;
        subjects += 1;
    }
    let tombstones = read.open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?;
    for row in tombstones.iter()? {
        let (key, value) = row?;
        let (account_id, target) = decode_change_key(key.value())?;
        let tombstone = decode_tombstone(value.value())?;
        if tombstone.author_account_id != account_id
            && tombstone.author_account_id != tombstone.peer_account_id
        {
            return Err(corrupt(
                "a tombstone names an author outside its conversation",
            ));
        }
        if deliveries.get(key.value())?.is_some() {
            return Err(corrupt("a tombstone names an archived DM"));
        }
        audit_subject(
            log,
            LogSubject::Delete {
                account_id,
                peer_account_id: tombstone.peer_account_id,
                target,
            },
            next_seq,
        )?;
        subjects += 1;
    }
    let pending = read.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    for row in pending.iter()? {
        let (key, value) = row?;
        if !pending_row_is_paired(&pending, key.value(), value.value())? {
            return Err(corrupt("pending archive change row is invalid"));
        }
    }
    Ok(subjects)
}

/// `subject` has its history log row under the allocator.
fn audit_sibling_subjects(
    read: &redb::ReadTransaction,
    deliveries: &redb::ReadOnlyTable<&[u8], &[u8]>,
    log: &redb::ReadOnlyTable<&[u8], &[u8]>,
    next_seq: u64,
) -> Result<u64, MessageArchiveStoreError> {
    let mut subjects = 0;
    for row in read
        .open_table(schema::MESSAGE_ARCHIVE_READ_THROUGH_MS)?
        .iter()?
    {
        let (key, value) = row?;
        let (account_id, peer_account_id) = decode_conversation_key(key.value())?;
        if account_id == peer_account_id || value.value() == 0 {
            return Err(corrupt("invalid sibling conversation watermark"));
        }
        let subject = LogSubject::Read {
            account_id,
            peer_account_id,
        };
        audit_subject(log, subject, next_seq)?;
        subjects += 1;
    }
    let legacy = read.open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?;
    let copied = read.open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)?;
    for row in copied.iter()? {
        let (key, value) = row?;
        let (account_id, target) = decode_change_key(key.value())?;
        let tombstone = super::sibling_changes::decode_copied_tombstone(value.value())?;
        if account_id == tombstone.peer_account_id
            || deliveries.get(key.value())?.is_some()
            || legacy.get(key.value())?.is_some()
        {
            return Err(corrupt(
                "copied tombstone conflicts with its conversation or held target",
            ));
        }
        audit_subject(
            log,
            LogSubject::Delete {
                account_id,
                peer_account_id: tombstone.peer_account_id,
                target,
            },
            next_seq,
        )?;
        subjects += 1;
    }
    Ok(subjects)
}

/// `subject` has its history log row under the allocator.
pub(super) fn audit_subject(
    log: &redb::ReadOnlyTable<&[u8], &[u8]>,
    subject: LogSubject,
    next_seq: u64,
) -> Result<(), MessageArchiveStoreError> {
    let expected = subject.encode();
    let history_seq = log
        .get(log_subject_key(&subject.key_bytes()).as_slice())?
        .map(|value| decode_sequence(value.value()))
        .transpose()?
        .ok_or(corrupt("history log has no row for an archive change"))?;
    let logged = log
        .get(log_row_key(history_seq).as_slice())?
        .is_some_and(|value| value.value() == expected.as_slice());
    if !logged || history_seq >= next_seq {
        return Err(corrupt("history log row does not match its subject"));
    }
    Ok(())
}

/// Every share-decision and Space reads log row has its subject index row: neither is backed by
/// an archive record.
fn audit_standalone_subjects(
    log: &redb::ReadOnlyTable<&[u8], &[u8]>,
    next_seq: u64,
) -> Result<u64, MessageArchiveStoreError> {
    let mut subjects = 0_u64;
    for row in log.iter()? {
        let (key, value) = row?;
        if !is_log_row_key(key.value()) {
            continue;
        }
        let subject = LogSubject::decode(value.value())?;
        if matches!(
            subject,
            LogSubject::ShareDecision { .. } | LogSubject::SpaceReads { .. }
        ) {
            audit_subject(log, subject, next_seq)?;
            subjects += 1;
        }
    }
    Ok(subjects)
}

/// One row and one subject index row per archived DM, edit overlay and tombstone, every row
/// under the allocator; the point checks tie each to its row.
fn audit_log_counts(
    log: &redb::ReadOnlyTable<&[u8], &[u8]>,
    subjects_expected: u64,
    next_seq: u64,
) -> Result<(), MessageArchiveStoreError> {
    let mut rows = 0_u64;
    let mut subjects = 0_u64;
    for row in log.iter()? {
        let (key, value) = row?;
        if is_log_row_key(key.value()) {
            if decode_log_row_key(key.value())? >= next_seq {
                return Err(corrupt("history log row is past its allocator"));
            }
            LogSubject::decode(value.value())?;
            rows += 1;
        } else {
            LogSubject::validate_index_key(decode_log_subject_key(key.value())?)?;
            decode_sequence(value.value())?;
            subjects += 1;
        }
    }
    if rows != subjects_expected || subjects != subjects_expected {
        return Err(corrupt("history log does not match the archive"));
    }
    Ok(())
}

/// Every audience row names a DM with files the archive holds, with that DM's peer and
/// direction, and has its reverse row; every reverse row has its audience row. Whether every
/// such DM has its rows is not checked: the DMs a backfill has not opened yet have none.
fn audit_attachments(read: &redb::ReadTransaction) -> Result<(), MessageArchiveStoreError> {
    let table = read.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?;
    let deliveries = read.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?;
    let records = read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
    load_backfill(&table)?;
    let present =
        |key: &[u8]| -> Result<bool, MessageArchiveStoreError> { Ok(table.get(key)?.is_some()) };
    for row in table.iter()? {
        let (key, value) = row?;
        if is_backfill_key(key.value()) {
            continue;
        }
        if let Some(mirrored) = reverse_row_audience_key(key.value())? {
            if !present(&mirrored)? {
                return Err(corrupt(
                    "archive file audience reverse row has no audience row",
                ));
            }
            continue;
        }
        let row_value = decode_audience_row(key.value(), value.value())?
            .ok_or(corrupt("archive file audience key is invalid"))?;
        let mirrored = audience_row_reverse_key(key.value())
            .ok_or(corrupt("archive file audience key is invalid"))?;
        if !present(&mirrored)? {
            return Err(corrupt("archive file audience row has no reverse row"));
        }
        let account_id = row_value.account_id;
        let sequence = deliveries
            .get(delivery_index_key(account_id, row_value.audience.delivery_id).as_slice())?
            .map(|value| decode_sequence(value.value()))
            .transpose()?
            .ok_or(corrupt(
                "archive file audience names no archived DM with files",
            ))?;
        let record = records
            .get(record_key(account_id, sequence).as_slice())?
            .ok_or(corrupt("delivery index record is missing"))?;
        let message = decode_record(account_id, sequence, record.value())?;
        if message.body != ArchivedMessageBody::Attachments
            || message.peer_account_id != row_value.audience.peer_account_id
            || message.direction != row_value.audience.direction
        {
            return Err(corrupt(
                "archive file audience names no archived DM with files",
            ));
        }
    }
    Ok(())
}

fn audit_history_cursors(read: &redb::ReadTransaction) -> Result<(), MessageArchiveStoreError> {
    let cursors = read.open_table(schema::MESSAGE_ARCHIVE_CURSORS)?;
    for row in cursors.iter()? {
        let (key, value) = row?;
        if key.value().len() != HISTORY_CURSOR_KEY_BYTES {
            return Err(corrupt("invalid history cursor key"));
        }
        decode_history_cursor(value.value())?;
    }
    Ok(())
}

fn audit_read_cursors(
    read: &redb::ReadTransaction,
    records: &redb::ReadOnlyTable<&[u8], &[u8]>,
) -> Result<(), MessageArchiveStoreError> {
    let cursors = read.open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)?;
    for row in cursors.iter()? {
        let (key, value) = row?;
        let (account_id, peer_account_id) = decode_conversation_key(key.value())?;
        let archive_seq = value.value();
        if archive_seq == 0 {
            return Err(corrupt("archive read cursor is zero"));
        }
        let key = record_key(account_id, archive_seq);
        let record = records
            .get(key.as_slice())?
            .ok_or(corrupt("archive read cursor record is missing"))?;
        let message = decode_record(account_id, archive_seq, record.value())?;
        if message.peer_account_id != peer_account_id
            || message.direction != LocalMessageDirection::Incoming
        {
            return Err(corrupt(
                "archive read cursor does not select an incoming message",
            ));
        }
    }
    Ok(())
}
