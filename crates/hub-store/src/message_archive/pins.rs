//! #142: one pin register per (account, peer, target), shared by both people
//! and every device. A record replaces the stored row only when
//! `(changed_at_ms, pin_delivery_id)` is greater; an unpin of a held message is
//! kept, so a late older pin cannot bring the pin back.
//!
//! Never-brick R9 (review 2026-11-30): the result depends only on the records, never on
//! the order a device receives them. A register row exists only for a message this
//! device holds (its retention is the message's); a record for a message not yet held
//! waits in a bounded per-author pending set (each author's newest
//! [`MAX_DM_PENDING_PINS_PER_AUTHOR`] by record time) and applies when the message
//! arrives. Each of the two accounts holds at most [`MAX_DM_PINS_PER_AUTHOR`] live pins,
//! so a peer can never use this account's share; a full share refuses that author only.

use hub_core::ids::{AccountId, DeliveryId};
use redb::{ReadableDatabase, ReadableTable};

use super::{
    changes::{record_in_write, tombstone_in_write},
    codec::{CHECKSUM_BYTES, SliceReader, checksum},
    history::{LogSubject, append_log_in_write, remove_log_subject_if_present_in_write},
    model::{MessageArchiveStoreError, RecordMetadata},
};
use crate::{Store, schema};

const KEY_BYTES: usize = 32 + 32 + 16;
const VALUE_FIXED_BYTES: usize = 2 + 1 + 8 + 16 + 32;
/// The live pins one author keeps in one conversation: half of 4,096, one share for each of
/// the two accounts. Bound label (never-brick R9): class = live state, freed by an unpin or
/// the message's deletion; a full share refuses that author's next pin (polite refuse).
pub(super) const MAX_DM_PINS_PER_AUTHOR: usize = 2_048;
/// The records of one author waiting for messages not held yet. Bound label (never-brick R9):
/// class = window, each author's newest by record time; an older one is dropped, never
/// another author's, and the same records leave the same set on every device.
pub(super) const MAX_DM_PENDING_PINS_PER_AUTHOR: usize = 1_024;
const PENDING_VALUE_BYTES: usize = 1 + 8 + 16 + 32;
const CHECKSUM_CONTEXT: &str = "hub.message-archive-dm-pin.v1";
const ROW_VERSION: u16 = 1;

/// One stored pin register row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchivedPin {
    pub target: DeliveryId,
    pub pinned: bool,
    pub changed_at_ms: u64,
    pub pin_delivery_id: DeliveryId,
    pub actor: AccountId,
}

/// What applying one pin record did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinOutcome {
    Applied,
    Older,
    MissingTarget,
    /// The author's share of live pins is full; the record is dropped.
    OverCap,
    /// The target is not held yet; the record waits for it.
    Pending,
}

/// One page of pinned targets, newest change first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmPinnedPage {
    pub pins: Vec<(DeliveryId, u64, DeliveryId, AccountId)>,
    pub next: Option<DmPinCursor>,
}

/// The `(changed_at_ms, pin_delivery_id)` pair a pinned page resumes before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmPinCursor {
    pub changed_at_ms: u64,
    pub pin_delivery_id: DeliveryId,
}

pub(super) fn key(account: AccountId, peer: AccountId, target: DeliveryId) -> Vec<u8> {
    [
        account.as_bytes().as_slice(),
        peer.as_bytes().as_slice(),
        target.as_bytes().as_slice(),
    ]
    .concat()
}

fn conversation_prefix(account: AccountId, peer: AccountId) -> Vec<u8> {
    [account.as_bytes().as_slice(), peer.as_bytes().as_slice()].concat()
}

pub(super) fn index_key(
    account: AccountId,
    peer: AccountId,
    changed_at_ms: u64,
    pin_delivery_id: DeliveryId,
) -> Vec<u8> {
    let mut key = conversation_prefix(account, peer);
    key.extend_from_slice(&changed_at_ms.to_be_bytes());
    key.extend_from_slice(pin_delivery_id.as_bytes());
    key
}

#[cfg(test)]
pub(super) fn encode_for_test(pin: &ArchivedPin) -> Vec<u8> {
    encode(pin)
}

