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
use hub_crypto::EntropySource;
use redb::{ReadableDatabase, ReadableTable};

use crate::{StoreError, schema};

use super::{
    changes::{decode_edit, decode_tombstone},
    codec::{
        StoredHistoryCursor, decode_history_cursor, decode_log_meta, decode_record,
        encode_history_cursor, encode_log_meta,
    },
    keys::{
        ACCOUNT_BYTES, DELIVERY_BYTES, decode_log_row_key, decode_sequence, delivery_index_key,
        history_cursor_key, log_row_key, log_subject_key, record_key,
    },
    model::{
        LogMeta, MessageArchiveHistoryEntry, MessageArchiveHistoryPage, MessageArchiveRepository,
        MessageArchiveStoreError,
    },
};

const LOG_META_KEY: &[u8] = b"log";
const MESSAGE_KIND: u8 = 1;
const EDIT_KIND: u8 = 2;
const DELETE_KIND: u8 = 3;
const READ_KIND: u8 = 5;
const REACTION_KIND: u8 = 6;
const POLL_DEFINITION_KIND: u8 = 7;
const SHARE_DECISION_KIND: u8 = 8;
const POLL_VOTE_KIND: u8 = 9;
const PIN_KIND: u8 = 10;
const POLL_END_KIND: u8 = 11;
/// The account's own Space read positions: one subject per account, the kind and the account.
const SPACE_READS_KIND: u8 = 12;
const SPACE_READS_SUBJECT_BYTES: usize = 1 + ACCOUNT_BYTES;
/// Note 33, S3: one mini app update row, by its instance and local serial (13: 12 is the
/// Space reads subject).
const APP_UPDATE_KIND: u8 = 13;
const SUBJECT_HEADER_BYTES: usize = 1 + ACCOUNT_BYTES * 2;
/// The decision fields after a share decision's subject header: request id, code and time.
const SHARE_DECISION_BODY_BYTES: usize = 16 + 2 + 8;
/// A mini app update's subject fields: the instance id and its local serial.
const APP_UPDATE_FIELDS_BYTES: usize = hub_core::webxdc::WEBXDC_INSTANCE_ID_BYTES + 8;

/// What one history log row is about. Its encoding is the row's value and, behind a tag, its
/// subject index key: the kind, the account and the peer, then the delivery for a subject about
/// one DM. A subject about a whole conversation (a read marker) ends
/// at the peer, so its newer event replaces the older one per conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LogSubject {
    Reaction {
        account_id: AccountId,
        peer_account_id: AccountId,
        target: DeliveryId,
        reactor: AccountId,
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
    Read {
        account_id: AccountId,
        peer_account_id: AccountId,
    },
    /// #142: one target's pin register, by the target's delivery.
    Pin {
        account_id: AccountId,
        peer_account_id: AccountId,
        target: DeliveryId,
    },
    /// Polls: one target's definition.
    PollDefinition {
        account_id: AccountId,
        peer_account_id: AccountId,
        target: DeliveryId,
    },
    /// Polls: one voter's latest state on one target.
    PollVote {
        account_id: AccountId,
        peer_account_id: AccountId,
        target: DeliveryId,
        voter: AccountId,
    },
    /// Polls: one target's earliest author end.
    PollEnd {
        account_id: AccountId,
        peer_account_id: AccountId,
        target: DeliveryId,
    },
    /// #182: the newest share decision for one conversation. The body is local; a newer
    /// decision replaces the older one, as a read marker does.
    ShareDecision {
        account_id: AccountId,
        peer_account_id: AccountId,
        request_id: [u8; 16],
        decision: u16,
        decided_at_ms: u64,
    },
    /// Note 33, S3: one mini app state update, by its instance and local arrival serial. Each
    /// update is its own row; nothing replaces it.
    AppUpdate {
        account_id: AccountId,
        peer_account_id: AccountId,
        instance: hub_core::webxdc::WebxdcInstanceId,
        local_serial: u64,
    },
    /// The account's own newest Space read positions (decision 2026-11-21): one subject
    /// per account, so a newer read move replaces the row and the sibling carrier's intent.
    SpaceReads { account_id: AccountId },
}

