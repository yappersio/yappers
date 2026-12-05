//! Aligned, finite writer and wake counters updated only with successful admission.
//! No clocks or commits are owned here; exact retries bypass these counters (I08).

use crate::transaction::WriteTransaction;
use crate::{Result, StoreError, quota::Scope, schema, tables};
use hub_core::mailbox::storage_types::data_rows::RateRow;

/// Every rate counter category (`take` callers); used to remove all rate rows of one scope.
pub(crate) const CATEGORIES: [u8; 13] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];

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
    let mut key = vec![limit.category];
    key.extend_from_slice(&scope.key());
    take_key(tx, key, limit, now, bytes)
}

/// Like [`take`] for a counter keyed `category || scope || suffix`, such as
/// one sender's slice of one device's budget.
pub(crate) fn take_key(
    tx: &WriteTransaction,
    key: Vec<u8>,
    limit: Limit,
    now: u64,
    bytes: u64,
) -> Result<bool> {
    let Some(row) = next(tx, &key, limit, now, bytes)? else {
        return Ok(false);
    };
    tables::put(tx, schema::RATES, &key, &row)?;
    Ok(true)
}

fn next(
    tx: &impl tables::ReadTables,
    key: &[u8],
    limit: Limit,
    now: u64,
    bytes: u64,
) -> Result<Option<RateRow>> {
    let window = now
        .checked_div(limit.window_ms)
        .ok_or(StoreError::Integrity)?;
    let mut row: RateRow = tables::get(tx, schema::RATES, key)?.unwrap_or(RateRow {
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
    Ok(Some(row))
}

/// Deletes every rate row of `scope`: its own counters (`category || scope`) and any per-sender
/// slices keyed under it (`category || scope || suffix`). Called when the scope's subject is
/// gone (a revoked grant, a removed slot) so no counter outlives what it counted (MBX-14). The
/// rows under one scope are bounded by its subject's own grants.
pub(crate) fn forget_scope(tx: &WriteTransaction, scope: Scope) -> Result<()> {
    let scope = scope.key();
    for category in CATEGORIES {
        let prefix = [&[category][..], &scope].concat();
        let mut after: Option<Vec<u8>> = None;
        loop {
            let rows = tables::scan_prefix(
                tx,
                schema::RATES,
                &prefix,
                after.as_deref(),
                256,
                1024 * 1024,
            )?;
            let Some((last, _)) = rows.last() else {
                break;
            };
            let last = last.clone();
            for (key, _) in &rows {
                tables::delete(tx, schema::RATES, key)?;
            }
            after = Some(last);
        }
    }
    Ok(())
}
