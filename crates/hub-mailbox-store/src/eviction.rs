//! Holder-backed eviction within the pressured quota scope only. I08: no pending
//! sole copy becomes eligible through rejection, dormancy or index reconstruction.

use crate::transaction::WriteTransaction;
use crate::{
    Result, StoreError, data,
    quota::{self, Scope},
    schema, tables,
};
use hub_core::mailbox::{ids::CopyId, storage_types::data_rows::CopyMetaRow};

pub(crate) struct Budget {
    victims: usize,
    bytes: usize,
}
impl Budget {
    pub(crate) fn new() -> Self {
        Self {
            victims: 0,
            bytes: 0,
        }
    }
}

pub(crate) fn ensure(
    tx: &WriteTransaction,
    scope: Scope,
    max_items: u32,
    max_bytes: u64,
    charge: u64,
    today: u32,
    budget: &mut Budget,
) -> Result<()> {
    if charge > max_bytes || max_items == 0 {
        return Err(StoreError::Quota);
    }
    if quota::fits(&data::scope_usage(tx, scope)?, max_items, max_bytes, charge) {
        return Ok(());
    }
    let prefix = scope.key();
    let remaining = data::TURN_BYTES
        .checked_sub(budget.bytes)
        .ok_or(StoreError::Quota)?;
    if remaining == 0 || budget.victims >= data::TURN_ROWS {
        return Err(StoreError::Quota);
    }
    let per_row = prefix
        .len()
        .checked_add(44 + CopyMetaRow::STRUCTURAL_MAX_BYTES)
        .ok_or(StoreError::Integrity)?;
    let limit = (remaining / per_row).min(4096);
    if limit == 0 {
        return Err(StoreError::Quota);
    }
    let rows = tables::scan_prefix(tx, schema::EVICTABLE, &prefix, None, limit, remaining)?;
    // Charge every materialized index key, including keys beyond the eventual victim.
    for (key, _) in &rows {
        budget.bytes = budget
            .bytes
            .checked_add(key.len())
            .ok_or(StoreError::Integrity)?;
    }
    for (key, _) in rows {
        let bytes = key
            .get(key.len().saturating_sub(32)..)
            .ok_or(StoreError::Integrity)?;
        let id = CopyId::from_bytes(bytes.try_into().map_err(|_| StoreError::Integrity)?);
        budget.bytes = budget
            .bytes
            .checked_add(CopyMetaRow::STRUCTURAL_MAX_BYTES)
            .ok_or(StoreError::Integrity)?;
        if budget.bytes > data::TURN_BYTES || budget.victims >= data::TURN_ROWS {
            break;
        }
        let row = match data::metadata(tx, id) {
            Ok(Some(row)) => row,
            Ok(None) => {
                tables::remove(tx, schema::EVICTABLE, &key)?;
                continue;
            }
            Err(error) if tables::unknown(&error) => continue,
            Err(error) => return Err(error),
        };
        let mut row = row;
        // MBX-12: a held copy whose lagging sibling's wait is not over stays indexed: it
        // becomes evictable later. The index is oldest first, so every later one waits too.
        if row.holder_evidence && row.pending_bitmap != 0 && !data::sibling_wait_over(&row, today) {
            break;
        }
        if !quota::resident_scopes(&row)?.contains(&scope)
            || !data::release_copy_tx(tx, &mut row, data::Release::Evict { today })?
        {
            tables::remove(tx, schema::EVICTABLE, &key)?;
            continue;
        }
        budget.victims += 1;
        if quota::fits(&data::scope_usage(tx, scope)?, max_items, max_bytes, charge) {
            return Ok(());
        }
    }
    Err(StoreError::Quota)
}