impl LogSubject {
    pub(super) const fn account_id(&self) -> AccountId {
        match self {
            Self::Reaction { account_id, .. }
            | Self::Message { account_id, .. }
            | Self::Edit { account_id, .. }
            | Self::Delete { account_id, .. }
            | Self::Read { account_id, .. }
            | Self::Pin { account_id, .. }
            | Self::PollDefinition { account_id, .. }
            | Self::PollVote { account_id, .. }
            | Self::PollEnd { account_id, .. }
            | Self::ShareDecision { account_id, .. }
            | Self::AppUpdate { account_id, .. }
            | Self::SpaceReads { account_id } => *account_id,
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
            Self::Read {
                account_id,
                peer_account_id,
            } => (READ_KIND, account_id, peer_account_id, None),
            Self::Pin {
                account_id,
                peer_account_id,
                target,
            } => (PIN_KIND, account_id, peer_account_id, Some(target)),
            Self::PollDefinition {
                account_id,
                peer_account_id,
                target,
            } => (
                POLL_DEFINITION_KIND,
                account_id,
                peer_account_id,
                Some(target),
            ),
            Self::PollVote {
                account_id,
                peer_account_id,
                target,
                ..
            } => (POLL_VOTE_KIND, account_id, peer_account_id, Some(target)),
            Self::PollEnd {
                account_id,
                peer_account_id,
                target,
            } => (POLL_END_KIND, account_id, peer_account_id, Some(target)),
            Self::ShareDecision {
                account_id,
                peer_account_id,
                ..
            } => (SHARE_DECISION_KIND, account_id, peer_account_id, None),
            Self::AppUpdate {
                account_id,
                peer_account_id,
                ..
            } => (APP_UPDATE_KIND, account_id, peer_account_id, None),
            // About no conversation: the kind and the account alone.
            Self::SpaceReads { account_id } => {
                let mut encoded = Vec::with_capacity(SPACE_READS_SUBJECT_BYTES);
                encoded.push(SPACE_READS_KIND);
                encoded.extend_from_slice(account_id.as_bytes());
                return encoded;
            }
        };
        let mut encoded = Vec::with_capacity(SUBJECT_HEADER_BYTES + DELIVERY_BYTES);
        encoded.push(kind);
        encoded.extend_from_slice(account_id.as_bytes());
        encoded.extend_from_slice(peer_account_id.as_bytes());
        if let Some(delivery_id) = delivery_id {
            encoded.extend_from_slice(delivery_id.as_bytes());
        }
        if let Self::Reaction { reactor, .. } = self {
            encoded.extend_from_slice(reactor.as_bytes());
        }
        if let Self::PollVote { voter, .. } = self {
            encoded.extend_from_slice(voter.as_bytes());
        }
        if let Self::ShareDecision {
            request_id,
            decision,
            decided_at_ms,
            ..
        } = self
        {
            encoded.extend_from_slice(request_id);
            encoded.extend_from_slice(&decision.to_be_bytes());
            encoded.extend_from_slice(&decided_at_ms.to_be_bytes());
        }
        if let Self::AppUpdate {
            instance,
            local_serial,
            ..
        } = self
        {
            encoded.extend_from_slice(instance);
            encoded.extend_from_slice(&local_serial.to_be_bytes());
        }
        encoded
    }

    /// The subject index key bytes. Every subject keys on its header; a share decision's
    /// details stay in the row value so a newer decision replaces the older one per contact.
    pub(super) fn key_bytes(&self) -> Vec<u8> {
        let encoded = self.encode();
        match self {
            Self::ShareDecision { .. } => encoded[..SUBJECT_HEADER_BYTES].to_vec(),
            _ => encoded,
        }
    }

    /// Checks that `encoded` is a subject index key: a full subject, except a share decision,
    /// whose index key is its header alone.
    pub(super) fn validate_index_key(encoded: &[u8]) -> Result<(), MessageArchiveStoreError> {
        if encoded.first() == Some(&SHARE_DECISION_KIND) {
            return if encoded.len() == SUBJECT_HEADER_BYTES {
                Ok(())
            } else {
                Err(MessageArchiveStoreError::InvalidRecord)
            };
        }
        Self::decode(encoded).map(|_| ())
    }

