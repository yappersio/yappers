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
//! and bytes, for the bloat scenario's disk breakdown.
//!
//! [`write_churn`] is what this process wrote to its database, by the call
//! site that began each write transaction (`Store::database().begin_write()`
//! and `durable_write`, through `#[track_caller]`): its transactions and the
//! backend writes, bytes and syncs made on that thread until its next one,
//! with the file's length every [`FILE_SAMPLE_INTERVAL_MS`] and each
//! [`database_space`] measure taken. Bytes are what reaches the file: a
//! commit that is not durable (`Durability::None`) writes its dirty pages to
//! the file as it commits, only without an fsync, so they count for it; the
//! durable write after it syncs them and writes a header. redb offers no
//! hook per row, so rows are not counted; [`table_sizes`] has each table's
//! entries. [`cache_stats`] is the main database's page cache, for its memory
//! breakdown. [`take_thread_writes`] is the same count for the calling thread
//! alone, for a test that measures its own commits while other tests write.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    io,
    panic::Location,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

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

/// The most write call sites counted apart; transactions begun at a site
/// first seen after these count as unattributed.
///
/// bound: live -- a ring: the oldest row goes when a new one comes.
const MAX_WRITE_SITES: usize = 1_024;
/// redb 4.1's page size: its builder sets another only in redb's own tests
/// and fuzzing. A commit's bytes over it are the pages it wrote.
pub const PAGE_BYTES: u64 = 4_096;
/// The least time between two samples of the file's length.
pub const FILE_SAMPLE_INTERVAL_MS: u64 = 30_000;
/// The most samples kept of each kind; the oldest go first.
///
/// bound: live -- a ring: the oldest row goes when a new one comes.
const MAX_SAMPLES: usize = 512;

/// What was written to the database at one call site, or unattributed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WriteCounters {
    /// Write transactions begun.
    pub transactions: u64,
    /// The backend's `write` calls (one per page run redb flushes).
    pub backend_writes: u64,
    /// Bytes those calls wrote to the file.
    pub bytes_written: u64,
    /// The backend's `sync_data` calls (fsyncs of durable commits).
    pub syncs: u64,
}

impl WriteCounters {
    const ZERO: Self = Self {
        transactions: 0,
        backend_writes: 0,
        bytes_written: 0,
        syncs: 0,
    };
}

/// One call site that began write transactions, as `#[track_caller]` names
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteSite {
    pub file: &'static str,
    pub line: u32,
    pub column: u32,
    pub counters: WriteCounters,
}

/// The database file's length at one time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileSample {
    pub at_ms: u64,
    pub file_bytes: u64,
}

/// The database file against what redb holds in it, as [`database_space`]
/// measured it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DatabaseSpace {
    pub at_ms: u64,
    pub file_bytes: u64,
    /// The pages redb has allocated, in bytes.
    pub allocated_bytes: u64,
    /// The file's bytes no allocated page holds: what startup compaction can
    /// give back.
    pub free_bytes: u64,
    /// Keys and values of every table.
    pub stored_bytes: u64,
    /// Branch pages and other metadata.
    pub metadata_bytes: u64,
    /// redb's fragmented bytes: unused space inside pages and free pages.
    pub fragmented_bytes: u64,
}

/// What [`write_churn`] answers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WriteChurn {
    /// Every call site counted apart, most bytes written first.
    pub sites: Vec<WriteSite>,
    /// Backend I/O on a thread before its first counted write transaction
    /// (the open, the schema check, startup compaction, audits that begin
    /// their own), and transactions begun at a site first seen after 1,024.
    pub unattributed: WriteCounters,
    /// The file's length, at most every [`FILE_SAMPLE_INTERVAL_MS`] as write
    /// transactions begin, oldest first.
    pub file_samples: Vec<FileSample>,
    /// Every [`database_space`] measure taken, oldest first.
    pub space_samples: Vec<DatabaseSpace>,
}

