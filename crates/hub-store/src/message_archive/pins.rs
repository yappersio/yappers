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
//! its newest by record time, so a peer can never use this account's share.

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
/// the two accounts. Bound label (never-brick R9): class = live state. Past it the author's
/// newest pins by record time are live and the rest wait in the pending set, so the records
/// alone decide which; an unpin or a deleted message frees a slot for the newest waiting one.
///
/// bound: live -- one author's live pins; an unpin or a deleted message frees a slot (R9).
pub(super) const MAX_DM_PINS_PER_AUTHOR: usize = 2_048;
/// The records of one author waiting: for messages not held yet, or pins past the author's
/// share. Bound label (never-brick R9): class = window. Past it the author's oldest pin goes
/// first, an unpin only when the author waits on unpins alone; never another author's.
///
/// bound: live -- a window of one author's waiting records; the author's oldest goes first (R9).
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

fn row_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Option<ArchivedPin>, MessageArchiveStoreError> {
    let row_key = key(account, peer, target);
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?
        .get(row_key.as_slice())?
        .map(|row| decode(row_key.as_slice(), row.value()))
        .transpose()
}

fn pending_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Option<ArchivedPin>, MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING)?
        .get(key(account, peer, target).as_slice())?
        .map(|row| decode_pending(target, row.value()))
        .transpose()
}

/// One live pin's row in the per-author index: by author, then record time.
pub(super) fn live_key(account: AccountId, peer: AccountId, pin: &ArchivedPin) -> Vec<u8> {
    let mut key = author_prefix(account, peer, pin.actor);
    key.extend_from_slice(&pin.changed_at_ms.to_be_bytes());
    key.extend_from_slice(pin.pin_delivery_id.as_bytes());
    key
}

fn author_prefix(account: AccountId, peer: AccountId, actor: AccountId) -> Vec<u8> {
    let mut key = conversation_prefix(account, peer);
    key.extend_from_slice(actor.as_bytes());
    key
}

/// Writes `pin` as its target's register row, with its index rows when it is a live pin.
fn write_row_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    pin: &ArchivedPin,
) -> Result<(), MessageArchiveStoreError> {
    write.open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?.insert(
        key(account, peer, pin.target).as_slice(),
        encode(pin).as_slice(),
    )?;
    if pin.pinned {
        write
            .open_table(schema::MESSAGE_ARCHIVE_DM_PINNED_BY_TIME)?
            .insert(
                index_key(account, peer, pin.changed_at_ms, pin.pin_delivery_id).as_slice(),
                pin.target.as_bytes().as_slice(),
            )?;
        write
            .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_LIVE_BY_AUTHOR)?
            .insert(
                live_key(account, peer, pin).as_slice(),
                pin.target.as_bytes().as_slice(),
            )?;
        let count = live_count_in_write(write, account, peer, pin.actor)?;
        set_live_count_in_write(write, account, peer, pin.actor, count + 1)?;
    }
    append_log_in_write(
        write,
        LogSubject::Pin {
            account_id: account,
            peer_account_id: peer,
            target: pin.target,
        },
    )?;
    Ok(())
}

/// Drops a live pin's index rows; its register row stays for the caller to overwrite or drop.
fn unlink_live_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    pin: &ArchivedPin,
) -> Result<(), MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PINNED_BY_TIME)?
        .remove(index_key(account, peer, pin.changed_at_ms, pin.pin_delivery_id).as_slice())?;
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_LIVE_BY_AUTHOR)?
        .remove(live_key(account, peer, pin).as_slice())?;
    let count = live_count_in_write(write, account, peer, pin.actor)?;
    set_live_count_in_write(
        write,
        account,
        peer,
        pin.actor,
        count
            .checked_sub(1)
            .ok_or(MessageArchiveStoreError::Corrupt(
                "DM pin live count underflow",
            ))?,
    )?;
    Ok(())
}

