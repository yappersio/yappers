//! The repair of the deferred archive audit (R-STORE-3, R-STORE-7).
//!
//! The records are the archive's authority; every other archive table derives from them. The
//! repair keeps the rows that do not decode aside in the quarantine table (never dropping one),
//! drops every derived row that names nothing, writes the derived rows the records lack, and
//! recounts. It runs in bounded batches, each its own write transaction, with its progress kept
//! in a row beside the usage counters, so the writer is released between batches and a repair a
//! restart interrupted resumes. The history log keeps its id unless its own metadata is
//! unreadable, so siblings do not read it again. A repair that ran to its end for a failure is
//! not repeated for that same failure: the archive is reported Degraded instead.

use std::ops::Bound;

use hub_core::ids::{AccountId, DeliveryId};
use hub_crypto::{LocalMessageDirection, OsEntropy};
use redb::ReadableTable;

use crate::{Store, StoreError, StoreTableState, schema};

use super::{
    attachments::{
        audience_row_reverse_key, decode_audience_row, is_backfill_key, load_backfill,
        persist_backfill_in_write, reverse_row_audience_key,
    },
    changes::{Tombstone, decode_change_key, decode_edit, decode_tombstone, pending_row_is_paired},
    codec::{decode_global_usage, decode_history_cursor, decode_record, encode_conversation_usage},
    history::{
        LogSubject, append_log_in_write, initialize_log_in_write, load_log_meta, persist_log_meta,
    },
    keys::{
        ACCOUNT_BYTES, CONVERSATION_KEY_BYTES, HISTORY_CURSOR_KEY_BYTES, conversation_index_key,
        conversation_key, decode_conversation_index_key, decode_conversation_key,
        decode_delivery_marker, decode_log_row_key, decode_log_subject_key, decode_record_key,
        decode_sequence, decode_timeline_key, delivery_index_key, log_row_key, log_subject_key,
        record_key, timeline_key,
    },
    model::{
        ArchivedEdit, ArchivedMessage, ArchivedMessageBody, AttachmentIndexBackfill,
        ConversationUsage, GlobalUsage, MessageArchiveStoreError,
    },
    usage::{GLOBAL_USAGE_KEY, persist_global_usage},
};

/// The repair's progress row, in the usage table beside the global counters.
pub(super) const REPAIR_KEY: &[u8] = b"repair";
const REPAIR_BATCH: usize = 512;
const REPAIR_STATE_VERSION: u8 = 1;

#[cfg(test)]
thread_local! {
    static BATCH_OVERRIDE: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    #[expect(clippy::type_complexity, reason = "The thread-local fixture hook mutates the store between bounded repair batches.")]
    static BETWEEN_BATCHES: std::cell::RefCell<Option<Box<dyn FnMut(&Store)>>> =
        const { std::cell::RefCell::new(None) };
}

/// Makes the repairs on this thread run batches of `rows` and call `between` after each one.
#[cfg(test)]
pub(super) fn set_test_batches(rows: usize, between: Box<dyn FnMut(&Store)>) {
    BATCH_OVERRIDE.with(|batch| batch.set(Some(rows)));
    BETWEEN_BATCHES.with(|hook| *hook.borrow_mut() = Some(between));
}

fn batch_rows() -> usize {
    #[cfg(test)]
    if let Some(rows) = BATCH_OVERRIDE.with(std::cell::Cell::get) {
        return rows;
    }
    REPAIR_BATCH
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Quarantine,
    PruneConversations,
    PruneDeliveries,
    PruneTimeline,
    PruneReadCursors,
    PruneHistoryCursors,
    PruneAttachments,
    Fill,
    PruneUsage,
    PruneFloors,
    Count,
    Global,
    LogRows,
    LogSubjects,
    LogFill,
    PruneEdits,
    PruneTombstones,
    PrunePending,
    Done,
    SiblingCopiedDeletes,
    SiblingReads,
    PruneCopiedTombstones,
    PruneReactions,
    ReactionLogFill,
    PrunePollDefinitions,
    PrunePollVotes,
    PrunePollEnds,
    PrunePollTallies,
    PollTallies,
    PollLogFill,
}

impl Phase {
    const ALL: [Self; 30] = [
        Self::Quarantine,
        Self::PruneConversations,
        Self::PruneDeliveries,
        Self::PruneTimeline,
        Self::PruneReadCursors,
        Self::PruneHistoryCursors,
        Self::PruneAttachments,
        Self::Fill,
        Self::PruneUsage,
        Self::PruneFloors,
        Self::Count,
        Self::Global,
        Self::LogRows,
        Self::LogSubjects,
        Self::LogFill,
        Self::PruneEdits,
        Self::PruneTombstones,
        Self::PrunePending,
        Self::Done,
        Self::SiblingCopiedDeletes,
        Self::SiblingReads,
        Self::PruneCopiedTombstones,
        Self::PruneReactions,
        Self::ReactionLogFill,
        Self::PrunePollDefinitions,
        Self::PrunePollVotes,
        Self::PrunePollEnds,
        Self::PrunePollTallies,
        Self::PollTallies,
        Self::PollLogFill,
    ];

    fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|phase| *phase == self)
            .map_or(0, |index| index as u8 + 1)
    }

    fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code).checked_sub(1)?).copied()
    }

    fn next(self) -> Self {
        match self {
            Self::PrunePending => Self::SiblingCopiedDeletes,
            Self::SiblingReads => Self::PruneCopiedTombstones,
            Self::PruneCopiedTombstones => Self::PruneReactions,
            Self::PruneReactions => Self::ReactionLogFill,
            Self::ReactionLogFill => Self::PrunePollDefinitions,
            Self::PrunePollDefinitions => Self::PrunePollVotes,
            Self::PrunePollVotes => Self::PrunePollEnds,
            Self::PrunePollEnds => Self::PrunePollTallies,
            Self::PrunePollTallies => Self::PollTallies,
            Self::PollTallies => Self::PollLogFill,
            Self::PollLogFill => Self::Done,
            Self::Done => Self::Done,
            _ => Self::from_code(self.code() + 1).unwrap_or(Self::Done),
        }
    }
}

/// How far a repair went, and for which audit failure.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RepairState {
    failure: [u8; 32],
    phase: Phase,
    /// The last key the phase handled, `None` at its start.
    cursor: Option<Vec<u8>>,
    quarantined: u64,
    /// The file audience lost rows the records cannot give back: hub-app backfills it again.
    reindex_files: bool,
}

impl RepairState {
    fn encode(&self) -> Vec<u8> {
        let mut encoded = vec![REPAIR_STATE_VERSION];
        encoded.extend_from_slice(&self.failure);
        encoded.push(self.phase.code());
        encoded.extend_from_slice(&self.quarantined.to_be_bytes());
        encoded.push(u8::from(self.reindex_files));
        if let Some(cursor) = &self.cursor {
            encoded.extend_from_slice(cursor);
        }
        encoded
    }

    /// `None` for a row this build cannot read, which a new repair replaces.
    fn decode(encoded: &[u8]) -> Option<Self> {
        let (&version, rest) = encoded.split_first()?;
        if version != REPAIR_STATE_VERSION || rest.len() < 32 + 1 + 8 + 1 {
            return None;
        }
        let failure = rest[..32].try_into().ok()?;
        let phase = Phase::from_code(rest[32])?;
        let quarantined = u64::from_be_bytes(rest[33..41].try_into().ok()?);
        let reindex_files = match rest[41] {
            0 => false,
            1 => true,
            _ => return None,
        };
        let cursor = rest[42..].to_vec();
        Some(Self {
            failure,
            phase,
            cursor: (!cursor.is_empty()).then_some(cursor),
            quarantined,
            reindex_files,
        })
    }
}

fn map_error(error: MessageArchiveStoreError) -> StoreError {
    match error {
        MessageArchiveStoreError::Store(error) => error,
        _ => StoreError::Corrupt("message archive repair failed"),
    }
}

