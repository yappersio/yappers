//! Bounded dormant-bit clearing and restartable reactivation; positions are never reused early.
use crate::transaction::WriteTransaction;
use crate::{
    ClockSample, Result, Store, StoreCommit, StoreError, counters, data, schema,
    tables::{self, ReadTables},
};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body},
    mailbox_next::{
        ids::{AllocationId, CopyId, SlotId},
        storage_types::{
            data_rows::{BackfillRetryRow, ClearProgress},
            slots::{BackfillProgress, SlotRecord, SlotState},
        },
    },
};
mod clear;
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
        if tables::raw_get(
            tx,
            schema::MAINTENANCE,
            &progress_key(b"clear", allocation, slot),
        )?
        .is_some()
        {
            return Err(StoreError::RetryLater);
        }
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
    let after = schema::order_key(allocation, progress.next_sequence.saturating_sub(1));
    let rows = tables::scan_prefix(
        tx,
        schema::ORDER,
        allocation.as_bytes(),
        Some(&after),
        data::TURN_ROWS,
        data::TURN_BYTES,
    )?;
    let mut complete = rows.is_empty() || progress.next_sequence > progress.captured_tail;
    let mut scanned = 0;
    for (key, value) in rows {
        let sequence = tables::u64_value(key.get(32..).ok_or(StoreError::Integrity)?)?;
        if sequence > progress.captured_tail {
            complete = true;
            break;
        }
        scanned += 1;
        progress.next_sequence = sequence.checked_add(1).ok_or(StoreError::Integrity)?;
        let id = CopyId::from_bytes(
            value
                .as_slice()
                .try_into()
                .map_err(|_| StoreError::Integrity)?,
        );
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
                        ext: Default::default(),
                    });
                retry.first_sequence = retry.first_sequence.min(sequence);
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
            data::update_slot_counts(tx, allocation, bit, sequence, true)?;
            tables::put(tx, schema::COPY_META, id.as_bytes(), &copy)?;
        }
    }
    if progress.next_sequence > progress.captured_tail {
        complete = true;
    }
    // Preserve count changes made while adding bits and all unknown even row fields.
    row = load_slot(tx, allocation, slot)?;
    let retry_key = progress_key(b"backfill-retry", allocation, slot);
    if complete {
        if let Some(retry) = tables::get::<BackfillRetryRow>(tx, schema::MAINTENANCE, &retry_key)? {
            progress.next_sequence = retry.first_sequence;
            tables::delete(tx, schema::MAINTENANCE, &retry_key)?;
            row.backfill = Some(CanonicalBytes::from_value(&progress)?);
        } else {
            row.state = SlotState::ACTIVE;
            row.backfill = None;
        }
    } else {
        row.backfill = Some(CanonicalBytes::from_value(&progress)?);
    }
    tables::put(tx, schema::SLOTS, &schema::slot_key(allocation, slot), &row)?;
    Ok(scanned)
}

impl Store {
    /// Runs one bounded removed-slot, dormant-clear or reactivation turn.
    /// Removed rows are handled even while allocation control is rebuilding.
    pub fn maintain_slots(
        &self,
        sample: ClockSample,
        allocation: AllocationId,
    ) -> Result<StoreCommit<usize>> {
        self.write(sample, false, |tx, now| {
            let removed_cursor = [b"removed-scan".as_slice(), allocation.as_bytes()].concat();
            let after = tables::raw_get(tx, schema::MAINTENANCE, &removed_cursor)?;
            let removed = tables::scan_prefix(
                tx,
                schema::REMOVED_SLOTS,
                allocation.as_bytes(),
                after.as_deref(),
                1,
                4096,
            )?;
            if let Some((key, bytes)) = removed.first() {
                tables::raw_put(tx, schema::MAINTENANCE, &removed_cursor, key)?;
                let row: SlotRecord = match decode_canonical_body(bytes) {
                    Ok(row) => row,
                    Err(hub_core::codec::CanonicalWireError::Unknown(_)) => return Ok(0),
                    Err(error) => return Err(error.into()),
                };
                let slot = row.roster_slot.decode()?.slot;
                // Park an unsupported cursor before starting any bitmap mutation.
                match tables::get::<ClearProgress>(
                    tx,
                    schema::MAINTENANCE,
                    &progress_key(b"clear", allocation, slot),
                ) {
                    Err(error) if tables::unknown(&error) => return Ok(0),
                    Err(error) => return Err(error),
                    Ok(_) => {}
                }
                schedule_removed_tx(tx, allocation, slot, now)?;
                return clear_turn(tx, allocation, slot, true);
            }
            tables::delete(tx, schema::MAINTENANCE, &removed_cursor)?;
            let slots = match self.active_slots(tx, allocation) {
                Ok(slots) => slots,
                Err(StoreError::Rebuild) => return Ok(0),
                Err(error) => return Err(error),
            };
            for (slot, row) in &slots {
                if row.state == SlotState::REACTIVATING {
                    return backfill_slot_tx(tx, allocation, *slot, now);
                }
                if row.state == SlotState::DORMANT
                    && tables::raw_get(
                        tx,
                        schema::MAINTENANCE,
                        &progress_key(b"clear", allocation, *slot),
                    )?
                    .is_some()
                {
                    return clear_slot_turn_tx(tx, allocation, *slot);
                }
            }
            let anchor = slots
                .iter()
                .max_by(|(left_id, left), (right_id, right)| {
                    left.last_seen_day
                        .cmp(&right.last_seen_day)
                        .then_with(|| right_id.cmp(left_id))
                })
                .map(|(id, _)| *id);
            let today = u32::try_from(now / DAY_MS).map_err(|_| StoreError::Clock)?;
            for (slot, row) in slots {
                if Some(slot) != anchor
                    && row.state == SlotState::ACTIVE
                    && today.saturating_sub(row.last_seen_day) >= 14
                {
                    return find_dormant_start(tx, allocation, slot, row);
                }
            }
            Ok(0)
        })
    }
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
    let after = schema::order_key(allocation, progress.next_sequence.saturating_sub(1));
    let rows = tables::scan_prefix(
        tx,
        schema::ORDER,
        allocation.as_bytes(),
        Some(&after),
        data::TURN_ROWS,
        data::TURN_BYTES,
    )?;
    let mut scanned = 0;
    let mut replay = None;
    let ended = rows.len() < data::TURN_ROWS;
    for (order, value) in rows {
        let sequence = tables::u64_value(order.get(32..).ok_or(StoreError::Integrity)?)?;
        scanned += 1;
        progress.next_sequence = sequence.checked_add(1).ok_or(StoreError::Integrity)?;
        let id = CopyId::from_bytes(
            value
                .as_slice()
                .try_into()
                .map_err(|_| StoreError::Integrity)?,
        );
        let Some(copy) = data::metadata(tx, id)? else {
            continue;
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
