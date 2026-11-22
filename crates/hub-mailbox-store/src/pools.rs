//! Stranger request pools stay bounded store-wide and favor established
//! senders (owner decision 2026-11-22).
//!
//! - **Store-wide reserve.** Every resident public or invitation request is
//!   charged to one store-wide total, refused with `Full` past
//!   `StoreConfig::request_pool_bytes` or once records plus pools would pass
//!   the record budget, so the larger per-allocation pools cannot outgrow
//!   the disk.
//! - **Youngest first.** A resident public request remembers its sender's
//!   age (`CopyMetaRow` ext). When a target's public pool is full, a request
//!   from an older sender displaces the request of the youngest sender, never
//!   one of equal or greater age, so a flood of fresh endpoints cannot keep
//!   established senders out.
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

/// Moves the store-wide total by one copy's charge.
pub(crate) fn adjust(tx: &WriteTransaction, bytes: u64, adding: bool) -> Result<()> {
    let current = total(tx)?;
    let next = if adding {
        current.checked_add(bytes).ok_or(StoreError::Full)?
    } else {
        current.saturating_sub(bytes)
    };
    tables::raw_put(tx, schema::RATES, POOL_TOTAL, &next.to_be_bytes())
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

/// Terminalizes the youngest sender's resident public request to
/// `allocation` when that sender is younger than `age`. False when no
/// younger request is resident.
pub(crate) fn displace_younger(
    tx: &WriteTransaction,
    allocation: AllocationId,
    age: u16,
) -> Result<bool> {
    let prefix = age_prefix(allocation);
    let Some((key, value)) = tables::scan_prefix(tx, schema::RATES, &prefix, None, 1, 1024)?
        .into_iter()
        .next()
    else {
        return Ok(false);
    };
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
        Some(row) if row.pool == PoolKind::PUBLIC && row.allocation == allocation => {
            data::terminalize_copy_tx(tx, &row, false)?;
            Ok(true)
        }
        // An entry without its copy cannot hold space; drop it.
        _ => {
            tables::delete(tx, schema::RATES, &key)?;
            Ok(false)
        }
    }
}