/// Repairs what the deferred archive audit finds wrong; see the module documentation.
pub(crate) fn repair(store: &Store) -> Result<(), StoreError> {
    // After one quarantine in a21-row group, structural audit may already
    // look healthy. Finish the persisted whole-group repair instead of
    // abandoning its remaining original ciphertext records on restart.
    let reaction_resume = load_state(store)
        .map_err(map_error)?
        .filter(|state| state.phase == Phase::PruneReactions);
    let mut state = if let Some(state) = reaction_resume {
        state
    } else {
        let failure = match super::audit::audit(&store.database()) {
            Ok(()) => return Ok(()),
            Err(failure) => failure.to_string(),
        };
        let failure = *blake3::hash(failure.as_bytes()).as_bytes();

        match load_state(store).map_err(map_error)? {
            Some(state) if state.phase == Phase::Done && state.failure == failure => {
                return Err(StoreError::Corrupt(
                    "an earlier repair of this archive failure did not fix it",
                ));
            }
            Some(state) if state.phase != Phase::Done => state,
            _ => RepairState {
                failure,
                phase: Phase::Quarantine,
                cursor: None,
                quarantined: 0,
                reindex_files: false,
            },
        }
    };
    while state.phase != Phase::Done {
        state = run_batch(store, state).map_err(map_error)?;
        #[cfg(test)]
        BETWEEN_BATCHES.with(|hook| {
            if let Some(hook) = hook.borrow_mut().as_mut() {
                hook(store);
            }
        });
    }
    if state.quarantined > 0 {
        store.note_table_health(
            "message_archive_records",
            StoreTableState::Degraded,
            format!(
                "kept {} unreadable archive source records aside",
                state.quarantined
            ),
        );
    }
    Ok(())
}

fn load_state(store: &Store) -> Result<Option<RepairState>, MessageArchiveStoreError> {
    let read = redb::ReadableDatabase::begin_read(&*store.database())?;
    let table = read.open_table(schema::MESSAGE_ARCHIVE_USAGE)?;
    let value = table.get(REPAIR_KEY)?;
    Ok(value.and_then(|value| RepairState::decode(value.value())))
}

/// Runs one batch of the current phase in its own write transaction and records the progress.
fn run_batch(
    store: &Store,
    mut state: RepairState,
) -> Result<RepairState, MessageArchiveStoreError> {
    let write = crate::durable_write(&store.database())?;
    if state.phase == Phase::Quarantine && state.cursor.is_none() {
        // Source-index repair invalidates its derived file ledger too. Rebuild is paged and
        // uncertified cleanup refuses releases until both archive/outbox passes complete.
        write.delete_table(schema::DM_FILE_REFERENCES)?;
        write.open_table(schema::DM_FILE_REFERENCES)?;
    }
    let cursor = state.cursor.take();
    let next = match state.phase {
        Phase::Quarantine => quarantine(&write, cursor, &mut state)?,
        Phase::PruneConversations => prune_conversations(&write, cursor)?,
        Phase::PruneDeliveries => prune_deliveries(&write, cursor)?,
        Phase::PruneTimeline => prune_timeline(&write, cursor)?,
        Phase::PruneReadCursors => prune_read_cursors(&write, cursor)?,
        Phase::PruneHistoryCursors => prune_history_cursors(&write, cursor)?,
        Phase::PruneAttachments => prune_attachments(&write, cursor, &mut state)?,
        Phase::Fill => fill(&write, cursor)?,
        Phase::PruneUsage => prune_usage(&write, cursor)?,
        Phase::PruneFloors => prune_floors(&write, cursor)?,
        Phase::Count => count(&write, cursor)?,
        Phase::Global => {
            global(&write, &state)?;
            None
        }
        Phase::LogRows => match log_rows(&write, cursor)? {
            LogStep::Next(next) => next,
            LogStep::Rekeyed => {
                state.phase = Phase::LogSubjects;
                None
            }
        },
        Phase::LogSubjects => log_subjects(&write, cursor)?,
        Phase::LogFill => log_fill(&write, cursor)?,
        Phase::PruneEdits => prune_edits(&write, cursor)?,
        Phase::PruneTombstones => prune_tombstones(&write, cursor)?,
        Phase::PrunePending => prune_pending(&write, cursor, &mut state)?,
        Phase::Done => None,
        Phase::SiblingCopiedDeletes => sibling_subjects(&write, cursor, 0)?,
        Phase::SiblingReads => sibling_subjects(&write, cursor, 1)?,
        Phase::PruneCopiedTombstones => prune_copied_tombstones(&write, cursor)?,
        Phase::PruneReactions => prune_reactions(&write, cursor, &mut state)?,
        Phase::ReactionLogFill => reaction_log_fill(&write, cursor)?,
        Phase::PrunePollDefinitions => {
            prune_poll_rows(&write, cursor, PollTable::Definitions, &mut state)?
        }
        Phase::PrunePollVotes => prune_poll_rows(&write, cursor, PollTable::Votes, &mut state)?,
        Phase::PrunePollEnds => prune_poll_rows(&write, cursor, PollTable::Ends, &mut state)?,
        Phase::PrunePollTallies => prune_poll_tallies(&write, cursor, &mut state)?,
        Phase::PollTallies => poll_tallies(&write, cursor)?,
        Phase::PollLogFill => poll_log_fill(&write, cursor)?,
    };
    match next {
        Some(cursor) => state.cursor = Some(cursor),
        None => state.phase = state.phase.next(),
    }
    write
        .open_table(schema::MESSAGE_ARCHIVE_USAGE)?
        .insert(REPAIR_KEY, state.encode().as_slice())?;
    write.commit()?;
    Ok(state)
}

/// Up to one batch of rows after `cursor`, from `start` on. The batch is copied out, so the
/// caller may change the table.
fn byte_rows(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    cursor: Option<&[u8]>,
    start: &[u8],
) -> Result<Vec<crate::OwnedRow>, MessageArchiveStoreError> {
    let lower = cursor.map_or(Bound::Included(start), Bound::Excluded);
    let mut rows = Vec::new();
    for row in table.range::<&[u8]>((lower, Bound::Unbounded))? {
        let (key, value) = row?;
        rows.push((key.value().to_vec(), value.value().to_vec()));
        if rows.len() == batch_rows() {
            break;
        }
    }
    Ok(rows)
}

fn u64_rows(
    table: &impl ReadableTable<&'static [u8], u64>,
    cursor: Option<&[u8]>,
) -> Result<Vec<(Vec<u8>, u64)>, MessageArchiveStoreError> {
    let lower = cursor.map_or(Bound::Unbounded, Bound::Excluded);
    let mut rows = Vec::new();
    for row in table.range::<&[u8]>((lower, Bound::Unbounded))? {
        let (key, value) = row?;
        rows.push((key.value().to_vec(), value.value()));
        if rows.len() == batch_rows() {
            break;
        }
    }
    Ok(rows)
}

/// Where the next batch resumes: after the last row of a full batch, `None` once the table ran
/// out.
fn resume_after<V>(rows: &[(Vec<u8>, V)]) -> Option<Vec<u8>> {
    (rows.len() == batch_rows())
        .then(|| rows.last().map(|(key, _)| key.clone()))
        .flatten()
}

fn record_at(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    archive_seq: u64,
) -> Result<Option<ArchivedMessage>, MessageArchiveStoreError> {
    let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
    let value = records.get(record_key(account_id, archive_seq).as_slice())?;
    Ok(value.and_then(|value| decode_record(account_id, archive_seq, value.value()).ok()))
}

/// The record `account_id` archived under `delivery_id`, by the delivery index.
fn record_by_delivery(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    delivery_id: DeliveryId,
) -> Result<Option<ArchivedMessage>, MessageArchiveStoreError> {
    let sequence = {
        let deliveries = write.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?;
        let value = deliveries.get(delivery_index_key(account_id, delivery_id).as_slice())?;
        value.and_then(|value| decode_sequence(value.value()).ok())
    };
    match sequence {
        Some(sequence) => Ok(record_at(write, account_id, sequence)?
            .filter(|message| message.delivery_id == delivery_id)),
        None => Ok(None),
    }
}

