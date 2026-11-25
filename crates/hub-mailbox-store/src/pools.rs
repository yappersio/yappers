//! Fair, bounded stranger and invitation request pools.
//!
//! - **Store-wide reserve.** Every resident public or invitation request is
//!   charged to one store-wide total, refused with `Full` past
//!   `StoreConfig::request_pool_bytes` or once records plus pools would pass
//!   the record budget, so the larger per-allocation pools cannot outgrow
//!   the disk.
//! - **Per-sender fairness.** A bounded sender index groups each pool's
//!   residents by transport sender. One established sender may hold a quarter
//!   of a pool; one sender younger than `work_floor::YOUNG_SENDER_DAYS` may
//!   hold an eighth. Each pool keeps a quarter of its slots for senders that
//!   are not new, so a burst of fresh accounts cannot take the whole pool and
//!   lock out a real request.
//! - **Delivered-only, heaviest-first displacement.** A full pool makes room
//!   only from a request some device has stored (`holder_evidence`): an
//!   un-ACKed body is the only copy and is never dropped. Among the senders
//!   that hold the most requests, the oldest delivered request is displaced.
//!   A sender at its own share, or a pool with no delivered request from the
//!   heaviest senders, refuses the newcomer.
//!
//! The store-wide total lives in `RATES` at `[POOL_TOTAL]`; the sender index
//! at `[REQUEST_SHARE] || allocation || pool || sender || day || sequence ||
//! copy`. Terminalizing a copy removes its index entry, so the index never
//! outgrows the resident pool. Compaction verifies both directions.

use crate::transaction::WriteTransaction;
use crate::{
    Result, StoreConfig, StoreError, counters, data, quota, schema,
    tables::{self, ReadTables},
};
use hub_core::mailbox::{
    ids::{AllocationId, CopyId},
    storage_types::data_rows::{CopyMetaRow, PoolKind},
};
use std::collections::BTreeMap;

const POOL_TOTAL: &[u8] = &[0xb9];
const REQUEST_SHARE: u8 = 0xba;
/// One established sender's share divisor of a pool.
const SENDER_SHARE_DIVISOR: u32 = 4;
/// One new sender's share divisor of a pool.
const NEW_SENDER_SHARE_DIVISOR: u32 = 8;
/// The share of the public pool reserved for senders that are not new.
const RESERVED_DIVISOR: u32 = 4;
/// The most sender-index rows one fairness decision reads.
const SHARE_SCAN_BYTES: usize = 128 * 1024;

/// The resident request bytes of the whole store.
pub(crate) fn total(tx: &impl ReadTables) -> Result<u64> {
    tables::raw_get(tx, schema::RATES, POOL_TOTAL)?.map_or(Ok(0), |bytes| tables::u64_value(&bytes))
}

/// Moves the store-wide total by one copy's charge. It always equals the
/// sum of every allocation's `request_bytes`; compaction verifies that.
pub(crate) fn adjust(tx: &WriteTransaction, bytes: u64, adding: bool) -> Result<()> {
    let current = total(tx)?;
    let next = if adding {
        current.checked_add(bytes).ok_or(StoreError::Full)?
    } else {
        current.checked_sub(bytes).ok_or(StoreError::Integrity)?
    };
    tables::raw_put(tx, schema::RATES, POOL_TOTAL, &next.to_be_bytes())
}

/// The sum of every allocation's resident request bytes, read in pages.
pub(crate) fn sum_usage(tx: &impl ReadTables) -> Result<u64> {
    let mut sum = 0_u64;
    let mut after: Option<Vec<u8>> = None;
    loop {
        let rows = tables::scan_prefix(
            tx,
            schema::ALLOCATION_USAGE,
            b"",
            after.as_deref(),
            4096,
            4 * 1024 * 1024,
        )?;
        let Some((last, _)) = rows.last() else {
            return Ok(sum);
        };
        let last = last.clone();
        for (_, bytes) in &rows {
            let usage: hub_core::mailbox::storage_types::counters::AllocationUsage =
                hub_core::codec::decode_canonical_body(bytes)?;
            sum = sum
                .checked_add(usage.request_bytes)
                .ok_or(StoreError::Integrity)?;
        }
        after = Some(last);
    }
}

/// Writes the store-wide total once, from the allocations' own counters,
/// for a store whose image predates it. Runs at open, before any request.
pub(crate) fn ensure_total(db: &redb::Database) -> Result<()> {
    use redb::ReadableDatabase;
    if tables::raw_get(&db.begin_read()?, schema::RATES, POOL_TOTAL)?.is_some() {
        return Ok(());
    }
    let mut tx = db.begin_write()?;
    tx.set_durability(redb::Durability::Immediate)?;
    let tx = WriteTransaction::new(tx)?;
    let sum = sum_usage(&tx)?;
    tables::raw_put(&tx, schema::RATES, POOL_TOTAL, &sum.to_be_bytes())?;
    tx.commit()?;
    Ok(())
}

