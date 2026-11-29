//! #142: one pin register per (account, peer, target), shared by both people
//! and every device. A record replaces the stored row only when
//! `(changed_at_ms, pin_delivery_id)` is greater; an unpin is kept, so a late
//! older pin cannot bring the pin back.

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
/// The most pin register rows one conversation keeps, pinned and unpinned together: a remote
/// pin names any target it likes, so the registers need a bound of their own.
///
/// Bound label (never-brick R9): class = history window, freed by eviction. A full register
/// drops its oldest unpinned row (else its oldest pin whose target never arrived) and raises
/// the conversation's floor to it, so history never blocks a new pin. Only 4,096 live pins of
/// held messages refuse a new pin (polite refuse; unpinning one frees a row).
pub(super) const MAX_DM_PIN_ROWS: usize = 4_096;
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
    /// This conversation's pin register is full; the record is dropped.
    OverCap,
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

fn index_key(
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
/// pin_delivery_id)` wins. A target that has not arrived yet keeps its
/// register row, as a reaction that arrives before its message does; a
/// deleted target or one of another conversation is refused.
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
    if let Some((message, _)) = record_in_write(write, account, pin.target)?
        && message.peer_account_id() != peer
    {
        return Ok(PinOutcome::MissingTarget);
    }
    let row_key = key(account, peer, pin.target);
    let held = write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?
        .get(row_key.as_slice())?
        .map(|row| decode(row_key.as_slice(), row.value()))
        .transpose()?;
    if held.is_none() {
        let order = (pin.changed_at_ms, pin.pin_delivery_id);
        if floor_in_write(write, account, peer)?.is_some_and(|floor| order <= floor) {
            return Ok(PinOutcome::Older);
        }
        match make_room_in_write(write, account, peer, &pin)? {
            Room::Free => {}
            Room::IncomingIsOldest => return Ok(PinOutcome::Older),
            Room::Full => return Ok(PinOutcome::OverCap),
        }
    }
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?;
    if held.is_some_and(|held| {
        (pin.changed_at_ms, pin.pin_delivery_id) <= (held.changed_at_ms, held.pin_delivery_id)
    }) {
        return Ok(PinOutcome::Older);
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
    table.insert(row_key.as_slice(), encode(&pin).as_slice())?;
    drop(table);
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

enum Room {
    Free,
    /// The incoming unpin is the oldest droppable row, so it is the one dropped.
    IncomingIsOldest,
    /// Every row is a live pin of a held message.
    Full,
}

fn floor_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
) -> Result<Option<(u64, DeliveryId)>, MessageArchiveStoreError> {
    let table = write.open_table(schema::MESSAGE_ARCHIVE_DM_PIN_FLOORS)?;
    let Some(row) = table.get(conversation_prefix(account, peer).as_slice())? else {
        return Ok(None);
    };
    let value = row.value();
    if value.len() != 8 + 16 {
        return Err(MessageArchiveStoreError::Corrupt(
            "DM pin floor has the wrong length",
        ));
    }
    let mut reader = SliceReader::new(value);
    let changed_at_ms = reader.u64()?;
    let pin_delivery_id = DeliveryId::from_bytes(reader.array::<16>()?);
    Ok(Some((changed_at_ms, pin_delivery_id)))
}

fn raise_floor_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    order: (u64, DeliveryId),
) -> Result<(), MessageArchiveStoreError> {
    if floor_in_write(write, account, peer)?.is_some_and(|floor| floor >= order) {
        return Ok(());
    }
    let mut value = Vec::with_capacity(8 + 16);
    value.extend_from_slice(&order.0.to_be_bytes());
    value.extend_from_slice(order.1.as_bytes());
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_FLOORS)?
        .insert(
            conversation_prefix(account, peer).as_slice(),
            value.as_slice(),
        )?;
    Ok(())
}

/// Frees one register row for a new target when the conversation is full: the oldest unpinned
/// row goes first (the incoming unpin counts as one), else the oldest pin of a message this
/// device never received. The floor rises to what was dropped, so a replay of it stays dropped.
fn make_room_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    incoming: &ArchivedPin,
) -> Result<Room, MessageArchiveStoreError> {
    let prefix = conversation_prefix(account, peer);
    let mut rows = 0_usize;
    let mut oldest_unpinned: Option<ArchivedPin> = None;
    let mut pinned = Vec::new();
    {
        let table = write.open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?;
        for row in table.range(prefix.as_slice()..)? {
            let (key, value) = row?;
            if !key.value().starts_with(&prefix) {
                break;
            }
            rows += 1;
            let held = decode(key.value(), value.value())?;
            if held.pinned {
                pinned.push(held);
            } else if oldest_unpinned.is_none_or(|oldest| order_of(&held) < order_of(&oldest)) {
                oldest_unpinned = Some(held);
            }
        }
    }
    if rows < MAX_DM_PIN_ROWS {
        return Ok(Room::Free);
    }
    let victim = match oldest_unpinned {
        Some(oldest) if incoming.pinned || order_of(&oldest) < order_of(incoming) => oldest,
        Some(_) => {
            raise_floor_in_write(write, account, peer, order_of(incoming))?;
            return Ok(Room::IncomingIsOldest);
        }
        None => {
            pinned.sort_by_key(order_of);
            let mut orphan = None;
            for held in pinned {
                if record_in_write(write, account, held.target)?.is_none() {
                    orphan = Some(held);
                    break;
                }
            }
            match orphan {
                Some(orphan) => orphan,
                None if !incoming.pinned => {
                    raise_floor_in_write(write, account, peer, order_of(incoming))?;
                    return Ok(Room::IncomingIsOldest);
                }
                None => return Ok(Room::Full),
            }
        }
    };
    remove_target_in_write(write, account, peer, victim.target)?;
    raise_floor_in_write(write, account, peer, order_of(&victim))?;
    Ok(Room::Free)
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
