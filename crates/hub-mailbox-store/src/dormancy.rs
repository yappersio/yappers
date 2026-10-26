//! Bounded dormant-bit clearing and restartable reactivation; positions are never reused early.
use crate::transaction::WriteTransaction;
use crate::{
    ClockSample, Result, Store, StoreCommit, StoreError, counters, data, schema,
    tables::{self, ReadTables},
};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body},
    mailbox_next::{
        ids::{AllocationId, SlotId},
        storage_types::{
            data_rows::{BackfillRetryRow, ClearProgress},
            slots::{BackfillProgress, SlotRecord, SlotState},
        },
    },
};
mod backfill;
mod clear;
mod maintenance;
pub(crate) use backfill::backfill_slot_tx;
use clear::clear_turn;

const DAY_MS: u64 = 86_400_000;

fn progress_key(prefix: &[u8], allocation: AllocationId, slot: SlotId) -> Vec<u8> {
    [prefix, schema::slot_key(allocation, slot).as_slice()].concat()
}
fn load_slot(tx: &impl ReadTables, allocation: AllocationId, slot: SlotId) -> Result<SlotRecord> {
    let row: SlotRecord = tables::get(tx, schema::SLOTS, &schema::slot_key(allocation, slot))?
        .ok_or(StoreError::Auth)?;
    if row.allocation != allocation || row.roster_slot.decode()?.slot != slot {
        return Err(StoreError::Integrity);
    }
    Ok(row)
}

pub(crate) fn activity_due(
    tx: &impl ReadTables,
    allocation: AllocationId,
    slot: SlotId,
    now: u64,
) -> Result<bool> {
    let row = load_slot(tx, allocation, slot)?;
    let today = u32::try_from(now / DAY_MS).map_err(|_| StoreError::Clock)?;
    Ok(row.state != SlotState::ACTIVE || row.last_seen_day < today)
}

pub(crate) fn touch_slot_tx(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: SlotId,
    now: u64,
) -> Result<()> {
    let mut row = load_slot(tx, allocation, slot)?;
    let today = u32::try_from(now / DAY_MS).map_err(|_| StoreError::Clock)?;
    if row.state == SlotState::ACTIVE && row.last_seen_day >= today {
        return Ok(());
    }
    if row.state == SlotState::DORMANT {
        // The persisted replay barrier already covers bits cleared so far.
        tables::delete(
            tx,
            schema::MAINTENANCE,
            &progress_key(b"clear", allocation, slot),
        )?;
        tables::delete(
            tx,
            schema::MAINTENANCE,
            &progress_key(b"blocked", allocation, slot),
        )?;
        let tail = counters::allocation_usage(tx, allocation)?
            .next_sequence
            .checked_sub(1)
            .ok_or(StoreError::Integrity)?;
        row.state = SlotState::REACTIVATING;
        row.backfill = Some(CanonicalBytes::from_value(&BackfillProgress {
            next_sequence: row.replay_from_seq.max(1),
            captured_tail: tail,
            ext: Default::default(),
        })?);
    }
    row.last_seen_day = row.last_seen_day.max(today);
    tables::remove(
        tx,
        schema::MAINTENANCE,
        &progress_key(b"find", allocation, slot),
    )?;
    tables::put(tx, schema::SLOTS, &schema::slot_key(allocation, slot), &row)
}

pub(crate) fn schedule_removed_tx(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: SlotId,
    _now: u64,
) -> Result<()> {
    tables::delete(
        tx,
        schema::MAINTENANCE,
        &progress_key(b"backfill-retry", allocation, slot),
    )?;
    let key = progress_key(b"clear", allocation, slot);
    if tables::raw_get(tx, schema::MAINTENANCE, &key)?.is_none() {
        let tail = counters::allocation_usage(tx, allocation)?
            .next_sequence
            .checked_sub(1)
            .ok_or(StoreError::Integrity)?;
        tables::put(
            tx,
            schema::MAINTENANCE,
            &key,
            &ClearProgress {
                allocation,
                slot,
                next_sequence: 1,
                captured_tail: tail,
                ext: Default::default(),
            },
        )?;
    }
    tables::remove(
        tx,
        schema::MAINTENANCE,
        &progress_key(b"find", allocation, slot),
    )?;
    crate::wake::clear_slot_tx(tx, allocation, slot)
}

pub(crate) fn find_dormant_start(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: SlotId,
    mut row: SlotRecord,
) -> Result<usize> {
    let key = progress_key(b"find", allocation, slot);
    let next = counters::allocation_usage(tx, allocation)?.next_sequence;
    let mut progress: ClearProgress =
        tables::get(tx, schema::MAINTENANCE, &key)?.unwrap_or(ClearProgress {
            allocation,
            slot,
            next_sequence: 1,
            captured_tail: next.saturating_sub(1),
            ext: Default::default(),
        });
    let rows = crate::order::rows(
        tx,
        allocation,
        progress.next_sequence.saturating_sub(1),
        data::TURN_ROWS,
        data::TURN_BYTES,
    )?;
    let mut scanned = 0;
    let mut replay = None;
    let ended = rows.len() < data::TURN_ROWS;
    for entry in rows {
        let sequence = entry.sequence;
        scanned += 1;
        progress.next_sequence = sequence.checked_add(1).ok_or(StoreError::Integrity)?;
        let id = entry.id;
        let copy = match data::metadata(tx, id) {
            Ok(Some(copy)) => copy,
            Ok(None) => continue,
            Err(error) if tables::unknown(&error) => {
                // Conservatively include this sequence in the replay barrier.
                replay = Some(sequence);
                break;
            }
            Err(error) => return Err(error),
        };
        if copy.pending_bitmap & data::bit(row.bitmap_position)? != 0 {
            replay = Some(sequence);
            break;
        }
    }
    if replay.is_some() || ended {
        let from = replay.unwrap_or(next);
        row.state = SlotState::DORMANT;
        row.replay_from_seq = from;
        row.backfill = None;
        tables::put(tx, schema::SLOTS, &schema::slot_key(allocation, slot), &row)?;
        tables::remove(tx, schema::MAINTENANCE, &key)?;
        tables::put(
            tx,
            schema::MAINTENANCE,
            &progress_key(b"clear", allocation, slot),
            &ClearProgress {
                allocation,
                slot,
                next_sequence: from,
                captured_tail: next.saturating_sub(1),
                ext: Default::default(),
            },
        )?;
        crate::wake::clear_slot_tx(tx, allocation, slot)?;
    } else {
        tables::put(tx, schema::MAINTENANCE, &key, &progress)?;
    }
    Ok(scanned)
}

pub(crate) fn clear_slot_turn_tx(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: SlotId,
) -> Result<usize> {
    clear_turn(tx, allocation, slot, false)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod forward_tests;

#[cfg(test)]
mod review_tests;
