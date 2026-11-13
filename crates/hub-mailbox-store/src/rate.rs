//! Aligned, finite writer and wake counters updated only with successful admission.
//! No clocks or commits are owned here; exact retries bypass these counters (I08).

use crate::transaction::WriteTransaction;
use crate::{Result, StoreError, quota::Scope, schema, tables};
use hub_core::mailbox::storage_types::data_rows::RateRow;

pub(crate) struct Limit {
    pub(crate) category: u8,
    pub(crate) window_ms: u64,
    pub(crate) items: u32,
    pub(crate) bytes: u64,
}

pub(crate) fn take(
    tx: &WriteTransaction,
    scope: Scope,
    limit: Limit,
    now: u64,
    bytes: u64,
) -> Result<bool> {
    let Some((key, row)) = next(tx, scope, limit, now, bytes)? else {
        return Ok(false);
    };
    tables::put(tx, schema::RATES, &key, &row)?;
    Ok(true)
}

pub(crate) fn available(
    tx: &impl tables::ReadTables,
    scope: Scope,
    limit: Limit,
    now: u64,
    bytes: u64,
) -> Result<bool> {
    Ok(next(tx, scope, limit, now, bytes)?.is_some())
}

/// The entries taken in the current window of `limit` for `scope`.
pub(crate) fn used(
    tx: &impl tables::ReadTables,
    scope: Scope,
    limit: Limit,
    now: u64,
) -> Result<u32> {
    let mut key = vec![limit.category];
    key.extend_from_slice(&scope.key());
    let window = now
        .checked_div(limit.window_ms)
        .ok_or(StoreError::Integrity)?;
    Ok(tables::get::<RateRow>(tx, schema::RATES, &key)?
        .filter(|row| row.window == window)
        .map_or(0, |row| row.items))
}

fn next(
    tx: &impl tables::ReadTables,
    scope: Scope,
    limit: Limit,
    now: u64,
    bytes: u64,
) -> Result<Option<(Vec<u8>, RateRow)>> {
    let mut key = vec![limit.category];
    key.extend_from_slice(&scope.key());
    let window = now
        .checked_div(limit.window_ms)
        .ok_or(StoreError::Integrity)?;
    let mut row: RateRow = tables::get(tx, schema::RATES, &key)?.unwrap_or(RateRow {
        window,
        items: 0,
        bytes: 0,
        ext: Default::default(),
    });
    if row.window != window {
        row.window = window;
        row.items = 0;
        row.bytes = 0;
    }
    let next_items = row.items.checked_add(1).ok_or(StoreError::Integrity)?;
    let next_bytes = row.bytes.checked_add(bytes).ok_or(StoreError::Integrity)?;
    if next_items > limit.items || next_bytes > limit.bytes {
        return Ok(None);
    }
    row.items = next_items;
    row.bytes = next_bytes;
    Ok(Some((key, row)))
}
