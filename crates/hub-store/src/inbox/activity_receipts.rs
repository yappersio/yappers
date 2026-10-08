//! Signed receipt copies for local activity display only. Never replay/admission evidence.
//! Kept while the exact activity row exists (newest20,000 per account), pruned by its eviction hook.
use crate::{StoreError, StoreResult, schema};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::PacketId,
    receipt::Receipt,
};
use redb::ReadableTable;
const CURSOR: &[u8] = b"~display_cursor";
const USAGE: &[u8] = b"~display_usage";
fn key(packet: PacketId) -> [u8; 33] {
    let mut key = [0; 33];
    key[0] = b'z';
    key[1..].copy_from_slice(packet.as_bytes());
    key
}
fn read_usage(bytes: &[u8]) -> Option<[u64; 2]> {
    if bytes.len() != 16 {
        return None;
    }
    Some([
        u64::from_be_bytes(bytes[..8].try_into().ok()?),
        u64::from_be_bytes(bytes[8..].try_into().ok()?),
    ])
}
fn store_usage(write: &redb::WriteTransaction, value: [u64; 2]) -> StoreResult<()> {
    let bytes = value
        .into_iter()
        .flat_map(u64::to_be_bytes)
        .collect::<Vec<_>>();
    write
        .open_table(schema::INBOX_RETENTION)?
        .insert(USAGE, bytes.as_slice())?;
    Ok(())
}
pub(crate) fn initialize(write: &redb::WriteTransaction, fresh: bool) -> StoreResult<()> {
    let mut table = write.open_table(schema::INBOX_RETENTION)?;
    let valid = table
        .get(USAGE)?
        .is_some_and(|value| read_usage(value.value()).is_some())
        && table.get(CURSOR)?.is_some_and(|value| {
            matches!(value.value(), [1])
                || value.value().first() == Some(&0) && matches!(value.value().len(), 1 | 34)
        });
    if !valid {
        table.insert(CURSOR, if fresh { &[1u8][..] } else { &[0u8][..] })?;
        table.insert(USAGE, &[0u8; 16][..])?;
    }
    Ok(())
}
fn adjust(
    write: &redb::WriteTransaction,
    rowkey: &[u8],
    added: u64,
    removed: u64,
    bytes_added: u64,
    bytes_removed: u64,
) -> StoreResult<()> {
    initialize(write, false)?;
    let table = write.open_table(schema::INBOX_RETENTION)?;
    let cursor = table
        .get(CURSOR)?
        .ok_or(StoreError::Corrupt("activity receipt cursor missing"))?
        .value()
        .to_vec();
    if cursor[0] == 0 && (cursor.len() == 1 || rowkey > &cursor[1..]) {
        return Ok(());
    }
    let usage = read_usage(
        table
            .get(USAGE)?
            .ok_or(StoreError::Corrupt("activity receipt usage missing"))?
            .value(),
    )
    .ok_or(StoreError::Corrupt("activity receipt usage invalid"))?;
    drop(table);
    let Some(rows) = usage[0]
        .checked_add(added)
        .and_then(|value| value.checked_sub(removed))
    else {
        write
            .open_table(schema::INBOX_RETENTION)?
            .insert(CURSOR, &[0u8][..])?;
        store_usage(write, [0, 0])?;
        return Ok(());
    };
    let Some(bytes) = usage[1]
        .checked_add(bytes_added)
        .and_then(|value| value.checked_sub(bytes_removed))
    else {
        write
            .open_table(schema::INBOX_RETENTION)?
            .insert(CURSOR, &[0u8][..])?;
        store_usage(write, [0, 0])?;
        return Ok(());
    };
    store_usage(write, [rows, bytes])
}
pub(super) fn preserve(write: &redb::WriteTransaction, receipt: &Receipt) -> StoreResult<()> {
    if !crate::local_packet_activity::has_received_receipt_in_write(write, receipt)? {
        return Ok(());
    }
    let encoded = encode_canonical_body(receipt)
        .map_err(|_| StoreError::Corrupt("activity receipt encoding"))?;
    let rowkey = key(receipt.unsigned.packet_id);
    let previous = write
        .open_table(schema::INBOX_RETENTION)?
        .insert(rowkey.as_slice(), encoded.as_slice())?
        .map(|value| value.value().len() as u64);
    adjust(
        write,
        &rowkey,
        u64::from(previous.is_none()),
        0,
        encoded.len() as u64,
        previous.unwrap_or(0),
    )
}
/// Called while the activity table is mutably open: this intentionally consults
/// the supplied activity table for a remaining exact reference, never reopens
/// that table or changes packet evidence.
pub(crate) fn evicted(
    write: &redb::WriteTransaction,
    record: &crate::PacketActivityRecord,
    activity: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> StoreResult<()> {
    let rowkey = key(record.packet_id);
    let copy = write
        .open_table(schema::INBOX_RETENTION)?
        .get(rowkey.as_slice())?
        .map(|value| value.value().to_vec());
    let Some(copy) = copy else {
        return Ok(());
    };
    if let Ok(receipt) = decode_canonical_body::<Receipt>(&copy)
        && receipt.unsigned.packet_id == record.packet_id
        && crate::local_packet_activity::has_received_receipt_in_table(activity, &receipt)?
    {
        return Ok(());
    }
    write
        .open_table(schema::INBOX_RETENTION)?
        .remove(rowkey.as_slice())?;
    adjust(write, &rowkey, 0, 1, 0, copy.len() as u64)
}
pub(super) fn lookup(
    read: &redb::ReadTransaction,
    packet: PacketId,
) -> StoreResult<Option<Receipt>> {
    let copy = read
        .open_table(schema::INBOX_RETENTION)?
        .get(key(packet).as_slice())?
        .map(|value| value.value().to_vec());
    let Some(copy) = copy else {
        return Ok(None);
    };
    let Ok(receipt) = decode_canonical_body::<Receipt>(&copy) else {
        return Ok(None);
    };
    if receipt.unsigned.packet_id != packet
        || !crate::local_packet_activity::has_received_receipt_in_read(read, &receipt)?
    {
        return Ok(None);
    }
    Ok(Some(receipt))
}
pub(super) fn pending(read: &redb::ReadTransaction) -> StoreResult<bool> {
    let table = read.open_table(schema::INBOX_RETENTION)?;
    Ok(!table
        .get(CURSOR)?
        .is_some_and(|value| value.value() == [1u8])
        || !table
            .get(USAGE)?
            .is_some_and(|value| read_usage(value.value()).is_some()))
}
pub(super) fn row_count(write: &redb::WriteTransaction) -> StoreResult<Option<u64>> {
    let table = write.open_table(schema::INBOX_RETENTION)?;
    if !table
        .get(CURSOR)?
        .is_some_and(|value| value.value() == [1u8])
    {
        return Ok(None);
    }
    Ok(table
        .get(USAGE)?
        .and_then(|value| read_usage(value.value()))
        .map(|value| value[0]))
}
pub(super) fn maintain(write: &redb::WriteTransaction, limit: usize) -> StoreResult<usize> {
    initialize(write, false)?;
    let table = write.open_table(schema::INBOX_RETENTION)?;
    let cursor = table
        .get(CURSOR)?
        .ok_or(StoreError::Corrupt("activity receipt cursor missing"))?
        .value()
        .to_vec();
    if cursor[0] == 1 || limit == 0 {
        return Ok(0);
    }
    let lower = [b'z'];
    let mut upper = [0xff; 33];
    upper[0] = b'z';
    let start = if cursor.len() == 1 {
        std::ops::Bound::Included(lower.as_slice())
    } else {
        std::ops::Bound::Excluded(&cursor[1..])
    };
    let rows = table
        .range::<&[u8]>((start, std::ops::Bound::Included(upper.as_slice())))?
        .take(limit)
        .map(|entry| {
            let (key, value) = entry?;
            Ok((key.value().to_vec(), value.value().to_vec()))
        })
        .collect::<StoreResult<Vec<_>>>()?;
    let mut usage = read_usage(
        table
            .get(USAGE)?
            .ok_or(StoreError::Corrupt("activity receipt usage missing"))?
            .value(),
    )
    .ok_or(StoreError::Corrupt("activity receipt usage invalid"))?;
    drop(table);
    for (key, value) in &rows {
        let valid = match decode_canonical_body::<Receipt>(value) {
            Ok(receipt) => {
                receipt.unsigned.packet_id.as_bytes() == &key[1..]
                    && crate::local_packet_activity::has_received_receipt_in_write(write, &receipt)?
            }
            Err(_) => false,
        };
        if valid {
            usage[0] = usage[0]
                .checked_add(1)
                .ok_or(StoreError::Corrupt("activity receipt count overflow"))?;
            usage[1] = usage[1]
                .checked_add(value.len() as u64)
                .ok_or(StoreError::Corrupt("activity receipt byte overflow"))?;
        } else {
            write
                .open_table(schema::INBOX_RETENTION)?
                .remove(key.as_slice())?;
        }
    }
    store_usage(write, usage)?;
    let next = if rows.len() < limit {
        vec![1]
    } else {
        let mut next = vec![0];
        next.extend_from_slice(&rows.last().expect("full display batch").0);
        next
    };
    write
        .open_table(schema::INBOX_RETENTION)?
        .insert(CURSOR, next.as_slice())?;
    Ok(rows.len())
}
#[cfg(test)]
pub(super) fn snapshot(read: &redb::ReadTransaction) -> [u64; 2] {
    let table = read.open_table(schema::INBOX_RETENTION).unwrap();
    read_usage(table.get(USAGE).unwrap().unwrap().value()).unwrap()
}