/// Drops `target`'s register row (its index rows were unlinked) and its history subject.
fn drop_row_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<(), MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?
        .remove(key(account, peer, target).as_slice())?;
    remove_log_subject_if_present_in_write(
        write,
        LogSubject::Pin {
            account_id: account,
            peer_account_id: peer,
            target,
        },
    )?;
    Ok(())
}

/// `actor`'s live pins in the conversation: one counter row, so the share check is O(1).
fn live_count_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    actor: AccountId,
) -> Result<usize, MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_AUTHOR_LIVE)?
        .get(author_prefix(account, peer, actor).as_slice())?
        .map(|row| decode_count(row.value()))
        .transpose()
        .map(Option::unwrap_or_default)
}

pub(super) fn decode_count(bytes: &[u8]) -> Result<usize, MessageArchiveStoreError> {
    let bytes: [u8; 8] = bytes
        .try_into()
        .map_err(|_| MessageArchiveStoreError::Corrupt("DM pin live count is invalid"))?;
    usize::try_from(u64::from_be_bytes(bytes))
        .map_err(|_| MessageArchiveStoreError::Corrupt("DM pin live count is invalid"))
}

/// Writes `actor`'s live count; a zero count keeps no row.
pub(super) fn set_live_count_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    actor: AccountId,
    count: usize,
) -> Result<(), MessageArchiveStoreError> {
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_DM_PIN_AUTHOR_LIVE)?;
    let key = author_prefix(account, peer, actor);
    if count == 0 {
        table.remove(key.as_slice())?;
    } else {
        table.insert(key.as_slice(), (count as u64).to_be_bytes().as_slice())?;
    }
    Ok(())
}

/// The order of the newest waiting record of `target` the pending window dropped.
fn dropped_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Option<(u64, DeliveryId)>, MessageArchiveStoreError> {
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_DROPPED)?
        .get(key(account, peer, target).as_slice())?
        .map(|row| decode_order(row.value()))
        .transpose()
}

pub(super) fn decode_order(bytes: &[u8]) -> Result<(u64, DeliveryId), MessageArchiveStoreError> {
    if bytes.len() != 8 + 16 {
        return Err(MessageArchiveStoreError::Corrupt(
            "DM pin drop watermark is invalid",
        ));
    }
    let mut reader = SliceReader::new(bytes);
    let changed_at_ms = reader.u64()?;
    Ok((changed_at_ms, DeliveryId::from_bytes(reader.array::<16>()?)))
}

fn raise_dropped_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    pin: &ArchivedPin,
) -> Result<(), MessageArchiveStoreError> {
    if dropped_in_write(write, account, peer, pin.target)?
        .is_some_and(|dropped| dropped >= order_of(pin))
    {
        return Ok(());
    }
    let mut value = Vec::with_capacity(8 + 16);
    value.extend_from_slice(&pin.changed_at_ms.to_be_bytes());
    value.extend_from_slice(pin.pin_delivery_id.as_bytes());
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_DROPPED)?
        .insert(key(account, peer, pin.target).as_slice(), value.as_slice())?;
    Ok(())
}

/// `actor`'s oldest live pin by record time.
fn oldest_live_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    actor: AccountId,
) -> Result<Option<ArchivedPin>, MessageArchiveStoreError> {
    let prefix = author_prefix(account, peer, actor);
    let target = {
        let table = write.open_table(schema::MESSAGE_ARCHIVE_DM_PIN_LIVE_BY_AUTHOR)?;
        let mut range = table.range(prefix.as_slice()..)?;
        match range.next().transpose()? {
            Some((key, target)) if key.value().starts_with(&prefix) => {
                Some(DeliveryId::from_bytes(target.value().try_into().map_err(
                    |_| MessageArchiveStoreError::Corrupt("DM pin target is invalid"),
                )?))
            }
            _ => None,
        }
    };
    let Some(target) = target else {
        return Ok(None);
    };
    row_in_write(write, account, peer, target)?
        .filter(|pin| pin.pinned && pin.actor == actor)
        .map(Some)
        .ok_or(MessageArchiveStoreError::Corrupt(
            "DM pin author index names no live row",
        ))
}

