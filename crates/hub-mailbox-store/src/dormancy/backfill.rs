//! Bounded backfill parks unknown rows once per format level without blocking current traffic.
use super::*;

pub(crate) fn backfill_slot_tx(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: SlotId,
    now: u64,
) -> Result<usize> {
    let mut row = load_slot(tx, allocation, slot)?;
    if row.state != SlotState::REACTIVATING {
        return Ok(0);
    }
    let mut progress = row
        .backfill
        .as_ref()
        .ok_or(StoreError::Integrity)?
        .decode()?;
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
                let key = progress_key(b"backfill-retry", allocation, slot);
                let mut retry: BackfillRetryRow = tables::get(tx, schema::MAINTENANCE, &key)?
                    .unwrap_or(BackfillRetryRow {
                        allocation,
                        slot,
                        first_sequence: sequence,
                        format_level: hub_core::FORMAT_LEVEL,
                        ext: Default::default(),
                    });
                retry.first_sequence = retry.first_sequence.min(sequence);
                retry.format_level = hub_core::FORMAT_LEVEL;
                tables::put(tx, schema::MAINTENANCE, &key, &retry)?;
                continue;
            }
            Err(error) => return Err(error),
        };
        if copy.allocation != allocation || copy.sequence != sequence {
            return Err(StoreError::Integrity);
        }
        let bit = data::bit(row.bitmap_position)?;
        if copy.author_slot != Some(slot)
            && now <= data::fence(copy.header.decode()?.not_after)?
            && copy.pending_bitmap & bit == 0
        {
            copy.pending_bitmap |= bit;
            copy.retained_for_backfill = false;
            data::update_slot_counts(tx, allocation, bit, sequence, true)?;
            tables::put(tx, schema::COPY_META, id.as_bytes(), &copy)?;
        }
    }
    if progress.next_sequence > progress.captured_tail {
        complete = true;
    }
    // Preserve count changes made while adding bits and all unknown even row fields.
    row = load_slot(tx, allocation, slot)?;
    if complete {
        row.state = SlotState::ACTIVE;
        row.backfill = None;
    } else {
        row.backfill = Some(CanonicalBytes::from_value(&progress)?);
    }
    tables::put(tx, schema::SLOTS, &schema::slot_key(allocation, slot), &row)?;
    Ok(scanned)
}
