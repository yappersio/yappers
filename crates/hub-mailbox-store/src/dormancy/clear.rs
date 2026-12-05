//! Removed and dormant positions remain reserved until every predecessor bit is cleared.
use super::*;

pub(super) fn clear_turn(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: SlotId,
    removed: bool,
) -> Result<usize> {
    let table = if removed {
        schema::REMOVED_SLOTS
    } else {
        schema::SLOTS
    };
    let row: SlotRecord = tables::get(tx, table, &schema::slot_key(allocation, slot))?
        .ok_or(StoreError::Integrity)?;
    let key = progress_key(b"clear", allocation, slot);
    let Some(mut progress): Option<ClearProgress> = tables::get(tx, schema::MAINTENANCE, &key)?
    else {
        return Ok(0);
    };
    let blocked = progress_key(b"blocked", allocation, slot);
    if progress.next_sequence == 1 {
        tables::delete(tx, schema::MAINTENANCE, &blocked)?;
    }
    let rows = crate::order::rows(
        tx,
        allocation,
        progress.next_sequence.saturating_sub(1),
        data::TURN_ROWS,
        data::TURN_BYTES,
    )?;
    let mut complete = rows.is_empty() || progress.next_sequence > progress.captured_tail;
    let mut scanned = 0;
    for entry in rows {
        let sequence = entry.sequence;
        if sequence > progress.captured_tail {
            complete = true;
            break;
        }
        scanned += 1;
        progress.next_sequence = sequence.checked_add(1).ok_or(StoreError::Integrity)?;
        let id = entry.id;
        let mut copy = match data::metadata(tx, id) {
            Ok(Some(copy)) => copy,
            Ok(None) => continue,
            Err(error) if tables::unknown(&error) => {
                // Park this row but continue later predecessors. Its position remains reserved.
                tables::raw_put(tx, schema::MAINTENANCE, &blocked, &[1])?;
                continue;
            }
            Err(error) => return Err(error),
        };
        let bit = data::bit(row.bitmap_position)?;
        if copy.allocation != allocation || copy.sequence != sequence {
            return Err(StoreError::Integrity);
        }
        if copy.pending_bitmap & bit == 0 {
            continue;
        }
        if copy.pending_bitmap == bit {
            // A dormant or removed slot is no holder: an un-held sole copy stays for backfill.
            data::release_copy_tx(tx, &mut copy, data::Release::LastBit { bit, stored: false })?;
        } else {
            data::update_slot_counts(tx, allocation, bit, sequence, false)?;
            copy.pending_bitmap &= !bit;
            tables::put(tx, schema::COPY_META, id.as_bytes(), &copy)?;
        }
    }
    if progress.next_sequence > progress.captured_tail {
        complete = true;
    }
    if complete && tables::raw_get(tx, schema::MAINTENANCE, &blocked)?.is_some() {
        progress.next_sequence = 1;
        tables::put(tx, schema::MAINTENANCE, &key, &progress)?;
    } else if complete {
        tables::delete(tx, schema::MAINTENANCE, &blocked)?;
        tables::remove(tx, schema::MAINTENANCE, &key)?;
        if removed {
            tables::remove(
                tx,
                schema::REMOVED_SLOTS,
                &schema::slot_key(allocation, slot),
            )?;
            crate::slot_counts::forget(tx, allocation, slot, row.bitmap_position)?;
            crate::audit::forget(tx, allocation, slot)?;
            // MBX-14: a removed device's rate counters go with it.
            let own = crate::quota::Scope::Own(allocation, slot);
            crate::rate::forget_scope(tx, own)?;
            tables::delete(tx, schema::USAGE, &own.key())?;
        }
    } else {
        tables::put(tx, schema::MAINTENANCE, &key, &progress)?;
    }
    Ok(scanned)
}