/// Applies `pin` to the register of a held message. Each author's live pins are its newest
/// [`MAX_DM_PINS_PER_AUTHOR`] by record time: a newer pin past the share displaces the
/// author's oldest live one into the pending set, an older one waits there itself, and a
/// freed slot takes the author's newest waiting pin of a held message. So the records alone
/// decide which pins are live, never the order they arrived in.
fn apply_held_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    pin: ArchivedPin,
) -> Result<PinOutcome, MessageArchiveStoreError> {
    let row = row_in_write(write, account, peer, pin.target)?;
    let waiting = pending_in_write(write, account, peer, pin.target)?;
    if row
        .iter()
        .chain(waiting.iter())
        .map(order_of)
        .chain(dropped_in_write(write, account, peer, pin.target)?)
        .any(|newest| order_of(&pin) <= newest)
    {
        return Ok(PinOutcome::Older);
    }
    if waiting.is_some() {
        take_pending_in_write(write, account, peer, pin.target)?;
    }
    let freed = match row {
        Some(row) if row.pinned => {
            unlink_live_in_write(write, account, peer, &row)?;
            Some(row.actor)
        }
        _ => None,
    };
    let outcome = if !pin.pinned
        || live_count_in_write(write, account, peer, pin.actor)? < MAX_DM_PINS_PER_AUTHOR
    {
        write_row_in_write(write, account, peer, &pin)?;
        PinOutcome::Applied
    } else {
        match oldest_live_in_write(write, account, peer, pin.actor)? {
            Some(oldest) if order_of(&oldest) < order_of(&pin) => {
                unlink_live_in_write(write, account, peer, &oldest)?;
                drop_row_in_write(write, account, peer, oldest.target)?;
                write_row_in_write(write, account, peer, &pin)?;
                place_pending_in_write(write, account, peer, oldest)?;
                PinOutcome::Applied
            }
            _ => {
                if row.is_some() {
                    drop_row_in_write(write, account, peer, pin.target)?;
                }
                place_pending_in_write(write, account, peer, pin)?
            }
        }
    };
    if let Some(actor) = freed {
        promote_author_in_write(write, account, peer, actor)?;
    }
    Ok(outcome)
}

/// A freed slot of `actor` takes its newest waiting pins of held messages.
fn promote_author_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    actor: AccountId,
) -> Result<(), MessageArchiveStoreError> {
    while live_count_in_write(write, account, peer, actor)? < MAX_DM_PINS_PER_AUTHOR {
        let mut pins = author_prefix(account, peer, actor);
        pins.push(PENDING_PIN);
        let keys: Vec<Vec<u8>> = {
            let order = write.open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING_ORDER)?;
            let mut keys = Vec::new();
            for row in order.range(pins.as_slice()..)? {
                let key = row?.0.value().to_vec();
                if !key.starts_with(&pins) {
                    break;
                }
                keys.push(key);
            }
            keys
        };
        let mut promoted = None;
        for key in keys.iter().rev() {
            let target = pending_target(key)?;
            if record_in_write(write, account, target)?
                .is_some_and(|(message, _)| message.peer_account_id() == peer)
            {
                promoted = Some(target);
                break;
            }
        }
        let Some(target) = promoted else {
            return Ok(());
        };
        if let Some(pin) = take_pending_in_write(write, account, peer, target)? {
            write_row_in_write(write, account, peer, &pin)?;
        }
    }
    Ok(())
}

const PENDING_PIN: u8 = 0;
const PENDING_UNPIN: u8 = 1;

fn pending_order_key(account: AccountId, peer: AccountId, pin: &ArchivedPin) -> Vec<u8> {
    let mut key = author_prefix(account, peer, pin.actor);
    key.push(if pin.pinned {
        PENDING_PIN
    } else {
        PENDING_UNPIN
    });
    key.extend_from_slice(&pin.changed_at_ms.to_be_bytes());
    key.extend_from_slice(pin.pin_delivery_id.as_bytes());
    key.extend_from_slice(pin.target.as_bytes());
    key
}

