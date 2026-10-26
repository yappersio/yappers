//! Custody metadata, quota deltas and immutable index bindings. No commit or I/O
//! outside the caller's redb transaction. I01: every byte release uses one path.

use crate::transaction::WriteTransaction;
use hub_core::{
    limits::ALLOWED_CLOCK_SKEW_MS,
    mailbox_next::{
        ids::{AllocationId, CopyId},
        storage_types::{
            data_rows::{CopyMetaRow, PoolKind, UsageRow},
            slots::SlotRecord,
        },
    },
};

use crate::{
    Result, StoreError, counters,
    quota::{self, Scope},
    schema,
    tables::{self, ReadTables},
};

pub(crate) const TURN_ROWS: usize = 128;
pub(crate) const TURN_BYTES: usize = 1024 * 1024;

pub(crate) fn fence(deadline: u64) -> Result<u64> {
    deadline
        .checked_add(ALLOWED_CLOCK_SKEW_MS)
        .ok_or(StoreError::Malformed)
}

pub(crate) fn metadata(tx: &impl ReadTables, id: CopyId) -> Result<Option<CopyMetaRow>> {
    let row: Option<CopyMetaRow> = tables::get(tx, schema::COPY_META, id.as_bytes())?;
    if let Some(row) = &row
        && row.header.decode()?.copy_id != id
    {
        return Err(StoreError::Integrity);
    }
    Ok(row)
}

pub(crate) fn retained(tx: &impl ReadTables, id: CopyId, now: u64) -> Result<bool> {
    if let Some(row) = metadata(tx, id)? {
        return Ok(now <= fence(row.header.decode()?.not_after)?);
    }
    match tables::raw_get(tx, schema::TOMBSTONES, id.as_bytes())? {
        Some(bytes) => Ok(now <= fence(tables::u64_value(&bytes)?)?),
        None => Ok(false),
    }
}

pub(crate) fn scope_usage(tx: &impl ReadTables, scope: Scope) -> Result<UsageRow> {
    match scope {
        Scope::Allocation(id) => {
            let usage = counters::allocation_usage(tx, id)?;
            Ok(UsageRow {
                items: usage.resident_items,
                bytes: usage.resident_bytes,
                ext: Default::default(),
            })
        }
        Scope::Requests(id) => {
            let usage = counters::allocation_usage(tx, id)?;
            Ok(UsageRow {
                items: u32::from(usage.request_public_items)
                    + u32::from(usage.request_invitation_items),
                bytes: usage.request_bytes,
                ext: Default::default(),
            })
        }
        _ => Ok(tables::get(tx, schema::USAGE, &scope.key())?.unwrap_or_else(quota::empty_usage)),
    }
}

pub(crate) fn charge(tx: &WriteTransaction, row: &CopyMetaRow, adding: bool) -> Result<()> {
    let mut allocation = counters::allocation_usage(tx, row.allocation)?;
    let mut value = match row.pool {
        PoolKind::ORDINARY => UsageRow {
            items: allocation.resident_items,
            bytes: allocation.resident_bytes,
            ext: Default::default(),
        },
        PoolKind::PUBLIC | PoolKind::INVITATION => UsageRow {
            items: u32::from(allocation.request_public_items)
                + u32::from(allocation.request_invitation_items),
            bytes: allocation.request_bytes,
            ext: Default::default(),
        },
        _ => return Err(StoreError::Unsupported),
    };
    if adding {
        quota::add(&mut value, row.charged_bytes)?;
    } else {
        quota::release(&mut value, row.charged_bytes)?;
    }
    if row.pool == PoolKind::ORDINARY {
        allocation.resident_items = value.items;
        allocation.resident_bytes = value.bytes;
    } else {
        allocation.request_bytes = value.bytes;
        let count = if row.pool == PoolKind::PUBLIC {
            &mut allocation.request_public_items
        } else {
            &mut allocation.request_invitation_items
        };
        *count = if adding {
            count.checked_add(1)
        } else {
            count.checked_sub(1)
        }
        .ok_or(StoreError::Integrity)?;
    }
    for scope in quota::resident_scopes(row)?.into_iter().skip(1) {
        let mut usage = scope_usage(tx, scope)?;
        if adding {
            quota::add(&mut usage, row.charged_bytes)?;
        } else {
            quota::release(&mut usage, row.charged_bytes)?;
        }
        tables::put(tx, schema::USAGE, &scope.key(), &usage)?;
    }
    counters::put_allocation_usage(tx, row.allocation, &allocation)
}

