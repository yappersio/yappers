//! Small per-position pending counters; immutable slot metadata is not rewritten per bit.

use crate::{
    Result, StoreError, audit, data, schema,
    tables::{self, ReadTables},
    transaction::WriteTransaction,
};
use hub_core::mailbox_next::{
    ids::{AllocationId, SlotId},
    storage_types::slots::SlotCounterRow,
};

fn key(allocation: AllocationId, position: u8) -> Result<Vec<u8>> {
    data::bit(position)?;
    Ok([allocation.as_bytes().as_slice(), &[position]].concat())
}

pub(crate) fn install(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: SlotId,
    position: u8,
) -> Result<()> {
    let key = key(allocation, position)?;
    if tables::raw_get(tx, schema::SLOT_COUNTS, &key)?.is_some() {
        return Err(StoreError::Integrity);
    }
    tables::put(
        tx,
        schema::SLOT_COUNTS,
        &key,
        &SlotCounterRow {
            slot,
            pending_count: 0,
            ext: Default::default(),
        },
    )
}

pub(crate) fn count(
    tx: &impl ReadTables,
    allocation: AllocationId,
    slot: SlotId,
    position: u8,
) -> Result<u32> {
    let row = load(tx, allocation, slot, position)?;
    Ok(row.pending_count)
}

fn load(
    tx: &impl ReadTables,
    allocation: AllocationId,
    slot: SlotId,
    position: u8,
) -> Result<SlotCounterRow> {
    let row: SlotCounterRow = tables::get(tx, schema::SLOT_COUNTS, &key(allocation, position)?)?
        .ok_or(StoreError::Integrity)?;
    if row.slot != slot {
        return Err(StoreError::Integrity);
    }
    Ok(row)
}

pub(crate) fn repair(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: SlotId,
    position: u8,
    count: u32,
) -> Result<()> {
    let mut row = load(tx, allocation, slot, position)?;
    row.pending_count = count;
    tables::put(tx, schema::SLOT_COUNTS, &key(allocation, position)?, &row)
}

pub(crate) fn forget(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: SlotId,
    position: u8,
) -> Result<()> {
    // A completed predecessor sweep is authoritative even if its derived
    // counter was already corrupt; validate ownership, then retire the counter.
    count(tx, allocation, slot, position)?;
    tables::delete(tx, schema::SLOT_COUNTS, &key(allocation, position)?)
}

pub(crate) fn update(
    tx: &WriteTransaction,
    allocation: AllocationId,
    bitmap: u32,
    sequence: u64,
    adding: bool,
) -> Result<()> {
    for position in 0..32 {
        if bitmap & data::bit(position)? == 0 {
            continue;
        }
        let key = key(allocation, position)?;
        let mut row: SlotCounterRow = match tables::get(tx, schema::SLOT_COUNTS, &key) {
            Ok(Some(row)) => row,
            Ok(None) => return Err(StoreError::Integrity),
            Err(error) if tables::unknown(&error) => continue,
            Err(error) => return Err(error),
        };
        let count = if adding {
            row.pending_count.checked_add(1)
        } else {
            row.pending_count.checked_sub(1)
        };
        if let Some(count) = count {
            row.pending_count = count;
        } else {
            audit::start(tx, allocation, row.slot)?;
            if !adding {
                row.pending_count = 0;
            }
        }
        audit::delta(tx, allocation, row.slot, sequence, adding)?;
        tables::put(tx, schema::SLOT_COUNTS, &key, &row)?;
    }
    Ok(())
}
