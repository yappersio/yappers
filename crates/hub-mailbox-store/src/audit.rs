//! Restartable pending-count repair against authoritative bitmaps, including concurrent deltas.
use crate::{
    ClockSample, Result, Store, StoreCommit, StoreError, counters, data, schema, tables,
    transaction::WriteTransaction,
};
use hub_core::mailbox_next::{
    ids::{AllocationId, CopyId, SlotId},
    storage_types::{data_rows::SlotAuditRow, slots::SlotRecord},
};

fn key(allocation: AllocationId, slot: SlotId) -> Vec<u8> {
    [
        b"audit".as_slice(),
        schema::slot_key(allocation, slot).as_slice(),
    ]
    .concat()
}
pub(crate) fn forget(tx: &WriteTransaction, allocation: AllocationId, slot: SlotId) -> Result<()> {
    tables::delete(tx, schema::MAINTENANCE, &key(allocation, slot))
}
fn fresh(tx: &WriteTransaction, allocation: AllocationId, slot: SlotId) -> Result<SlotAuditRow> {
    Ok(SlotAuditRow {
        allocation,
        slot,
        next_sequence: 1,
        captured_tail: counters::allocation_usage(tx, allocation)?
            .next_sequence
            .checked_sub(1)
            .ok_or(StoreError::Integrity)?,
        counted: 0,
        blocked: false,
        ext: Default::default(),
    })
}
pub(crate) fn start(tx: &WriteTransaction, allocation: AllocationId, slot: SlotId) -> Result<()> {
    let key = key(allocation, slot);
    if tables::raw_get(tx, schema::MAINTENANCE, &key)?.is_none() {
        tables::put(tx, schema::MAINTENANCE, &key, &fresh(tx, allocation, slot)?)?;
    }
    Ok(())
}
pub(crate) fn delta(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: SlotId,
    sequence: u64,
    adding: bool,
) -> Result<()> {
    let key = key(allocation, slot);
    let Some(mut audit): Option<SlotAuditRow> = tables::get(tx, schema::MAINTENANCE, &key)? else {
        return Ok(());
    };
    if sequence < audit.next_sequence || sequence > audit.captured_tail {
        let count = if adding {
            audit.counted.checked_add(1)
        } else {
            audit.counted.checked_sub(1)
        };
        if let Some(count) = count {
            audit.counted = count;
        } else {
            let ext = audit.ext;
            audit = fresh(tx, allocation, slot)?;
            audit.ext = ext;
        }
        tables::put(tx, schema::MAINTENANCE, &key, &audit)?;
    }
    Ok(())
}
impl Store {
    /// Audits at most 128 ordered rows; Some returns an atomically repaired exact count.
    /// None retains bounded progress, including a no-rights retry when a row is opaque.
    pub fn audit_slot_counts(
        &self,
        sample: ClockSample,
        allocation: AllocationId,
        slot: SlotId,
    ) -> Result<StoreCommit<Option<u32>>> {
        self.write(sample, false, |tx, _| {
            let slot_key = schema::slot_key(allocation, slot);
            let (table, mut row) = match tables::get::<SlotRecord>(tx, schema::SLOTS, &slot_key)? {
                Some(row) => (schema::SLOTS, row),
                None => (
                    schema::REMOVED_SLOTS,
                    tables::get::<SlotRecord>(tx, schema::REMOVED_SLOTS, &slot_key)?
                        .ok_or(StoreError::NotFound)?,
                ),
            };
            start(tx, allocation, slot)?;
            let key = key(allocation, slot);
            let mut audit: SlotAuditRow =
                tables::get(tx, schema::MAINTENANCE, &key)?.ok_or(StoreError::Integrity)?;
            let after = schema::order_key(allocation, audit.next_sequence.saturating_sub(1));
            let rows = tables::scan_prefix(
                tx,
                schema::ORDER,
                allocation.as_bytes(),
                Some(&after),
                data::TURN_ROWS,
                data::TURN_BYTES,
            )?;
            let mut complete = rows.len() < data::TURN_ROWS;
            for (order, value) in rows {
                let sequence = tables::u64_value(order.get(32..).ok_or(StoreError::Integrity)?)?;
                if sequence > audit.captured_tail {
                    complete = true;
                    break;
                }
                audit.next_sequence = sequence.checked_add(1).ok_or(StoreError::Integrity)?;
                let id = CopyId::from_bytes(
                    value
                        .as_slice()
                        .try_into()
                        .map_err(|_| StoreError::Integrity)?,
                );
                let copy = match data::metadata(tx, id) {
                    Ok(Some(copy)) => copy,
                    Ok(None) => continue,
                    Err(error) if tables::unknown(&error) => {
                        audit.blocked = true;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if copy.allocation != allocation || copy.sequence != sequence {
                    return Err(StoreError::Integrity);
                }
                if copy.pending_bitmap & data::bit(row.bitmap_position)? != 0 {
                    audit.counted = audit.counted.checked_add(1).ok_or(StoreError::Integrity)?;
                }
            }
            complete |= audit.next_sequence > audit.captured_tail;
            if complete && !audit.blocked {
                row.pending_count = audit.counted;
                tables::put(tx, table, &slot_key, &row)?;
                tables::delete(tx, schema::MAINTENANCE, &key)?;
                return Ok(Some(audit.counted));
            }
            if complete {
                let ext = audit.ext;
                audit = fresh(tx, allocation, slot)?;
                audit.ext = ext;
            }
            tables::put(tx, schema::MAINTENANCE, &key, &audit)?;
            Ok(None)
        })
    }
}

#[cfg(test)]
mod tests;
