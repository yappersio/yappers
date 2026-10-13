//! The DM history log (P-MULTI-DEVICE-DM, D2) over this device's message archive, and this
//! device's cursor into each sibling's log.
//!
//! Every admitted DM, incoming or outgoing, from a packet or from a sibling, appends a row under
//! the log's next `history_seq`. A row names its subject: the kind of event and what it is about.
//! The subject index keeps one row per subject, so a newer event for the same subject replaces
//! the older row, and a DM that leaves the archive takes its row with it; the log never outgrows
//! what the archive holds.

use hub_core::{
    dm_history::{DM_HISTORY_LOG_ID_BYTES, DmHistoryLogId},
    ids::{AccountId, DeliveryId, DeviceId},
    limits::DM_HISTORY_PAGE_ENTRIES,
};
use hub_crypto::{EntropySource, OsEntropy};
use redb::{ReadableDatabase, ReadableTable};

use crate::{StoreError, StoreResult, schema};

use super::{
    changes::{decode_edit, decode_tombstone},
    codec::{
        StoredHistoryCursor, decode_history_cursor, decode_log_meta, decode_record,
        encode_history_cursor, encode_log_meta,
    },
    keys::{
        ACCOUNT_BYTES, DELIVERY_BYTES, decode_log_row_key, decode_record_key, decode_sequence,
        delivery_index_key, history_cursor_key, log_row_key, log_subject_key, record_key,
        timeline_key,
    },
    model::{
        LogMeta, MessageArchiveHistoryEntry, MessageArchiveHistoryPage, MessageArchiveRepository,
        MessageArchiveStoreError,
    },
    usage::durable_write,
};

const LOG_META_KEY: &[u8] = b"log";
const MESSAGE_KIND: u8 = 1;
const EDIT_KIND: u8 = 2;
const DELETE_KIND: u8 = 3;
const CLEAR_KIND: u8 = 4;
const READ_KIND: u8 = 5;
const REACTION_KIND: u8 = 6;
const SUBJECT_HEADER_BYTES: usize = 1 + ACCOUNT_BYTES * 2;

/// What one history log row is about. Its encoding is the row's value and, behind a tag, its
/// subject index key: the kind, the account and the peer, then the delivery for a subject about
/// one DM. A subject about a whole conversation (a clear or read marker, in a later slice) ends
/// at the peer, so its newer event replaces the older one per conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LogSubject {
    Reaction {
        account_id: AccountId,
        peer_account_id: AccountId,
        target: DeliveryId,
        reactor: AccountId,
        index: [u8; 32],
    },
    /// An admitted DM, by the delivery it is archived under.
    Message {
        account_id: AccountId,
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
    },
    /// The newest edit of an archived DM (P-MULTI-DEVICE-DM, D4), by the DM's delivery: a newer
    /// edit replaces the row.
    Edit {
        account_id: AccountId,
        peer_account_id: AccountId,
        target: DeliveryId,
    },
    /// A DM deleted for everyone (P-MULTI-DEVICE-DM, D4), by the delivery its tombstone keeps.
    Delete {
        account_id: AccountId,
        peer_account_id: AccountId,
        target: DeliveryId,
    },
    Clear {
        account_id: AccountId,
        peer_account_id: AccountId,
    },
    Read {
        account_id: AccountId,
        peer_account_id: AccountId,
    },
}

impl LogSubject {
    pub(super) const fn account_id(&self) -> AccountId {
        match self {
            Self::Reaction { account_id, .. }
            | Self::Message { account_id, .. }
            | Self::Edit { account_id, .. }
            | Self::Delete { account_id, .. }
            | Self::Clear { account_id, .. }
            | Self::Read { account_id, .. } => *account_id,
        }
    }

