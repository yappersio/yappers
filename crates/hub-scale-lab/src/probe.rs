//! Probes measured from outside the store: the rows and stored key and value
//! bytes of every redb table, through a read-only open of the closed
//! database file, and the file's size. The store keeps its database private
//! and holds it locked while open, so a probe runs only while the store's
//! app is closed ([`crate::device::LabDevice::close`]).
//!
//! What a probe cannot see: rows read, rows rewritten in place (an update
//! changes no count), and seals and opens, for which no public counter
//! exists. Rows are net: a delete offsets an insert.

use std::{collections::BTreeMap, path::Path};

use redb::{ReadableDatabase, ReadableTableMetadata, TableHandle};

use crate::{LabContext, LabResult, disk};

/// One table's size at a probe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TableSize {
    pub rows: u64,
    /// Key and value bytes stored, without the B-tree's own overhead.
    pub stored_bytes: u64,
}

/// A store's size at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoreProbe {
    pub tables: BTreeMap<String, TableSize>,
    pub file_bytes: u64,
}

impl StoreProbe {
    #[must_use]
    pub fn rows(&self) -> u64 {
        self.tables.values().map(|table| table.rows).sum()
    }

    #[must_use]
    pub fn stored_bytes(&self) -> u64 {
        self.tables.values().map(|table| table.stored_bytes).sum()
    }

    /// The net change from `before` to `self`, per table, leaving out the
    /// tables that did not change.
    #[must_use]
    pub fn table_changes(&self, before: &Self) -> Vec<TableChange> {
        let mut names: Vec<&String> = self.tables.keys().chain(before.tables.keys()).collect();
        names.sort();
        names.dedup();
        names
            .into_iter()
            .filter_map(|name| {
                let later = self.tables.get(name).copied().unwrap_or_default();
                let earlier = before.tables.get(name).copied().unwrap_or_default();
                let change = TableChange {
                    table: name.clone(),
                    rows: signed_difference(later.rows, earlier.rows),
                    stored_bytes: signed_difference(later.stored_bytes, earlier.stored_bytes),
                };
                (change.rows != 0 || change.stored_bytes != 0).then_some(change)
            })
            .collect()
    }
}

/// One table's net change between two probes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableChange {
    pub table: String,
    pub rows: i64,
    pub stored_bytes: i64,
}

#[must_use]
pub fn signed_difference(after: u64, before: u64) -> i64 {
    i64::try_from(i128::from(after) - i128::from(before)).unwrap_or(i64::MAX)
}

/// Probes the closed database at `database_path`.
pub fn probe(database_path: &Path) -> LabResult<StoreProbe> {
    let file_bytes = std::fs::metadata(database_path)
        .lab("read the database file size")?
        .len();
    let database = redb::Builder::new()
        .open_read_only(database_path)
        .lab("open the database read-only (is its app still open?)")?;
    let read = database.begin_read().lab("begin a probe read")?;
    let handles: Vec<redb::UntypedTableHandle> =
        read.list_tables().lab("list the tables")?.collect();
    let mut tables = BTreeMap::new();
    for handle in handles {
        let name = handle.name().to_owned();
        let table = read.open_untyped_table(handle).lab("open a table")?;
        let rows = table.len().lab("count a table's rows")?;
        let stored_bytes = table.stats().lab("read a table's stats")?.stored_bytes();
        tables.insert(name, TableSize { rows, stored_bytes });
    }
    drop(read);
    drop(database);
    disk::sample_peak();
    Ok(StoreProbe { tables, file_bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(tables: &[(&str, u64, u64)]) -> StoreProbe {
        StoreProbe {
            tables: tables
                .iter()
                .map(|(name, rows, stored_bytes)| {
                    let size = TableSize {
                        rows: *rows,
                        stored_bytes: *stored_bytes,
                    };
                    ((*name).to_owned(), size)
                })
                .collect(),
            file_bytes: 0,
        }
    }

    #[test]
    fn table_changes_name_every_changed_table_and_nothing_else() {
        let before = probe(&[("gone", 3, 30), ("grows", 10, 100), ("same", 5, 50)]);
        let after = probe(&[("grows", 12, 120), ("new", 1, 10), ("same", 5, 50)]);
        let changes = after.table_changes(&before);
        let expected: [(&str, i64, i64); 3] = [("gone", -3, -30), ("grows", 2, 20), ("new", 1, 10)];
        assert_eq!(changes.len(), expected.len());
        for (change, (table, rows, stored_bytes)) in changes.iter().zip(expected) {
            assert_eq!(change.table, table);
            assert_eq!(change.rows, rows);
            assert_eq!(change.stored_bytes, stored_bytes);
        }
        assert_eq!(after.rows(), 18);
        assert_eq!(after.stored_bytes(), 180);
    }
}
