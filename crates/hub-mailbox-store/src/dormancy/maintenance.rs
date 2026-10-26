//! Round-robin slot maintenance; waiting positions install after predecessor clearing.
use super::*;

impl Store {
    /// Runs one bounded removed-slot, dormant-clear or reactivation turn.
    /// Removed rows are handled even while allocation control is rebuilding.
    pub fn maintain_slots(
        &self,
        sample: ClockSample,
        allocation: AllocationId,
    ) -> Result<StoreCommit<usize>> {
        self.write(sample, false, |tx, now| {
            let control = tables::get(tx, schema::ALLOCATIONS, allocation.as_bytes())?;
            let before = crate::slots::control_charge(tx, allocation, control.as_ref())?;
            let scanned = self.maintain_slots_tx(tx, allocation, now)?;
            let after = crate::slots::control_charge(tx, allocation, control.as_ref())?;
            // Clearing and installing transfer an already reserved position in
            // one turn; a transient release must not turn that into new growth.
            if before != after {
                self.change_control_charge(tx, allocation, before, after)?;
            }
            Ok(scanned)
        })
    }

    fn maintain_slots_tx(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        now: u64,
    ) -> Result<usize> {
        self.install_waiting_slots_tx(tx, allocation, now)?;
        let cursor_key = [b"current-scan".as_slice(), allocation.as_bytes()].concat();
        let cursor = tables::raw_get(tx, schema::MAINTENANCE, &cursor_key)?;
        let mut slots = match self.active_slots(tx, allocation) {
            Ok(slots) => slots,
            Err(StoreError::Rebuild) => Vec::new(),
            Err(error) => return Err(error),
        };
        slots.sort_by_key(|(slot, _)| {
            (
                cursor
                    .as_ref()
                    .is_some_and(|last| slot.as_bytes().as_slice() <= last.as_slice()),
                *slot,
            )
        });
        // Establish the new reader's bits before any predecessor can release
        // the last resident bit. Each captured sweep is bounded and finite;
        // opaque rows park at completion rather than holding this priority.
        for (slot, row) in &slots {
            if row.state == SlotState::REACTIVATING
                || (row.state == SlotState::ACTIVE
                    && replay_after_upgrade(tx, allocation, *slot, row)?)
            {
                tables::raw_put(tx, schema::MAINTENANCE, &cursor_key, slot.as_bytes())?;
                return backfill_slot_tx(tx, allocation, *slot, now);
            }
        }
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
            let cleared = clear_turn(tx, allocation, slot, true)?;
            if slots.is_empty()
                && tables::raw_get(
                    tx,
                    schema::MAINTENANCE,
                    &progress_key(b"clear", allocation, slot),
                )?
                .is_some()
                && tables::raw_get(
                    tx,
                    schema::MAINTENANCE,
                    &progress_key(b"blocked", allocation, slot),
                )?
                .is_none()
            {
                // With every position occupied, complete one predecessor
                // before clearing the same prefix across all old positions.
                // Otherwise a body can lose every bit before any new slot fits.
                if let Some(after) = after.as_deref() {
                    tables::raw_put(tx, schema::MAINTENANCE, &removed_cursor, after)?;
                } else {
                    tables::delete(tx, schema::MAINTENANCE, &removed_cursor)?;
                }
            }
            self.install_waiting_slots_tx(tx, allocation, now)?;
            return Ok(cleared);
        }
        tables::delete(tx, schema::MAINTENANCE, &removed_cursor)?;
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
            if row.state == SlotState::DORMANT
                && tables::raw_get(
                    tx,
                    schema::MAINTENANCE,
                    &progress_key(b"clear", allocation, slot),
                )?
                .is_some()
            {
                tables::raw_put(tx, schema::MAINTENANCE, &cursor_key, slot.as_bytes())?;
                return clear_slot_turn_tx(tx, allocation, slot);
            }
            if Some(slot) != anchor
                && row.state == SlotState::ACTIVE
                && today.saturating_sub(row.last_seen_day) >= 15
            {
                tables::raw_put(tx, schema::MAINTENANCE, &cursor_key, slot.as_bytes())?;
                return find_dormant_start(tx, allocation, slot, row);
            }
        }
        Ok(0)
    }
}

fn replay_after_upgrade(
    tx: &WriteTransaction,
    allocation: AllocationId,
    slot: SlotId,
    row: &SlotRecord,
) -> Result<bool> {
    let key = progress_key(b"backfill-retry", allocation, slot);
    let retry: BackfillRetryRow = match tables::get(tx, schema::MAINTENANCE, &key) {
        Ok(Some(retry)) => retry,
        Ok(None) => return Ok(false),
        Err(error) if tables::unknown(&error) => return Ok(false),
        Err(error) => return Err(error),
    };
    if retry.format_level >= hub_core::FORMAT_LEVEL {
        return Ok(false);
    }
    let mut row = row.clone();
    row.state = SlotState::REACTIVATING;
    row.backfill = Some(CanonicalBytes::from_value(&BackfillProgress {
        next_sequence: retry.first_sequence,
        captured_tail: counters::allocation_usage(tx, allocation)?
            .next_sequence
            .saturating_sub(1),
        ext: Default::default(),
    })?);
    tables::delete(tx, schema::MAINTENANCE, &key)?;
    tables::put(tx, schema::SLOTS, &schema::slot_key(allocation, slot), &row)?;
    Ok(true)
}
