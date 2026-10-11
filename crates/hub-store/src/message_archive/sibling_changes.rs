//! Durable effects of authenticated current-sibling history entries (MD5).

use hub_core::{
    dm_history::{DmHistoryDelete, DmHistoryEdit},
    ids::{AccountId, DeliveryId},
    limits::ALLOWED_CLOCK_SKEW_MS,
    wire::ActivityDirection,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, LocalMessageDirection};
use redb::{ReadableTable, ReadableTableMetadata};

use crate::{StoreError, StoreResult, schema};

use super::{
    changes::{
        ChangeOutcome, EditChange, apply_edit_in_write, prepare_edit, record_in_write,
        tombstone_in_write,
    },
    codec::{CHECKSUM_BYTES, SliceReader, checksum, decode_record},
    history::{LogSubject, append_log_in_write},
    keys::{
        CONVERSATION_KEY_BYTES, conversation_index_key, conversation_key,
        decode_conversation_index_key, delivery_index_key, record_key, validate_conversation,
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
/// The incoming tip table's marker row: this store held records before schema 98, so a missing
/// tip proves nothing about a conversation's older incoming messages. Its key cannot collide
/// with a conversation key, which is `CONVERSATION_KEY_BYTES` wide.
const LEGACY_INCOMING_TIPS_KEY: &[u8] = b"legacy";
const INCOMING_TIP_BYTES: usize = 17;
/// The copied-tombstone retention window (ADR 0056 rule 3): each conversation keeps at most
/// this many rows, the oldest dropped. A sibling page that carries a target message carries
/// its delete too, so a re-import restores a dropped row identically.
pub(super) const COPIED_TOMBSTONE_WINDOW: usize = 1_024;

/// A conversation's incoming tip (schema 98): the highest admitted incoming sequence, and the
/// bounded creation time over the incoming the tip covers. `grounded` proves that the cache
/// summarizes all currently held incoming records; merges preserve that proof, never create it.
/// Legacy rows and invalidated caches are grounded by one exact conversation scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct IncomingTip {
    pub seq: u64,
    pub prefix_max_created_ms: u64,
    pub grounded: bool,
}

fn encode_incoming_tip(tip: IncomingTip) -> [u8; INCOMING_TIP_BYTES] {
    let mut encoded = [0; INCOMING_TIP_BYTES];
    encoded[..8].copy_from_slice(&tip.seq.to_le_bytes());
    encoded[8..16].copy_from_slice(&tip.prefix_max_created_ms.to_le_bytes());
    encoded[16] = u8::from(tip.grounded);
    encoded
}

fn decode_incoming_tip(encoded: &[u8]) -> Result<IncomingTip, MessageArchiveStoreError> {
    if encoded.len() != INCOMING_TIP_BYTES && encoded.len() != 16 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let tip = IncomingTip {
        seq: u64::from_le_bytes(encoded[..8].try_into().expect("split at 8")),
        prefix_max_created_ms: u64::from_le_bytes(encoded[8..16].try_into().expect("split at 8")),
        // A legacy cache cannot prove that all pre-98 records contributed. Reground it once.
        grounded: match encoded.get(16) {
            Some(0) | None => false,
            Some(1) => true,
            _ => return Err(MessageArchiveStoreError::InvalidRecord),
        },
    };
    if tip.seq == 0 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(tip)
}

/// The conversation's incoming tip. A row that does not decode reads as an ungrounded tip with
/// sequence 0: the tip is a derived cache and the exact scan regrounds it, but an unreadable row
/// may have summarized older incoming records, so it never reads as absent and an admission
/// never replaces it with a grounded tip.
pub(super) fn incoming_tip_in_write(
    write: &redb::WriteTransaction,
    conversation: [u8; CONVERSATION_KEY_BYTES],
) -> Result<Option<IncomingTip>, MessageArchiveStoreError> {
    Ok(write
        .open_table(schema::MESSAGE_ARCHIVE_INCOMING_TIPS)
        .map_err(StoreError::from)?
        .get(conversation.as_slice())
        .map_err(StoreError::from)?
        .map(|value| {
            decode_incoming_tip(value.value()).unwrap_or(IncomingTip {
                seq: 0,
                prefix_max_created_ms: 0,
                grounded: false,
            })
        }))
}

fn write_incoming_tip_in_write(
    write: &redb::WriteTransaction,
    conversation: [u8; CONVERSATION_KEY_BYTES],
    tip: Option<IncomingTip>,
) -> Result<(), MessageArchiveStoreError> {
    let mut table = write
        .open_table(schema::MESSAGE_ARCHIVE_INCOMING_TIPS)
        .map_err(StoreError::from)?;
    match tip {
        Some(tip) => {
            table
                .insert(conversation.as_slice(), encode_incoming_tip(tip).as_slice())
                .map_err(StoreError::from)?;
        }
        None => {
            table
                .remove(conversation.as_slice())
                .map_err(StoreError::from)?;
        }
    }
    Ok(())
}

pub(super) fn invalidate_incoming_tip_in_write(
    write: &redb::WriteTransaction,
    conversation: [u8; CONVERSATION_KEY_BYTES],
) -> Result<(), MessageArchiveStoreError> {
    // An ungrounded tip, an unreadable row included, is left as it is.
    if let Some(mut tip) = incoming_tip_in_write(write, conversation)?
        && tip.grounded
    {
        tip.grounded = false;
        write_incoming_tip_in_write(write, conversation, Some(tip))?;
    }
    Ok(())
}

/// The local wall clock in Unix milliseconds, the time a local mutation is admitted at.
pub(super) fn local_now_ms() -> Result<u64, MessageArchiveStoreError> {
    use hub_core::time::{ClockError, unix_now_ms};
    unix_now_ms().map_err(|error| match error {
        ClockError::BeforeEpoch => MessageArchiveStoreError::Clock,
        ClockError::Overflow => MessageArchiveStoreError::ClockOutOfRange,
    })
}

pub(super) fn bounded_record_time(created_at_ms: u64, admitted_at_ms: u64) -> u64 {
    created_at_ms.min(admitted_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS))
}

