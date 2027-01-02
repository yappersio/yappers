//! This device's packet activity (P-ACCOUNT-LOG AL2): one row per delivery this device sent
//! or received, and per DM a sibling device's DM history log copied here (D2), each written in
//! the transaction that commits that fact. The rows are local and ephemeral: never signed, never
//! synced, and an account keeps its newest [`MAX_PACKET_ACTIVITY_ROWS`] (D3). A delivery's state
//! is not stored here; readers join the outbox and inbox per row.
//!
//! One table, two key spaces per account:
//! - `account` (32 bytes): the account's row count, a big-endian `u64`;
//! - `account || !created_at_ms || delivery_id || direction` (57 bytes): one row, so an
//!   account's rows run newest first, then by delivery id.

use std::collections::BTreeMap;
use std::ops::Bound;

use hub_core::{
    codec::encode_canonical_body,
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    packet::PacketEnvelope,
    receipt::Receipt,
    wire::{ActivityDirection, ContentType, PacketKind},
};
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};

use crate::{Store, StoreError, StoreResult, schema};

/// The rows an account keeps; past it the oldest row is dropped in the same write (D3).
///
/// bound: live -- a ring: the oldest row goes when a new one comes.
pub const MAX_PACKET_ACTIVITY_ROWS: u64 = 20_000;
/// The most rows one page reads.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_PACKET_ACTIVITY_PAGE: usize = 100;

const VALUE_VERSION: u8 = 1;
const COUNT_KEY_BYTES: usize = AccountId::BYTE_LEN;
const ROW_KEY_BYTES: usize = AccountId::BYTE_LEN + 8 + DeliveryId::BYTE_LEN + 1;
const FIXED_VALUE_BYTES: usize =
    1 + DeviceId::BYTE_LEN + 4 + AccountId::BYTE_LEN + PacketId::BYTE_LEN + 4 + 2 + 8 + 1;

/// One packet as this device saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PacketActivityRecord {
    pub account_id: AccountId,
    pub direction: ActivityDirection,
    /// The device that sent or received the packet: this one, or the sibling whose DM history
    /// this device copied it from.
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub peer_account: AccountId,
    pub delivery_id: DeliveryId,
    pub packet_id: PacketId,
    pub delivery_revision: u32,
    pub packet_kind: PacketKind,
    pub content_type: ContentType,
    pub byte_count: u64,
    pub created_at_ms: u64,
}

impl PacketActivityRecord {
    /// The row of a packet this device queued for sending.
    pub(crate) fn sent(envelope: &PacketEnvelope) -> Result<Self, StoreError> {
        Ok(Self {
            account_id: envelope.from_account,
            direction: ActivityDirection::SENT,
            author_device_id: envelope.from_device,
            author_device_generation: envelope.from_device_generation,
            peer_account: envelope.to_account,
            delivery_id: envelope.delivery_id,
            packet_id: envelope.packet_id,
            delivery_revision: envelope.delivery_revision,
            packet_kind: envelope.kind,
            content_type: envelope.content_type.clone(),
            byte_count: envelope_bytes(envelope)?,
            created_at_ms: envelope.created_at_ms,
        })
    }

    /// The row of a packet this device received, at the time its receipt names.
    pub(crate) fn received(
        envelope: &PacketEnvelope,
        receipt: &Receipt,
    ) -> Result<Self, StoreError> {
        let unsigned = &receipt.unsigned;
        Ok(Self {
            account_id: unsigned.receiver_account,
            direction: ActivityDirection::RECEIVED,
            author_device_id: unsigned.receiving_device,
            author_device_generation: unsigned.receiving_device_generation,
            peer_account: envelope.from_account,
            delivery_id: envelope.delivery_id,
            packet_id: envelope.packet_id,
            delivery_revision: envelope.delivery_revision,
            packet_kind: envelope.kind,
            content_type: envelope.content_type.clone(),
            byte_count: envelope_bytes(envelope)?,
            created_at_ms: unsigned.received_at_ms,
        })
    }

    fn key(&self) -> [u8; ROW_KEY_BYTES] {
        row_key(
            self.account_id,
            self.created_at_ms,
            self.delivery_id,
            self.direction,
        )
    }
}

/// Where a page of an account's rows starts: after every row of this delivery at this time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacketActivityCursor {
    pub created_at_ms: u64,
    pub delivery_id: DeliveryId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PacketActivityPage {
    /// Newest first, then by delivery id.
    pub records: Vec<PacketActivityRecord>,
    pub has_more: bool,
}