/// Moves record rows that do not decode, or repeat a delivery an earlier record of the account
/// holds, to the quarantine table, and points the delivery index at every record kept.
fn quarantine(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
    state: &mut RepairState,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let rows = byte_rows(
        &write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?,
        cursor.as_deref(),
        &[],
    )?;
    for (key, value) in &rows {
        let decoded = decode_record_key(key)
            .and_then(|(account_id, archive_seq)| decode_record(account_id, archive_seq, value));
        let keep = match decoded {
            Ok(message) => claim_delivery(write, &message)?,
            Err(_) => false,
        };
        if !keep {
            checked_quarantine_insert(write, key, value)?;
            write
                .open_table(schema::MESSAGE_ARCHIVE_RECORDS)?
                .remove(key.as_slice())?;
            state.quarantined += 1;
        }
    }
    Ok(resume_after(&rows))
}

/// Whether `message` keeps its delivery: the first record of the account under it does.
fn claim_delivery(
    write: &redb::WriteTransaction,
    message: &ArchivedMessage,
) -> Result<bool, MessageArchiveStoreError> {
    if let Some(holder) = record_by_delivery(write, message.account_id, message.delivery_id)? {
        if holder.archive_seq == message.archive_seq {
            return Ok(true);
        }
        if holder.archive_seq < message.archive_seq {
            return Ok(false);
        }
    }
    write
        .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?
        .insert(
            delivery_index_key(message.account_id, message.delivery_id).as_slice(),
            message.archive_seq.to_be_bytes().as_slice(),
        )?;
    Ok(true)
}

/// Removes the rows `keep` rejects from one batch of a byte table.
fn prune_bytes(
    write: &redb::WriteTransaction,
    table: redb::TableDefinition<'static, &'static [u8], &'static [u8]>,
    cursor: Option<Vec<u8>>,
    keep: impl Fn(&[u8], &[u8]) -> Result<bool, MessageArchiveStoreError>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let rows = byte_rows(&write.open_table(table)?, cursor.as_deref(), &[])?;
    for (key, value) in &rows {
        if !keep(key, value)? {
            write.open_table(table)?.remove(key.as_slice())?;
        }
    }
    Ok(resume_after(&rows))
}

fn prune_u64(
    write: &redb::WriteTransaction,
    table: redb::TableDefinition<'static, &'static [u8], u64>,
    cursor: Option<Vec<u8>>,
    keep: impl Fn(&[u8], u64) -> Result<bool, MessageArchiveStoreError>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let rows = u64_rows(&write.open_table(table)?, cursor.as_deref())?;
    for (key, value) in &rows {
        if !keep(key, *value)? {
            write.open_table(table)?.remove(key.as_slice())?;
        }
    }
    Ok(resume_after(&rows))
}

fn prune_conversations(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    prune_bytes(
        write,
        schema::MESSAGE_ARCHIVE_CONVERSATIONS,
        cursor,
        |key, value| {
            let (Ok((account_id, peer_account_id, archive_seq)), Ok(delivery_id)) = (
                decode_conversation_index_key(key),
                decode_delivery_marker(value),
            ) else {
                return Ok(false);
            };
            Ok(
                record_at(write, account_id, archive_seq)?.is_some_and(|message| {
                    message.peer_account_id == peer_account_id && message.delivery_id == delivery_id
                }),
            )
        },
    )
}

fn prune_deliveries(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    prune_bytes(
        write,
        schema::MESSAGE_ARCHIVE_DELIVERIES,
        cursor,
        |key, value| {
            let Some((account, delivery)) = key.split_at_checked(ACCOUNT_BYTES) else {
                return Ok(false);
            };
            let (Ok(account), Ok(delivery), Ok(archive_seq)) = (
                <[u8; ACCOUNT_BYTES]>::try_from(account),
                <[u8; DeliveryId::BYTE_LEN]>::try_from(delivery),
                decode_sequence(value),
            ) else {
                return Ok(false);
            };
            Ok(
                record_at(write, AccountId::from_bytes(account), archive_seq)?
                    .is_some_and(|message| message.delivery_id == DeliveryId::from_bytes(delivery)),
            )
        },
    )
}

fn prune_timeline(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    prune_bytes(
        write,
        schema::MESSAGE_ARCHIVE_TIMELINE,
        cursor,
        |key, value| {
            let (Ok((account_id, peer_account_id, created_at_ms, archive_seq)), Ok(delivery_id)) =
                (decode_timeline_key(key), decode_delivery_marker(value))
            else {
                return Ok(false);
            };
            Ok(
                record_at(write, account_id, archive_seq)?.is_some_and(|message| {
                    message.peer_account_id == peer_account_id
                        && message.delivery_id == delivery_id
                        && message.created_at_ms == created_at_ms
                }),
            )
        },
    )
}

fn prune_read_cursors(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    prune_u64(
        write,
        schema::MESSAGE_ARCHIVE_READ_CURSORS,
        cursor,
        |key, archive_seq| {
            let Ok((account_id, peer_account_id)) = decode_conversation_key(key) else {
                return Ok(false);
            };
            Ok(
                record_at(write, account_id, archive_seq)?.is_some_and(|message| {
                    message.peer_account_id == peer_account_id
                        && message.direction == LocalMessageDirection::Incoming
                }),
            )
        },
    )
}

/// A sibling cursor that does not decode is dropped: the next session pulls that sibling's log
/// again from the start, and admission is idempotent.
fn prune_history_cursors(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    prune_bytes(
        write,
        schema::MESSAGE_ARCHIVE_CURSORS,
        cursor,
        |key, value| {
            Ok(key.len() == HISTORY_CURSOR_KEY_BYTES && decode_history_cursor(value).is_ok())
        },
    )
}

/// Drops audience rows that name no archived DM with files, or whose reverse row is missing,
/// and reverse rows without their audience row. A row that names a DM wrongly or does not
/// decode means the index lost what only hub-app can give back: the files are indexed again.
fn prune_attachments(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
    state: &mut RepairState,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let rows = byte_rows(
        &write.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?,
        cursor.as_deref(),
        &[],
    )?;
    for (key, value) in &rows {
        let present = |key: &[u8]| -> Result<bool, MessageArchiveStoreError> {
            Ok(write
                .open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?
                .get(key)?
                .is_some())
        };
        let keep = if is_backfill_key(key) {
            let valid =
                load_backfill(&write.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?).is_ok();
            state.reindex_files |= !valid;
            valid
        } else if let Ok(Some(mirrored)) = reverse_row_audience_key(key) {
            present(&mirrored)?
        } else {
            match decode_audience_row(key, value) {
                Ok(Some(row)) => {
                    let named =
                        record_by_delivery(write, row.account_id, row.audience.delivery_id)?;
                    let matches = named.as_ref().is_some_and(|message| {
                        message.body == ArchivedMessageBody::Attachments
                            && message.peer_account_id == row.audience.peer_account_id
                            && message.direction == row.audience.direction
                    });
                    state.reindex_files |= named.is_some() && !matches;
                    let mirrored = audience_row_reverse_key(key);
                    let paired = match &mirrored {
                        Some(mirrored) => present(mirrored)?,
                        None => false,
                    };
                    state.reindex_files |= matches && !paired;
                    matches && paired
                }
                _ => {
                    state.reindex_files = true;
                    false
                }
            }
        };
        if !keep {
            let mut table = write.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?;
            table.remove(key.as_slice())?;
            if let Some(mirrored) = audience_row_reverse_key(key) {
                table.remove(mirrored.as_slice())?;
            }
        }
    }
    Ok(resume_after(&rows))
}