fn encode(pin: &ArchivedPin) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(VALUE_FIXED_BYTES + CHECKSUM_BYTES);
    bytes.extend_from_slice(&ROW_VERSION.to_be_bytes());
    bytes.push(u8::from(pin.pinned));
    bytes.extend_from_slice(&pin.changed_at_ms.to_be_bytes());
    bytes.extend_from_slice(pin.pin_delivery_id.as_bytes());
    bytes.extend_from_slice(pin.actor.as_bytes());
    let checksum = checksum(CHECKSUM_CONTEXT, &bytes);
    bytes.extend_from_slice(checksum.as_bytes());
    bytes
}

/// The account, peer and target a pin register key names.
pub(super) fn decode_key(
    key: &[u8],
) -> Result<(AccountId, AccountId, DeliveryId), MessageArchiveStoreError> {
    if key.len() != KEY_BYTES {
        return Err(MessageArchiveStoreError::Corrupt(
            "DM pin row has the wrong length",
        ));
    }
    let account_id = AccountId::from_bytes(
        key[..32]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::Corrupt("DM pin account is invalid"))?,
    );
    let peer_account_id = AccountId::from_bytes(
        key[32..64]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::Corrupt("DM pin peer is invalid"))?,
    );
    let target = DeliveryId::from_bytes(
        key[64..]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::Corrupt("DM pin target is invalid"))?,
    );
    Ok((account_id, peer_account_id, target))
}

pub(super) fn decode(key: &[u8], value: &[u8]) -> Result<ArchivedPin, MessageArchiveStoreError> {
    if value.len() != VALUE_FIXED_BYTES + CHECKSUM_BYTES {
        return Err(MessageArchiveStoreError::Corrupt(
            "DM pin row has the wrong length",
        ));
    }
    let (_, _, target) = decode_key(key)?;
    let (body, sum) = value.split_at(VALUE_FIXED_BYTES);
    if checksum(CHECKSUM_CONTEXT, body).as_bytes() != sum {
        return Err(MessageArchiveStoreError::Corrupt(
            "DM pin checksum does not match",
        ));
    }
    let mut reader = SliceReader::new(body);
    if reader.u16()? != ROW_VERSION {
        return Err(MessageArchiveStoreError::Corrupt(
            "DM pin row version is unknown",
        ));
    }
    let pinned = match reader.u8()? {
        0 => false,
        1 => true,
        _ => {
            return Err(MessageArchiveStoreError::Corrupt("DM pin flag is invalid"));
        }
    };
    let changed_at_ms = reader.u64()?;
    let pin_delivery_id = DeliveryId::from_bytes(reader.array::<16>()?);
    let actor = AccountId::from_bytes(reader.array::<32>()?);
    Ok(ArchivedPin {
        target,
        pinned,
        changed_at_ms,
        pin_delivery_id,
        actor,
    })
}

/// Applies one pin record in `write`: the newer `(changed_at_ms,
/// pin_delivery_id)` wins. A target this device does not hold yet waits in the
/// pending set and applies when it arrives; a deleted target or one of another
/// conversation is refused.
pub(super) fn apply_pin_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    pin: ArchivedPin,
) -> Result<PinOutcome, MessageArchiveStoreError> {
    if tombstone_in_write(write, account, pin.target)?.is_some()
        || super::sibling_changes::copied_tombstone_in_write(write, account, pin.target)?.is_some()
    {
        return Ok(PinOutcome::MissingTarget);
    }
    match record_in_write(write, account, pin.target)? {
        Some((message, _)) if message.peer_account_id() != peer => Ok(PinOutcome::MissingTarget),
        Some(_) => apply_held_in_write(write, account, peer, pin),
        None => pend_in_write(write, account, peer, pin),
    }
}