fn pending_target(order_key: &[u8]) -> Result<DeliveryId, MessageArchiveStoreError> {
    order_key
        .len()
        .checked_sub(16)
        .and_then(|start| order_key.get(start..))
        .and_then(|bytes| bytes.try_into().ok())
        .map(DeliveryId::from_bytes)
        .ok_or(MessageArchiveStoreError::Corrupt(
            "pending DM pin key is invalid",
        ))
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

/// A record for a message this device does not hold yet.
fn pend_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    pin: ArchivedPin,
) -> Result<PinOutcome, MessageArchiveStoreError> {
    if pending_in_write(write, account, peer, pin.target)?
        .map(|existing| order_of(&existing))
        .into_iter()
        .chain(dropped_in_write(write, account, peer, pin.target)?)
        .any(|newest| order_of(&pin) <= newest)
    {
        return Ok(PinOutcome::Older);
    }
    place_pending_in_write(write, account, peer, pin)
}

/// Keeps `pin` as its target's newest waiting record. Each author keeps at most
/// [`MAX_DM_PENDING_PINS_PER_AUTHOR`] waiting records: past it the author's oldest pin goes
/// first, and an unpin only when the author waits on unpins alone, so a dropped record never
/// lets an older pin come back.
fn place_pending_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    pin: ArchivedPin,
) -> Result<PinOutcome, MessageArchiveStoreError> {
    if let Some(existing) = pending_in_write(write, account, peer, pin.target)? {
        write
            .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING_ORDER)?
            .remove(pending_order_key(account, peer, &existing).as_slice())?;
    }
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING_ORDER)?
        .insert(
            pending_order_key(account, peer, &pin).as_slice(),
            [].as_slice(),
        )?;
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING)?
        .insert(
            key(account, peer, pin.target).as_slice(),
            encode_pending(&pin).as_slice(),
        )?;
    let author = author_prefix(account, peer, pin.actor);
    let (mut pins, mut unpins) = (Vec::new(), Vec::new());
    {
        let order = write.open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING_ORDER)?;
        for row in order.range(author.as_slice()..)? {
            let key = row?.0.value().to_vec();
            if !key.starts_with(&author) {
                break;
            }
            match key.get(author.len()) {
                Some(&PENDING_PIN) => pins.push(key),
                _ => unpins.push(key),
            }
        }
    }
    let excess = (pins.len() + unpins.len()).saturating_sub(MAX_DM_PENDING_PINS_PER_AUTHOR);
    let victims = pins.iter().chain(unpins.iter()).take(excess);
    let mut kept = true;
    for victim in victims {
        let target = pending_target(victim)?;
        // The dropped record was its target's newest: a record at or below it stays
        // superseded on every device, whatever reached this one first.
        if let Some(dropped) = take_pending_in_write(write, account, peer, target)? {
            raise_dropped_in_write(write, account, peer, &dropped)?;
        }
        if target == pin.target {
            kept = false;
        }
    }
    Ok(if kept {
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
    let taken = write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING)?
        .remove(key(account, peer, target).as_slice())?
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

/// Removes one target's register row, its index rows and its waiting record; a live pin's
/// author then takes its newest waiting pin of a held message.
pub(super) fn remove_target_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<(), MessageArchiveStoreError> {
    if let Some(actor) = remove_target_rows_in_write(write, account, peer, target)? {
        promote_author_in_write(write, account, peer, actor)?;
    }
    Ok(())
}

/// [`remove_target_in_write`] without the promotion; returns the removed live pin's author.
fn remove_target_rows_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) -> Result<Option<AccountId>, MessageArchiveStoreError> {
    let held = row_in_write(write, account, peer, target)?;
    let mut freed = None;
    if let Some(held) = held {
        if held.pinned {
            unlink_live_in_write(write, account, peer, &held)?;
            freed = Some(held.actor);
        }
        write
            .open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?
            .remove(key(account, peer, target).as_slice())?;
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
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_DROPPED)?
        .remove(key(account, peer, target).as_slice())?;
    Ok(freed)
}