/// Writes the conversation index, delivery index and timeline rows of one batch of records.
fn fill(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let rows = byte_rows(
        &write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?,
        cursor.as_deref(),
        &[],
    )?;
    for (key, value) in &rows {
        let Ok(message) = decode_record_key(key)
            .and_then(|(account_id, archive_seq)| decode_record(account_id, archive_seq, value))
        else {
            continue;
        };
        let delivery = message.delivery_id.as_bytes().as_slice();
        write
            .open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)?
            .insert(
                conversation_index_key(
                    message.account_id,
                    message.peer_account_id,
                    message.archive_seq,
                )
                .as_slice(),
                delivery,
            )?;
        write
            .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?
            .insert(
                delivery_index_key(message.account_id, message.delivery_id).as_slice(),
                message.archive_seq.to_be_bytes().as_slice(),
            )?;
        write.open_table(schema::MESSAGE_ARCHIVE_TIMELINE)?.insert(
            timeline_key(
                message.account_id,
                message.peer_account_id,
                message.created_at_ms,
                message.archive_seq,
            )
            .as_slice(),
            delivery,
        )?;
    }
    Ok(resume_after(&rows))
}

/// Whether a conversation still has an archived message.
fn conversation_exists(
    write: &redb::WriteTransaction,
    key: &[u8],
) -> Result<bool, MessageArchiveStoreError> {
    let Ok((account_id, peer_account_id)) = decode_conversation_key(key) else {
        return Ok(false);
    };
    let index = write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)?;
    let start = conversation_index_key(account_id, peer_account_id, 0);
    let end = conversation_index_key(account_id, peer_account_id, u64::MAX);
    let mut range = index.range(start.as_slice()..=end.as_slice())?;
    Ok(range.next().is_some())
}

fn prune_usage(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    prune_bytes(
        write,
        schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE,
        cursor,
        |key, _| conversation_exists(write, key),
    )
}

fn prune_floors(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    prune_u64(
        write,
        schema::MESSAGE_ARCHIVE_OWN_FLOORS,
        cursor,
        |key, _| conversation_exists(write, key),
    )
}

/// Recounts whole conversations, at least one and about a batch of messages per transaction:
/// each conversation's usage and own-message floor is written in the transaction that counted
/// it, so an admission or clear between batches never meets a half-counted conversation.
fn count(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let mut after = cursor;
    let mut counted = 0;
    loop {
        // The first index row past the conversations already counted; the cursor is the
        // highest index key of the last one.
        let next = {
            let index = write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)?;
            let lower = after.as_deref().map_or(Bound::Unbounded, Bound::Excluded);
            index
                .range::<&[u8]>((lower, Bound::Unbounded))?
                .next()
                .transpose()?
                .map(|(key, _)| key.value().to_vec())
        };
        let Some(key) = next else {
            return Ok(None);
        };
        let Ok((account_id, peer_account_id, _)) = decode_conversation_index_key(&key) else {
            after = Some(key);
            continue;
        };
        counted += count_conversation(
            write,
            account_id,
            peer_account_id,
            conversation_key(account_id, peer_account_id),
        )?;
        after = Some(conversation_index_key(account_id, peer_account_id, u64::MAX).to_vec());
        if counted >= batch_rows() {
            return Ok(after);
        }
    }
}

fn count_conversation(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account_id: AccountId,
    conversation: [u8; CONVERSATION_KEY_BYTES],
) -> Result<usize, MessageArchiveStoreError> {
    let mut usage = ConversationUsage::default();
    let mut floor = None;
    let mut rows = 0;
    {
        let index = write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)?;
        let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
        let start = conversation_index_key(account_id, peer_account_id, 0);
        let end = conversation_index_key(account_id, peer_account_id, u64::MAX);
        for row in index.range(start.as_slice()..=end.as_slice())? {
            let (key, _) = row?;
            let (_, _, archive_seq) = decode_conversation_index_key(key.value())?;
            let Some(value) = records.get(record_key(account_id, archive_seq).as_slice())? else {
                continue;
            };
            let message = decode_record(account_id, archive_seq, value.value())?;
            let encoded_bytes = value.value().len() as u64;
            usage.add(encoded_bytes)?;
            if message.direction == LocalMessageDirection::Incoming {
                usage.incoming_records = usage.incoming_records.saturating_add(1);
                usage.incoming_bytes = usage.incoming_bytes.saturating_add(encoded_bytes);
                usage.incoming_attachment_bytes = usage.incoming_attachment_bytes.saturating_add(
                    super::attachments::delivery_attachment_bytes_in_write(
                        write,
                        account_id,
                        message.delivery_id,
                    )
                    .unwrap_or(0),
                );
            }
            if message.direction == LocalMessageDirection::Outgoing {
                floor = Some(archive_seq);
            }
            rows += 1;
        }
    }
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)?;
    if usage.records == 0 {
        table.remove(conversation.as_slice())?;
    } else {
        table.insert(
            conversation.as_slice(),
            encode_conversation_usage(usage).as_slice(),
        )?;
    }
    drop(table);
    let mut floors = write.open_table(schema::MESSAGE_ARCHIVE_OWN_FLOORS)?;
    match floor {
        Some(floor) => floors.insert(conversation.as_slice(), floor)?,
        None => floors.remove(conversation.as_slice())?,
    };
    Ok(rows.max(1))
}

/// Sums the conversation counters into the global ones and moves the allocator past every
/// record; one row per conversation, one per account.
fn global(
    write: &redb::WriteTransaction,
    state: &RepairState,
) -> Result<(), MessageArchiveStoreError> {
    let previous = {
        let table = write.open_table(schema::MESSAGE_ARCHIVE_USAGE)?;
        let value = table.get(GLOBAL_USAGE_KEY)?;
        value.and_then(|value| decode_global_usage(value.value()).ok())
    };
    let mut global = previous.unwrap_or_else(GlobalUsage::zero);
    global.records = 0;
    global.bytes = 0;
    {
        let usage = write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)?;
        for row in usage.iter()? {
            let (_, value) = row?;
            let counted = super::codec::decode_conversation_usage(value.value())?;
            global.records = global
                .records
                .checked_add(counted.records)
                .ok_or(MessageArchiveStoreError::Corrupt("archive usage overflow"))?;
            global.bytes = global
                .bytes
                .checked_add(counted.bytes)
                .ok_or(MessageArchiveStoreError::Corrupt("archive usage overflow"))?;
        }
    }
    let mut newest = 0;
    {
        let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
        let mut after: Option<Vec<u8>> = None;
        // The newest record of each account: keys sort by account, then sequence.
        loop {
            let first = match &after {
                Some(after) => records
                    .range::<&[u8]>((Bound::Excluded(after.as_slice()), Bound::Unbounded))?
                    .next()
                    .transpose()?
                    .map(|(key, _)| key.value().to_vec()),
                None => records.first()?.map(|(key, _)| key.value().to_vec()),
            };
            let Some(first) = first else {
                break;
            };
            let Ok((account_id, _)) = decode_record_key(&first) else {
                break;
            };
            let last = record_key(account_id, u64::MAX);
            if let Some((key, value)) = records
                .range::<&[u8]>(first.as_slice()..=last.as_slice())?
                .next_back()
                .transpose()?
            {
                let (_, archive_seq) = decode_record_key(key.value())?;
                let message = decode_record(account_id, archive_seq, value.value())?;
                newest = newest.max(archive_seq);
                global.next_seq = global.next_seq.max(archive_seq.saturating_add(1));
                global.last_admitted_at_ms = global.last_admitted_at_ms.max(message.admitted_at_ms);
            }
            after = Some(last.to_vec());
        }
    }
    persist_global_usage(write, global)?;
    if state.reindex_files && newest > 0 {
        persist_backfill_in_write(
            write,
            Some(AttachmentIndexBackfill {
                after_seq: 0,
                through_seq: newest,
            }),
        )?;
    }
    Ok(())
}

enum LogStep {
    Next(Option<Vec<u8>>),
    /// The log metadata did not decode: a new log under a new id, filled from the records.
    Rekeyed,
}