pub struct PacketActivityRepository<'store> {
    store: &'store Store,
}

impl<'store> PacketActivityRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    /// Up to `limit` of `account_id`'s rows after `after`, newest first: one range read.
    pub fn page(
        &self,
        account_id: AccountId,
        after: Option<PacketActivityCursor>,
        limit: usize,
    ) -> Result<PacketActivityPage, PacketActivityStoreError> {
        if !(1..=MAX_PACKET_ACTIVITY_PAGE).contains(&limit) {
            return Err(PacketActivityStoreError::InvalidLimit);
        }
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::LOCAL_PACKET_ACTIVITY)?;
        let start = match after {
            // No row has direction byte 0xff, so this skips every row of the cursor's delivery.
            Some(cursor) => Bound::Excluded(row_key_with_tag(
                account_id,
                cursor.created_at_ms,
                cursor.delivery_id,
                u8::MAX,
            )),
            None => Bound::Excluded(count_key_end(account_id)),
        };
        let end = Bound::Included(account_rows_end(account_id));
        let mut records = Vec::with_capacity(limit);
        let mut has_more = false;
        for entry in table.range::<&[u8]>((
            start.as_ref().map(|key| key.as_slice()),
            end.as_ref().map(|key| key.as_slice()),
        ))? {
            if records.len() == limit {
                has_more = true;
                break;
            }
            let (key, value) = entry?;
            records.push(decode_row(key.value(), value.value())?);
        }
        Ok(PacketActivityPage { records, has_more })
    }

    /// How many rows `account_id` keeps.
    pub fn count(&self, account_id: AccountId) -> Result<u64, PacketActivityStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::LOCAL_PACKET_ACTIVITY)?;
        Ok(read_count(&table, account_id)?)
    }
}

/// When `account_id`'s packets of `content_type` were queued for sending, by friend: one range
/// read over the account's rows.
pub(crate) fn sent_times_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    content_type: &str,
) -> Result<crate::webxdc_state::SentTimes, StoreError> {
    let table = read.open_table(schema::LOCAL_PACKET_ACTIVITY)?;
    let mut sent = crate::webxdc_state::SentTimes::default();
    let full = read_count(&table, account_id)? >= MAX_PACKET_ACTIVITY_ROWS;
    for entry in table
        .range::<&[u8]>((
            Bound::Excluded(count_key_end(account_id).as_slice()),
            Bound::Included(account_rows_end(account_id).as_slice()),
        ))?
        .rev()
    {
        let (key, value) = entry?;
        let Ok(record) = decode_row(key.value(), value.value()) else {
            continue;
        };
        // The oldest row kept: what came before it is no longer recorded.
        if full && sent.known_from_ms == 0 {
            sent.known_from_ms = record.created_at_ms;
        }
        if record.direction == ActivityDirection::SENT
            && record.content_type.as_str() == content_type
        {
            sent.by_peer
                .entry(record.peer_account)
                .or_default()
                .push(record.created_at_ms);
        }
    }
    Ok(sent)
}

/// Writes `record`'s row, replacing the same row written before. Past the bound the account's
/// oldest row is dropped.
pub(crate) fn insert_in_write(
    write: &WriteTransaction,
    record: &PacketActivityRecord,
) -> Result<(), StoreError> {
    let encoded = encode_value(record)?;
    let mut table = write.open_table(schema::LOCAL_PACKET_ACTIVITY)?;
    // A replaced row that does not decode is treated as gone: one bad row never fails a send or
    // a receive.
    let previous = table
        .insert(record.key().as_slice(), encoded.as_slice())?
        .map(|value| decode_row(record.key().as_slice(), value.value()).ok());
    if let Some(previous) = previous {
        if let Some(previous) = previous
            && previous.packet_id != record.packet_id
        {
            crate::inbox::activity_receipts::evicted(write, &previous, &table)?;
        }
        return Ok(());
    }
    let mut count = read_count(&table, record.account_id)?
        .checked_add(1)
        .ok_or(StoreError::Corrupt("packet activity count overflow"))?;
    while count > MAX_PACKET_ACTIVITY_ROWS {
        let oldest = table
            .range::<&[u8]>((
                Bound::Excluded(count_key_end(record.account_id).as_slice()),
                Bound::Included(account_rows_end(record.account_id).as_slice()),
            ))?
            .next_back()
            .transpose()?
            .map(|(key, value)| {
                (
                    key.value().to_vec(),
                    decode_row(key.value(), value.value()).ok(),
                )
            })
            .ok_or(StoreError::Corrupt(
                "packet activity count exceeds its rows",
            ))?;
        table.remove(oldest.0.as_slice())?;
        // An oldest row that does not decode is evicted all the same, without its receipt hook.
        if let Some(row) = &oldest.1 {
            crate::inbox::activity_receipts::evicted(write, row, &table)?;
        }
        count -= 1;
    }
    write_count(&mut table, record.account_id, count)
}

