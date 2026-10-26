//! Root-roster membership owns positions; removed positions remain occupied until bounded clearing ends.

use crate::{
    Result, Store, StoreError, counters, dormancy, schema,
    tables::{self, ReadTables},
    transaction::WriteTransaction,
};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    mailbox_next::{
        ids::AllocationId,
        provisioning::RootSlotRoster,
        storage_types::slots::{AllocationControlRow, BackfillProgress, SlotRecord, SlotState},
    },
};
use std::collections::{BTreeMap, BTreeSet};

// Reserve one bounded slot row, activation envelope, maintenance cursor and index keys.
const SLOT_CONTROL_RESERVATION: u64 = 4_096;

impl Store {
    pub(crate) fn install_roster_slots(
        &self,
        tx: &WriteTransaction,
        roster: &RootSlotRoster,
        now: u64,
    ) -> Result<bool> {
        let allocation = roster.allocation;
        let tail = counters::allocation_usage(tx, allocation)?
            .next_sequence
            .saturating_sub(1);
        let desired = roster
            .slots
            .as_slice()
            .iter()
            .map(|bytes| Ok((bytes.decode()?.slot, bytes)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let mut occupied = BTreeSet::new();
        for (_, raw) in slot_rows(tx, schema::REMOVED_SLOTS, allocation)? {
            let row: SlotRecord = decode_canonical_body(&raw)?;
            if !occupied.insert(row.bitmap_position) {
                return Err(StoreError::Integrity);
            }
        }
        let mut current = BTreeMap::new();
        let mut removed = Vec::new();
        for (key, raw) in slot_rows(tx, schema::SLOTS, allocation)? {
            let mut row: SlotRecord = decode_canonical_body(&raw)?;
            let slot = row.roster_slot.decode()?.slot;
            if row.allocation != allocation
                || key != schema::slot_key(allocation, slot)
                || !occupied.insert(row.bitmap_position)
            {
                return Err(StoreError::Integrity);
            }
            if let Some(bytes) = desired.get(&slot) {
                if row.roster_slot.as_bytes() != bytes.as_bytes() {
                    let was_pending = row.roster_slot.decode()?.pending;
                    tables::remove(tx, schema::ACTIVATIONS, &key)?;
                    row.roster_slot = (*bytes).clone();
                    if bytes.decode()?.pending {
                        row.state = SlotState::DORMANT;
                        row.backfill = None;
                    } else if was_pending {
                        row.state = SlotState::REACTIVATING;
                        row.replay_from_seq = 1;
                        row.backfill = Some(CanonicalBytes::from_value(&BackfillProgress {
                            next_sequence: 1,
                            captured_tail: tail,
                            ext: Default::default(),
                        })?);
                    }
                    tables::put(tx, schema::SLOTS, &key, &row)?;
                }
                current.insert(slot, row);
            } else {
                tables::put(tx, schema::REMOVED_SLOTS, &key, &row)?;
                tables::remove(tx, schema::SLOTS, &key)?;
                tables::remove(tx, schema::ACTIVATIONS, &key)?;
                dormancy::schedule_removed_tx(tx, allocation, slot, now)?;
                removed.push(slot);
            }
        }
        self.cancel_record_candidates_tx(tx, allocation, &removed)?;
        let day = u32::try_from(now / 86_400_000).map_err(|_| StoreError::Clock)?;
        let mut complete = true;
        for (slot, bytes) in desired {
            if current.contains_key(&slot) {
                continue;
            }
            let key = schema::slot_key(allocation, slot);
            if tables::raw_get(tx, schema::REMOVED_SLOTS, &key)?.is_some() {
                complete = false;
                continue;
            }
            let Some(position) = (0_u8..32).find(|position| !occupied.contains(position)) else {
                complete = false;
                continue;
            };
            occupied.insert(position);
            let pending = bytes.decode()?.pending;
            let row = SlotRecord {
                allocation,
                roster_slot: bytes.clone(),
                bitmap_position: position,
                last_seen_day: day,
                pending_count: 0,
                state: if pending {
                    SlotState::DORMANT
                } else {
                    SlotState::REACTIVATING
                },
                replay_from_seq: 1,
                backfill: if pending {
                    None
                } else {
                    Some(CanonicalBytes::from_value(&BackfillProgress {
                        next_sequence: 1,
                        captured_tail: tail,
                        ext: Default::default(),
                    })?)
                },
                push_registration: None,
                ext: Default::default(),
            };
            tables::put(tx, schema::SLOTS, &key, &row)?;
        }
        Ok(complete)
    }
}

pub(crate) fn control_charge(
    tx: &impl ReadTables,
    allocation: AllocationId,
    control: Option<&AllocationControlRow>,
) -> Result<u64> {
    let rows = slot_rows(tx, schema::SLOTS, allocation)?.len()
        + slot_rows(tx, schema::REMOVED_SLOTS, allocation)?.len();
    if rows > 32 {
        return Err(StoreError::Integrity);
    }
    let roster = control
        .map(encode_canonical_body)
        .transpose()?
        .map_or(0, |bytes| bytes.len() + 32);
    u64::try_from(roster)
        .ok()
        .and_then(|bytes| {
            bytes.checked_add(
                u64::try_from(rows)
                    .ok()?
                    .checked_mul(SLOT_CONTROL_RESERVATION)?,
            )
        })
        .ok_or(StoreError::Quota)
}

fn slot_rows(
    tx: &impl ReadTables,
    table: schema::BytesTable,
    allocation: AllocationId,
) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let rows = tables::scan_prefix(tx, table, allocation.as_bytes(), None, 33, 64 * 1024)?;
    if rows.len() > 32 {
        return Err(StoreError::Integrity);
    }
    Ok(rows)
}

pub(crate) fn release_slot_charge(tx: &WriteTransaction, allocation: AllocationId) -> Result<()> {
    let mut global = counters::global(tx)?;
    let mut usage = counters::allocation_usage(tx, allocation)?;
    global.control_bytes = global
        .control_bytes
        .checked_sub(SLOT_CONTROL_RESERVATION)
        .ok_or(StoreError::Integrity)?;
    usage.control_bytes = usage
        .control_bytes
        .checked_sub(SLOT_CONTROL_RESERVATION)
        .ok_or(StoreError::Integrity)?;
    counters::put_global(tx, &global)?;
    counters::put_allocation_usage(tx, allocation, &usage)
}