/// Merges one admitted incoming record into the conversation's tip: O(1), in the admission's own
/// write. A conversation that may hold older incoming (a legacy tip row is marked, or no tip
/// exists while older records are unproven) starts ungrounded; the first read marker grounds it.
pub(super) fn touch_incoming_tip_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    archive_seq: u64,
    created_at_ms: u64,
) -> Result<(), MessageArchiveStoreError> {
    let conversation = conversation_key(account, peer);
    let tip = match incoming_tip_in_write(write, conversation)? {
        Some(tip) => IncomingTip {
            seq: tip.seq.max(archive_seq),
            prefix_max_created_ms: tip.prefix_max_created_ms.max(created_at_ms),
            grounded: tip.grounded,
        },
        None if legacy_incoming_tips_in_write(write)? => IncomingTip {
            seq: archive_seq,
            prefix_max_created_ms: 0,
            grounded: false,
        },
        None => IncomingTip {
            seq: archive_seq,
            prefix_max_created_ms: created_at_ms,
            grounded: true,
        },
    };
    write_incoming_tip_in_write(write, conversation, Some(tip))
}

fn legacy_incoming_tips_in_write(
    write: &redb::WriteTransaction,
) -> Result<bool, MessageArchiveStoreError> {
    Ok(write
        .open_table(schema::MESSAGE_ARCHIVE_INCOMING_TIPS)
        .map_err(StoreError::from)?
        .get(LEGACY_INCOMING_TIPS_KEY)
        .map_err(StoreError::from)?
        .is_some())
}

/// Grounds the tip with the actual highest incoming sequence and the exact bounded maximum
/// of a complete current snapshot. Imported read watermarks are not part of this cache.
pub(super) fn ground_incoming_tip_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    through_seq: u64,
    prefix_max_created_ms: u64,
) -> Result<(), MessageArchiveStoreError> {
    let conversation = conversation_key(account, peer);
    let tip = IncomingTip {
        seq: through_seq,
        prefix_max_created_ms,
        grounded: true,
    };
    write_incoming_tip_in_write(write, conversation, Some(tip))
}