/// Keeps one row per subject under the log's allocator and drops rows that name no archived
/// DM. Only a log whose own metadata cannot be read is begun again under a new id.
fn log_rows(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<LogStep, MessageArchiveStoreError> {
    let meta = load_log_meta(&write.open_table(schema::MESSAGE_ARCHIVE_LOG_META)?);
    let Ok(mut meta) = meta else {
        write.delete_table(schema::MESSAGE_ARCHIVE_LOG)?;
        write.delete_table(schema::MESSAGE_ARCHIVE_LOG_META)?;
        write.open_table(schema::MESSAGE_ARCHIVE_LOG)?;
        initialize_log_in_write(write, &mut OsEntropy)?;
        // The new log renumbers every subject, so no carrier intent names a row of it.
        super::carrier::drop_all_in_write(write)?;
        return Ok(LogStep::Rekeyed);
    };
    let first = log_row_key(1);
    let end = log_row_key(u64::MAX);
    let rows = {
        let log = write.open_table(schema::MESSAGE_ARCHIVE_LOG)?;
        let mut rows = byte_rows(&log, cursor.as_deref(), &first)?;
        rows.retain(|(key, _)| key.as_slice() <= end.as_slice());
        rows
    };
    let full = rows.len() == batch_rows();
    for (key, value) in &rows {
        let Ok(history_seq) = decode_log_row_key(key) else {
            remove_log_key(write, key)?;
            continue;
        };
        let Ok(subject) = LogSubject::decode(value) else {
            remove_log_key(write, key)?;
            continue;
        };
        let archived = subject_held(write, subject)?;
        let subject_bytes = subject.key_bytes();
        let subject_key = log_subject_key(&subject_bytes);
        let indexed = {
            let log = write.open_table(schema::MESSAGE_ARCHIVE_LOG)?;
            let value = log.get(subject_key.as_slice())?;
            value.and_then(|value| decode_sequence(value.value()).ok())
        };
        if !archived {
            remove_log_key(write, key)?;
            if indexed == Some(history_seq) {
                remove_log_key(write, &subject_key)?;
            }
            continue;
        }
        meta.next_seq = meta.next_seq.max(history_seq.saturating_add(1));
        match indexed {
            Some(other) if other > history_seq && row_names(write, other, &subject_bytes)? => {
                remove_log_key(write, key)?;
            }
            Some(other) if other == history_seq => {}
            _ => {
                if let Some(other) = indexed
                    && row_names(write, other, &subject_bytes)?
                {
                    remove_log_key(write, &log_row_key(other))?;
                }
                write
                    .open_table(schema::MESSAGE_ARCHIVE_LOG)?
                    .insert(subject_key.as_slice(), history_seq.to_be_bytes().as_slice())?;
            }
        }
    }
    persist_log_meta(write, meta)?;
    Ok(LogStep::Next(
        full.then(|| rows.last().map(|(key, _)| key.clone()))
            .flatten(),
    ))
}

/// Whether the archive holds what `subject` names: its DM, its edit overlay or its tombstone.
fn subject_held(
    write: &redb::WriteTransaction,
    subject: LogSubject,
) -> Result<bool, MessageArchiveStoreError> {
    Ok(match subject {
        LogSubject::Reaction {
            account_id,
            peer_account_id,
            target,
            reactor,
            index,
        } => {
            let key = super::reactions::log_subject_key(
                account_id,
                peer_account_id,
                target,
                reactor,
                index,
            );
            let table = write.open_table(schema::MESSAGE_ARCHIVE_REACTIONS)?;
            if let Some(value) = table.get(key.as_slice())? {
                if let Ok(subject) = super::reactions::structural_subject(&key, value.value()) {
                    let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
                    let deliveries = write.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?;
                    let tombstones = write.open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?;
                    super::reactions::subject_matches_target(
                        subject,
                        &records,
                        &deliveries,
                        &tombstones,
                    )?
                } else {
                    false
                }
            } else {
                false
            }
        }
        LogSubject::Message {
            account_id,
            peer_account_id,
            delivery_id,
        } => record_by_delivery(write, account_id, delivery_id)?
            .is_some_and(|message| message.peer_account_id == peer_account_id),
        LogSubject::Edit {
            account_id,
            peer_account_id,
            target,
        } => edit_kept(write, account_id, target)?
            .is_some_and(|edit| edit.peer_account_id == peer_account_id),
        LogSubject::Delete {
            account_id,
            peer_account_id,
            target,
        } => {
            tombstone_kept(write, account_id, target)?
                .is_some_and(|tombstone| tombstone.peer_account_id == peer_account_id)
                || super::sibling_changes::copied_tombstone_in_write(write, account_id, target)?
                    .is_some_and(|tombstone| tombstone.peer_account_id == peer_account_id)
        }
        LogSubject::Pin {
            account_id,
            peer_account_id,
            target,
        } => write
            .open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?
            .get(super::pins::key(account_id, peer_account_id, target).as_slice())?
            .is_some(),
        LogSubject::PollDefinition {
            account_id,
            peer_account_id,
            target,
        } => poll_held(poll_definition_kept(
            write,
            account_id,
            peer_account_id,
            target,
        ))?,
        LogSubject::PollVote {
            account_id,
            peer_account_id,
            target,
            voter,
        } => poll_held(poll_vote_kept(
            write,
            account_id,
            peer_account_id,
            target,
            voter,
        ))?,
        LogSubject::PollEnd {
            account_id,
            peer_account_id,
            target,
        } => poll_held(poll_end_kept(write, account_id, peer_account_id, target))?,
        LogSubject::Read {
            account_id,
            peer_account_id,
        } => {
            let table = schema::MESSAGE_ARCHIVE_READ_THROUGH_MS;
            write
                .open_table(table)?
                .get(conversation_key(account_id, peer_account_id).as_slice())?
                .is_some_and(|value| value.value() > 0)
        }
        // The share decision is the log row itself; its row table keeps it.
        LogSubject::ShareDecision { .. } => true,
        LogSubject::AppUpdate {
            account_id,
            instance,
            local_serial,
            ..
        } => write
            .open_table(schema::WEBXDC_UPDATES)?
            .get(crate::webxdc_state::update_key(account_id, &instance, local_serial).as_slice())?
            .is_some(),
        // The Space reads row is read from the read-marker table when served; it stands alone.
        LogSubject::SpaceReads { .. } => true,
    })
}

/// The edit overlay of `target` when it decodes and belongs to an archived DM, written as it.
fn edit_kept(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    target: DeliveryId,
) -> Result<Option<ArchivedEdit>, MessageArchiveStoreError> {
    let edit = {
        let edits = write.open_table(schema::MESSAGE_ARCHIVE_EDITS)?;
        let value = edits.get(delivery_index_key(account_id, target).as_slice())?;
        value.and_then(|value| decode_edit(account_id, target, value.value()).ok())
    };
    let Some(edit) = edit else {
        return Ok(None);
    };
    let fits = record_by_delivery(write, account_id, target)?.is_some_and(|message| {
        message.peer_account_id == edit.peer_account_id && message.direction == edit.direction
    });
    Ok(fits.then_some(edit))
}

/// The tombstone of `target` when it decodes and the archive does not hold the DM.
fn tombstone_kept(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    target: DeliveryId,
) -> Result<Option<Tombstone>, MessageArchiveStoreError> {
    let tombstone = {
        let tombstones = write.open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?;
        let value = tombstones.get(delivery_index_key(account_id, target).as_slice())?;
        value.and_then(|value| decode_tombstone(value.value()).ok())
    };
    if record_by_delivery(write, account_id, target)?.is_some() {
        return Ok(None);
    }
    Ok(tombstone)
}

/// Appends `subject`'s log row when it has none.
fn sibling_subjects(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
    kind: u8,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    if kind == 0 {
        let rows = byte_rows(
            &write.open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)?,
            cursor.as_deref(),
            &[],
        )?;
        for (key, value) in &rows {
            let (account_id, target) = decode_change_key(key)?;
            let tombstone = super::sibling_changes::decode_copied_tombstone(value)?;
            ensure_log_subject(
                write,
                LogSubject::Delete {
                    account_id,
                    peer_account_id: tombstone.peer_account_id,
                    target,
                },
            )?;
        }
        return Ok(resume_after(&rows));
    }
    let table = schema::MESSAGE_ARCHIVE_READ_THROUGH_MS;
    let rows = u64_rows(&write.open_table(table)?, cursor.as_deref())?;
    for (key, value) in &rows {
        let (account_id, peer_account_id) = decode_conversation_key(key)?;
        if *value == 0 || account_id == peer_account_id {
            return Err(MessageArchiveStoreError::Corrupt(
                "invalid sibling conversation watermark",
            ));
        }
        ensure_log_subject(
            write,
            LogSubject::Read {
                account_id,
                peer_account_id,
            },
        )?;
    }
    Ok(resume_after(&rows))
}

