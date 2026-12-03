//! The sibling mailbox carrier's intents (P-SIBLING-MAILBOX-CARRIER, section 3): the DM changes
//! this device authored that still owe its siblings a mailbox copy.
//!
//! A local change notes its intent in the same write that appends its history log row, when the
//! app asks it to carry the change (`carry_to_siblings`: the current own manifest lists another
//! active device). The local changes are a sent DM, an edit, a delete and an own reaction (the
//! outbox enqueue, beside the archive change), a read marker
//! ([`MessageArchiveRepository::mark_read_through_with_outcome_at`]), and the account's Space
//! read positions ([`MessageArchiveRepository::note_space_reads`]). Packet admission, copied
//! (sibling) admission and parked replay never note one: a row this device did not author is its
//! author's to carry. An intent is noted only for a log row the change appended in that very
//! write ([`CarrierMark`]), so a change that appended none (an older reaction, a read marker that
//! did not move) notes nothing.
//!
//! One intent per log subject: a newer local event for the same subject replaces it, under the
//! subject's new `history_seq` and the next revision. At most [`DM_SIBLING_CARRIER_MAX_INTENTS`]
//! intents are kept; the next one drops the one with the lowest `history_seq`, which live sync
//! still carries. Two tables hold them:
//!
//! - `dm_sibling_carrier`: the subject's log encoding -> `{history_seq, revision,
//!   created_at_ms}`; and, under [`CARRIER_META_KEY`], which no subject encoding equals, this
//!   device's carrier key and next revision, created by the first intent;
//! - `dm_sibling_carrier_order`: `history_seq` (eight bytes, big-endian) -> the subject's log
//!   encoding, the order the worker reads them in.
//!
//! The worker (hub-app) reads the intents oldest first ([`MessageArchiveRepository::
//! carrier_intents`]), the entry each carries while its subject's log row is still the intent's
//! ([`MessageArchiveRepository::carrier_entry`]), and settles one by compare-and-delete once the
//! mailbox accepted its copy, its row moved on, or every sibling holds it
//! ([`MessageArchiveRepository::settle_carrier`]).
//!
//! The carrier is a convenience over live sync, so its rows never fail the change they ride
//! with: a write that meets a carrier row that does not decode, or does not match its index,
//! drops it (a damaged carrier key is replaced, which gives every subject a new delivery id), and
//! a read skips it.

use hub_core::{
    dm_history::DmHistoryEntryKind,
    ids::{AccountId, DeliveryId},
};
use hub_crypto::{EntropySource, OsEntropy};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::schema;

use super::{
    admission::PreparedDirectMessage,
    codec::{CHECKSUM_BYTES, SliceReader, checksum},
    history::{HistoryEntryTables, LogSubject, load_log_meta},
    keys::{decode_sequence, log_subject_key},
    model::{MessageArchiveHistoryEntry, MessageArchiveRepository, MessageArchiveStoreError},
};
pub(crate) mod mailbox;

/// The most carrier intents one device keeps; the next one drops the one with the lowest
/// `history_seq`.
///
/// bound: live -- a ring: the oldest row goes when a new one comes.
pub const DM_SIBLING_CARRIER_MAX_INTENTS: usize = 1_024;

/// The carrier key and revision counter's row of `dm_sibling_carrier`. A subject's log encoding
/// starts with its kind, never 0, and is at least 65 bytes long.
const CARRIER_META_KEY: &[u8] = &[0];
const CARRIER_KEY_BYTES: usize = 32;
const VALUE_VERSION: u16 = 1;
const INTENT_BYTES: usize = 2 + 8 + 4 + 8 + CHECKSUM_BYTES;
const META_BYTES: usize = 2 + CARRIER_KEY_BYTES + 4 + CHECKSUM_BYTES;
const INTENT_CHECKSUM_CONTEXT: &str = "hub.dm-sibling-carrier-intent.v1";
const META_CHECKSUM_CONTEXT: &str = "hub.dm-sibling-carrier-meta.v1";
/// The domain of a copy's delivery id, keyed with the carrier key over this tag and the
/// subject's log encoding (P-SIBLING-MAILBOX-CARRIER, section 2).
const CARRIER_DELIVERY_DOMAIN: &[u8] = b"hub.dm-sibling-copy.delivery.v1";