    pub(super) fn decode(encoded: &[u8]) -> Result<Self, MessageArchiveStoreError> {
        if encoded.first() == Some(&SPACE_READS_KIND) {
            let account_id = AccountId::from_bytes(
                encoded[1..]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            if account_id.as_bytes() == &[0; ACCOUNT_BYTES] {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            return Ok(Self::SpaceReads { account_id });
        }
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
                READ_KIND => Ok(Self::Read {
                    account_id,
                    peer_account_id,
                }),
                _ => Err(MessageArchiveStoreError::InvalidRecord),
            };
        }
        if encoded[0] == SHARE_DECISION_KIND {
            if encoded.len() != SUBJECT_HEADER_BYTES + SHARE_DECISION_BODY_BYTES {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            let body = &encoded[SUBJECT_HEADER_BYTES..];
            let request_id = body[..16]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
            let decision = u16::from_be_bytes(
                body[16..18]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            let decided_at_ms = u64::from_be_bytes(
                body[18..26]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            if request_id == [0; 16] || decided_at_ms == 0 {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            return Ok(Self::ShareDecision {
                account_id,
                peer_account_id,
                request_id,
                decision,
                decided_at_ms,
            });
        }
        if encoded[0] == REACTION_KIND {
            if encoded.len() != SUBJECT_HEADER_BYTES + DELIVERY_BYTES + ACCOUNT_BYTES {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            let target = DeliveryId::from_bytes(
                encoded[SUBJECT_HEADER_BYTES..SUBJECT_HEADER_BYTES + DELIVERY_BYTES]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            let reactor = AccountId::from_bytes(
                encoded[SUBJECT_HEADER_BYTES + DELIVERY_BYTES..]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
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
            });
        }
        if encoded[0] == APP_UPDATE_KIND {
            if encoded.len() != SUBJECT_HEADER_BYTES + APP_UPDATE_FIELDS_BYTES {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            let fields = &encoded[SUBJECT_HEADER_BYTES..];
            let instance = fields[..hub_core::webxdc::WEBXDC_INSTANCE_ID_BYTES]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
            let local_serial = u64::from_be_bytes(
                fields[hub_core::webxdc::WEBXDC_INSTANCE_ID_BYTES..]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            if instance == [0; hub_core::webxdc::WEBXDC_INSTANCE_ID_BYTES] || local_serial == 0 {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            return Ok(Self::AppUpdate {
                account_id,
                peer_account_id,
                instance,
                local_serial,
            });
        }
        if encoded[0] == POLL_DEFINITION_KIND || encoded[0] == POLL_END_KIND {
            if encoded.len() != SUBJECT_HEADER_BYTES + DELIVERY_BYTES {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            let target = DeliveryId::from_bytes(
                encoded[SUBJECT_HEADER_BYTES..]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            if target.as_bytes() == &[0; 16] {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            return Ok(if encoded[0] == POLL_DEFINITION_KIND {
                Self::PollDefinition {
                    account_id,
                    peer_account_id,
                    target,
                }
            } else {
                Self::PollEnd {
                    account_id,
                    peer_account_id,
                    target,
                }
            });
        }
        if encoded[0] == POLL_VOTE_KIND {
            if encoded.len() != SUBJECT_HEADER_BYTES + DELIVERY_BYTES + ACCOUNT_BYTES {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            let target = DeliveryId::from_bytes(
                encoded[SUBJECT_HEADER_BYTES..SUBJECT_HEADER_BYTES + DELIVERY_BYTES]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            let voter = AccountId::from_bytes(
                encoded[SUBJECT_HEADER_BYTES + DELIVERY_BYTES..]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            if target.as_bytes() == &[0; 16]
                || voter.as_bytes() == &[0; 32]
                || (voter != account_id && voter != peer_account_id)
            {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            return Ok(Self::PollVote {
                account_id,
                peer_account_id,
                target,
                voter,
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
            PIN_KIND => Ok(Self::Pin {
                account_id,
                peer_account_id,
                target: delivery_id,
            }),
            _ => Err(MessageArchiveStoreError::InvalidRecord),
        }
    }
}

/// Creates the history log of a fresh or repaired archive: a random id and no row.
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
    let value = table
        .get(LOG_META_KEY)?
        .ok_or(MessageArchiveStoreError::Corrupt(
            "history log metadata is missing",
        ))?;
    decode_log_meta(value.value())
}

pub(super) fn persist_log_meta(
    write: &redb::WriteTransaction,
    meta: LogMeta,
) -> Result<(), MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_LOG_META)?
        .insert(LOG_META_KEY, encode_log_meta(meta).as_slice())?;
    Ok(())
}

/// Appends `subject`'s row under the log's next sequence, replacing the subject's older row.
pub(super) fn append_log_in_write(
    write: &redb::WriteTransaction,
    subject: LogSubject,
) -> Result<u64, MessageArchiveStoreError> {
    let mut meta = load_log_meta(&write.open_table(schema::MESSAGE_ARCHIVE_LOG_META)?)?;
    let history_seq = meta.next_seq;
    meta.next_seq = history_seq
        .checked_add(1)
        .ok_or(MessageArchiveStoreError::SequenceExhausted)?;
    let encoded = subject.encode();
    let subject_key = log_subject_key(&subject.key_bytes());
    let mut log = write.open_table(schema::MESSAGE_ARCHIVE_LOG)?;
    let replaced = log
        .insert(subject_key.as_slice(), history_seq.to_be_bytes().as_slice())?
        .map(|previous| decode_sequence(previous.value()))
        .transpose()?;
    if let Some(previous) = replaced {
        remove_row(&mut log, previous, &subject.key_bytes())?;
    }
    log.insert(log_row_key(history_seq).as_slice(), encoded.as_slice())?;
    drop(log);
    persist_log_meta(write, meta)?;
    Ok(history_seq)
}

/// Removes `subject`'s row; the subject must have one.
pub(super) fn remove_log_subject_in_write(
    write: &redb::WriteTransaction,
    subject: LogSubject,
) -> Result<(), MessageArchiveStoreError> {
    let mut log = write.open_table(schema::MESSAGE_ARCHIVE_LOG)?;
    let history_seq = log
        .remove(log_subject_key(&subject.key_bytes()).as_slice())?
        .map(|previous| decode_sequence(previous.value()))
        .transpose()?
        .ok_or(MessageArchiveStoreError::Corrupt(
            "history log subject is missing",
        ))?;
    remove_row(&mut log, history_seq, &subject.key_bytes())
}

/// Removes `subject`'s row and subject index row when either is held; a subject the log never
/// held is a no-op, as removing a pin target that had no pin is.
pub(super) fn remove_log_subject_if_present_in_write(
    write: &redb::WriteTransaction,
    subject: LogSubject,
) -> Result<(), MessageArchiveStoreError> {
    let mut log = write.open_table(schema::MESSAGE_ARCHIVE_LOG)?;
    let Some(history_seq) = log
        .remove(log_subject_key(&subject.key_bytes()).as_slice())?
        .map(|previous| decode_sequence(previous.value()))
        .transpose()?
    else {
        return Ok(());
    };
    let Some(removed) = log.remove(log_row_key(history_seq).as_slice())? else {
        return Ok(());
    };
    let stored = LogSubject::decode(removed.value())?;
    if stored.key_bytes() != subject.key_bytes() {
        return Err(MessageArchiveStoreError::Corrupt(
            "history log row does not match its subject",
        ));
    }
    Ok(())
}

fn remove_row(
    log: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    history_seq: u64,
    expected_subject_key: &[u8],
) -> Result<(), MessageArchiveStoreError> {
    let removed = log.remove(log_row_key(history_seq).as_slice())?.ok_or(
        MessageArchiveStoreError::Corrupt("history log row of a subject is missing"),
    )?;
    let subject = LogSubject::decode(removed.value())?;
    if subject.key_bytes() != expected_subject_key {
        return Err(MessageArchiveStoreError::Corrupt(
            "history log row does not match its subject",
        ));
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
    cleared: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
    reactions: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
    polls: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
    poll_votes: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
    poll_ends: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
    pins: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
    read_watermarks: redb::ReadOnlyTable<&'static [u8], u64>,
    webxdc_updates: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
    read_markers: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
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
            polls: open(schema::MESSAGE_ARCHIVE_POLLS)?,
            poll_votes: open(schema::MESSAGE_ARCHIVE_POLL_VOTES)?,
            poll_ends: open(schema::MESSAGE_ARCHIVE_POLL_ENDS)?,
            pins: open(schema::MESSAGE_ARCHIVE_DM_PINS)?,
            cleared: open(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?,
            read_watermarks: open_u64(schema::MESSAGE_ARCHIVE_READ_THROUGH_MS)?,
            webxdc_updates: open(schema::WEBXDC_UPDATES)?,
            read_markers: open(schema::ROOM_SCOPED_READ_MARKERS)?,
        })
    }

    fn poll_target_is_live(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        target: DeliveryId,
    ) -> Result<bool, MessageArchiveStoreError> {
        let Some(sequence) = self
            .deliveries
            .get(delivery_index_key(account_id, target).as_slice())?
        else {
            return Ok(false);
        };
        let archive_seq = decode_sequence(sequence.value())?;
        let Some(value) = self
            .records
            .get(record_key(account_id, archive_seq).as_slice())?
        else {
            return Ok(false);
        };
        let message = decode_record(account_id, archive_seq, value.value())?;
        Ok(message.peer_account_id == peer_account_id && message.delivery_id == target)
    }

    /// What the log row at `history_seq` records about `subject`, with the stored bytes it
    /// reads; `None` for a read marker past `now_ms` and the allowed skew, which is
    /// never served, and for a mini app update row the store no longer holds. Any other row
    /// whose subject the archive does not hold is corrupt.
    pub(super) fn entry(
        &self,
        history_seq: u64,
        subject: LogSubject,
        now_ms: u64,
    ) -> Result<Option<(MessageArchiveHistoryEntry, usize)>, MessageArchiveStoreError> {
        let target = match subject {
            LogSubject::Message {
                account_id,
                peer_account_id,
                delivery_id,
            } => Some((account_id, peer_account_id, delivery_id)),
            LogSubject::Edit {
                account_id,
                peer_account_id,
                target,
            }
            | LogSubject::Reaction {
                account_id,
                peer_account_id,
                target,
                ..
            }
            | LogSubject::PollDefinition {
                account_id,
                peer_account_id,
                target,
            }
            | LogSubject::PollVote {
                account_id,
                peer_account_id,
                target,
                ..
            }
            | LogSubject::PollEnd {
                account_id,
                peer_account_id,
                target,
            } => Some((account_id, peer_account_id, target)),
            _ => None,
        };
        if let Some((account, peer, target)) = target {
            let cut = super::local_clear::boundary(&self.cleared, account, peer)?.through_seq;
            if let Some(seq) = self
                .deliveries
                .get(delivery_index_key(account, target).as_slice())?
                && decode_sequence(seq.value())? <= cut
            {
                return Ok(None);
            }
        }
        Ok(Some(match subject {
            LogSubject::Reaction {
                account_id,
                peer_account_id,
                target,
                reactor,
            } => {
                let key =
                    super::reactions::log_subject_key(account_id, peer_account_id, target, reactor);
                let value = self.reactions.get(key.as_slice())?.ok_or(
                    MessageArchiveStoreError::Corrupt("history log names a missing reaction"),
                )?;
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
                    .get(delivery_index_key(account_id, delivery_id).as_slice())?
                    .ok_or(MessageArchiveStoreError::Corrupt(
                        "history log names a DM the archive does not hold",
                    ))?;
                let archive_seq = decode_sequence(sequence.value())?;
                let record = self
                    .records
                    .get(record_key(account_id, archive_seq).as_slice())?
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
                    .get(delivery_index_key(account_id, target).as_slice())?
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
                    .get(delivery_index_key(account_id, target).as_slice())?;
                let (stored_peer, author_account_id, deleted_at_ms, entry_bytes) =
                    if let Some(value) = legacy {
                        let tombstone = decode_tombstone(value.value())?;
                        (
                            tombstone.peer_account_id,
                            tombstone.author_account_id,
                            tombstone.deleted_at_ms,
                            value.value().len(),
                        )
                    } else {
                        let value = self
                            .copied_tombstones
                            .get(delivery_index_key(account_id, target).as_slice())?
                            .ok_or(MessageArchiveStoreError::Corrupt(
                                "history log names a delete the archive does not hold",
                            ))?;
                        let tombstone =
                            super::sibling_changes::decode_copied_tombstone(value.value())?;
                        (
                            tombstone.peer_account_id,
                            tombstone.author_account_id,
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
                        author_account_id,
                        target,
                        deleted_at_ms,
                    },
                    entry_bytes,
                )
            }
            LogSubject::Pin {
                account_id,
                peer_account_id,
                target,
            } => {
                let key = super::pins::key(account_id, peer_account_id, target);
                let value =
                    self.pins
                        .get(key.as_slice())?
                        .ok_or(MessageArchiveStoreError::Corrupt(
                            "history log names a pin the archive does not hold",
                        ))?;
                let pin = super::pins::decode(&key, value.value())?;
                if pin.target != target {
                    return Err(MessageArchiveStoreError::Corrupt(
                        "history log row does not match its pin",
                    ));
                }
                (
                    MessageArchiveHistoryEntry::Pin {
                        history_seq,
                        peer_account_id,
                        target: pin.target,
                        pin_delivery_id: pin.pin_delivery_id,
                        actor: pin.actor,
                        pinned: pin.pinned,
                        changed_at_ms: pin.changed_at_ms,
                    },
                    value.value().len(),
                )
            }
            LogSubject::PollDefinition {
                account_id,
                peer_account_id,
                target,
            } => {
                if !self.poll_target_is_live(account_id, peer_account_id, target)? {
                    return Err(MessageArchiveStoreError::Corrupt(
                        "history poll definition target is not live",
                    ));
                }
                let key = super::polls::target_key(account_id, peer_account_id, target);
                let value =
                    self.polls
                        .get(key.as_slice())?
                        .ok_or(MessageArchiveStoreError::Corrupt(
                            "history log names a missing poll definition",
                        ))?;
                let definition = super::polls::ArchivedPollDefinition::decode(
                    account_id,
                    peer_account_id,
                    target,
                    value.value(),
                )?;
                if definition.peer_account_id != peer_account_id {
                    return Err(MessageArchiveStoreError::Corrupt(
                        "history poll definition does not match its conversation",
                    ));
                }
                (
                    MessageArchiveHistoryEntry::Poll {
                        history_seq,
                        definition,
                    },
                    value.value().len(),
                )
            }
            LogSubject::PollVote {
                account_id,
                peer_account_id,
                target,
                voter,
            } => {
                if !self.poll_target_is_live(account_id, peer_account_id, target)? {
                    return Err(MessageArchiveStoreError::Corrupt(
                        "history poll vote target is not live",
                    ));
                }
                let key = super::polls::target_key(account_id, peer_account_id, target);
                if self.polls.get(key.as_slice())?.is_none() {
                    return Err(MessageArchiveStoreError::Corrupt(
                        "history poll vote has no definition",
                    ));
                }
                let key = super::polls::vote_key(account_id, peer_account_id, target, voter);
                let value = self.poll_votes.get(key.as_slice())?.ok_or(
                    MessageArchiveStoreError::Corrupt("history log names a missing poll vote"),
                )?;
                let vote = super::polls::ArchivedPollVote::decode(
                    account_id,
                    peer_account_id,
                    target,
                    voter,
                    value.value(),
                )?;
                (
                    MessageArchiveHistoryEntry::PollVote { history_seq, vote },
                    value.value().len(),
                )
            }
            LogSubject::PollEnd {
                account_id,
                peer_account_id,
                target,
            } => {
                if !self.poll_target_is_live(account_id, peer_account_id, target)? {
                    return Err(MessageArchiveStoreError::Corrupt(
                        "history poll end target is not live",
                    ));
                }
                let key = super::polls::target_key(account_id, peer_account_id, target);
                if self.polls.get(key.as_slice())?.is_none() {
                    return Err(MessageArchiveStoreError::Corrupt(
                        "history poll end has no definition",
                    ));
                }
                let value = self.poll_ends.get(key.as_slice())?.ok_or(
                    MessageArchiveStoreError::Corrupt("history log names a missing poll end"),
                )?;
                let end = super::polls::ArchivedPollEnd::decode(
                    account_id,
                    peer_account_id,
                    target,
                    value.value(),
                )?;
                (
                    MessageArchiveHistoryEntry::PollEnd { history_seq, end },
                    value.value().len(),
                )
            }
            LogSubject::Read {
                account_id,
                peer_account_id,
            } => {
                let table = &self.read_watermarks;
                let through_created_at_ms = table
                    .get(super::keys::conversation_key(account_id, peer_account_id).as_slice())?
                    .map(|value| value.value())
                    .filter(|through| *through > 0)
                    .ok_or(MessageArchiveStoreError::Corrupt(
                        "history log names no conversation watermark",
                    ))?;
                // A floor written before this device's clock was set back stays past it;
                // siblings must not take it past their own clock. DH-3: it goes clamped, not
                // dropped, so the cursor that moves past this entry loses no read marker.
                let through_created_at_ms = through_created_at_ms
                    .min(now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS));
                (
                    MessageArchiveHistoryEntry::Read {
                        history_seq,
                        peer_account_id,
                        through_created_at_ms,
                    },
                    8,
                )
            }
            LogSubject::SpaceReads { account_id } => {
                let reads = crate::room_scoped_read_marker::newest_read_positions(
                    &self.read_markers,
                    account_id,
                )?;
                if reads.is_empty() {
                    return Ok(None);
                }
                let bytes = reads.len() * (32 + 32 + 8 + 32);
                (
                    MessageArchiveHistoryEntry::SpaceReads {
                        history_seq,
                        account_id,
                        reads: hub_core::sibling_wake::SiblingWakeReads {
                            version: hub_core::wire::WireVersion::new(),
                            reads: hub_core::bounded::BoundedVec::new(reads)
                                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
                            ext: Default::default(),
                        },
                    },
                    bytes,
                )
            }
            LogSubject::ShareDecision {
                peer_account_id,
                request_id,
                decision,
                decided_at_ms,
                ..
            } => (
                MessageArchiveHistoryEntry::ShareDecision {
                    history_seq,
                    peer_account_id,
                    decision: hub_core::dm_history_share::DmHistoryShareDecision {
                        request_id,
                        decision:
                            hub_core::dm_history_share::DmHistoryShareDecisionCode::from_code(
                                decision,
                            )
                            .ok_or(MessageArchiveStoreError::InvalidRecord)?,
                        decided_at_ms,
                        ext: Default::default(),
                    },
                },
                SUBJECT_HEADER_BYTES + SHARE_DECISION_BODY_BYTES,
            ),
            LogSubject::AppUpdate {
                account_id,
                peer_account_id,
                instance,
                local_serial,
            } => {
                let key = crate::webxdc_state::update_key(account_id, &instance, local_serial);
                // HUNT-apps-3: an update row quarantined as unreadable (or its app started
                // fresh) is skipped, never a reason to stop serving the log.
                let Some(value) = self.webxdc_updates.get(key.as_slice())? else {
                    return Ok(None);
                };
                // Review H4: the row stays sealed; the reader opens it with its device.
                let row = value.value().to_vec();
                let bytes = row.len();
                (
                    MessageArchiveHistoryEntry::AppUpdate {
                        history_seq,
                        peer_account_id,
                        update: super::model::ArchivedAppUpdate::new(
                            account_id,
                            instance,
                            local_serial,
                            row,
                        ),
                    },
                    bytes,
                )
            }
        }))
    }
}

/// #182: removes the share-decision log row of one conversation if this device holds one. A
/// contact that ends keeps no decision that a sibling's later read could turn back into a row.
pub(crate) fn remove_dm_history_share_decision_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account_id: AccountId,
) -> Result<(), MessageArchiveStoreError> {
    let subject = LogSubject::ShareDecision {
        account_id,
        peer_account_id,
        request_id: [0; 16],
        decision: 0,
        decided_at_ms: 0,
    };
    let mut log = write.open_table(schema::MESSAGE_ARCHIVE_LOG)?;
    let Some(history_seq) = log
        .remove(log_subject_key(&subject.key_bytes()).as_slice())?
        .map(|previous| decode_sequence(previous.value()))
        .transpose()?
    else {
        return Ok(());
    };
    log.remove(log_row_key(history_seq).as_slice())?;
    Ok(())
}

/// Note 33, S3: removes one mini app update's log row and carrier intent when
/// its instance is deleted. A row that is already gone is not an error.
pub(crate) fn remove_app_update_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account_id: AccountId,
    instance: hub_core::webxdc::WebxdcInstanceId,
    local_serial: u64,
) -> Result<(), MessageArchiveStoreError> {
    let subject = LogSubject::AppUpdate {
        account_id,
        peer_account_id,
        instance,
        local_serial,
    };
    super::carrier::drop_subject_in_write(write, subject)?;
    let mut log = write.open_table(schema::MESSAGE_ARCHIVE_LOG)?;
    let Some(history_seq) = log
        .remove(log_subject_key(&subject.key_bytes()).as_slice())?
        .map(|previous| decode_sequence(previous.value()))
        .transpose()?
    else {
        return Ok(());
    };
    log.remove(log_row_key(history_seq).as_slice())?;
    Ok(())
}

/// Yapps lane 2: appends the DM history row of one stored mini app update inside the
/// update's own write (`crate::webxdc_state::append_update_in_write`).
pub(crate) fn append_app_update_log_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account_id: AccountId,
    instance: hub_core::webxdc::WebxdcInstanceId,
    local_serial: u64,
) -> Result<u64, MessageArchiveStoreError> {
    append_log_in_write(
        write,
        LogSubject::AppUpdate {
            account_id,
            peer_account_id,
            instance,
            local_serial,
        },
    )
}

/// #182: appends a share decision inside a caller's write, beside its incoming row.
pub(crate) fn append_dm_history_share_decision_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account_id: AccountId,
    decision: &hub_core::dm_history_share::DmHistoryShareDecision,
) -> Result<u64, MessageArchiveStoreError> {
    decision
        .validate_shape()
        .map_err(|_| MessageArchiveStoreError::InvalidHistoryRequest)?;
    append_log_in_write(
        write,
        LogSubject::ShareDecision {
            account_id,
            peer_account_id,
            request_id: decision.request_id,
            decision: decision.decision.code(),
            decided_at_ms: decision.decided_at_ms,
        },
    )
}

/// When a mini app update refused for a full route may be written again: the route drains as
/// its friend comes back, so a Yapp waits a little and tries again.
const APP_UPDATE_ROUTE_FULL_RETRY_MS: u64 = 30_000;

impl MessageArchiveRepository<'_> {
    /// This device's DM history log: its id and the newest sequence it allocated, 0 for a log
    /// that never held a row.
    pub fn history_log(&self) -> Result<(DmHistoryLogId, u64), MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        let meta = load_log_meta(&read.open_table(schema::MESSAGE_ARCHIVE_LOG_META)?)?;
        Ok((meta.log_id, meta.head_seq()))
    }

    /// Note 33, S3: append one mini app update this device authored, with its
    /// DM history row and its sibling carrier intent, in one write. The
    /// instance's next author sequence is allocated here; a gap never reuses a
    /// sequence, so a receiver's dedupe index stays exact. A `checkpoint` update releases
    /// every earlier update of this device in the instance
    /// ([`hub_core::webxdc::WEBXDC_UPDATE_EXT_CHECKPOINT`]); any other names the device's
    /// newest checkpoint. The friend packet the update owes is kept in the same write
    /// ([`crate::WebxdcOwedPacket`]), and the accepted update `accepted` it authors goes.
    #[allow(clippy::too_many_arguments)]
    pub fn author_app_update(
        &self,
        account: AccountId,
        peer: AccountId,
        instance: &hub_core::webxdc::WebxdcInstanceId,
        author_device: hub_core::ids::DeviceId,
        webxdc_key: &hub_crypto::WebxdcStorageKey,
        payload: Vec<u8>,
        summary: String,
        seen: Vec<hub_core::webxdc::WebxdcSeen>,
        checkpoint: bool,
        created_at_ms: u64,
        accepted: Option<u64>,
    ) -> Result<crate::WebxdcAuthorOutcome, MessageArchiveStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let mark = super::carrier::carrier_mark_in_write(&write)?;
        let record = {
            let table = write.open_table(schema::WEBXDC_INSTANCES)?;
            table
                .get(crate::webxdc_state::instance_key(account, instance).as_slice())?
                .map(|value| crate::webxdc_state::decode_instance(value.value()))
                .transpose()?
        };
        let Some(record) = record else {
            return Ok(crate::WebxdcAuthorOutcome::UnknownInstance);
        };
        if record.account != account || record.dm_peer() != Some(peer) {
            return Err(MessageArchiveStoreError::InvalidHistoryRequest);
        }
        let author_serial = record.next_sequence;
        // HUNT-apps-2, review 5.2: the sliding window every friend's device judges this
        // device's updates by holds here first, so the author never keeps an update its friend
        // drops: a write past it is refused before anything is stored.
        if let Some(retry_at_ms) = crate::webxdc_state::dm_author_paced_until_in_write(
            &write,
            account,
            instance,
            author_device,
            created_at_ms,
        )? {
            return Ok(crate::WebxdcAuthorOutcome::TooFast { retry_at_ms });
        }
        // A friend offline for hours must not collect every update a busy Yapp writes, and app
        // traffic never takes the outbox room the user's own messages need: past the route's
        // share, or the outbox's headroom, the Yapp is told to slow down before anything is
        // stored. Packets still owed to the friend count as the route's.
        if crate::webxdc_state::owed_packets_in_write(
            &write,
            account,
            peer,
            crate::outbox::APP_UPDATE_ROUTE_PENDING,
        )? >= crate::outbox::APP_UPDATE_ROUTE_PENDING
            || !crate::outbox::app_update_has_room_in_write(&write, account, peer)
                .map_err(|error| MessageArchiveStoreError::Outbox(Box::new(error)))?
        {
            return Ok(crate::WebxdcAuthorOutcome::TooFast {
                retry_at_ms: created_at_ms.saturating_add(APP_UPDATE_ROUTE_FULL_RETRY_MS),
            });
        }
        let checkpoint = crate::webxdc_state::own_checkpoint_in_write(
            &write,
            account,
            instance,
            author_device,
            author_serial,
            checkpoint,
        )?;
        let outcome = crate::webxdc_state::append_update_in_write(
            &write,
            webxdc_key,
            account,
            instance,
            account,
            author_device,
            author_serial,
            payload,
            summary,
            seen,
            checkpoint,
            created_at_ms,
            None,
        )?;
        let serial = match outcome {
            crate::WebxdcUpdateOutcome::Inserted { serial } => serial,
            crate::WebxdcUpdateOutcome::UnknownInstance => {
                return Ok(crate::WebxdcAuthorOutcome::UnknownInstance);
            }
            crate::WebxdcUpdateOutcome::Duplicate => {
                return Ok(crate::WebxdcAuthorOutcome::Duplicate);
            }
            crate::WebxdcUpdateOutcome::Conflict => {
                return Ok(crate::WebxdcAuthorOutcome::Conflict);
            }
            crate::WebxdcUpdateOutcome::InvalidPayload => {
                return Ok(crate::WebxdcAuthorOutcome::InvalidUpdate);
            }
            crate::WebxdcUpdateOutcome::Full => {
                return Ok(crate::WebxdcAuthorOutcome::Full);
            }
            // The instance was read above, so a local author can never be pending, and its
            // own updates are paced above, not by the friend rule.
            // A purge marker is set only in a Space instance, never in a DM.
            // It names this device's own newest checkpoint, so none releases it.
            crate::WebxdcUpdateOutcome::Pending
            | crate::WebxdcUpdateOutcome::TooFast
            | crate::WebxdcUpdateOutcome::WrittenWhileBlocked
            | crate::WebxdcUpdateOutcome::Purged
            | crate::WebxdcUpdateOutcome::Released => {
                return Ok(crate::WebxdcAuthorOutcome::UnknownInstance);
            }
        };
        // Re-read: the append above advanced the local serial and the counters.
        let fresh = {
            let table = write.open_table(schema::WEBXDC_INSTANCES)?;
            table
                .get(crate::webxdc_state::instance_key(account, instance).as_slice())?
                .map(|value| crate::webxdc_state::decode_instance(value.value()))
                .transpose()?
                .ok_or(MessageArchiveStoreError::PreparedStateChanged)?
        };
        crate::webxdc_state::note_dm_author_update_in_write(
            &write,
            account,
            instance,
            author_device,
            created_at_ms,
        )?;
        let mut fresh = fresh;
        fresh.next_sequence = author_serial
            .checked_add(1)
            .ok_or(MessageArchiveStoreError::SequenceExhausted)?;
        write.open_table(schema::WEBXDC_INSTANCES)?.insert(
            crate::webxdc_state::instance_key(account, instance).as_slice(),
            crate::webxdc_state::encode_instance(&fresh)?.as_slice(),
        )?;
        // The append above wrote the update's history row; this device authored it, so its
        // siblings are owed a carrier copy.
        let subject = LogSubject::AppUpdate {
            account_id: account,
            peer_account_id: peer,
            instance: *instance,
            local_serial: serial,
        };
        super::carrier::note_subject_in_write(&write, mark, subject, created_at_ms)?;
        let update = {
            let table = write.open_table(schema::WEBXDC_UPDATES)?;
            table
                .get(crate::webxdc_state::update_key(account, instance, serial).as_slice())?
                .map(|value| {
                    crate::webxdc_state::decode_update(value.value(), webxdc_key, account, instance)
                })
                .transpose()?
                .ok_or(MessageArchiveStoreError::Corrupt(
                    "authored mini app update row is missing",
                ))?
        };
        let body = hub_core::webxdc::DirectMessageAppUpdate::encode(
            *instance,
            update.author_serial,
            update.payload.as_slice(),
            update.summary.as_str(),
            update.seen.clone(),
            update.checkpoint,
        )
        .map_err(|_| MessageArchiveStoreError::InvalidHistoryRequest)?;
        crate::webxdc_state::owe_packet_in_write(
            &write,
            webxdc_key,
            account,
            peer,
            instance,
            update.author_serial,
            created_at_ms,
            &body,
        )?;
        if let Some(seq) = accepted {
            crate::webxdc_state::remove_accepted_in_write(&write, account, instance, seq)?;
        }
        write.commit()?;
        Ok(crate::WebxdcAuthorOutcome::Authored { update, body })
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
        let read = self.store.database().begin_read()?;
        let meta = load_log_meta(&read.open_table(schema::MESSAGE_ARCHIVE_LOG_META)?)?;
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
        let log = read.open_table(schema::MESSAGE_ARCHIVE_LOG)?;
        let tables = HistoryEntryTables::open(&read)?;
        let start = log_row_key(after_seq + 1);
        let end = log_row_key(u64::MAX);
        let mut consumed = after_seq;
        let mut bytes = 0_usize;
        for row in log.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = row?;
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
        let read = self.store.database().begin_read()?;
        let cursors = read.open_table(schema::MESSAGE_ARCHIVE_CURSORS)?;
        let stored = cursors
            .get(history_cursor_key(account_id, device_id).as_slice())?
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
        let write = crate::durable_write(&self.store.database())?;
        let seq = record_cursor_in_write(
            &write,
            account_id,
            device_id,
            device_generation,
            log_id,
            seq,
        )?;
        write.commit()?;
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
    let mut cursors = write.open_table(schema::MESSAGE_ARCHIVE_CURSORS)?;
    let stored = cursors
        .get(key.as_slice())?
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
    cursors.insert(key.as_slice(), encode_history_cursor(cursor).as_slice())?;
    drop(cursors);
    Ok(seq)
}