/// Appends `subject`'s log row when it has none.
fn ensure_log_subject(
    write: &redb::WriteTransaction,
    subject: LogSubject,
) -> Result<(), MessageArchiveStoreError> {
    let present = write
        .open_table(schema::MESSAGE_ARCHIVE_LOG)?
        .get(log_subject_key(&subject.key_bytes()).as_slice())?
        .is_some();
    if !present {
        append_log_in_write(write, subject)?;
    }
    Ok(())
}

/// Bounded copied-tombstone maintenance uses the per-conversation order/count index.
fn prune_copied_tombstones(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    super::copied_tombstones::repair_batch(write, cursor)
}
/// Drops edit overlays that do not decode or name no archived DM written as them, and gives
/// every kept overlay its log row.
fn prune_edits(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    prune_bytes(write, schema::MESSAGE_ARCHIVE_EDITS, cursor, |key, _| {
        let Ok((account_id, target)) = decode_change_key(key) else {
            return Ok(false);
        };
        let Some(edit) = edit_kept(write, account_id, target)? else {
            return Ok(false);
        };
        ensure_log_subject(
            write,
            LogSubject::Edit {
                account_id,
                peer_account_id: edit.peer_account_id,
                target,
            },
        )?;
        Ok(true)
    })
}

/// Drops tombstones that do not decode or name an archived DM, and gives every kept tombstone
/// its log row.
fn prune_tombstones(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    prune_bytes(
        write,
        schema::MESSAGE_ARCHIVE_TOMBSTONES,
        cursor,
        |key, _| {
            let Ok((account_id, target)) = decode_change_key(key) else {
                return Ok(false);
            };
            let Some(tombstone) = tombstone_kept(write, account_id, target)? else {
                return Ok(false);
            };
            ensure_log_subject(
                write,
                LogSubject::Delete {
                    account_id,
                    peer_account_id: tombstone.peer_account_id,
                    target,
                },
            )?;
            Ok(true)
        },
    )
}

/// Preserve invalid pending originals in the collision-checked quarantine.
fn prune_pending(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
    state: &mut RepairState,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    use std::ops::Bound;
    let table = write.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    let lower = cursor.as_deref().map_or(Bound::Unbounded, Bound::Excluded);
    let mut rows = Vec::new();
    for item in table.range::<&[u8]>((lower, Bound::Unbounded))? {
        let (key, value) = item?;
        if key.value().len() > REACTION_RECOVERY_KEY_BYTES
            || value.value().len() > REACTION_RECOVERY_VALUE_BYTES
        {
            return Err(MessageArchiveStoreError::Corrupt(
                "oversized pending source preserved in place; bounded repair stopped",
            ));
        }
        rows.push((key.value().to_vec(), value.value().to_vec()));
        if rows.len() == batch_rows() {
            break;
        }
    }
    let mut rejected = Vec::new();
    for (key, value) in &rows {
        if !pending_row_is_paired(&table, key, value)? {
            quarantine_pending(write, key, value)?;
            state.quarantined = state.quarantined.saturating_add(1);
            rejected.push(key.as_slice());
        }
    }
    drop(table);
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_PENDING)?;
    for key in rejected {
        table.remove(key)?;
    }
    Ok(resume_after(&rows))
}

pub(super) fn quarantine_pending(
    write: &redb::WriteTransaction,
    key: &[u8],
    value: &[u8],
) -> Result<(), MessageArchiveStoreError> {
    let mut original = vec![2];
    original.extend_from_slice(&(key.len() as u32).to_be_bytes());
    original.extend_from_slice(key);
    original.extend_from_slice(&(value.len() as u32).to_be_bytes());
    original.extend_from_slice(value);
    let mut hash = blake3::Hasher::new_derive_key("hub.message-archive-pending-quarantine.v1");
    hash.update(&original);
    let mut quarantined_key = vec![0];
    quarantined_key.extend_from_slice(hash.finalize().as_bytes());
    checked_quarantine_insert(write, &quarantined_key, &original)
}

/// Whether the log row at `history_seq` belongs to `expected_subject_key`.
fn row_names(
    write: &redb::WriteTransaction,
    history_seq: u64,
    expected_subject_key: &[u8],
) -> Result<bool, MessageArchiveStoreError> {
    let log = write.open_table(schema::MESSAGE_ARCHIVE_LOG)?;
    let value = log.get(log_row_key(history_seq).as_slice())?;
    Ok(value.is_some_and(|value| {
        LogSubject::decode(value.value())
            .is_ok_and(|subject| subject.key_bytes() == expected_subject_key)
    }))
}

fn remove_log_key(
    write: &redb::WriteTransaction,
    key: &[u8],
) -> Result<(), MessageArchiveStoreError> {
    write.open_table(schema::MESSAGE_ARCHIVE_LOG)?.remove(key)?;
    Ok(())
}

/// Drops subject index rows whose row is gone or holds another subject.
fn log_subjects(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let start = log_subject_key(&[]);
    let rows = byte_rows(
        &write.open_table(schema::MESSAGE_ARCHIVE_LOG)?,
        cursor.as_deref(),
        &start,
    )?;
    for (key, value) in &rows {
        let named = match (decode_log_subject_key(key), decode_sequence(value)) {
            (Ok(subject), Ok(history_seq)) => {
                LogSubject::validate_index_key(subject).is_ok()
                    && row_names(write, history_seq, subject)?
            }
            _ => false,
        };
        if !named {
            remove_log_key(write, key)?;
        }
    }
    Ok(resume_after(&rows))
}

/// Appends a log row for every record without one.
fn log_fill(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let rows = byte_rows(
        &write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?,
        cursor.as_deref(),
        &[],
    )?;
    for (key, value) in &rows {
        let Ok(message) = decode_record_key(key)
            .and_then(|(account_id, archive_seq)| decode_record(account_id, archive_seq, value))
        else {
            continue;
        };
        let subject = LogSubject::Message {
            account_id: message.account_id,
            peer_account_id: message.peer_account_id,
            delivery_id: message.delivery_id,
        };
        let present = write
            .open_table(schema::MESSAGE_ARCHIVE_LOG)?
            .get(log_subject_key(&subject.key_bytes()).as_slice())?
            .is_some();
        if !present {
            append_log_in_write(write, subject)?;
        }
    }
    Ok(resume_after(&rows))
}

const REACTION_RECOVERY_KEY_BYTES: usize = 1024;
const REACTION_RECOVERY_VALUE_BYTES: usize = hub_crypto::MAX_SEALED_LOCAL_MESSAGE_BYTES + 512;

#[expect(
    clippy::type_complexity,
    reason = "The persisted repair cursor resumes a table key and a distinct fixed-size reaction-group key."
)]
fn reaction_cursor(
    cursor: Option<Vec<u8>>,
) -> Result<(Option<Vec<u8>>, Option<[u8; 112]>), MessageArchiveStoreError> {
    let Some(cursor) = cursor else {
        return Ok((None, None));
    };
    let mut reader = super::codec::SliceReader::new(&cursor);
    if reader.u8()? != 1 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let length = usize::from(reader.u16()?);
    if length > REACTION_RECOVERY_KEY_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let key = reader.take(length)?.to_vec();
    let bad_group = match reader.u8()? {
        0 => None,
        1 => Some(reader.array()?),
        _ => return Err(MessageArchiveStoreError::InvalidRecord),
    };
    if reader.remaining() != 0 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok((Some(key), bad_group))
}