pub(crate) fn evict_key(scope: Scope, row: &CopyMetaRow) -> Result<Vec<u8>> {
    let header = row.header.decode()?;
    let mut key = scope.key();
    key.extend_from_slice(&row.received_day.to_be_bytes());
    key.extend_from_slice(&row.sequence.to_be_bytes());
    key.extend_from_slice(header.copy_id.as_bytes());
    Ok(key)
}

pub(crate) fn set_evictable(tx: &WriteTransaction, row: &CopyMetaRow) -> Result<()> {
    for scope in quota::resident_scopes(row)? {
        tables::raw_put(tx, schema::EVICTABLE, &evict_key(scope, row)?, &[])?;
    }
    Ok(())
}

pub(crate) fn bit(position: u8) -> Result<u32> {
    1_u32
        .checked_shl(u32::from(position))
        .ok_or(StoreError::Integrity)
}

pub(crate) fn update_slot_counts(
    tx: &WriteTransaction,
    allocation: AllocationId,
    bitmap: u32,
    sequence: u64,
    adding: bool,
) -> Result<()> {
    for table in [schema::SLOTS, schema::REMOVED_SLOTS] {
        for (key, bytes) in
            tables::scan_prefix(tx, table, allocation.as_bytes(), None, 32, 128 * 1024)?
        {
            let mut slot: SlotRecord = match hub_core::codec::decode_canonical_body(&bytes) {
                Ok(slot) => slot,
                // An opaque row grants no rights and its position remains reserved.
                // Its derived counter can be repaired when that format is understood.
                Err(hub_core::codec::CanonicalWireError::Unknown(_)) => continue,
                Err(error) => return Err(error.into()),
            };
            if bitmap & bit(slot.bitmap_position)? == 0 {
                continue;
            }
            let slot_id = slot.roster_slot.decode()?.slot;
            let count = if adding {
                slot.pending_count.checked_add(1)
            } else {
                slot.pending_count.checked_sub(1)
            };
            if let Some(count) = count {
                slot.pending_count = count;
            } else {
                crate::audit::start(tx, allocation, slot_id)?;
                if !adding {
                    slot.pending_count = 0;
                }
            }
            crate::audit::delta(tx, allocation, slot_id, sequence, adding)?;
            tables::put(tx, table, &key, &slot)?;
        }
    }
    Ok(())
}

/// Removes only immutable body ownership established by this loaded metadata row.
/// Callers supply original pending bits; terminal accounting never depends on a zero-bitmap row.
pub(crate) fn terminalize_copy_tx(
    tx: &WriteTransaction,
    row: &CopyMetaRow,
    expired: bool,
) -> Result<()> {
    let header = row.header.decode()?;
    update_slot_counts(tx, row.allocation, row.pending_bitmap, row.sequence, false)?;
    charge(tx, row, false)?;
    tables::delete(tx, schema::COPY_BODIES, header.copy_id.as_bytes())?;
    tables::remove(tx, schema::COPY_META, header.copy_id.as_bytes())?;
    tables::remove(
        tx,
        schema::ORDER,
        &schema::order_key(row.allocation, row.sequence),
    )?;
    tables::remove(
        tx,
        schema::EXPIRY,
        &schema::expiry_key(fence(header.not_after)?, header.copy_id, 0),
    )?;
    for scope in quota::resident_scopes(row)? {
        tables::remove(tx, schema::EVICTABLE, &evict_key(scope, row)?)?;
    }
    if expired {
        release_terminal(tx)?;
    } else {
        tables::raw_put(
            tx,
            schema::TOMBSTONES,
            header.copy_id.as_bytes(),
            &header.not_after.to_be_bytes(),
        )?;
        tables::raw_put(
            tx,
            schema::EXPIRY,
            &schema::expiry_key(fence(header.not_after)?, header.copy_id, 1),
            &[],
        )?;
    }
    Ok(())
}

pub(crate) fn release_terminal(tx: &WriteTransaction) -> Result<()> {
    let mut global = counters::global(tx)?;
    global.terminal_entries = global
        .terminal_entries
        .checked_sub(1)
        .ok_or(StoreError::Integrity)?;
    global.terminal_bytes = global
        .terminal_bytes
        .checked_sub(quota::TERMINAL_BYTES)
        .ok_or(StoreError::Integrity)?;
    counters::put_global(tx, &global)
}
