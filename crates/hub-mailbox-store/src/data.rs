//! Custody metadata, quota deltas and immutable index bindings. No commit or I/O
//! outside the caller's redb transaction. I01: every byte release uses one path.

use crate::transaction::WriteTransaction;
use hub_core::{
    limits::ALLOWED_CLOCK_SKEW_MS,
    mailbox::{
        ids::{AllocationId, CopyId},
        storage_types::data_rows::{CopyMetaRow, PoolKind, UsageRow},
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
        .ok_or(StoreError::Integrity)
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

/// CopyId leads the key so global identity fencing remains one bounded seek;
/// the allocation suffix is required for every writer-visible terminal query.
pub(crate) fn tombstone_key(id: CopyId, allocation: AllocationId) -> Vec<u8> {
    [id.as_bytes().as_slice(), allocation.as_bytes().as_slice()].concat()
}
pub(crate) fn tombstone(tx: &impl ReadTables, id: CopyId) -> Result<Option<(Vec<u8>, u64)>> {
    let rows = tables::scan_prefix(tx, schema::TOMBSTONES, id.as_bytes(), None, 1, 128)?;
    rows.into_iter()
        .next()
        .map(|(key, value)| {
            if key.len() != 64 {
                return Err(StoreError::Integrity);
            }
            Ok((key, tables::u64_value(&value)?))
        })
        .transpose()
}
#[cfg(test)]
pub(crate) fn retained(tx: &impl ReadTables, id: CopyId, now: u64) -> Result<bool> {
    if let Some(row) = metadata(tx, id)? {
        return Ok(now <= fence(row.header.decode()?.not_after)?);
    }
    match tombstone(tx, id)? {
        Some((_, deadline)) => Ok(now <= fence(deadline)?),
        None => Ok(false),
    }
}
/// Live and terminal commitment evidence belongs to the same authorized namespace.
pub(crate) fn retained_for(
    tx: &impl ReadTables,
    id: CopyId,
    allocation: AllocationId,
    now: u64,
) -> Result<bool> {
    if let Some(row) = metadata(tx, id)? {
        return Ok(row.allocation == allocation && now <= fence(row.header.decode()?.not_after)?);
    }
    match tables::raw_get(tx, schema::TOMBSTONES, &tombstone_key(id, allocation))? {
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
    let mut global = counters::global(tx)?;
    global.resident_body_bytes = if adding {
        global
            .resident_body_bytes
            .checked_add(row.charged_bytes)
            .ok_or(StoreError::Integrity)?
    } else {
        global
            .resident_body_bytes
            .checked_sub(row.charged_bytes)
            .ok_or(StoreError::Integrity)?
    };
    if row.pool == PoolKind::ORDINARY {
        // SRV-04: under pressure only established allocations' inboxes grow.
        crate::fair::admit(
            tx,
            crate::fair::Budget::Bodies,
            global.resident_body_bytes,
            row.allocation,
            allocation.resident_bytes,
            value.bytes,
        )?;
    }
    counters::put_global(tx, &global)?;
    if row.pool == PoolKind::ORDINARY {
        allocation.resident_items = value.items;
        allocation.resident_bytes = value.bytes;
    } else {
        crate::pools::adjust(tx, row.charged_bytes, adding)?;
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
        // MBX-14: the last copy of a removed grant takes its usage row along.
        if let Scope::Grant(id) = scope
            && !adding
            && usage.items == 0
        {
            crate::grants::forget_scope_tx(tx, id)?;
        }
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

pub(crate) use crate::slot_counts::update as update_slot_counts;

/// Why a resident copy is asked to leave before its `not_after`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Release {
    /// The last pending slot bit `bit` goes: that slot ACKed (`stored` when the ACK was
    /// `STORED`), or it turned dormant or was removed (`stored` false).
    LastBit { bit: u32, stored: bool },
    /// A full request pool makes room for a newcomer.
    Displace,
    /// A full quota scope makes room for a new copy at UTC day `today`.
    Evict { today: u32 },
}

/// The mailbox's one retention rule (A3): before its `not_after`, a body leaves only with a
/// `STORED` ACK behind it (holder evidence). Every early removal -- the last ACK, dormant or
/// removed slot clearing, pool displacement and quota eviction -- goes through here.
///
/// - With holder evidence (or the `STORED` ACK clearing the last bit) the copy is terminalized.
/// - Displacement and eviction of an un-held copy are refused: it is the only copy.
/// - When the last pending bit of an un-held copy goes, the body stays for backfill, without
///   pending bits, while the allocation has a dormant or reactivating slot that will replay
///   it. With no such slot nothing can ever read it again (every current slot declined it), so
///   it is terminalized rather than pinning quota or a pool item until it expires.
///
/// Returns whether the copy was terminalized. `row` is updated in place when it stays.
pub(crate) fn release_copy_tx(
    tx: &WriteTransaction,
    row: &mut CopyMetaRow,
    release: Release,
) -> Result<bool> {
    let held = row.holder_evidence || matches!(release, Release::LastBit { stored: true, .. });
    let Release::LastBit { bit, .. } = release else {
        // MB-15: a copy one device holds is still owed to every sibling
        // device with a pending bit; quota eviction waits for them, but only
        // for a bounded time (MBX-12): past it the lagging sibling reconciles
        // from the holder device, so a full scope is never stuck behind it.
        // (A full stranger pool may still displace a delivered request.)
        if !held
            || matches!(release, Release::Evict { today }
                if row.pending_bitmap != 0 && !sibling_wait_over(row, today))
        {
            return Ok(false);
        }
        terminalize_copy_tx(tx, row, false)?;
        return Ok(true);
    };
    if row.pending_bitmap & bit == 0 || row.pending_bitmap & !bit != 0 {
        return Err(StoreError::Integrity);
    }
    if held || !replay_pending(tx, row.allocation)? {
        terminalize_copy_tx(tx, row, false)?;
        return Ok(true);
    }
    update_slot_counts(tx, row.allocation, bit, row.sequence, false)?;
    row.pending_bitmap = 0;
    row.retained_for_backfill = true;
    tables::put(
        tx,
        schema::COPY_META,
        row.header.decode()?.copy_id.as_bytes(),
        row,
    )?;
    Ok(false)
}

/// MBX-12: whether a held copy has waited long enough for its lagging siblings to be evicted.
pub(crate) fn sibling_wait_over(row: &CopyMetaRow, today: u32) -> bool {
    today
        >= row
            .received_day
            .saturating_add(crate::policy::HELD_SIBLING_WAIT_DAYS)
}

/// Whether `allocation` has a dormant or reactivating slot whose backfill replays retained
/// copies. A mailbox has at most 32 slots.
fn replay_pending(tx: &impl ReadTables, allocation: AllocationId) -> Result<bool> {
    use hub_core::mailbox::storage_types::slots::{SlotRecord, SlotState};
    let rows = tables::scan_prefix(
        tx,
        schema::SLOTS,
        allocation.as_bytes(),
        None,
        64,
        4 * 1024 * 1024,
    )?;
    for (_, bytes) in rows {
        let slot: SlotRecord = hub_core::codec::decode_canonical_body(&bytes)?;
        if matches!(slot.state, SlotState::DORMANT | SlotState::REACTIVATING) {
            return Ok(true);
        }
    }
    Ok(false)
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
    crate::pools::unindex(tx, row)?;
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
        release_terminal(tx, row.allocation)?;
    } else {
        tables::raw_put(
            tx,
            schema::TOMBSTONES,
            &tombstone_key(header.copy_id, row.allocation),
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

/// Releases one replay fence of `allocation`. A fence that outlived its
/// reclaimed allocation releases only the store-wide count. MBX-16: an
/// allocation reclaimed and enrolled again starts a fresh count, so a fence of
/// its earlier life finds no charge of its own left and releases nothing of it.
/// While both lives' fences coexist its own count may read low by at most the
/// earlier life's fences (bounded by its fence ceiling, all gone within one
/// `not_after` window); the store-wide count stays exact either way.
pub(crate) fn release_terminal(tx: &WriteTransaction, allocation: AllocationId) -> Result<()> {
    let mut global = counters::global(tx)?;
    global.terminal_entries = global
        .terminal_entries
        .checked_sub(1)
        .ok_or(StoreError::Integrity)?;
    global.terminal_bytes = global
        .terminal_bytes
        .checked_sub(quota::TERMINAL_BYTES)
        .ok_or(StoreError::Integrity)?;
    if let Some(mut own) = tables::get::<hub_core::mailbox::storage_types::counters::AllocationUsage>(
        tx,
        schema::ALLOCATION_USAGE,
        allocation.as_bytes(),
    )? {
        own.terminal_entries = own.terminal_entries.saturating_sub(1);
        counters::put_allocation_usage(tx, allocation, &own)?;
    }
    counters::put_global(tx, &global)
}