/// What one carrier intent is about: a subject of this device's history log -- a DM, the newest
/// edit of one, its delete, one own reaction, or a conversation's read marker. The
/// store makes it; its log encoding is what the copy's delivery id is derived from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmSiblingCarrierSubject(LogSubject);

impl DmSiblingCarrierSubject {
    /// The local account whose archive the subject is in.
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.0.account_id()
    }

    /// The conversation's peer.
    #[must_use]
    pub const fn peer_account_id(&self) -> AccountId {
        match self.0 {
            LogSubject::Reaction {
                peer_account_id, ..
            }
            | LogSubject::Message {
                peer_account_id, ..
            }
            | LogSubject::Edit {
                peer_account_id, ..
            }
            | LogSubject::Delete {
                peer_account_id, ..
            }
            | LogSubject::Read {
                peer_account_id, ..
            }
            | LogSubject::Pin {
                peer_account_id, ..
            }
            | LogSubject::PollDefinition {
                peer_account_id, ..
            }
            | LogSubject::PollVote {
                peer_account_id, ..
            }
            | LogSubject::PollEnd {
                peer_account_id, ..
            }
            | LogSubject::ShareDecision {
                peer_account_id, ..
            }
            | LogSubject::AppUpdate {
                peer_account_id, ..
            } => peer_account_id,
            // The Space reads row is about no conversation: it names the account itself.
            LogSubject::SpaceReads { account_id } => account_id,
        }
    }

    /// The kind of history entry the subject's row is.
    #[must_use]
    pub const fn kind(&self) -> DmHistoryEntryKind {
        match self.0 {
            LogSubject::Reaction { .. } => DmHistoryEntryKind::REACTION,
            LogSubject::Message { .. } => DmHistoryEntryKind::MESSAGE,
            LogSubject::Edit { .. } => DmHistoryEntryKind::EDIT,
            LogSubject::Delete { .. } => DmHistoryEntryKind::DELETE,
            LogSubject::Read { .. } => DmHistoryEntryKind::READ,
            LogSubject::Pin { .. } => DmHistoryEntryKind::PIN,
            LogSubject::PollDefinition { .. } => DmHistoryEntryKind::POLL,
            LogSubject::PollVote { .. } => DmHistoryEntryKind::POLL_VOTE,
            LogSubject::PollEnd { .. } => DmHistoryEntryKind::POLL_END,
            LogSubject::ShareDecision { .. } => DmHistoryEntryKind::SHARE_DECISION,
            LogSubject::AppUpdate { .. } => DmHistoryEntryKind::APP_UPDATE,
            LogSubject::SpaceReads { .. } => DmHistoryEntryKind::SPACE_READS,
        }
    }

    /// The subject's log encoding.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        self.0.encode()
    }
}

/// One change this device authored that still owes its siblings a mailbox copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmSiblingCarrierIntent {
    pub subject: DmSiblingCarrierSubject,
    /// The subject's history log row when the intent was written: the copy carries the entry
    /// while the subject's current row is still this one.
    pub history_seq: u64,
    /// The device's carrier revision taken when the intent was written: nonzero, and higher for
    /// every later intent. The copy's delivery revision and packet sequence.
    pub revision: u32,
    /// When the intent was written, by this device's clock.
    pub created_at_ms: u64,
    /// The copy's delivery id ([`MessageArchiveRepository::carrier_delivery_id`]).
    pub delivery_id: DeliveryId,
}

/// Where the history log stood when a local change began its write: a row the change appends
/// gets this sequence or a later one.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CarrierMark {
    next_seq: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StoredIntent {
    history_seq: u64,
    revision: u32,
    created_at_ms: u64,
}

#[derive(Clone, Copy)]
struct CarrierMeta {
    key: [u8; CARRIER_KEY_BYTES],
    next_revision: u32,
}