fn pack_reaction_cursor(key: &[u8], bad_group: Option<[u8; 112]>) -> Vec<u8> {
    let mut cursor = vec![1];
    cursor.extend_from_slice(&(key.len() as u16).to_be_bytes());
    cursor.extend_from_slice(key);
    cursor.push(u8::from(bad_group.is_some()));
    if let Some(group) = bad_group {
        cursor.extend_from_slice(&group);
    }
    cursor
}

/// Normal legacy record keys are40 bytes, but malformed source keys may be
/// any length. All quarantine writers check collisions before source removal.
/// Include the original value in the digest to retain distinct source versions.
/// Never overwrite a different original source already held at this key.
/// A collision aborts the caller's uncommitted repair batch; the existing
/// quarantine value and the conflicting active source both remain intact.
fn checked_quarantine_insert(
    write: &redb::WriteTransaction,
    key: &[u8],
    value: &[u8],
) -> Result<(), MessageArchiveStoreError> {
    let mut quarantine = write.open_table(schema::MESSAGE_ARCHIVE_QUARANTINE)?;
    if let Some(existing) = quarantine.get(key)? {
        if existing.value() != value {
            return Err(MessageArchiveStoreError::Corrupt(
                "quarantine key conflict; both original sources preserved",
            ));
        }
        return Ok(());
    }
    quarantine.insert(key, value)?;
    Ok(())
}

fn quarantine_reaction(
    write: &redb::WriteTransaction,
    key: &[u8],
    value: &[u8],
) -> Result<(), MessageArchiveStoreError> {
    let mut original = vec![1];
    original.extend_from_slice(&(key.len() as u32).to_be_bytes());
    original.extend_from_slice(key);
    original.extend_from_slice(&(value.len() as u32).to_be_bytes());
    original.extend_from_slice(value);
    let mut hash = blake3::Hasher::new_derive_key("hub.message-archive-reaction-quarantine.v1");
    hash.update(&original);
    let mut quarantined_key = vec![0];
    quarantined_key.extend_from_slice(hash.finalize().as_bytes());
    checked_quarantine_insert(write, &quarantined_key, &original)
}

fn prune_reactions(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
    state: &mut RepairState,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    use super::reactions::{MAX_REACTION_GROUP, structural_subject, subject_matches_target};
    let (last, mut bad_group) = reaction_cursor(cursor)?;
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_REACTIONS)?;
    let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
    let deliveries = write.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?;
    let tombstones = write.open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?;
    let lower = last
        .as_deref()
        .map_or(Bound::Included(&[][..]), Bound::Excluded);
    let mut selected = Vec::new();
    for item in table.range::<&[u8]>((lower, Bound::Unbounded))? {
        let (key, value) = item?;
        if key.value().len() > REACTION_RECOVERY_KEY_BYTES
            || value.value().len() > REACTION_RECOVERY_VALUE_BYTES
        {
            // No bounded recovery representation can carry this row. Leave
            // its original source untouched and report Degraded, never clip.
            return Err(MessageArchiveStoreError::Corrupt(
                "oversized reaction source preserved in place; bounded repair stopped",
            ));
        }
        selected.push((key.value().to_vec(), value.value().to_vec()));
        if selected.len() == batch_rows() {
            break;
        }
    }
    if selected.is_empty() {
        return Ok(None);
    }
    for (key, value) in &selected {
        let group = (key.len() >= 112).then(|| <[u8; 112]>::try_from(&key[..112]).unwrap());
        if group != bad_group {
            bad_group = None;
        }
        if let Some(group) = group
            && bad_group != Some(group)
        {
            let mut count = 0;
            for item in table
                .range(group.as_slice()..)?
                .take(MAX_REACTION_GROUP + 1)
            {
                let (key, _) = item?;
                if !key.value().starts_with(&group) {
                    break;
                }
                count += 1;
            }
            if count > MAX_REACTION_GROUP {
                bad_group = Some(group);
            }
        }
        let keep = if bad_group.is_some() && bad_group == group {
            false
        } else if let Ok(subject) = structural_subject(key, value) {
            subject_matches_target(subject, &records, &deliveries, &tombstones)?
        } else {
            false
        };
        if !keep {
            quarantine_reaction(write, key, value)?;
            if key.len() == super::reactions::REACTION_KEY_BYTES {
                super::reactions::remove_log_if_present(write, key)?;
            }
            table.remove(key.as_slice())?;
            state.quarantined = state.quarantined.saturating_add(1);
        }
    }
    Ok(Some(pack_reaction_cursor(
        &selected.last().unwrap().0,
        bad_group,
    )))
}

fn reaction_log_fill(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let table = write.open_table(schema::MESSAGE_ARCHIVE_REACTIONS)?;
    let lower = cursor.as_deref().map_or(Bound::Unbounded, Bound::Excluded);
    let mut rows = Vec::new();
    for item in table.range::<&[u8]>((lower, Bound::Unbounded))? {
        let (key, value) = item?;
        if key.value().len() != super::reactions::REACTION_KEY_BYTES
            || value.value().len() > super::reactions::MAX_REACTION_VALUE_BYTES
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        super::reactions::structural_subject(key.value(), value.value())?;
        rows.push((key.value().to_vec(), ()));
        if rows.len() == batch_rows() {
            break;
        }
    }
    drop(table);
    for (key, _) in &rows {
        ensure_log_subject(write, super::reactions::log_subject(key)?)?;
    }
    Ok(resume_after(&rows))
}

#[derive(Clone, Copy)]
enum PollTable {
    Definitions,
    Votes,
    Ends,
}

impl PollTable {
    const fn tag(self) -> u8 {
        match self {
            Self::Definitions => 1,
            Self::Votes => 2,
            Self::Ends => 3,
        }
    }

    const fn definition(self) -> redb::TableDefinition<'static, &'static [u8], &'static [u8]> {
        match self {
            Self::Definitions => schema::MESSAGE_ARCHIVE_POLLS,
            Self::Votes => schema::MESSAGE_ARCHIVE_POLL_VOTES,
            Self::Ends => schema::MESSAGE_ARCHIVE_POLL_ENDS,
        }
    }
}