/// Removes the row of `envelope` received under `receipt`, if it is still kept.
pub(crate) fn remove_received_in_write(
    write: &WriteTransaction,
    envelope: &PacketEnvelope,
    receipt: &Receipt,
) -> Result<(), StoreError> {
    remove_in_write(
        write,
        receipt.unsigned.receiver_account,
        receipt.unsigned.received_at_ms,
        envelope.delivery_id,
        ActivityDirection::RECEIVED,
    )
}

/// Removes the row an earlier revision of a sent delivery wrote, if it is still kept.
pub(crate) fn remove_sent_in_write(
    write: &WriteTransaction,
    envelope: &PacketEnvelope,
) -> Result<(), StoreError> {
    remove_in_write(
        write,
        envelope.from_account,
        envelope.created_at_ms,
        envelope.delivery_id,
        ActivityDirection::SENT,
    )
}

fn remove_in_write(
    write: &WriteTransaction,
    account_id: AccountId,
    created_at_ms: u64,
    delivery_id: DeliveryId,
    direction: ActivityDirection,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::LOCAL_PACKET_ACTIVITY)?;
    let key = row_key(account_id, created_at_ms, delivery_id, direction);
    let removed = table
        .remove(key.as_slice())?
        .map(|value| decode_row(key.as_slice(), value.value()))
        .transpose()
        .map_err(|_| StoreError::Corrupt("removed packet activity row"))?;
    let Some(removed) = removed else {
        return Ok(());
    };
    crate::inbox::activity_receipts::evicted(write, &removed, &table)?;
    let count = read_count(&table, account_id)?
        .checked_sub(1)
        .ok_or(StoreError::Corrupt(
            "packet activity count is behind its rows",
        ))?;
    write_count(&mut table, account_id, count)
}

/// The deferred audit: every account's count row matches its rows, and every row decodes.
pub(crate) fn audit(database: &redb::Database) -> Result<(), PacketActivityStoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::LOCAL_PACKET_ACTIVITY)?;
    let (counts, rows) = derive_counts(&table)?;
    if counts != rows {
        return Err(PacketActivityStoreError::Corrupt(
            "packet activity counts disagree with their rows",
        ));
    }
    Ok(())
}

/// The repair after a failed [`audit`]: drops the rows that do not decode and writes every
/// account's count from the rows left.
pub(crate) fn rebuild_counts(database: &redb::Database) -> Result<(), StoreError> {
    let write = crate::durable_write(database)?;
    {
        let mut table = write.open_table(schema::LOCAL_PACKET_ACTIVITY)?;
        let mut dropped = Vec::new();
        let mut rows = BTreeMap::<AccountId, u64>::new();
        for entry in table.iter()? {
            let (key, value) = entry?;
            let key = key.value();
            match decode_row(key, value.value()) {
                Ok(record) => *rows.entry(record.account_id).or_default() += 1,
                // Every count row is written again below.
                Err(_) => dropped.push(key.to_vec()),
            }
        }
        for key in dropped {
            table.remove(key.as_slice())?;
        }
        for (account_id, count) in rows {
            write_count(&mut table, account_id, count)?;
        }
    }
    write.commit()?;
    Ok(())
}

type AccountCounts = BTreeMap<AccountId, u64>;

