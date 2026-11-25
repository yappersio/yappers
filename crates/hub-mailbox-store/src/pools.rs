//! Stranger request pools stay bounded store-wide and favor established
//! senders (owner decision 2026-11-22).
//!
//! - **Store-wide reserve.** Every resident public or invitation request is
//!   charged to one store-wide total, refused with `Full` past
//!   `StoreConfig::request_pool_bytes` or once records plus pools would pass
//!   the record budget, so the larger per-allocation pools cannot outgrow
//!   the disk.
//! - **Youngest delivered first.** A resident public request remembers its
//!   sender's age (`CopyMetaRow` ext). When a target's public pool is full, a
//!   request from an older sender displaces the youngest sender's *delivered*
//!   request, never one of equal or greater age and never one no device has
//!   stored, so a flood of fresh endpoints cannot keep established senders
//!   out at the cost of an un-ACKed body.
//!
//! Both live in `RATES` under tags no other key uses: the total at
//! `[POOL_TOTAL]`, the age index at `REQUEST_AGE || allocation || age (u16
//! BE) || sequence (u64 BE)` with the copy ID as value. Terminalizing a copy
//! removes its index entry, so the index never outgrows the resident pool.

use crate::transaction::WriteTransaction;
use crate::{
    Result, StoreConfig, StoreError, counters, data, schema,
    tables::{self, ReadTables},
};
use hub_core::mailbox::{
    ids::{AllocationId, CopyId},
    storage_types::data_rows::{CopyMetaRow, PoolKind},
};

const POOL_TOTAL: &[u8] = &[0xb9];
const REQUEST_AGE: u8 = 0xb8;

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

fn age_prefix(allocation: AllocationId) -> Vec<u8> {
    [&[REQUEST_AGE][..], allocation.as_bytes()].concat()
}

fn age_key(row: &CopyMetaRow, age: u16) -> Vec<u8> {
    [
        age_prefix(row.allocation).as_slice(),
        &age.to_be_bytes(),
        &row.sequence.to_be_bytes(),
    ]
    .concat()
}

/// Indexes a new resident public request by its sender's age.
pub(crate) fn index(tx: &WriteTransaction, row: &CopyMetaRow) -> Result<()> {
    if row.pool == PoolKind::PUBLIC
        && let Some(age) = row.ext.sender_age
    {
        tables::raw_put(
            tx,
            schema::RATES,
            &age_key(row, age),
            row.header.decode()?.copy_id.as_bytes(),
        )?;
    }
    Ok(())
}

/// Removes a terminal copy's age index entry.
pub(crate) fn unindex(tx: &WriteTransaction, row: &CopyMetaRow) -> Result<()> {
    if row.pool == PoolKind::PUBLIC
        && let Some(age) = row.ext.sender_age
    {
        tables::delete(tx, schema::RATES, &age_key(row, age))?;
    }
    Ok(())
}

/// Terminalizes the youngest sender's *delivered* resident public request to
/// `allocation` when that sender is younger than `age`. A request without holder
/// evidence is never displaced: no device stored it, so its body is the only copy.
/// False when no younger delivered request is resident.
pub(crate) fn displace_younger(
    tx: &WriteTransaction,
    allocation: AllocationId,
    age: u16,
) -> Result<bool> {
    let prefix = age_prefix(allocation);
    // The age index holds at most the resident pool; a stale entry is dropped as we pass it.
    let rows = tables::scan_prefix(
        tx,
        schema::RATES,
        &prefix,
        None,
        usize::try_from(crate::policy::PUBLIC_POOL_ITEMS).unwrap_or(usize::MAX),
        data::TURN_BYTES,
    )?;
    for (key, value) in rows {
        let youngest = key
            .get(33..35)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u16::from_be_bytes)
            .ok_or(StoreError::Integrity)?;
        if youngest >= age {
            return Ok(false);
        }
        let id = CopyId::from_bytes(value.try_into().map_err(|_| StoreError::Integrity)?);
        match data::metadata(tx, id)? {
            Some(row)
                if row.pool == PoolKind::PUBLIC
                    && row.allocation == allocation
                    && row.holder_evidence =>
            {
                data::terminalize_copy_tx(tx, &row, false)?;
                return Ok(true);
            }
            // Not delivered: it may not make room. Keep looking for a delivered copy.
            Some(row) if row.pool == PoolKind::PUBLIC && row.allocation == allocation => {}
            // An entry without its copy cannot hold space; drop it.
            _ => {
                tables::delete(tx, schema::RATES, &key)?;
            }
        }
    }
    Ok(false)
}