/// Applies `pin` to the register of a held message.
fn apply_held_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    pin: ArchivedPin,
) -> Result<PinOutcome, MessageArchiveStoreError> {
    let row_key = key(account, peer, pin.target);
    let held = write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?
        .get(row_key.as_slice())?
        .map(|row| decode(row_key.as_slice(), row.value()))
        .transpose()?;
    if held.is_some_and(|held| order_of(&pin) <= order_of(&held)) {
        return Ok(PinOutcome::Older);
    }
    let adds_live_pin =
        pin.pinned && held.is_none_or(|held| !held.pinned || held.actor != pin.actor);
    if adds_live_pin
        && live_pins_of_in_write(write, account, peer, pin.actor)? >= MAX_DM_PINS_PER_AUTHOR
    {
        return Ok(PinOutcome::OverCap);
    }
    if let Some(held) = held
        && held.pinned
    {
        write
            .open_table(schema::MESSAGE_ARCHIVE_DM_PINNED_BY_TIME)?
            .remove(
                index_key(account, peer, held.changed_at_ms, held.pin_delivery_id).as_slice(),
            )?;
    }
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?
        .insert(row_key.as_slice(), encode(&pin).as_slice())?;
    if pin.pinned {
        write
            .open_table(schema::MESSAGE_ARCHIVE_DM_PINNED_BY_TIME)?
            .insert(
                index_key(account, peer, pin.changed_at_ms, pin.pin_delivery_id).as_slice(),
                pin.target.as_bytes().as_slice(),
            )?;
    }
    append_log_in_write(
        write,
        LogSubject::Pin {
            account_id: account,
            peer_account_id: peer,
            target: pin.target,
        },
    )?;
    Ok(PinOutcome::Applied)
}

/// How many live pins `actor` holds in the conversation: the pinned index, at most two shares.
fn live_pins_of_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    actor: AccountId,
) -> Result<usize, MessageArchiveStoreError> {
    let prefix = conversation_prefix(account, peer);
    let index = write.open_table(schema::MESSAGE_ARCHIVE_DM_PINNED_BY_TIME)?;
    let rows = write.open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?;
    let mut count = 0_usize;
    for row in index.range(prefix.as_slice()..)? {
        let (index_key, target) = row?;
        if !index_key.value().starts_with(&prefix) {
            break;
        }
        let target = DeliveryId::from_bytes(
            target
                .value()
                .try_into()
                .map_err(|_| MessageArchiveStoreError::Corrupt("DM pin target is invalid"))?,
        );
        let row_key = key(account, peer, target);
        let pin = rows
            .get(row_key.as_slice())?
            .map(|row| decode(row_key.as_slice(), row.value()))
            .transpose()?
            .ok_or(MessageArchiveStoreError::Corrupt(
                "DM pin index names no row",
            ))?;
        if pin.actor == actor {
            count += 1;
        }
    }
    Ok(count)
}

fn pending_order_key(account: AccountId, peer: AccountId, pin: &ArchivedPin) -> Vec<u8> {
    let mut key = conversation_prefix(account, peer);
    key.extend_from_slice(pin.actor.as_bytes());
    key.extend_from_slice(&pin.changed_at_ms.to_be_bytes());
    key.extend_from_slice(pin.pin_delivery_id.as_bytes());
    key.extend_from_slice(pin.target.as_bytes());
    key
}

fn encode_pending(pin: &ArchivedPin) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(PENDING_VALUE_BYTES);
    bytes.push(u8::from(pin.pinned));
    bytes.extend_from_slice(&pin.changed_at_ms.to_be_bytes());
    bytes.extend_from_slice(pin.pin_delivery_id.as_bytes());
    bytes.extend_from_slice(pin.actor.as_bytes());
    bytes
}

fn decode_pending(
    target: DeliveryId,
    bytes: &[u8],
) -> Result<ArchivedPin, MessageArchiveStoreError> {
    if bytes.len() != PENDING_VALUE_BYTES {
        return Err(MessageArchiveStoreError::Corrupt(
            "pending DM pin has the wrong length",
        ));
    }
    let mut reader = SliceReader::new(bytes);
    let pinned = match reader.u8()? {
        0 => false,
        1 => true,
        _ => {
            return Err(MessageArchiveStoreError::Corrupt(
                "pending DM pin flag is invalid",
            ));
        }
    };
    let changed_at_ms = reader.u64()?;
    let pin_delivery_id = DeliveryId::from_bytes(reader.array::<16>()?);
    let actor = AccountId::from_bytes(reader.array::<32>()?);
    Ok(ArchivedPin {
        target,
        pinned,
        changed_at_ms,
        pin_delivery_id,
        actor,
    })
}