/// Marks the history log before a local change in `write`.
pub(crate) fn carrier_mark_in_write(
    write: &redb::WriteTransaction,
) -> Result<CarrierMark, MessageArchiveStoreError> {
    let meta = load_log_meta(&write.open_table(schema::MESSAGE_ARCHIVE_LOG_META)?)?;
    Ok(CarrierMark {
        next_seq: meta.next_seq,
    })
}

/// Notes the intent of the DM change `prepared` applied in `write` after `mark`: the outbox
/// enqueue's own send, edit, delete or reaction. Returns whether one was noted.
pub(crate) fn note_carrier_in_write(
    write: &redb::WriteTransaction,
    mark: CarrierMark,
    prepared: &PreparedDirectMessage,
    created_at_ms: u64,
) -> Result<bool, MessageArchiveStoreError> {
    note_subject_in_write(write, mark, prepared.log_subject()?, created_at_ms)
}

/// Notes `subject`'s intent when the change in `write` after `mark` appended its log row, under
/// the next revision, replacing the subject's older intent and keeping at most
/// [`DM_SIBLING_CARRIER_MAX_INTENTS`]. Returns whether one was noted.
pub(super) fn note_subject_in_write(
    write: &redb::WriteTransaction,
    mark: CarrierMark,
    subject: LogSubject,
    created_at_ms: u64,
) -> Result<bool, MessageArchiveStoreError> {
    if created_at_ms == 0 {
        return Err(MessageArchiveStoreError::InvalidHistoryRequest);
    }
    let encoded = subject.encode();
    let history_seq = write
        .open_table(schema::MESSAGE_ARCHIVE_LOG)?
        .get(log_subject_key(&encoded).as_slice())?
        .map(|value| decode_sequence(value.value()))
        .transpose()?;
    let Some(history_seq) = history_seq.filter(|seq| *seq >= mark.next_seq) else {
        return Ok(false);
    };
    let mut intents = write.open_table(schema::DM_SIBLING_CARRIER)?;
    let mut order = write.open_table(schema::DM_SIBLING_CARRIER_ORDER)?;
    let revision = take_revision(&mut intents)?;
    let replaced = intents
        .remove(encoded.as_slice())?
        .map(|value| decode_intent(value.value()));
    if let Some(Ok(replaced)) = replaced {
        remove_order_row_naming(&mut order, replaced.history_seq, &encoded)?;
    }
    // A row already under this sequence names a subject whose intent outlived a rebuilt log: it
    // can no longer be carried.
    let stale = order
        .insert(history_seq.to_be_bytes().as_slice(), encoded.as_slice())?
        .map(|value| value.value().to_vec());
    if let Some(stale) = stale.filter(|stale| *stale != encoded) {
        remove_intent_at(&mut intents, &stale, history_seq)?;
    }
    intents.insert(
        encoded.as_slice(),
        encode_intent(StoredIntent {
            history_seq,
            revision,
            created_at_ms,
        })
        .as_slice(),
    )?;
    while order.len()? > DM_SIBLING_CARRIER_MAX_INTENTS as u64 {
        let oldest = order
            .pop_first()?
            .map(|(key, value)| (key.value().to_vec(), value.value().to_vec()));
        let Some((key, subject)) = oldest else {
            break;
        };
        if let Ok(oldest_seq) = decode_order_key(&key) {
            remove_intent_at(&mut intents, &subject, oldest_seq)?;
        }
    }
    Ok(true)
}

/// Drops the intent of `subject`, if this device holds one, with its order row.
pub(super) fn drop_subject_in_write(
    write: &redb::WriteTransaction,
    subject: LogSubject,
) -> Result<(), MessageArchiveStoreError> {
    let encoded = subject.encode();
    let mut intents = write.open_table(schema::DM_SIBLING_CARRIER)?;
    let stored = intents
        .remove(encoded.as_slice())?
        .map(|value| decode_intent(value.value()));
    if let Some(Ok(stored)) = stored {
        let mut order = write.open_table(schema::DM_SIBLING_CARRIER_ORDER)?;
        remove_order_row_naming(&mut order, stored.history_seq, &encoded)?;
    }
    Ok(())
}