/// Removes every pin row and waiting record of one conversation.
pub(super) fn remove_conversation_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
) -> Result<(), MessageArchiveStoreError> {
    let prefix = conversation_prefix(account, peer);
    let mut targets = Vec::new();
    for table in [
        schema::MESSAGE_ARCHIVE_DM_PINS,
        schema::MESSAGE_ARCHIVE_DM_PIN_PENDING,
        schema::MESSAGE_ARCHIVE_DM_PIN_DROPPED,
    ] {
        let table = write.open_table(table)?;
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
    }
    for target in targets {
        remove_target_rows_in_write(write, account, peer, target)?;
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

/// The deferred check of the pin tables (never-brick R9 re-review): the pinned and per-author
/// indexes name exactly the live register rows, each author's count row matches its live pins
/// (no zero rows), every waiting record has exactly its order row, and every watermark row
/// decodes.
pub(super) fn audit_pins(read: &redb::ReadTransaction) -> Result<(), MessageArchiveStoreError> {
    let corrupt = MessageArchiveStoreError::Corrupt;
    let mut by_time = std::collections::BTreeMap::new();
    let mut by_author = std::collections::BTreeMap::new();
    let mut counts = std::collections::BTreeMap::<Vec<u8>, usize>::new();
    for row in read.open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?.iter()? {
        let (key, value) = row?;
        let (account, peer, target) = decode_key(key.value())?;
        let pin = decode(key.value(), value.value())?;
        if pin.pinned {
            by_time.insert(
                index_key(account, peer, pin.changed_at_ms, pin.pin_delivery_id),
                target,
            );
            by_author.insert(live_key(account, peer, &pin), target);
            *counts
                .entry(author_prefix(account, peer, pin.actor))
                .or_default() += 1;
        }
    }
    let read_index = |table: redb::TableDefinition<&[u8], &[u8]>| -> Result<
        std::collections::BTreeMap<Vec<u8>, DeliveryId>,
        MessageArchiveStoreError,
    > {
        let mut rows = std::collections::BTreeMap::new();
        for row in read.open_table(table)?.iter()? {
            let (key, value) = row?;
            let target = DeliveryId::from_bytes(
                value
                    .value()
                    .try_into()
                    .map_err(|_| corrupt("DM pin index target is invalid"))?,
            );
            rows.insert(key.value().to_vec(), target);
        }
        Ok(rows)
    };
    if read_index(schema::MESSAGE_ARCHIVE_DM_PINNED_BY_TIME)? != by_time {
        return Err(corrupt("DM pinned index does not match the live pins"));
    }
    if read_index(schema::MESSAGE_ARCHIVE_DM_PIN_LIVE_BY_AUTHOR)? != by_author {
        return Err(corrupt("DM pin author index does not match the live pins"));
    }
    let mut stored_counts = std::collections::BTreeMap::new();
    for row in read
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_AUTHOR_LIVE)?
        .iter()?
    {
        let (key, value) = row?;
        stored_counts.insert(key.value().to_vec(), decode_count(value.value())?);
    }
    if stored_counts != counts {
        return Err(corrupt("DM pin live counts do not match the live pins"));
    }
    let mut orders = std::collections::BTreeSet::new();
    for row in read
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING)?
        .iter()?
    {
        let (key, value) = row?;
        let (account, peer, target) = decode_key(key.value())?;
        let pin = decode_pending(target, value.value())?;
        orders.insert(pending_order_key(account, peer, &pin));
    }
    let mut stored_orders = std::collections::BTreeSet::new();
    for row in read
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_PENDING_ORDER)?
        .iter()?
    {
        stored_orders.insert(row?.0.value().to_vec());
    }
    if stored_orders != orders {
        return Err(corrupt(
            "DM pin pending order does not match the waiting records",
        ));
    }
    for row in read
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_DROPPED)?
        .iter()?
    {
        let (key, value) = row?;
        decode_key(key.value())?;
        decode_order(value.value())?;
    }
    Ok(())
}