/// One poll row's history subject when its key decodes, and whether the row is
/// still evidence of a live poll. An unreadable row is Err, for the quarantine.
fn poll_row_check(
    write: &redb::WriteTransaction,
    table: PollTable,
    key: &[u8],
    value: &[u8],
) -> Result<(LogSubject, bool), MessageArchiveStoreError> {
    let (account, peer, target) = super::polls::decode_target_key(
        key.get(..80)
            .ok_or(MessageArchiveStoreError::InvalidRecord)?,
    )?;
    match table {
        PollTable::Definitions => {
            let definition =
                super::polls::ArchivedPollDefinition::decode(account, peer, target, value)?;
            let subject = LogSubject::PollDefinition {
                account_id: account,
                peer_account_id: peer,
                target,
            };
            Ok((subject, poll_definition_valid(write, &definition)?))
        }
        PollTable::Votes => {
            let voter = AccountId::from_bytes(
                key.get(80..)
                    .ok_or(MessageArchiveStoreError::InvalidRecord)?
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            let vote = super::polls::ArchivedPollVote::decode(account, peer, target, voter, value)?;
            let subject = LogSubject::PollVote {
                account_id: account,
                peer_account_id: peer,
                target,
                voter,
            };
            Ok((subject, poll_vote_valid(write, &vote)?))
        }
        PollTable::Ends => {
            let end = super::polls::ArchivedPollEnd::decode(account, peer, target, value)?;
            let subject = LogSubject::PollEnd {
                account_id: account,
                peer_account_id: peer,
                target,
            };
            Ok((subject, poll_end_valid(write, &end)?))
        }
    }
}

fn poll_definition_valid(
    write: &redb::WriteTransaction,
    definition: &super::polls::ArchivedPollDefinition,
) -> Result<bool, MessageArchiveStoreError> {
    Ok(
        record_by_delivery(write, definition.account_id, definition.target)?.is_some_and(
            |message| {
                message.peer_account_id == definition.peer_account_id
                    && super::changes::author_of(&message) == definition.actor
            },
        ),
    )
}

/// An unreadable poll row is not held: its log row goes, and the prune phase
/// quarantines the original.
fn poll_held<T>(
    held: Result<Option<T>, MessageArchiveStoreError>,
) -> Result<bool, MessageArchiveStoreError> {
    match held {
        Ok(value) => Ok(value.is_some()),
        Err(MessageArchiveStoreError::InvalidRecord) => Ok(false),
        Err(error) => Err(error),
    }
}

fn poll_vote_valid(
    write: &redb::WriteTransaction,
    vote: &super::polls::ArchivedPollVote,
) -> Result<bool, MessageArchiveStoreError> {
    let Some(message) = record_by_delivery(write, vote.account_id, vote.target)? else {
        return Ok(false);
    };
    if message.peer_account_id != vote.peer_account_id {
        return Ok(false);
    }
    let Some(definition) =
        poll_definition_row(write, vote.account_id, vote.peer_account_id, vote.target)?
    else {
        return Ok(false);
    };
    Ok(super::polls::vote_fits_poll(vote.choices, &definition))
}

fn poll_end_valid(
    write: &redb::WriteTransaction,
    end: &super::polls::ArchivedPollEnd,
) -> Result<bool, MessageArchiveStoreError> {
    let Some(message) = record_by_delivery(write, end.account_id, end.target)? else {
        return Ok(false);
    };
    if message.peer_account_id != end.peer_account_id
        || super::changes::author_of(&message) != end.actor
    {
        return Ok(false);
    }
    Ok(poll_definition_row(write, end.account_id, end.peer_account_id, end.target)?.is_some())
}

fn poll_definition_row(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Option<super::polls::ArchivedPollDefinition>, MessageArchiveStoreError> {
    let key = super::polls::target_key(account, peer, target);
    let Some(value) = write
        .open_table(schema::MESSAGE_ARCHIVE_POLLS)?
        .get(key.as_slice())?
        .map(|value| value.value().to_vec())
    else {
        return Ok(None);
    };
    super::polls::ArchivedPollDefinition::decode(account, peer, target, &value).map(Some)
}

fn poll_definition_kept(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Option<super::polls::ArchivedPollDefinition>, MessageArchiveStoreError> {
    let Some(definition) = poll_definition_row(write, account, peer, target)? else {
        return Ok(None);
    };
    Ok(poll_definition_valid(write, &definition)?.then_some(definition))
}

fn poll_vote_kept(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    voter: AccountId,
) -> Result<Option<super::polls::ArchivedPollVote>, MessageArchiveStoreError> {
    let key = super::polls::vote_key(account, peer, target, voter);
    let Some(value) = write
        .open_table(schema::MESSAGE_ARCHIVE_POLL_VOTES)?
        .get(key.as_slice())?
        .map(|value| value.value().to_vec())
    else {
        return Ok(None);
    };
    let vote = super::polls::ArchivedPollVote::decode(account, peer, target, voter, &value)?;
    Ok(poll_vote_valid(write, &vote)?.then_some(vote))
}

fn poll_end_kept(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Option<super::polls::ArchivedPollEnd>, MessageArchiveStoreError> {
    let key = super::polls::target_key(account, peer, target);
    let Some(value) = write
        .open_table(schema::MESSAGE_ARCHIVE_POLL_ENDS)?
        .get(key.as_slice())?
        .map(|value| value.value().to_vec())
    else {
        return Ok(None);
    };
    let end = super::polls::ArchivedPollEnd::decode(account, peer, target, &value)?;
    Ok(poll_end_valid(write, &end)?.then_some(end))
}

fn prune_poll_rows(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
    table: PollTable,
    state: &mut RepairState,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let rows = byte_rows(
        &write.open_table(table.definition())?,
        cursor.as_deref(),
        &[],
    )?;
    for (key, value) in &rows {
        let checked = poll_row_check(write, table, key, value);
        let remove = match checked {
            Err(_) => {
                quarantine_poll(write, table.tag(), key, value)?;
                state.quarantined = state.quarantined.saturating_add(1);
                true
            }
            Ok((subject, keep)) => {
                if !keep {
                    super::polls::remove_log_if_present(write, subject)?;
                }
                !keep
            }
        };
        if remove {
            write
                .open_table(table.definition())?
                .remove(key.as_slice())?;
        }
    }
    Ok(resume_after(&rows))
}

fn prune_poll_tallies(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
    _state: &mut RepairState,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let rows = byte_rows(
        &write.open_table(schema::MESSAGE_ARCHIVE_POLL_TALLIES)?,
        cursor.as_deref(),
        &[],
    )?;
    for (key, value) in &rows {
        let keep =
            super::polls::decode_target_key(key)
                .ok()
                .is_some_and(|(account, peer, target)| {
                    poll_definition_row(write, account, peer, target)
                        .ok()
                        .flatten()
                        .is_some()
                        && super::polls::ArchivedPollTally::decode(account, peer, target, value)
                            .is_ok()
                });
        if !keep {
            write
                .open_table(schema::MESSAGE_ARCHIVE_POLL_TALLIES)?
                .remove(key.as_slice())?;
        }
    }
    Ok(resume_after(&rows))
}

fn poll_tallies(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let rows = byte_rows(
        &write.open_table(schema::MESSAGE_ARCHIVE_POLLS)?,
        cursor.as_deref(),
        &[],
    )?;
    for (key, value) in &rows {
        let Ok((account, peer, target)) = super::polls::decode_target_key(key) else {
            continue;
        };
        if super::polls::ArchivedPollDefinition::decode(account, peer, target, value).is_err() {
            continue;
        }
        super::polls::recount_target_tally_in_write(write, account, peer, target)?;
    }
    Ok(resume_after(&rows))
}

fn poll_log_fill(
    write: &redb::WriteTransaction,
    cursor: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    let (mut index, mut after) = poll_log_cursor(cursor)?;
    loop {
        let table = match index {
            0 => PollTable::Definitions,
            1 => PollTable::Votes,
            2 => PollTable::Ends,
            _ => return Ok(None),
        };
        let rows = byte_rows(
            &write.open_table(table.definition())?,
            after.as_deref(),
            &[],
        )?;
        for (key, value) in &rows {
            if let Ok((subject, true)) = poll_row_check(write, table, key, value) {
                ensure_log_subject(write, subject)?;
            }
        }
        if rows.len() == batch_rows() {
            return Ok(rows.last().map(|(key, _)| pack_poll_log_cursor(index, key)));
        }
        index += 1;
        after = None;
    }
}

fn poll_log_cursor(
    cursor: Option<Vec<u8>>,
) -> Result<(u8, Option<Vec<u8>>), MessageArchiveStoreError> {
    let Some(cursor) = cursor else {
        return Ok((0, None));
    };
    let (&index, rest) = cursor
        .split_first()
        .ok_or(MessageArchiveStoreError::InvalidRecord)?;
    if index > 2 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok((index, (!rest.is_empty()).then(|| rest.to_vec())))
}

fn pack_poll_log_cursor(index: u8, key: &[u8]) -> Vec<u8> {
    let mut cursor = vec![index];
    cursor.extend_from_slice(key);
    cursor
}

fn quarantine_poll(
    write: &redb::WriteTransaction,
    tag: u8,
    key: &[u8],
    value: &[u8],
) -> Result<(), MessageArchiveStoreError> {
    let mut original = vec![tag];
    original.extend_from_slice(&(key.len() as u32).to_be_bytes());
    original.extend_from_slice(key);
    original.extend_from_slice(&(value.len() as u32).to_be_bytes());
    original.extend_from_slice(value);
    let mut hash = blake3::Hasher::new_derive_key("hub.message-archive-poll-quarantine.v1");
    hash.update(&original);
    let mut quarantined_key = vec![0];
    quarantined_key.extend_from_slice(hash.finalize().as_bytes());
    checked_quarantine_insert(write, &quarantined_key, &original)
}
