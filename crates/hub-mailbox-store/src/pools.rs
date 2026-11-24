//! Stranger request pools stay bounded store-wide and per sender.
//!
//! - **Store-wide reserve.** Every resident public or invitation request is
//!   charged to one store-wide total, refused with `Full` past
//!   `StoreConfig::request_pool_bytes` or once records plus pools would pass
//!   the record budget, so the larger per-allocation pools cannot outgrow
//!   the disk.
//! - **One resident request per sender and target.** A resident public request
//!   snapshots its transport sender (`CopyMetaRow` ext). A second request from
//!   the same sender waits instead of occupying another pool slot, so filling a
//!   target needs many distinct senders rather than one endpoint's hourly quota.
//! - **No silent displacement.** A full pool refuses the newcomer; it never
//!   terminalizes an unread request whose sender was told `COMMITTED`.
//!
//! Both live in `RATES` under tags no other key uses: the total at
//! `[POOL_TOTAL]`, the sender index at `REQUEST_SENDER || allocation || sender`
//! with the copy ID as value. Terminalizing a copy removes its index entry, so
//! the index never outgrows the resident pool.

use crate::transaction::WriteTransaction;
use crate::{
    Result, StoreConfig, StoreError, counters, schema,
    tables::{self, ReadTables},
};
use hub_core::mailbox::{
    ids::{AllocationId, CopyId},
    storage_types::data_rows::{CopyMetaRow, PoolKind},
};

const POOL_TOTAL: &[u8] = &[0xb9];
const REQUEST_SENDER: u8 = 0xb8;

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

fn sender_key(allocation: AllocationId, sender: &[u8; 32]) -> Vec<u8> {
    [
        &[REQUEST_SENDER][..],
        allocation.as_bytes(),
        sender.as_slice(),
    ]
    .concat()
}

/// The resident public request `sender` already holds for `allocation`, if any.
pub(crate) fn sender_resident(
    tx: &impl ReadTables,
    allocation: AllocationId,
    sender: &[u8; 32],
) -> Result<Option<CopyId>> {
    tables::raw_get(tx, schema::RATES, &sender_key(allocation, sender))?
        .map(|bytes| {
            bytes
                .as_slice()
                .try_into()
                .map(CopyId::from_bytes)
                .map_err(|_| StoreError::Integrity)
        })
        .transpose()
}

/// Indexes a new resident public request by its transport sender.
pub(crate) fn index(tx: &WriteTransaction, row: &CopyMetaRow) -> Result<()> {
    if row.pool == PoolKind::PUBLIC
        && let Some(sender) = row.ext.sender
    {
        tables::raw_put(
            tx,
            schema::RATES,
            &sender_key(row.allocation, &sender),
            row.header.decode()?.copy_id.as_bytes(),
        )?;
    }
    Ok(())
}

/// Removes a terminal copy's sender index entry.
pub(crate) fn unindex(tx: &WriteTransaction, row: &CopyMetaRow) -> Result<()> {
    if row.pool == PoolKind::PUBLIC
        && let Some(sender) = row.ext.sender
    {
        let key = sender_key(row.allocation, &sender);
        if tables::raw_get(tx, schema::RATES, &key)?.as_deref()
            == Some(row.header.decode()?.copy_id.as_bytes().as_slice())
        {
            tables::delete(tx, schema::RATES, &key)?;
        }
    }
    Ok(())
}