fn derive_counts(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<(AccountCounts, AccountCounts), PacketActivityStoreError> {
    let mut counts = AccountCounts::new();
    let mut rows = AccountCounts::new();
    for entry in table.iter()? {
        let (key, value) = entry?;
        if key.value().len() == COUNT_KEY_BYTES {
            let account_id =
                AccountId::from_bytes(key.value().try_into().expect("count key is one account id"));
            counts.insert(account_id, decode_count(value.value())?);
        } else {
            let record = decode_row(key.value(), value.value())?;
            *rows.entry(record.account_id).or_default() += 1;
        }
    }
    counts.retain(|_, count| *count != 0);
    Ok((counts, rows))
}

fn read_count(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account_id: AccountId,
) -> Result<u64, StoreError> {
    table
        .get(account_id.as_bytes().as_slice())?
        .map_or(Ok(0), |value| {
            decode_count(value.value())
                .map_err(|_| StoreError::Corrupt("packet activity count row is invalid"))
        })
}

fn write_count(
    table: &mut redb::Table<&'static [u8], &'static [u8]>,
    account_id: AccountId,
    count: u64,
) -> Result<(), StoreError> {
    if count == 0 {
        table.remove(account_id.as_bytes().as_slice())?;
    } else {
        table.insert(
            account_id.as_bytes().as_slice(),
            count.to_be_bytes().as_slice(),
        )?;
    }
    Ok(())
}

fn decode_count(value: &[u8]) -> Result<u64, PacketActivityStoreError> {
    <[u8; 8]>::try_from(value)
        .map(u64::from_be_bytes)
        .map_err(|_| PacketActivityStoreError::Corrupt("packet activity count row is invalid"))
}

fn envelope_bytes(envelope: &PacketEnvelope) -> Result<u64, StoreError> {
    encode_canonical_body(envelope)
        .ok()
        .and_then(|encoded| u64::try_from(encoded.len()).ok())
        .ok_or(StoreError::Corrupt(
            "packet activity envelope does not encode",
        ))
}

fn direction_tag(direction: ActivityDirection) -> u8 {
    u8::try_from(direction.code()).expect("activity direction codes fit one byte")
}

fn row_key(
    account_id: AccountId,
    created_at_ms: u64,
    delivery_id: DeliveryId,
    direction: ActivityDirection,
) -> [u8; ROW_KEY_BYTES] {
    row_key_with_tag(
        account_id,
        created_at_ms,
        delivery_id,
        direction_tag(direction),
    )
}

fn row_key_with_tag(
    account_id: AccountId,
    created_at_ms: u64,
    delivery_id: DeliveryId,
    tag: u8,
) -> [u8; ROW_KEY_BYTES] {
    let mut key = [0_u8; ROW_KEY_BYTES];
    key[..32].copy_from_slice(account_id.as_bytes());
    key[32..40].copy_from_slice(&(u64::MAX - created_at_ms).to_be_bytes());
    key[40..56].copy_from_slice(delivery_id.as_bytes());
    key[56] = tag;
    key
}

/// The count key, padded to a row key: every row key of the account sorts after it.
fn count_key_end(account_id: AccountId) -> [u8; ROW_KEY_BYTES] {
    let mut key = [0_u8; ROW_KEY_BYTES];
    key[..32].copy_from_slice(account_id.as_bytes());
    key
}

fn account_rows_end(account_id: AccountId) -> [u8; ROW_KEY_BYTES] {
    let mut key = [u8::MAX; ROW_KEY_BYTES];
    key[..32].copy_from_slice(account_id.as_bytes());
    key
}

fn encode_value(record: &PacketActivityRecord) -> Result<Vec<u8>, StoreError> {
    let content_type = record.content_type.as_str().as_bytes();
    let content_type_len = u8::try_from(content_type.len())
        .map_err(|_| StoreError::Corrupt("packet activity content type is too long"))?;
    let mut value = Vec::with_capacity(FIXED_VALUE_BYTES + content_type.len());
    value.push(VALUE_VERSION);
    value.extend_from_slice(record.author_device_id.as_bytes());
    value.extend_from_slice(&record.author_device_generation.to_be_bytes());
    value.extend_from_slice(record.peer_account.as_bytes());
    value.extend_from_slice(record.packet_id.as_bytes());
    value.extend_from_slice(&record.delivery_revision.to_be_bytes());
    value.extend_from_slice(&record.packet_kind.code().to_be_bytes());
    value.extend_from_slice(&record.byte_count.to_be_bytes());
    value.push(content_type_len);
    value.extend_from_slice(content_type);
    Ok(value)
}

fn decode_row(key: &[u8], value: &[u8]) -> Result<PacketActivityRecord, PacketActivityStoreError> {
    let invalid = PacketActivityStoreError::Corrupt("packet activity row is invalid");
    if key.len() != ROW_KEY_BYTES
        || value.len() < FIXED_VALUE_BYTES
        || value[0] != VALUE_VERSION
        || value.len() != FIXED_VALUE_BYTES + usize::from(value[FIXED_VALUE_BYTES - 1])
    {
        return Err(invalid);
    }
    let direction = match u16::from(key[56]) {
        code if code == ActivityDirection::SENT.code() => ActivityDirection::SENT,
        code if code == ActivityDirection::RECEIVED.code() => ActivityDirection::RECEIVED,
        _ => return Err(invalid),
    };
    let field = |start: usize, len: usize| &value[start..start + len];
    let packet_kind = PacketKind::from_code(u16::from_be_bytes(
        field(105, 2).try_into().expect("fixed packet kind"),
    ))
    .filter(|kind| kind.is_known())
    .ok_or(PacketActivityStoreError::Corrupt(
        "packet activity row is invalid",
    ))?;
    let content_type = std::str::from_utf8(&value[FIXED_VALUE_BYTES..])
        .ok()
        .and_then(|content_type| ContentType::new(content_type.to_owned()).ok())
        .ok_or(PacketActivityStoreError::Corrupt(
            "packet activity row is invalid",
        ))?;
    Ok(PacketActivityRecord {
        account_id: AccountId::from_bytes(key[..32].try_into().expect("fixed account id")),
        direction,
        author_device_id: DeviceId::from_bytes(field(1, 32).try_into().expect("fixed device")),
        author_device_generation: u32::from_be_bytes(
            field(33, 4).try_into().expect("fixed generation"),
        ),
        peer_account: AccountId::from_bytes(field(37, 32).try_into().expect("fixed peer")),
        delivery_id: DeliveryId::from_bytes(key[40..56].try_into().expect("fixed delivery id")),
        packet_id: PacketId::from_bytes(field(69, 32).try_into().expect("fixed packet id")),
        delivery_revision: u32::from_be_bytes(field(101, 4).try_into().expect("fixed revision")),
        packet_kind,
        content_type,
        byte_count: u64::from_be_bytes(field(107, 8).try_into().expect("fixed byte count")),
        created_at_ms: u64::MAX
            - u64::from_be_bytes(key[32..40].try_into().expect("fixed creation time")),
    })
}

#[derive(Debug, thiserror::Error)]
pub enum PacketActivityStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("packet activity page limit is outside 1..=100")]
    InvalidLimit,
    #[error("packet activity storage is corrupt: {0}")]
    Corrupt(&'static str),
}