pub(super) fn rebuild_incoming_tip_and_prefix_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    through_seq: u64,
) -> Result<u64, MessageArchiveStoreError> {
    let index = write
        .open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)
        .map_err(StoreError::from)?;
    let records = write
        .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
        .map_err(StoreError::from)?;
    let start = conversation_index_key(account, peer, 0);
    let end = conversation_index_key(account, peer, u64::MAX);
    let mut prefix = 0;
    let mut full: Option<IncomingTip> = None;
    for row in index
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, _) = row.map_err(StoreError::from)?;
        let (_, _, seq) = decode_conversation_index_key(key.value())?;
        let value = records
            .get(record_key(account, seq).as_slice())
            .map_err(StoreError::from)?
            .ok_or(MessageArchiveStoreError::Corrupt(
                "incoming tip record is missing",
            ))?;
        let record = decode_record(account, seq, value.value())?;
        if record.direction() != LocalMessageDirection::Incoming {
            continue;
        }
        let time = bounded_record_time(record.created_at_ms(), record.admitted_at_ms());
        if seq <= through_seq {
            prefix = prefix.max(time);
        }
        full = Some(match full {
            Some(tip) => IncomingTip {
                seq: tip.seq.max(seq),
                prefix_max_created_ms: tip.prefix_max_created_ms.max(time),
                grounded: true,
            },
            None => IncomingTip {
                seq,
                prefix_max_created_ms: time,
                grounded: true,
            },
        });
    }
    drop(records);
    drop(index);
    if let Some(tip) = full {
        ground_incoming_tip_in_write(write, account, peer, tip.seq, tip.prefix_max_created_ms)?;
    } else {
        write_incoming_tip_in_write(write, conversation_key(account, peer), None)?;
    }
    Ok(prefix)
}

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

/// PM-16: drops a sibling's copied delete of `target`, a DM arriving incoming from `peer`, when
/// it was written while this account blocked `peer`. Only a DM's author deletes it for everyone,
/// so the delete was the peer's, and the block rule ignores it as the packet ingress would.
pub(super) fn drop_blocked_copied_delete_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<(), MessageArchiveStoreError> {
    let Some(tombstone) = copied_tombstone_in_write(write, account, target)? else {
        return Ok(());
    };
    if tombstone.peer_account_id == peer
        && crate::account_blocks::sent_while_blocked_in_write(
            write,
            account,
            peer,
            tombstone.deleted_at_ms,
        )?
    {
        super::copied_tombstones::drop_in_write(write, account, peer, target)?;
    }
    Ok(())
}

pub(super) fn suppressed_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    created_at_ms: u64,
    observed_now_ms: u64,
    apply_clear_floor: bool,
) -> Result<bool, MessageArchiveStoreError> {
    if let Some(tombstone) = copied_tombstone_in_write(write, account, target)? {
        if tombstone.peer_account_id != peer {
            return Err(MessageArchiveStoreError::DeliveryConflict);
        }
        return Ok(true);
    }
    let key = conversation_key(account, peer);
    let floor = write
        .open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)
        .map_err(StoreError::from)?
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value());
    if floor.is_some_and(|floor| floor > observed_now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)) {
        // A previously poisoned cutoff has no trustworthy historic value to recover. Omit it
        // instead of inventing one or blocking fresh own sends for an entire skew window.
        write
            .open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)
            .map_err(StoreError::from)?
            .remove(key.as_slice())
            .map_err(StoreError::from)?;
        let subject = LogSubject::Clear {
            account_id: account,
            peer_account_id: peer,
        };
        let present = write
            .open_table(schema::MESSAGE_ARCHIVE_LOG)
            .map_err(StoreError::from)?
            .get(super::keys::log_subject_key(&subject.encode()).as_slice())
            .map_err(StoreError::from)?
            .is_some();
        if present {
            super::history::remove_log_subject_in_write(write, subject)?;
        }
        return Ok(false);
    }
    Ok(apply_clear_floor && floor.is_some_and(|floor| created_at_ms <= floor))
}