/// Drops every intent and keeps the carrier key and revision counter: the archive repair's new
/// history log renumbers every subject, so no intent names a row of it.
pub(super) fn drop_all_in_write(
    write: &redb::WriteTransaction,
) -> Result<(), MessageArchiveStoreError> {
    write
        .open_table(schema::DM_SIBLING_CARRIER)?
        .retain(|key, _| key == CARRIER_META_KEY)?;
    write
        .open_table(schema::DM_SIBLING_CARRIER_ORDER)?
        .retain(|_, _| false)?;
    Ok(())
}

/// The next revision, taken from the carrier's meta row, which is created with a new random key
/// when absent or damaged.
fn take_revision(
    intents: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
) -> Result<u32, MessageArchiveStoreError> {
    let meta = intents
        .get(CARRIER_META_KEY)?
        .and_then(|value| decode_meta(value.value()).ok());
    let meta = match meta {
        Some(meta) => meta,
        None => {
            let mut key = [0; CARRIER_KEY_BYTES];
            while key == [0; CARRIER_KEY_BYTES] {
                OsEntropy.fill(&mut key)?;
            }
            CarrierMeta {
                key,
                next_revision: 1,
            }
        }
    };
    let revision = meta.next_revision;
    let next_revision = revision
        .checked_add(1)
        .ok_or(MessageArchiveStoreError::SequenceExhausted)?;
    intents.insert(
        CARRIER_META_KEY,
        encode_meta(CarrierMeta {
            key: meta.key,
            next_revision,
        })
        .as_slice(),
    )?;
    Ok(revision)
}

/// Removes the order row at `history_seq` when it names `subject`.
fn remove_order_row_naming(
    order: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    history_seq: u64,
    subject: &[u8],
) -> Result<(), MessageArchiveStoreError> {
    let key = history_seq.to_be_bytes();
    let names = order
        .get(key.as_slice())?
        .is_some_and(|value| value.value() == subject);
    if names {
        order.remove(key.as_slice())?;
    }
    Ok(())
}

/// Removes `subject`'s intent when it is the one at `history_seq`, or does not decode.
fn remove_intent_at(
    intents: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    subject: &[u8],
    history_seq: u64,
) -> Result<(), MessageArchiveStoreError> {
    if subject == CARRIER_META_KEY {
        return Ok(());
    }
    let at = intents
        .get(subject)?
        .map(|value| decode_intent(value.value()));
    if matches!(at, Some(Err(_)))
        || matches!(at, Some(Ok(intent)) if intent.history_seq == history_seq)
    {
        intents.remove(subject)?;
    }
    Ok(())
}