store_error_from_redb!(PacketActivityStoreError);

#[cfg(test)]
#[path = "local_packet_activity_tests.rs"]
mod tests;

fn receipt_activity_key(receipt: &Receipt) -> [u8; ROW_KEY_BYTES] {
    row_key(
        receipt.unsigned.receiver_account,
        receipt.unsigned.received_at_ms,
        receipt.unsigned.delivery_id,
        ActivityDirection::RECEIVED,
    )
}
fn receipt_activity_matches(record: &PacketActivityRecord, receipt: &Receipt) -> bool {
    record.direction == ActivityDirection::RECEIVED
        && record.packet_id == receipt.unsigned.packet_id
        && record.delivery_revision == receipt.unsigned.delivery_revision
        && record.peer_account == receipt.unsigned.sender_account
        && record.author_device_id == receipt.unsigned.receiving_device
        && record.author_device_generation == receipt.unsigned.receiving_device_generation
}
pub(crate) fn has_received_receipt_in_table(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    receipt: &Receipt,
) -> StoreResult<bool> {
    let key = receipt_activity_key(receipt);
    Ok(table
        .get(key.as_slice())?
        .and_then(|value| decode_row(key.as_slice(), value.value()).ok())
        .is_some_and(|record| receipt_activity_matches(&record, receipt)))
}
pub(crate) fn has_received_receipt_in_write(
    write: &WriteTransaction,
    receipt: &Receipt,
) -> StoreResult<bool> {
    has_received_receipt_in_table(&write.open_table(schema::LOCAL_PACKET_ACTIVITY)?, receipt)
}
pub(crate) fn has_received_receipt_in_read(
    read: &redb::ReadTransaction,
    receipt: &Receipt,
) -> StoreResult<bool> {
    has_received_receipt_in_table(&read.open_table(schema::LOCAL_PACKET_ACTIVITY)?, receipt)
}