/// Refuses a new resident request of `charge` bytes past the reserve.
pub(crate) fn check_reserve(tx: &impl ReadTables, config: &StoreConfig, charge: u64) -> Result<()> {
    let after = total(tx)?.checked_add(charge).ok_or(StoreError::Full)?;
    let records = counters::global(tx)?.record_bytes;
    if after > config.request_pool_bytes
        || records
            .checked_add(after)
            .is_none_or(|sum| sum > config.record_bytes)
    {
        return Err(StoreError::Full);
    }
    Ok(())
}

fn share_prefix(allocation: AllocationId, pool: PoolKind) -> Vec<u8> {
    [
        &[REQUEST_SHARE][..],
        allocation.as_bytes(),
        &[u8::try_from(pool.code()).unwrap_or(u8::MAX)],
    ]
    .concat()
}

/// The exact fairness index key of one resident pool row.
pub(crate) fn share_key(row: &CopyMetaRow, sender: &[u8; 32]) -> Result<Vec<u8>> {
    Ok([
        share_prefix(row.allocation, row.pool).as_slice(),
        sender,
        &row.received_day.to_be_bytes(),
        &row.sequence.to_be_bytes(),
        row.header.decode()?.copy_id.as_bytes(),
    ]
    .concat())
}

/// One resident request as the sender index orders it.
struct Share {
    sender: [u8; 32],
    day: u32,
    sequence: u64,
    copy: CopyId,
    fresh: bool,
}

fn shares(
    tx: &impl ReadTables,
    allocation: AllocationId,
    pool: PoolKind,
    items: u32,
    now: u64,
) -> Result<Vec<Share>> {
    let limit = usize::try_from(items)
        .map_err(|_| StoreError::Integrity)?
        .checked_add(16)
        .ok_or(StoreError::Integrity)?;
    let rows = tables::scan_prefix(
        tx,
        schema::RATES,
        &share_prefix(allocation, pool),
        None,
        limit,
        SHARE_SCAN_BYTES,
    )?;
    let mut out = Vec::with_capacity(rows.len());
    let mut ages = BTreeMap::<[u8; 32], bool>::new();
    for (key, value) in rows {
        if !value.is_empty() || key.len() != 110 {
            return Err(StoreError::Integrity);
        }
        let sender: [u8; 32] = key
            .get(34..66)
            .ok_or(StoreError::Integrity)?
            .try_into()
            .map_err(|_| StoreError::Integrity)?;
        let day = u32::from_be_bytes(
            key.get(66..70)
                .ok_or(StoreError::Integrity)?
                .try_into()
                .map_err(|_| StoreError::Integrity)?,
        );
        let sequence = tables::u64_value(key.get(70..78).ok_or(StoreError::Integrity)?)?;
        let copy = CopyId::from_bytes(
            key.get(78..110)
                .ok_or(StoreError::Integrity)?
                .try_into()
                .map_err(|_| StoreError::Integrity)?,
        );
        let fresh = match ages.get(&sender) {
            Some(fresh) => *fresh,
            None => {
                let fresh = crate::work_floor::sender_age(tx, &sender, now)?
                    < crate::work_floor::YOUNG_SENDER_DAYS;
                ages.insert(sender, fresh);
                fresh
            }
        };
        out.push(Share {
            sender,
            day,
            sequence,
            copy,
            fresh,
        });
    }
    Ok(out)
}

fn share_items(items: u32, divisor: u32) -> usize {
    usize::try_from((items / divisor.max(1)).max(1)).unwrap_or(usize::MAX)
}

fn reserved_end(items: u32) -> usize {
    usize::try_from(items.saturating_sub(items / RESERVED_DIVISOR.max(1))).unwrap_or(usize::MAX)
}