pub(super) fn read_through_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    through: u64,
    max_allowed: u64,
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
    let previous = if previous > max_allowed { 0 } else { previous };
    let next = previous.max(through).min(max_allowed);
    if next == previous {
        return Ok(false);
    }
    table
        .insert(key.as_slice(), next)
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
            through = through.max(bounded_record_time(
                message.created_at_ms(),
                message.admitted_at_ms(),
            ));
        }
    }
    Ok(through)
}

pub(super) fn clear_through_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    through: u64,
    max_allowed: u64,
) -> Result<(u64, bool), MessageArchiveStoreError> {
    clear_inner_in_write(write, account, peer, through, None, max_allowed)
}

pub(super) fn clear_snapshot_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    through: u64,
    through_seq: u64,
    now_ms: u64,
) -> Result<(u64, bool), MessageArchiveStoreError> {
    clear_inner_in_write(write, account, peer, through, Some(through_seq), now_ms)
}

fn clear_inner_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    through: u64,
    through_seq: Option<u64>,
    max_allowed: u64,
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
    let safe_previous = if previous > max_allowed { 0 } else { previous };
    let floor = safe_previous.max(through).min(max_allowed);
    let changed = floor != previous;
    if !changed && through_seq.is_none() {
        return Ok((0, false));
    }
    table
        .insert(key.as_slice(), floor)
        .map_err(StoreError::from)?;
    drop(table);
    let mut global = load_global_usage_in_write(write)?;
    let mut usage = load_conversation_usage_in_write(write, key)?;
    let mut removed = 0;
    // The clear already walks the whole conversation, so the incoming tip is rebuilt from the
    // survivors in the same pass: the removed prefix the old tip summarized is gone, and a
    // stale tip could over-advance the watermark against a skewed new incoming message.
    let mut surviving_tip: Option<IncomingTip> = None;
    for record in conversation_records_in_write(write, account, peer)? {
        if through_seq.map_or(record.created_at_ms <= floor, |seq| {
            record.archive_seq <= seq
        }) {
            remove_record_in_write(write, &record)?;
            global.remove(record.encoded_bytes)?;
            usage.remove(record.encoded_bytes)?;
            removed += 1;
        } else if record.direction == LocalMessageDirection::Incoming {
            surviving_tip = Some(match surviving_tip {
                Some(tip) => IncomingTip {
                    seq: tip.seq.max(record.archive_seq),
                    prefix_max_created_ms: tip.prefix_max_created_ms.max(bounded_record_time(
                        record.created_at_ms,
                        record.admitted_at_ms,
                    )),
                    grounded: true,
                },
                None => IncomingTip {
                    seq: record.archive_seq,
                    prefix_max_created_ms: bounded_record_time(
                        record.created_at_ms,
                        record.admitted_at_ms,
                    ),
                    grounded: true,
                },
            });
        }
    }
    write_incoming_tip_in_write(write, key, surviving_tip)?;
    persist_conversation_usage(write, key, usage)?;
    persist_global_usage(write, global)?;
    super::copied_tombstones::prune_floor_in_write(write, account, peer, floor)?;
    if changed || removed > 0 {
        append_log_in_write(
            write,
            LogSubject::Clear {
                account_id: account,
                peer_account_id: peer,
            },
        )?;
    }
    Ok((removed, changed || removed > 0))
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
        // PM-16: the peer's edit written while this account blocked it is never applied.
        if direction == LocalMessageDirection::Incoming
            && crate::account_blocks::sent_while_blocked_in_write(
                &write,
                account,
                peer,
                body.edited_at_ms,
            )?
        {
            return Ok(false);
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
        super::copied_tombstones::ensure_ready(self.store)?;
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
        super::copied_tombstones::ensure_ready(self.store)?;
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
        // PM-16: a delete of the peer's DM is the peer's; written while this account blocked
        // it, it is never applied. One of a DM not held yet is judged once the DM arrives
        // (`drop_blocked_copied_delete_in_write`).
        if record_in_write(&write, account, body.target)?
            .is_some_and(|(message, _)| message.direction() == LocalMessageDirection::Incoming)
            && crate::account_blocks::sent_while_blocked_in_write(
                write,
                account,
                peer,
                body.deleted_at_ms,
            )?
        {
            return Ok(false);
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
            super::changes::discard_pending_in_write(write, account, peer, body.target)?;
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
        super::changes::discard_pending_in_write(&write, account, peer, body.target)?;
        append_log_in_write(
            &write,
            LogSubject::Delete {
                account_id: account,
                peer_account_id: peer,
                target: body.target,
            },
        )?;
        super::copied_tombstones::index_in_write(
            write,
            account,
            body.target,
            previous,
            CopiedTombstone {
                peer_account_id: peer,
                deleted_at_ms: body.deleted_at_ms,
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
        self.apply_copied_read_at(account, peer, through, local_now_ms()?)
    }

    pub fn apply_copied_read_at(
        &self,
        account: AccountId,
        peer: AccountId,
        through: u64,
        now_ms: u64,
    ) -> Result<bool, MessageArchiveStoreError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let max_allowed = now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS);
        let changed =
            read_through_in_write(&write, account, peer, through.min(max_allowed), max_allowed)?;
        write.commit().map_err(StoreError::from)?;
        Ok(changed)
    }

    pub fn apply_copied_clear(
        &self,
        account: AccountId,
        peer: AccountId,
        through: u64,
    ) -> Result<bool, MessageArchiveStoreError> {
        self.apply_copied_clear_at(account, peer, through, local_now_ms()?)
    }

    pub fn apply_copied_clear_at(
        &self,
        account: AccountId,
        peer: AccountId,
        through: u64,
        now_ms: u64,
    ) -> Result<bool, MessageArchiveStoreError> {
        super::copied_tombstones::ensure_ready(self.store)?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let max_allowed = now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS);
        let (_, changed) =
            clear_through_in_write(&write, account, peer, through.min(max_allowed), max_allowed)?;
        write.commit().map_err(StoreError::from)?;
        Ok(changed)
    }
}