/// Keeps `pin` for a message not held yet: the newest record per target, and each author's
/// newest [`MAX_DM_PENDING_PINS_PER_AUTHOR`] records by record time.
fn pend_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    pin: ArchivedPin,
) -> Result<PinOutcome, MessageArchiveStoreError> {
    let pending_key = key(account, peer, pin.target);
    let existing = write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING)?
        .get(pending_key.as_slice())?
        .map(|row| decode_pending(pin.target, row.value()))
        .transpose()?;
    if existing.is_some_and(|existing| order_of(&pin) <= order_of(&existing)) {
        return Ok(PinOutcome::Older);
    }
    let mut order = write.open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING_ORDER)?;
    if let Some(existing) = existing {
        order.remove(pending_order_key(account, peer, &existing).as_slice())?;
    }
    order.insert(
        pending_order_key(account, peer, &pin).as_slice(),
        [].as_slice(),
    )?;
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING)?
        .insert(pending_key.as_slice(), encode_pending(&pin).as_slice())?;
    let mut author = conversation_prefix(account, peer);
    author.extend_from_slice(pin.actor.as_bytes());
    let keys: Vec<Vec<u8>> = order
        .range(author.as_slice()..)?
        .map(|row| row.map(|(key, _)| key.value().to_vec()))
        .take_while(|key| key.as_ref().is_ok_and(|key| key.starts_with(&author)))
        .collect::<Result<_, _>>()?;
    let mut kept_self = true;
    for oldest in keys
        .iter()
        .take(keys.len().saturating_sub(MAX_DM_PENDING_PINS_PER_AUTHOR))
    {
        order.remove(oldest.as_slice())?;
        let target = DeliveryId::from_bytes(
            oldest[oldest.len() - 16..]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::Corrupt("pending DM pin key is invalid"))?,
        );
        write
            .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING)?
            .remove(key(account, peer, target).as_slice())?;
        if target == pin.target {
            kept_self = false;
        }
    }
    Ok(if kept_self {
        PinOutcome::Pending
    } else {
        PinOutcome::Older
    })
}

/// Drops `target`'s waiting record, if any, and returns it.
fn take_pending_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Option<ArchivedPin>, MessageArchiveStoreError> {
    let pending_key = key(account, peer, target);
    let taken = write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING)?
        .remove(pending_key.as_slice())?
        .map(|row| decode_pending(target, row.value()))
        .transpose()?;
    if let Some(pin) = &taken {
        write
            .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING_ORDER)?
            .remove(pending_order_key(account, peer, pin).as_slice())?;
    }
    Ok(taken)
}

/// A message arrived: its waiting pin record, if any, applies to its register now.
pub(super) fn promote_pending_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<(), MessageArchiveStoreError> {
    if let Some(pin) = take_pending_in_write(write, account, peer, target)? {
        apply_held_in_write(write, account, peer, pin)?;
    }
    Ok(())
}

fn order_of(pin: &ArchivedPin) -> (u64, DeliveryId) {
    (pin.changed_at_ms, pin.pin_delivery_id)
}

/// Removes one target's register row and its index row, if held.
pub(super) fn remove_target_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<(), MessageArchiveStoreError> {
    let row_key = key(account, peer, target);
    let held = {
        let mut table = write.open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?;
        let held = table
            .get(row_key.as_slice())?
            .map(|row| decode(row_key.as_slice(), row.value()))
            .transpose()?;
        if held.is_some() {
            table.remove(row_key.as_slice())?;
        }
        held
    };
    if let Some(held) = held
        && held.pinned
    {
        write
            .open_table(schema::MESSAGE_ARCHIVE_DM_PINNED_BY_TIME)?
            .remove(
                index_key(account, peer, held.changed_at_ms, held.pin_delivery_id).as_slice(),
            )?;
    }
    remove_log_subject_if_present_in_write(
        write,
        LogSubject::Pin {
            account_id: account,
            peer_account_id: peer,
            target,
        },
    )?;
    take_pending_in_write(write, account, peer, target)?;
    Ok(())
}

/// Removes every pin row of one conversation.
pub(super) fn remove_conversation_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
) -> Result<(), MessageArchiveStoreError> {
    let prefix = conversation_prefix(account, peer);
    let targets: Vec<DeliveryId> = {
        let table = write.open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?;
        let mut targets = Vec::new();
        for row in table.range(prefix.as_slice()..)? {
            let (key, _) = row?;
            let key = key.value();
            if !key.starts_with(&prefix) {
                break;
            }
            targets.push(DeliveryId::from_bytes(
                key[prefix.len()..]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::Corrupt("DM pin key is invalid"))?,
            ));
        }
        targets
    };
    for target in targets {
        remove_target_in_write(write, account, peer, target)?;
    }
    let pending: Vec<DeliveryId> = {
        let table = write.open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING)?;
        let mut pending = Vec::new();
        for row in table.range(prefix.as_slice()..)? {
            let (key, _) = row?;
            let key = key.value();
            if !key.starts_with(&prefix) {
                break;
            }
            pending.push(DeliveryId::from_bytes(
                key[prefix.len()..]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::Corrupt("DM pin key is invalid"))?,
            ));
        }
        pending
    };
    for target in pending {
        take_pending_in_write(write, account, peer, target)?;
    }
    Ok(())
}