struct Churn {
    sites: Vec<WriteSite>,
    index: BTreeMap<(&'static str, u32, u32), usize>,
    unattributed: WriteCounters,
    /// The file's length the backend last reported or set.
    file_bytes: u64,
    file_samples: VecDeque<FileSample>,
    space_samples: VecDeque<DatabaseSpace>,
}

impl Churn {
    fn counters(&mut self, site: Option<usize>) -> &mut WriteCounters {
        match site.and_then(|index| self.sites.get_mut(index)) {
            Some(site) => &mut site.counters,
            None => &mut self.unattributed,
        }
    }
}

static CHURN: Mutex<Churn> = Mutex::new(Churn {
    sites: Vec::new(),
    index: BTreeMap::new(),
    unattributed: WriteCounters::ZERO,
    file_bytes: 0,
    file_samples: VecDeque::new(),
    space_samples: VecDeque::new(),
});

thread_local! {
    /// The site of the write transaction this thread began last: redb writes
    /// a transaction's pages on the thread that commits it.
    static CURRENT_SITE: Cell<Option<usize>> = const { Cell::new(None) };
    /// What this thread wrote by site index since [`take_thread_writes`] last
    /// took it.
    static THREAD_SITES: RefCell<BTreeMap<usize, WriteCounters>> =
        const { RefCell::new(BTreeMap::new()) };
}

/// Applies `count` to this thread's own counters of `site`, if it has one.
fn count_on_thread(site: Option<usize>, count: impl FnOnce(&mut WriteCounters)) {
    if let Some(site) = site {
        THREAD_SITES.with_borrow_mut(|sites| count(sites.entry(site).or_default()));
    }
}

fn churn() -> MutexGuard<'static, Churn> {
    CHURN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn push_sample<T>(samples: &mut VecDeque<T>, sample: T) {
    if samples.len() == MAX_SAMPLES {
        samples.pop_front();
    }
    samples.push_back(sample);
}

/// A write transaction began at `site` on this thread: the backend I/O on it
/// counts for `site` until the next one.
pub(crate) fn write_began(site: &'static Location<'static>) {
    let key = (site.file(), site.line(), site.column());
    let mut churn = churn();
    let known = churn.index.get(&key).copied();
    let index = match known {
        Some(index) => Some(index),
        None if churn.sites.len() < MAX_WRITE_SITES => {
            let index = churn.sites.len();
            churn.sites.push(WriteSite {
                file: key.0,
                line: key.1,
                column: key.2,
                counters: WriteCounters::ZERO,
            });
            churn.index.insert(key, index);
            Some(index)
        }
        None => None,
    };
    CURRENT_SITE.set(index);
    churn.counters(index).transactions += 1;
    count_on_thread(index, |counters| counters.transactions += 1);
    let now = hub_core::time::unix_now_ms_saturating();
    let due = churn
        .file_samples
        .back()
        .is_none_or(|last| now.saturating_sub(last.at_ms) >= FILE_SAMPLE_INTERVAL_MS);
    if due {
        let file_bytes = churn.file_bytes;
        push_sample(
            &mut churn.file_samples,
            FileSample {
                at_ms: now,
                file_bytes,
            },
        );
    }
}

/// The backend wrote `bytes` to the file on this thread.
pub(crate) fn backend_wrote(bytes: usize) {
    let site = CURRENT_SITE.get();
    let mut churn = churn();
    let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
    let counters = churn.counters(site);
    counters.backend_writes += 1;
    counters.bytes_written += bytes;
    count_on_thread(site, |counters| {
        counters.backend_writes += 1;
        counters.bytes_written += bytes;
    });
}

/// The backend synced the file on this thread.
pub(crate) fn backend_synced() {
    let site = CURRENT_SITE.get();
    churn().counters(site).syncs += 1;
    count_on_thread(site, |counters| counters.syncs += 1);
}

/// The backend reported or set the file's length.
pub(crate) fn file_len(bytes: u64) {
    churn().file_bytes = bytes;
}

/// What this process wrote to its database so far (see the module doc).
#[must_use]
pub fn write_churn() -> WriteChurn {
    let churn = churn();
    let mut sites = churn.sites.clone();
    sites.sort_by(|a, b| {
        b.counters
            .bytes_written
            .cmp(&a.counters.bytes_written)
            .then(b.counters.transactions.cmp(&a.counters.transactions))
    });
    WriteChurn {
        sites,
        unattributed: churn.unattributed,
        file_samples: churn.file_samples.iter().copied().collect(),
        space_samples: churn.space_samples.iter().copied().collect(),
    }
}

/// What the calling thread wrote to the database by call site since its last
/// call (or since it began), in the order the process first saw the sites,
/// and forgets it. Unattributed I/O
/// is not kept per thread.
#[must_use]
pub fn take_thread_writes() -> Vec<WriteSite> {
    let taken = THREAD_SITES.with_borrow_mut(std::mem::take);
    let churn = churn();
    taken
        .into_iter()
        .filter_map(|(index, counters)| {
            let site = churn.sites.get(index)?;
            Some(WriteSite {
                file: site.file,
                line: site.line,
                column: site.column,
                counters,
            })
        })
        .collect()
}

/// Measures `store`'s database file against what redb holds in it and keeps
/// the measure for [`write_churn`]. It walks every table in a write
/// transaction it aborts, so other writes wait for it: the swarm calls it at
/// an interval of its own.
pub fn database_space(store: &crate::Store) -> Result<DatabaseSpace, String> {
    let database = store.database();
    // Not the counted `begin_write`: the measure is none of the store's writes.
    let write = redb::Database::begin_write(&database).map_err(|error| error.to_string())?;
    let stats = write.stats().map_err(|error| error.to_string())?;
    write.abort().map_err(|error| error.to_string())?;
    let file_bytes = std::fs::metadata(store.database_path())
        .map_err(|error| error.to_string())?
        .len();
    let page = u64::try_from(stats.page_size()).unwrap_or(u64::MAX);
    let space = DatabaseSpace {
        at_ms: hub_core::time::unix_now_ms_saturating(),
        file_bytes,
        allocated_bytes: stats.allocated_pages().saturating_mul(page),
        free_bytes: crate::startup_compaction::free_bytes(file_bytes, &stats),
        stored_bytes: stats.stored_bytes(),
        metadata_bytes: stats.metadata_bytes(),
        fragmented_bytes: stats.fragmented_bytes(),
    };
    push_sample(&mut churn().space_samples, space);
    Ok(space)
}

#[cfg(test)]
mod tests;
