//! Test-only storage faults for the bot swarm's fault schedule
//! (`apps/yappers-swarm`, audit assurance item AS-2), compiled only with the
//! `swarm-hooks` feature, which no shipped build enables.
//!
//! While the swarm turns the switch on, every write, length change and sync
//! of the database's backend ([`crate::database_handle`]) fails as on a full
//! disk (`ErrorKind::StorageFull`); reads still work. It is off until the
//! swarm says otherwise.
//!
//! [`table_sizes`] lists every table of the open database with its entries
//! and bytes, for the bloat scenario's disk breakdown, [`write_churn`]
//! what each write site wrote since the process started
//! ([`record_write`]), for its write churn, and [`cache_stats`] the main
//! database's page cache, for its memory breakdown.

use std::{
    io,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

mod write_churn;
pub use write_churn::{WriteSite, record_write, write_churn};

static STORAGE_FULL: AtomicBool = AtomicBool::new(false);
static REFUSED_WRITES: AtomicU64 = AtomicU64::new(0);

/// Turns the full disk on or off for this process's database.
pub fn set_storage_full(full: bool) {
    STORAGE_FULL.store(full, Ordering::Release);
}

/// Writes refused so far in this process.
#[must_use]
pub fn refused_writes() -> u64 {
    REFUSED_WRITES.load(Ordering::Acquire)
}

/// Refuses a database write while the disk is "full".
pub(crate) fn refuse_write() -> io::Result<()> {
    if STORAGE_FULL.load(Ordering::Acquire) {
        REFUSED_WRITES.fetch_add(1, Ordering::AcqRel);
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            "swarm fault: the disk is full",
        ));
    }
    Ok(())
}

/// The main database's page cache as redb counts it (its `cache_metrics`
/// feature, which this feature turns on).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub used_bytes: u64,
    pub evictions: u64,
    pub read_hits: u64,
    pub read_misses: u64,
}

/// The main database's page cache now.
pub fn cache_stats(store: &crate::Store) -> CacheStats {
    use redb::ReadableDatabase;

    let stats = store.database().cache_stats();
    CacheStats {
        used_bytes: u64::try_from(stats.used_bytes()).unwrap_or(u64::MAX),
        evictions: stats.evictions(),
        read_hits: stats.read_hits(),
        read_misses: stats.read_misses(),
    }
}

/// One redb table's size as the bot swarm's bloat scenario records it
/// (`apps/yappers-swarm`, `--bloat`): its entries and the bytes redb reports
/// for it ([`redb::TableStats`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableSize {
    pub name: String,
    pub multimap: bool,
    pub entries: u64,
    pub stored_bytes: u64,
    pub metadata_bytes: u64,
    pub fragmented_bytes: u64,
    pub leaf_pages: u64,
    pub branch_pages: u64,
}

/// Every table of `store`'s database with its size, read in one read
/// transaction of the open database (a second process may not open it).
pub fn table_sizes(store: &crate::Store) -> Result<Vec<TableSize>, String> {
    use redb::{MultimapTableHandle, ReadableDatabase, ReadableTableMetadata, TableHandle};

    let database = store.database();
    let read = database.begin_read().map_err(|error| error.to_string())?;
    let mut sizes = Vec::new();
    let tables: Vec<_> = read
        .list_tables()
        .map_err(|error| error.to_string())?
        .collect();
    for handle in tables {
        let name = handle.name().to_owned();
        let table = read
            .open_untyped_table(handle)
            .map_err(|error| format!("{name}: {error}"))?;
        let stats = table.stats().map_err(|error| format!("{name}: {error}"))?;
        sizes.push(TableSize {
            entries: table.len().map_err(|error| format!("{name}: {error}"))?,
            name,
            multimap: false,
            stored_bytes: stats.stored_bytes(),
            metadata_bytes: stats.metadata_bytes(),
            fragmented_bytes: stats.fragmented_bytes(),
            leaf_pages: stats.leaf_pages(),
            branch_pages: stats.branch_pages(),
        });
    }
    let multimaps: Vec<_> = read
        .list_multimap_tables()
        .map_err(|error| error.to_string())?
        .collect();
    for handle in multimaps {
        let name = handle.name().to_owned();
        let table = read
            .open_untyped_multimap_table(handle)
            .map_err(|error| format!("{name}: {error}"))?;
        let stats = table.stats().map_err(|error| format!("{name}: {error}"))?;
        sizes.push(TableSize {
            entries: table.len().map_err(|error| format!("{name}: {error}"))?,
            name,
            multimap: true,
            stored_bytes: stats.stored_bytes(),
            metadata_bytes: stats.metadata_bytes(),
            fragmented_bytes: stats.fragmented_bytes(),
            leaf_pages: stats.leaf_pages(),
            branch_pages: stats.branch_pages(),
        });
    }
    Ok(sizes)
}