    pub(super) fn encode(&self) -> Vec<u8> {
        let (kind, account_id, peer_account_id, delivery_id) = match *self {
            Self::Reaction {
                account_id,
                peer_account_id,
                target,
                ..
            } => (REACTION_KIND, account_id, peer_account_id, Some(target)),
            Self::Message {
                account_id,
                peer_account_id,
                delivery_id,
            } => (MESSAGE_KIND, account_id, peer_account_id, Some(delivery_id)),
            Self::Edit {
                account_id,
                peer_account_id,
                target,
            } => (EDIT_KIND, account_id, peer_account_id, Some(target)),
            Self::Delete {
                account_id,
                peer_account_id,
                target,
            } => (DELETE_KIND, account_id, peer_account_id, Some(target)),
            Self::Clear {
                account_id,
                peer_account_id,
            } => (CLEAR_KIND, account_id, peer_account_id, None),
            Self::Read {
                account_id,
                peer_account_id,
            } => (READ_KIND, account_id, peer_account_id, None),
        };
        let mut encoded = Vec::with_capacity(SUBJECT_HEADER_BYTES + DELIVERY_BYTES);
        encoded.push(kind);
        encoded.extend_from_slice(account_id.as_bytes());
        encoded.extend_from_slice(peer_account_id.as_bytes());
        if let Some(delivery_id) = delivery_id {
            encoded.extend_from_slice(delivery_id.as_bytes());
        }
        if let Self::Reaction { reactor, index, .. } = self {
            encoded.extend_from_slice(reactor.as_bytes());
            encoded.extend_from_slice(index);
        }
        encoded
    }