/// The newest-first page of pins in `(account, peer)`, by
/// `(changed_at_ms, pin_delivery_id)` descending. Walks the index backwards
/// from the cursor, so a page reads only its own rows.
pub fn pinned_page(
    store: &Store,
    account: AccountId,
    peer: AccountId,
    before: Option<DmPinCursor>,
    limit: usize,
) -> Result<DmPinnedPage, MessageArchiveStoreError> {
    if !(1..=super::model::MAX_MESSAGE_ARCHIVE_PAGE).contains(&limit) {
        return Err(MessageArchiveStoreError::InvalidPage);
    }
    let read = store.database().begin_read()?;
    let table = read.open_table(schema::MESSAGE_ARCHIVE_DM_PINNED_BY_TIME)?;
    let rows = read.open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?;
    let prefix = conversation_prefix(account, peer);
    let upper = match before {
        Some(before) => index_key(account, peer, before.changed_at_ms, before.pin_delivery_id),
        None => index_key(
            account,
            peer,
            u64::MAX,
            DeliveryId::from_bytes([u8::MAX; 16]),
        ),
    };
    let mut pins = Vec::with_capacity(limit);
    let mut next = None;
    for row in table.range(prefix.as_slice()..upper.as_slice())?.rev() {
        let (index, value) = row?;
        let index = index.value();
        if index.len() != prefix.len() + 8 + 16 {
            continue;
        }
        let changed_at_ms = u64::from_be_bytes(
            index[prefix.len()..prefix.len() + 8]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::Corrupt("DM pin index is invalid"))?,
        );
        let pin_delivery_id = DeliveryId::from_bytes(
            index[prefix.len() + 8..]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::Corrupt("DM pin index is invalid"))?,
        );
        let target = DeliveryId::from_bytes(
            value
                .value()
                .try_into()
                .map_err(|_| MessageArchiveStoreError::Corrupt("DM pin target is invalid"))?,
        );
        let row_key = key(account, peer, target);
        let pin = rows
            .get(row_key.as_slice())?
            .map(|row| decode(row_key.as_slice(), row.value()))
            .transpose()?
            .ok_or(MessageArchiveStoreError::Corrupt(
                "DM pin index names no row",
            ))?;
        if !pin.pinned
            || pin.changed_at_ms != changed_at_ms
            || pin.pin_delivery_id != pin_delivery_id
        {
            return Err(MessageArchiveStoreError::Corrupt(
                "DM pin index does not match its row",
            ));
        }
        pins.push((target, changed_at_ms, pin_delivery_id, pin.actor));
        if pins.len() == limit + 1 {
            pins.truncate(limit);
            next = pins
                .last()
                .map(|(_, changed_at_ms, pin_delivery_id, _)| DmPinCursor {
                    changed_at_ms: *changed_at_ms,
                    pin_delivery_id: *pin_delivery_id,
                });
            break;
        }
    }
    Ok(DmPinnedPage { pins, next })
}

/// Whether one target's register says pinned.
pub fn is_pinned(
    store: &Store,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<bool, MessageArchiveStoreError> {
    let read = store.database().begin_read()?;
    let table = read.open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?;
    let row_key = key(account, peer, target);
    Ok(table
        .get(row_key.as_slice())?
        .map(|row| decode(row_key.as_slice(), row.value()))
        .transpose()?
        .is_some_and(|pin| pin.pinned))
}

/// Removes the pin row of a record physically removed from the archive.
pub(super) fn record_removed(
    write: &redb::WriteTransaction,
    record: &RecordMetadata,
) -> Result<(), MessageArchiveStoreError> {
    remove_target_in_write(
        write,
        record.account_id,
        record.peer_account_id,
        record.delivery_id,
    )
}