impl MessageArchiveRepository<'_> {
    /// Moves `account_id`'s Space reads row to the head of the history log, so live sync and
    /// the carrier serve the newest read positions (owner decision 2026-11-21), and with
    /// `carry_to_siblings` notes its carrier intent, replacing an older one: one latest-state
    /// copy per account change, never a log of reads. One durable write; returns whether an
    /// intent was noted.
    pub fn note_space_reads(
        &self,
        account_id: AccountId,
        carry_to_siblings: bool,
        now_ms: u64,
    ) -> Result<bool, MessageArchiveStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let mark = carrier_mark_in_write(&write)?;
        let subject = LogSubject::SpaceReads { account_id };
        super::history::append_log_in_write(&write, subject)?;
        let noted = carry_to_siblings && note_subject_in_write(&write, mark, subject, now_ms)?;
        write.commit()?;
        Ok(noted)
    }

    /// `account_id`'s carrier intents after `after_seq`, by ascending `history_seq`: at most
    /// `limit`, between 1 and [`DM_SIBLING_CARRIER_MAX_INTENTS`]. Each names its copy's delivery
    /// id. A row that does not decode or does not match its index is skipped.
    pub fn carrier_intents(
        &self,
        account_id: AccountId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<DmSiblingCarrierIntent>, MessageArchiveStoreError> {
        if !(1..=DM_SIBLING_CARRIER_MAX_INTENTS).contains(&limit) {
            return Err(MessageArchiveStoreError::InvalidHistoryRequest);
        }
        let mut intents = Vec::new();
        if after_seq == u64::MAX {
            return Ok(intents);
        }
        let read = self.store.database().begin_read()?;
        let rows = read.open_table(schema::DM_SIBLING_CARRIER)?;
        let Some(meta) = load_meta(&rows)? else {
            return Ok(intents);
        };
        let order = read.open_table(schema::DM_SIBLING_CARRIER_ORDER)?;
        let start = (after_seq + 1).to_be_bytes();
        for row in order.range::<&[u8]>(start.as_slice()..)? {
            let (key, value) = row?;
            let Ok(history_seq) = decode_order_key(key.value()) else {
                continue;
            };
            let Ok(subject) = LogSubject::decode(value.value()) else {
                continue;
            };
            if subject.account_id() != account_id {
                continue;
            }
            let stored = rows
                .get(value.value())?
                .map(|stored| decode_intent(stored.value()));
            let Some(Ok(stored)) = stored else {
                continue;
            };
            if stored.history_seq != history_seq {
                continue;
            }
            intents.push(DmSiblingCarrierIntent {
                subject: DmSiblingCarrierSubject(subject),
                history_seq,
                revision: stored.revision,
                created_at_ms: stored.created_at_ms,
                delivery_id: delivery_id(&meta.key, value.value()),
            });
            if intents.len() == limit {
                break;
            }
        }
        Ok(intents)
    }

    /// The history entry `intent` carries, exactly as a live session's page serves it, while its
    /// subject's current log row is still the intent's. `None` when the row is gone, or another
    /// event moved the subject to a newer row: the intent is then dropped with
    /// [`Self::settle_carrier`].
    pub fn carrier_entry(
        &self,
        intent: &DmSiblingCarrierIntent,
    ) -> Result<Option<MessageArchiveHistoryEntry>, MessageArchiveStoreError> {
        self.carrier_entry_at(intent, super::sibling_changes::local_now_ms()?)
    }

    /// [`Self::carrier_entry`] at `now_ms`: a read marker past it and the allowed skew is
    /// never carried, as a live page never serves one.
    pub fn carrier_entry_at(
        &self,
        intent: &DmSiblingCarrierIntent,
        now_ms: u64,
    ) -> Result<Option<MessageArchiveHistoryEntry>, MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        let current = read
            .open_table(schema::MESSAGE_ARCHIVE_LOG)?
            .get(log_subject_key(&intent.subject.encode()).as_slice())?
            .map(|value| decode_sequence(value.value()))
            .transpose()?;
        if current != Some(intent.history_seq) {
            return Ok(None);
        }
        Ok(HistoryEntryTables::open(&read)?
            .entry(intent.history_seq, intent.subject.0, now_ms)?
            .map(|(entry, _)| entry))
    }

    /// Settles `subject`'s intent written under `revision`: deletes it in one durable write and
    /// returns true, or returns false and changes nothing when the subject's intent is gone or a
    /// newer local event replaced it meanwhile (compare-and-delete). The worker settles an
    /// intent once the mailbox accepted its copy, its subject's row moved on, or every current
    /// sibling holds the row.
    pub fn settle_carrier(
        &self,
        subject: &DmSiblingCarrierSubject,
        revision: u32,
    ) -> Result<bool, MessageArchiveStoreError> {
        let encoded = subject.encode();
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut intents = write.open_table(schema::DM_SIBLING_CARRIER)?;
            let stored = intents
                .get(encoded.as_slice())?
                .map(|value| decode_intent(value.value()));
            let Some(Ok(stored)) = stored else {
                return Ok(false);
            };
            if stored.revision != revision {
                return Ok(false);
            }
            intents.remove(encoded.as_slice())?;
            let mut order = write.open_table(schema::DM_SIBLING_CARRIER_ORDER)?;
            remove_order_row_naming(&mut order, stored.history_seq, &encoded)?;
        }
        write.commit()?;
        Ok(true)
    }

    /// The delivery id of `subject`'s copies from this device: the first 16 bytes of BLAKE3
    /// keyed with the device's carrier key over `hub.dm-sibling-copy.delivery.v1` and the
    /// subject's log encoding. Stable per subject, so the mailbox replaces an older revision;
    /// keyed, so the mailbox cannot link it to the DM's own delivery id. `None` while this
    /// device never wrote an intent and so has no carrier key.
    pub fn carrier_delivery_id(
        &self,
        subject: &DmSiblingCarrierSubject,
    ) -> Result<Option<DeliveryId>, MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        let rows = read.open_table(schema::DM_SIBLING_CARRIER)?;
        Ok(load_meta(&rows)?.map(|meta| delivery_id(&meta.key, &subject.encode())))
    }
}