    pub(super) fn decode(encoded: &[u8]) -> Result<Self, MessageArchiveStoreError> {
        if encoded.len() < SUBJECT_HEADER_BYTES {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let account_id = AccountId::from_bytes(
            encoded[1..1 + ACCOUNT_BYTES]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        );
        let peer_account_id = AccountId::from_bytes(
            encoded[1 + ACCOUNT_BYTES..SUBJECT_HEADER_BYTES]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        );
        if account_id == peer_account_id {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        if encoded.len() == SUBJECT_HEADER_BYTES {
            return match encoded[0] {
                CLEAR_KIND => Ok(Self::Clear {
                    account_id,
                    peer_account_id,
                }),
                READ_KIND => Ok(Self::Read {
                    account_id,
                    peer_account_id,
                }),
                _ => Err(MessageArchiveStoreError::InvalidRecord),
            };
        }
        if encoded[0] == REACTION_KIND {
            if encoded.len() != SUBJECT_HEADER_BYTES + DELIVERY_BYTES + ACCOUNT_BYTES + 32 {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            let target = DeliveryId::from_bytes(
                encoded[SUBJECT_HEADER_BYTES..SUBJECT_HEADER_BYTES + DELIVERY_BYTES]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            let reactor = AccountId::from_bytes(
                encoded[SUBJECT_HEADER_BYTES + DELIVERY_BYTES
                    ..SUBJECT_HEADER_BYTES + DELIVERY_BYTES + ACCOUNT_BYTES]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            let index = encoded[SUBJECT_HEADER_BYTES + DELIVERY_BYTES + ACCOUNT_BYTES..]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
            if (reactor != account_id && reactor != peer_account_id)
                || target.as_bytes() == &[0; 16]
            {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            return Ok(Self::Reaction {
                account_id,
                peer_account_id,
                target,
                reactor,
                index,
            });
        }
        let delivery_id = DeliveryId::from_bytes(
            encoded[SUBJECT_HEADER_BYTES..]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        );
        match encoded[0] {
            MESSAGE_KIND => Ok(Self::Message {
                account_id,
                peer_account_id,
                delivery_id,
            }),
            EDIT_KIND => Ok(Self::Edit {
                account_id,
                peer_account_id,
                target: delivery_id,
            }),
            DELETE_KIND => Ok(Self::Delete {
                account_id,
                peer_account_id,
                target: delivery_id,
            }),
            _ => Err(MessageArchiveStoreError::InvalidRecord),
        }
    }
}

/// Creates the history log of a fresh or migrated archive: a random id and no row.
pub(super) fn initialize_log_in_write(
    write: &redb::WriteTransaction,
    entropy: &mut impl EntropySource,
) -> Result<(), MessageArchiveStoreError> {
    let mut log_id = [0; DM_HISTORY_LOG_ID_BYTES];
    while log_id == [0; DM_HISTORY_LOG_ID_BYTES] {
        entropy.fill(&mut log_id)?;
    }
    persist_log_meta(
        write,
        LogMeta {
            log_id,
            next_seq: 1,
        },
    )
}

pub(super) fn load_log_meta(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<LogMeta, MessageArchiveStoreError> {
    let value = table.get(LOG_META_KEY).map_err(StoreError::from)?.ok_or(
        MessageArchiveStoreError::Corrupt("history log metadata is missing"),
    )?;
    decode_log_meta(value.value())
}

pub(super) fn persist_log_meta(
    write: &redb::WriteTransaction,
    meta: LogMeta,
) -> Result<(), MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_LOG_META)
        .map_err(StoreError::from)?
        .insert(LOG_META_KEY, encode_log_meta(meta).as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

/// Appends `subject`'s row under the log's next sequence, replacing the subject's older row.
pub(super) fn append_log_in_write(
    write: &redb::WriteTransaction,
    subject: LogSubject,
) -> Result<u64, MessageArchiveStoreError> {
    let mut meta = load_log_meta(
        &write
            .open_table(schema::MESSAGE_ARCHIVE_LOG_META)
            .map_err(StoreError::from)?,
    )?;
    let history_seq = meta.next_seq;
    meta.next_seq = history_seq
        .checked_add(1)
        .ok_or(MessageArchiveStoreError::SequenceExhausted)?;
    let encoded = subject.encode();
    let subject_key = log_subject_key(&encoded);
    let mut log = write
        .open_table(schema::MESSAGE_ARCHIVE_LOG)
        .map_err(StoreError::from)?;
    let replaced = log
        .insert(subject_key.as_slice(), history_seq.to_be_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|previous| decode_sequence(previous.value()))
        .transpose()?;
    if let Some(previous) = replaced {
        remove_row(&mut log, previous, &encoded)?;
    }
    log.insert(log_row_key(history_seq).as_slice(), encoded.as_slice())
        .map_err(StoreError::from)?;
    drop(log);
    persist_log_meta(write, meta)?;
    Ok(history_seq)
}

/// Removes `subject`'s row; the subject must have one.
pub(super) fn remove_log_subject_in_write(
    write: &redb::WriteTransaction,
    subject: LogSubject,
) -> Result<(), MessageArchiveStoreError> {
    let encoded = subject.encode();
    let mut log = write
        .open_table(schema::MESSAGE_ARCHIVE_LOG)
        .map_err(StoreError::from)?;
    let history_seq = log
        .remove(log_subject_key(&encoded).as_slice())
        .map_err(StoreError::from)?
        .map(|previous| decode_sequence(previous.value()))
        .transpose()?
        .ok_or(MessageArchiveStoreError::Corrupt(
            "history log subject is missing",
        ))?;
    remove_row(&mut log, history_seq, &encoded)
}

fn remove_row(
    log: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    history_seq: u64,
    expected_subject: &[u8],
) -> Result<(), MessageArchiveStoreError> {
    let removed = log
        .remove(log_row_key(history_seq).as_slice())
        .map_err(StoreError::from)?
        .ok_or(MessageArchiveStoreError::Corrupt(
            "history log row of a subject is missing",
        ))?;
    if removed.value() != expected_subject {
        return Err(MessageArchiveStoreError::Corrupt(
            "history log row does not match its subject",
        ));
    }
    Ok(())
}

/// Schema 76 (P-MULTI-DEVICE-DM, MD2a): a new history log, and the timeline and log filled from
/// every archived record in archive sequence order, in the migration's one write. The timeline
/// and log hold one small row per record, built in one pass; no sealed body is opened.
pub(crate) fn migrate_to_76_in_write(write: &redb::WriteTransaction) -> StoreResult<()> {
    rebuild_timeline_and_log_in_write(write, &mut OsEntropy).map_err(|error| match error {
        MessageArchiveStoreError::Store(error) => error,
        _ => StoreError::Corrupt("message archive migration to schema 76 failed"),
    })
}

/// Builds the timeline and a new history log, under a new id, from every record that decodes:
/// schema 76's fill, and the archive repair's rebuild.
pub(super) fn rebuild_timeline_and_log_in_write(
    write: &redb::WriteTransaction,
    entropy: &mut impl EntropySource,
) -> Result<(), MessageArchiveStoreError> {
    for table in [
        schema::MESSAGE_ARCHIVE_TIMELINE,
        schema::MESSAGE_ARCHIVE_LOG,
        schema::MESSAGE_ARCHIVE_LOG_META,
        schema::MESSAGE_ARCHIVE_CURSORS,
        schema::MESSAGE_ARCHIVE_EDITS,
        schema::MESSAGE_ARCHIVE_TOMBSTONES,
        schema::MESSAGE_ARCHIVE_PENDING,
    ] {
        write.open_table(table).map_err(StoreError::from)?;
    }
    initialize_log_in_write(write, entropy)?;
    let mut records = Vec::new();
    {
        let table = write
            .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
            .map_err(StoreError::from)?;
        // A record that does not decode is left for the deferred archive audit, which keeps it
        // aside and rebuilds what derives from the rest; it never fails the migration.
        for row in table.iter().map_err(StoreError::from)? {
            let (key, value) = row.map_err(StoreError::from)?;
            let Ok((account_id, archive_seq)) = decode_record_key(key.value()) else {
                continue;
            };
            let Ok(message) = decode_record(account_id, archive_seq, value.value()) else {
                continue;
            };
            records.push((
                archive_seq,
                account_id,
                message.peer_account_id(),
                message.created_at_ms(),
                message.delivery_id(),
            ));
        }
    }
    records.sort_unstable_by_key(|record| record.0);
    let mut timeline = write
        .open_table(schema::MESSAGE_ARCHIVE_TIMELINE)
        .map_err(StoreError::from)?;
    for (archive_seq, account_id, peer_account_id, created_at_ms, delivery_id) in records {
        timeline
            .insert(
                timeline_key(account_id, peer_account_id, created_at_ms, archive_seq).as_slice(),
                delivery_id.as_bytes().as_slice(),
            )
            .map_err(StoreError::from)?;
        append_log_in_write(
            write,
            LogSubject::Message {
                account_id,
                peer_account_id,
                delivery_id,
            },
        )?;
    }
    Ok(())
}

/// The archive tables one history log row's entry is read from, opened in one read: the page a
/// live session serves and the sibling carrier's single entry read the same rows the same way.
pub(super) struct HistoryEntryTables {
    deliveries: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
    records: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
    edits: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
    tombstones: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
    copied_tombstones: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
    reactions: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
    read_watermarks: redb::ReadOnlyTable<&'static [u8], u64>,
    clear_watermarks: redb::ReadOnlyTable<&'static [u8], u64>,
}

impl HistoryEntryTables {
    pub(super) fn open(read: &redb::ReadTransaction) -> Result<Self, MessageArchiveStoreError> {
        let open = |table| read.open_table(table).map_err(StoreError::from);
        let open_u64 = |table| read.open_table(table).map_err(StoreError::from);
        Ok(Self {
            deliveries: open(schema::MESSAGE_ARCHIVE_DELIVERIES)?,
            records: open(schema::MESSAGE_ARCHIVE_RECORDS)?,
            edits: open(schema::MESSAGE_ARCHIVE_EDITS)?,
            tombstones: open(schema::MESSAGE_ARCHIVE_TOMBSTONES)?,
            copied_tombstones: open(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)?,
            reactions: open(schema::MESSAGE_ARCHIVE_REACTIONS)?,
            read_watermarks: open_u64(schema::MESSAGE_ARCHIVE_READ_THROUGH_MS)?,
            clear_watermarks: open_u64(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)?,
        })
    }

    /// What the log row at `history_seq` records about `subject`, with the stored bytes it
    /// reads; `None` for a read or clear marker past `now_ms` and the allowed skew, which is
    /// never served. A row whose subject the archive does not hold is corrupt.
    pub(super) fn entry(
        &self,
        history_seq: u64,
        subject: LogSubject,
        now_ms: u64,
    ) -> Result<Option<(MessageArchiveHistoryEntry, usize)>, MessageArchiveStoreError> {
        Ok(Some(match subject {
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
                let value = self
                    .reactions
                    .get(key.as_slice())
                    .map_err(StoreError::from)?
                    .ok_or(MessageArchiveStoreError::Corrupt(
                        "history log names a missing reaction",
                    ))?;
                let subject = super::reactions::structural_subject(&key, value.value())?;
                if !super::reactions::subject_matches_target(
                    subject,
                    &self.records,
                    &self.deliveries,
                    &self.tombstones,
                )? {
                    return Err(MessageArchiveStoreError::Corrupt(
                        "history reaction target is not live",
                    ));
                }
                (
                    MessageArchiveHistoryEntry::Reaction {
                        history_seq,
                        reaction: super::reactions::archived_reaction(&key, value.value())?,
                    },
                    value.value().len(),
                )
            }
            LogSubject::Message {
                account_id,
                peer_account_id,
                delivery_id,
            } => {
                let sequence = self
                    .deliveries
                    .get(delivery_index_key(account_id, delivery_id).as_slice())
                    .map_err(StoreError::from)?
                    .ok_or(MessageArchiveStoreError::Corrupt(
                        "history log names a DM the archive does not hold",
                    ))?;
                let archive_seq = decode_sequence(sequence.value())?;
                let record = self
                    .records
                    .get(record_key(account_id, archive_seq).as_slice())
                    .map_err(StoreError::from)?
                    .ok_or(MessageArchiveStoreError::Corrupt(
                        "delivery index record is missing",
                    ))?;
                let message = decode_record(account_id, archive_seq, record.value())?;
                if message.peer_account_id() != peer_account_id
                    || message.delivery_id() != delivery_id
                {
                    return Err(MessageArchiveStoreError::Corrupt(
                        "history log row does not match its record",
                    ));
                }
                (
                    MessageArchiveHistoryEntry::Message {
                        history_seq,
                        message,
                    },
                    record.value().len(),
                )
            }
            LogSubject::Edit {
                account_id,
                peer_account_id,
                target,
            } => {
                let value = self
                    .edits
                    .get(delivery_index_key(account_id, target).as_slice())
                    .map_err(StoreError::from)?
                    .ok_or(MessageArchiveStoreError::Corrupt(
                        "history log names an edit the archive does not hold",
                    ))?;
                let edit = decode_edit(account_id, target, value.value())?;
                if edit.peer_account_id() != peer_account_id {
                    return Err(MessageArchiveStoreError::Corrupt(
                        "history log row does not match its edit",
                    ));
                }
                (
                    MessageArchiveHistoryEntry::Edit { history_seq, edit },
                    value.value().len(),
                )
            }
            LogSubject::Delete {
                account_id,
                peer_account_id,
                target,
            } => {
                let legacy = self
                    .tombstones
                    .get(delivery_index_key(account_id, target).as_slice())
                    .map_err(StoreError::from)?;
                let (stored_peer, deleted_at_ms, entry_bytes) = if let Some(value) = legacy {
                    let tombstone = decode_tombstone(value.value())?;
                    (
                        tombstone.peer_account_id,
                        tombstone.deleted_at_ms,
                        value.value().len(),
                    )
                } else {
                    let value = self
                        .copied_tombstones
                        .get(delivery_index_key(account_id, target).as_slice())
                        .map_err(StoreError::from)?
                        .ok_or(MessageArchiveStoreError::Corrupt(
                            "history log names a delete the archive does not hold",
                        ))?;
                    let tombstone = super::sibling_changes::decode_copied_tombstone(value.value())?;
                    (
                        tombstone.peer_account_id,
                        tombstone.deleted_at_ms,
                        value.value().len(),
                    )
                };
                if stored_peer != peer_account_id {
                    return Err(MessageArchiveStoreError::Corrupt(
                        "history log row does not match its tombstone",
                    ));
                }
                (
                    MessageArchiveHistoryEntry::Delete {
                        history_seq,
                        peer_account_id,
                        target,
                        deleted_at_ms,
                    },
                    entry_bytes,
                )
            }
            LogSubject::Read {
                account_id,
                peer_account_id,
            }
            | LogSubject::Clear {
                account_id,
                peer_account_id,
            } => {
                let is_read = matches!(subject, LogSubject::Read { .. });
                let table = if is_read {
                    &self.read_watermarks
                } else {
                    &self.clear_watermarks
                };
                let through_created_at_ms = table
                    .get(super::keys::conversation_key(account_id, peer_account_id).as_slice())
                    .map_err(StoreError::from)?
                    .map(|value| value.value())
                    .filter(|through| *through > 0)
                    .ok_or(MessageArchiveStoreError::Corrupt(
                        "history log names no conversation watermark",
                    ))?;
                if through_created_at_ms
                    > now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
                {
                    // Invalid old derived markers must not export poisoned floors to siblings.
                    return Ok(None);
                }
                (
                    if is_read {
                        MessageArchiveHistoryEntry::Read {
                            history_seq,
                            peer_account_id,
                            through_created_at_ms,
                        }
                    } else {
                        MessageArchiveHistoryEntry::Clear {
                            history_seq,
                            peer_account_id,
                            through_created_at_ms,
                        }
                    },
                    8,
                )
            }
        }))
    }
}

impl MessageArchiveRepository<'_> {
    /// This device's DM history log: its id and the newest sequence it allocated, 0 for a log
    /// that never held a row.
    pub fn history_log(&self) -> Result<(DmHistoryLogId, u64), MessageArchiveStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let meta = load_log_meta(
            &read
                .open_table(schema::MESSAGE_ARCHIVE_LOG_META)
                .map_err(StoreError::from)?,
        )?;
        Ok((meta.log_id, meta.head_seq()))
    }

    /// The rows of this device's DM history log after `after_seq` that are about `account_id`'s
    /// conversations, oldest first: at most `max_entries` (1 to the history page's entry bound)
    /// and, past the first, no more than `max_bytes` of stored rows. A DM row carries its sealed
    /// record and an edit row its sealed overlay, which only this device's key opens. An
    /// `after_seq` past the head reads as the head: the log the caller followed is behind it, and
    /// the caller resumes from the head.
    pub fn history_page(
        &self,
        account_id: AccountId,
        after_seq: u64,
        max_entries: usize,
        max_bytes: usize,
    ) -> Result<MessageArchiveHistoryPage, MessageArchiveStoreError> {
        self.history_page_at(
            account_id,
            after_seq,
            max_entries,
            max_bytes,
            super::sibling_changes::local_now_ms()?,
        )
    }

    pub fn history_page_at(
        &self,
        account_id: AccountId,
        after_seq: u64,
        max_entries: usize,
        max_bytes: usize,
        now_ms: u64,
    ) -> Result<MessageArchiveHistoryPage, MessageArchiveStoreError> {
        if !(1..=DM_HISTORY_PAGE_ENTRIES).contains(&max_entries) || max_bytes == 0 {
            return Err(MessageArchiveStoreError::InvalidHistoryRequest);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let meta = load_log_meta(
            &read
                .open_table(schema::MESSAGE_ARCHIVE_LOG_META)
                .map_err(StoreError::from)?,
        )?;
        let head_seq = meta.head_seq();
        let mut page = MessageArchiveHistoryPage {
            log_id: meta.log_id,
            entries: Vec::new(),
            next_seq: head_seq,
            head_seq,
        };
        if after_seq >= head_seq {
            return Ok(page);
        }
        let log = read
            .open_table(schema::MESSAGE_ARCHIVE_LOG)
            .map_err(StoreError::from)?;
        let tables = HistoryEntryTables::open(&read)?;
        let start = log_row_key(after_seq + 1);
        let end = log_row_key(u64::MAX);
        let mut consumed = after_seq;
        let mut bytes = 0_usize;
        for row in log
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = row.map_err(StoreError::from)?;
            let history_seq = decode_log_row_key(key.value())?;
            if history_seq > head_seq {
                return Err(MessageArchiveStoreError::Corrupt(
                    "history log row is past its allocator",
                ));
            }
            let subject = LogSubject::decode(value.value())?;
            if subject.account_id() != account_id {
                consumed = history_seq;
                continue;
            }
            let Some((entry, entry_bytes)) = tables.entry(history_seq, subject, now_ms)? else {
                consumed = history_seq;
                continue;
            };
            if page.entries.len() == max_entries
                || (!page.entries.is_empty() && bytes.saturating_add(entry_bytes) > max_bytes)
            {
                page.next_seq = consumed;
                return Ok(page);
            }
            bytes = bytes.saturating_add(entry_bytes);
            consumed = history_seq;
            page.entries.push(entry);
        }
        Ok(page)
    }

    /// Where this device stands in the history log `log_id` of its sibling `device_id` at
    /// `device_generation`: the newest sequence it admitted through, 0 when it never followed
    /// that log -- a new sibling, a new generation, or a log the sibling recreated.
    pub fn history_cursor(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        log_id: DmHistoryLogId,
    ) -> Result<u64, MessageArchiveStoreError> {
        validate_history_cursor(device_generation, log_id)?;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let cursors = read
            .open_table(schema::MESSAGE_ARCHIVE_CURSORS)
            .map_err(StoreError::from)?;
        let stored = cursors
            .get(history_cursor_key(account_id, device_id).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_history_cursor(value.value()))
            .transpose()?;
        Ok(stored
            .filter(|stored| {
                stored.device_generation == device_generation && stored.log_id == log_id
            })
            .map_or(0, |stored| stored.seq))
    }

    /// Records that this device admitted the history log `log_id` of its sibling `device_id`
    /// through `seq`, and returns the cursor it keeps: never lower within one log and
    /// generation, while a changed log or generation starts the cursor over at `seq`.
    pub fn record_history_cursor(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        log_id: DmHistoryLogId,
        seq: u64,
    ) -> Result<u64, MessageArchiveStoreError> {
        validate_history_cursor(device_generation, log_id)?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let seq = record_cursor_in_write(
            &write,
            account_id,
            device_id,
            device_generation,
            log_id,
            seq,
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(seq)
    }
}

fn validate_history_cursor(
    device_generation: u32,
    log_id: DmHistoryLogId,
) -> Result<(), MessageArchiveStoreError> {
    if device_generation == 0 || log_id == [0; DM_HISTORY_LOG_ID_BYTES] {
        return Err(MessageArchiveStoreError::InvalidHistoryRequest);
    }
    Ok(())
}

pub(crate) fn record_cursor_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    log_id: DmHistoryLogId,
    seq: u64,
) -> Result<u64, MessageArchiveStoreError> {
    validate_history_cursor(device_generation, log_id)?;
    let key = history_cursor_key(account_id, device_id);
    let mut cursors = write
        .open_table(schema::MESSAGE_ARCHIVE_CURSORS)
        .map_err(StoreError::from)?;
    let stored = cursors
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_history_cursor(value.value()))
        .transpose()?;
    let seq = match stored {
        Some(stored)
            if stored.device_generation == device_generation && stored.log_id == log_id =>
        {
            stored.seq.max(seq)
        }
        _ => seq,
    };
    let cursor = StoredHistoryCursor {
        device_generation,
        log_id,
        seq,
    };
    cursors
        .insert(key.as_slice(), encode_history_cursor(cursor).as_slice())
        .map_err(StoreError::from)?;
    drop(cursors);
    Ok(seq)
}
