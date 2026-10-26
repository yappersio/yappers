//! Ordered merge of staged changes and resident rows without materializing a table.

use std::collections::BTreeMap;

use redb::{ReadableTable, TableHandle};

use super::WriteTransaction;
use crate::{Result, StoreError, schema::BytesTable};

pub(super) fn scan(
    tx: &WriteTransaction,
    definition: BytesTable,
    prefix: &[u8],
    after: Option<&[u8]>,
    limit: usize,
    budget: usize,
) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    crate::tables::validate_scan(prefix, after, limit, budget)?;
    let accepted = tx.accepted.try_borrow().map_err(|_| StoreError::Poisoned)?;
    let request = tx.request.try_borrow().map_err(|_| StoreError::Poisoned)?;
    let mut overlay = BTreeMap::new();
    for changes in [&accepted.rows, &request.rows] {
        let start = (
            definition.name().to_owned(),
            after.unwrap_or(prefix).to_vec(),
        );
        for ((name, key), change) in changes.range(start..) {
            if name != definition.name() || !key.starts_with(prefix) {
                break;
            }
            if after.is_none_or(|after| key.as_slice() > after) {
                overlay.insert(key.as_slice(), &change.value);
            }
        }
    }
    let table = tx.base.open_table(definition)?;
    let mut base = table.range(after.unwrap_or(prefix)..)?;
    let mut next_base = || -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        for row in base.by_ref() {
            let (key, value) = row?;
            let key = key.value();
            if !key.starts_with(prefix) {
                return Ok(None);
            }
            if after.is_some_and(|after| key <= after) || overlay.contains_key(key) {
                continue;
            }
            crate::tables::validate_disk_row(key, value.value())?;
            return Ok(Some((key.to_vec(), value.value().to_vec())));
        }
        Ok(None)
    };
    let mut disk = next_base()?;
    let mut changed = overlay
        .iter()
        .filter_map(|(key, value)| value.as_ref().map(|value| (*key, value)))
        .peekable();
    let mut rows = Vec::new();
    let mut bytes = 0_usize;
    while rows.len() < limit {
        let staged_first = changed
            .peek()
            .is_some_and(|(key, _)| disk.as_ref().is_none_or(|(disk, _)| *key < disk.as_slice()));
        let row = if staged_first {
            changed
                .next()
                .map(|(key, value)| (key.to_vec(), value.clone()))
        } else {
            disk.take()
        };
        let Some((key, value)) = row else {
            break;
        };
        let next = bytes
            .checked_add(key.len())
            .and_then(|n| n.checked_add(value.len()))
            .ok_or(StoreError::Integrity)?;
        if next > budget {
            if rows.is_empty() {
                return Err(StoreError::Integrity);
            }
            break;
        }
        rows.push((key, value));
        bytes = next;
        if !staged_first && rows.len() < limit {
            disk = next_base()?;
        }
    }
    Ok(rows)
}