fn load_meta(
    rows: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<Option<CarrierMeta>, MessageArchiveStoreError> {
    Ok(rows
        .get(CARRIER_META_KEY)?
        .and_then(|value| decode_meta(value.value()).ok()))
}

fn delivery_id(key: &[u8; CARRIER_KEY_BYTES], subject: &[u8]) -> DeliveryId {
    let mut hasher = blake3::Hasher::new_keyed(key);
    hasher.update(CARRIER_DELIVERY_DOMAIN);
    hasher.update(subject);
    let mut id = [0; DeliveryId::BYTE_LEN];
    id.copy_from_slice(&hasher.finalize().as_bytes()[..DeliveryId::BYTE_LEN]);
    DeliveryId::from_bytes(id)
}

fn decode_order_key(key: &[u8]) -> Result<u64, MessageArchiveStoreError> {
    decode_sequence(key)
}

fn encode_intent(intent: StoredIntent) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(INTENT_BYTES);
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&intent.history_seq.to_be_bytes());
    encoded.extend_from_slice(&intent.revision.to_be_bytes());
    encoded.extend_from_slice(&intent.created_at_ms.to_be_bytes());
    let checksum = checksum(INTENT_CHECKSUM_CONTEXT, &encoded);
    encoded.extend_from_slice(checksum.as_bytes());
    encoded
}

fn decode_intent(encoded: &[u8]) -> Result<StoredIntent, MessageArchiveStoreError> {
    if encoded.len() != INTENT_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let body_len = encoded.len() - CHECKSUM_BYTES;
    if checksum(INTENT_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes() != &encoded[body_len..] {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut reader = SliceReader::new(&encoded[..body_len]);
    if reader.u16()? != VALUE_VERSION {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let intent = StoredIntent {
        history_seq: reader.u64()?,
        revision: reader.u32()?,
        created_at_ms: reader.u64()?,
    };
    if intent.history_seq == 0
        || intent.revision == 0
        || intent.created_at_ms == 0
        || reader.remaining() != 0
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(intent)
}

fn encode_meta(meta: CarrierMeta) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(META_BYTES);
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&meta.key);
    encoded.extend_from_slice(&meta.next_revision.to_be_bytes());
    let checksum = checksum(META_CHECKSUM_CONTEXT, &encoded);
    encoded.extend_from_slice(checksum.as_bytes());
    encoded
}

fn decode_meta(encoded: &[u8]) -> Result<CarrierMeta, MessageArchiveStoreError> {
    if encoded.len() != META_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let body_len = encoded.len() - CHECKSUM_BYTES;
    if checksum(META_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes() != &encoded[body_len..] {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut reader = SliceReader::new(&encoded[..body_len]);
    if reader.u16()? != VALUE_VERSION {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let meta = CarrierMeta {
        key: reader.array()?,
        next_revision: reader.u32()?,
    };
    if meta.key == [0; CARRIER_KEY_BYTES] || meta.next_revision == 0 || reader.remaining() != 0 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(meta)
}
