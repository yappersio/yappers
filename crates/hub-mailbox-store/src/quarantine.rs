//! One corrupt row never stops store-wide maintenance (SRV-07, SRV-08).
//!
//! A maintenance page that meets a row it cannot process (an integrity
//! failure, a malformed key or a body that does not decode) rolls back as
//! before. The row it was working on is then moved aside into
//! [`schema::QUARANTINE`] in a separate small transaction, so the next turn
//! continues past it. The damage stays with that row's owner; expiry, record
//! GC and every other allocation's maintenance keep running. Quarantined rows
//! are kept verbatim for an operator's audit and are bounded by corruption
//! alone (bound label: corruption-only, freed by an operator).

use crate::{
    ClockSample, Result, Store, StoreError, schema, tables, transaction::WriteTransaction,
};
use redb::TableHandle;
use std::cell::Cell;

/// The table and key a maintenance page is processing right now.
pub(crate) type RowCursor = Cell<Option<(schema::BytesTable, Vec<u8>)>>;

/// A failure that belongs to the one row a page is processing: its own decode
/// or shape check. A counter mismatch (`Integrity`) is never a row fault: the
/// task stops for that turn, is logged and retried, and nothing is moved.
pub(crate) fn row_fault(error: &StoreError) -> bool {
    matches!(error, StoreError::RowShape)
}

/// Consecutive quarantines after which a maintenance task stops and reports:
/// that many bad rows in a row means something wider is wrong.
///
/// bound: object -- a streak of bad rows in one task run; it resets and the task is retried.
pub(crate) const MAX_QUARANTINE_STREAK: usize = 16;

fn quarantine_key(table: schema::BytesTable, key: &[u8]) -> Result<Vec<u8>> {
    let tag = schema::MESSAGE_TABLES
        .iter()
        .position(|candidate| candidate.name() == table.name())
        .and_then(|index| u8::try_from(index).ok())
        .ok_or(StoreError::Integrity)?;
    Ok(if key.len() < 256 {
        [&[tag][..], key].concat()
    } else {
        [&[tag][..], blake3::hash(key).as_bytes()].concat()
    })
}

/// Moves one row out of `table` into the quarantine, keeping its bytes.
pub(crate) fn quarantine_tx(
    tx: &WriteTransaction,
    table: schema::BytesTable,
    key: &[u8],
) -> Result<()> {
    let value = tables::raw_get(tx, table, key).ok().flatten();
    tables::delete(tx, table, key)?;
    tables::raw_put(
        tx,
        schema::QUARANTINE,
        &quarantine_key(table, key)?,
        value.as_deref().unwrap_or_default(),
    )
}

impl Store {
    /// Runs one maintenance `page`. When it fails on a row (a row fault, with
    /// `at` naming the row), that row is quarantined in its own transaction
    /// and `Ok(None)` reports one skipped row; any other failure is returned.
    pub(crate) fn page_or_quarantine<T>(
        &self,
        sample: ClockSample,
        page: impl FnOnce(&RowCursor) -> Result<T>,
    ) -> Result<Option<T>> {
        let at = RowCursor::new(None);
        match page(&at) {
            Ok(value) => Ok(Some(value)),
            Err(error) if row_fault(&error) => {
                let Some((table, key)) = at.take() else {
                    return Err(error);
                };
                self.write(sample, false, |tx, _| quarantine_tx(tx, table, &key))?
                    .into_outcome();
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests;