/// Admits one request of `charge` bytes into `pool`, enforcing the per-sender
/// shares and, when the pool is full, displacing the oldest delivered request
/// of the senders that hold the most. A sender younger than
/// `work_floor::YOUNG_SENDER_DAYS` gets the new sender share.
pub(crate) fn ensure_room(
    tx: &WriteTransaction,
    allocation: AllocationId,
    pool: PoolKind,
    sender: &[u8; 32],
    charge: u64,
    items: u32,
    now: u64,
) -> Result<()> {
    let bytes = crate::policy::pool_bytes(items);
    let fresh =
        crate::work_floor::sender_age(tx, sender, now)? < crate::work_floor::YOUNG_SENDER_DAYS;
    let scope = match pool {
        PoolKind::PUBLIC => quota::Scope::Public(allocation),
        PoolKind::INVITATION => quota::Scope::Invitation(allocation),
        _ => return Err(StoreError::Unsupported),
    };
    let resident = shares(tx, allocation, pool, items, now)?;
    let own = resident
        .iter()
        .filter(|share| share.sender == *sender)
        .count();
    let share = if fresh {
        share_items(items, NEW_SENDER_SHARE_DIVISOR)
    } else {
        share_items(items, SENDER_SHARE_DIVISOR)
    };
    if own >= share {
        return Err(StoreError::Quota);
    }
    if fresh && resident.iter().filter(|share| share.fresh).count() >= reserved_end(items) {
        return Err(StoreError::Quota);
    }
    if quota::fits(&data::scope_usage(tx, scope)?, items, bytes, charge) {
        return Ok(());
    }
    // Group every resident by sender, oldest first. Only senders that hold
    // the most requests may make room; their oldest *delivered* request is
    // the victim. A body no device stored is never dropped.
    let mut groups = BTreeMap::<[u8; 32], Vec<&Share>>::new();
    for share in &resident {
        if share.sender != *sender {
            groups.entry(share.sender).or_default().push(share);
        }
    }
    let heaviest = groups
        .values()
        .map(Vec::len)
        .max()
        .ok_or(StoreError::Quota)?;
    let mut victim: Option<(u32, u64, [u8; 32], CopyId)> = None;
    for (candidate, group) in &groups {
        if group.len() != heaviest {
            continue;
        }
        for share in group {
            let row = data::metadata(tx, share.copy)?.ok_or(StoreError::Integrity)?;
            if row.pool != pool || row.allocation != allocation {
                return Err(StoreError::Integrity);
            }
            if !row.holder_evidence {
                continue;
            }
            let entry = (share.day, share.sequence, *candidate, share.copy);
            if victim.is_none_or(|best| (entry.0, entry.1, entry.2) < (best.0, best.1, best.2)) {
                victim = Some(entry);
            }
            break;
        }
    }
    let (_, _, _, copy) = victim.ok_or(StoreError::Quota)?;
    let row = data::metadata(tx, copy)?.ok_or(StoreError::Integrity)?;
    if row.pool != pool || row.allocation != allocation || !row.holder_evidence {
        return Err(StoreError::Integrity);
    }
    // A delivered request already has a holder; its retry stays COMMITTED
    // through the retained tombstone instead of being delivered twice.
    data::terminalize_copy_tx(tx, &row, false)?;
    if quota::fits(&data::scope_usage(tx, scope)?, items, bytes, charge) {
        Ok(())
    } else {
        Err(StoreError::Quota)
    }
}

/// Indexes a new resident pool request by its transport sender.
pub(crate) fn index(tx: &WriteTransaction, row: &CopyMetaRow) -> Result<()> {
    if matches!(row.pool, PoolKind::PUBLIC | PoolKind::INVITATION) {
        let sender = row.ext.sender.ok_or(StoreError::Integrity)?;
        tables::raw_put(tx, schema::RATES, &share_key(row, &sender)?, &[])?;
    }
    Ok(())
}

/// Removes a terminal copy's sender index entry.
pub(crate) fn unindex(tx: &WriteTransaction, row: &CopyMetaRow) -> Result<()> {
    if matches!(row.pool, PoolKind::PUBLIC | PoolKind::INVITATION)
        && let Some(sender) = row.ext.sender
    {
        tables::delete(tx, schema::RATES, &share_key(row, &sender)?)?;
    }
    Ok(())
}

/// Verifies that every fairness index entry names its exact resident row.
/// The forward direction (each pool row is indexed) is checked while
/// reconciliation walks the allocation order.
pub(crate) fn verify_index(tx: &impl ReadTables) -> Result<()> {
    let mut after: Option<Vec<u8>> = None;
    loop {
        let rows = tables::scan_prefix(
            tx,
            schema::RATES,
            &[REQUEST_SHARE],
            after.as_deref(),
            128,
            1024 * 1024,
        )?;
        let Some((last, _)) = rows.last() else {
            return Ok(());
        };
        let last = last.clone();
        for (key, value) in &rows {
            if !value.is_empty() || key.len() != 110 {
                return Err(StoreError::Integrity);
            }
            let allocation = AllocationId::from_bytes(
                key.get(1..33)
                    .ok_or(StoreError::Integrity)?
                    .try_into()
                    .map_err(|_| StoreError::Integrity)?,
            );
            let pool = PoolKind::from_code(u16::from(*key.get(33).ok_or(StoreError::Integrity)?))
                .ok_or(StoreError::Integrity)?;
            if !matches!(pool, PoolKind::PUBLIC | PoolKind::INVITATION) {
                return Err(StoreError::Integrity);
            }
            let sender: [u8; 32] = key
                .get(34..66)
                .ok_or(StoreError::Integrity)?
                .try_into()
                .map_err(|_| StoreError::Integrity)?;
            let day = u32::from_be_bytes(
                key.get(66..70)
                    .ok_or(StoreError::Integrity)?
                    .try_into()
                    .map_err(|_| StoreError::Integrity)?,
            );
            let sequence = tables::u64_value(key.get(70..78).ok_or(StoreError::Integrity)?)?;
            let copy = CopyId::from_bytes(
                key.get(78..110)
                    .ok_or(StoreError::Integrity)?
                    .try_into()
                    .map_err(|_| StoreError::Integrity)?,
            );
            let row: CopyMetaRow = tables::get(tx, schema::COPY_META, copy.as_bytes())?
                .ok_or(StoreError::Integrity)?;
            if row.allocation != allocation
                || row.pool != pool
                || row.received_day != day
                || row.sequence != sequence
                || row.ext.sender != Some(sender)
                || row.header.decode()?.copy_id != copy
            {
                return Err(StoreError::Integrity);
            }
        }
        after = Some(last);
    }
}