/// Opens schema 97's watermark and copied-tombstone tables, empty. The legacy read watermark a
/// read cursor implies is derived lazily at the first mark instead: no store work at open
/// (ADR 0056 rule 6).
pub(crate) fn migrate_to_97_in_write(write: &redb::WriteTransaction) -> StoreResult<()> {
    write.open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)?;
    write.open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)?;
    write.open_table(schema::MESSAGE_ARCHIVE_READ_THROUGH_MS)?;
    Ok(())
}

/// Opens schema 98's incoming tip table, empty. A store that already holds records takes the
/// table's legacy marker: its conversations' tips are built lazily -- an admission notes the
/// highest incoming sequence, the first mark grounds the prefix maximum with one exact scan --
/// never by scanning records at open.
pub(crate) fn mark_legacy_incoming_tips_in_write(
    write: &redb::WriteTransaction,
) -> StoreResult<()> {
    let mut tips = write.open_table(schema::MESSAGE_ARCHIVE_INCOMING_TIPS)?;
    let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
    let held = records.len()?;
    drop(records);
    if held > 0 {
        tips.insert(LEGACY_INCOMING_TIPS_KEY, &[1_u8][..])?;
    }
    Ok(())
}

#[cfg(test)]
mod incoming_tip_encoding {
    use super::*;

    #[test]
    fn incoming_tip_encoding_roundtrips_and_rejects_wrong_rows() {
        let tip = IncomingTip {
            seq: 0x0102_0304_0506_0708,
            prefix_max_created_ms: 0x090a_0b0c_0d0e_0f10,
            grounded: true,
        };
        let encoded = encode_incoming_tip(tip);
        assert_eq!(encoded.len(), INCOMING_TIP_BYTES);
        assert_eq!(&encoded[..8], &tip.seq.to_le_bytes());
        assert_eq!(decode_incoming_tip(&encoded).unwrap(), tip);
        assert!(decode_incoming_tip(&encoded[..15]).is_err());
        assert!(decode_incoming_tip(&[0; INCOMING_TIP_BYTES]).is_err());
        // A tip that knows its sequence but not the prefix maximum is a valid row.
        let ungrounded = IncomingTip {
            seq: 7,
            prefix_max_created_ms: 0,
            grounded: false,
        };
        assert_eq!(
            decode_incoming_tip(&encode_incoming_tip(ungrounded)).unwrap(),
            ungrounded
        );
    }
}
