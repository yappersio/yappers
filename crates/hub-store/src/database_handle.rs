//! The store's redb database, opened again in place after an I/O error
//! (SW-16).
//!
//! redb poisons a database at its first I/O error: every later transaction
//! fails with `PreviousIo` until the database is closed and opened again. A
//! disk that was full for a moment would otherwise leave the running app
//! unable to write anything until it restarts. Every database here opens on
//! [`WatchedBackend`], redb's own file backend that also notes that it
//! failed; the next [`DatabaseHandle::get`] after a failure starts opening
//! the file again as a new generation, and every caller once it is open gets
//! that one.
//!
//! - **Never blocking** (review MEDIUM-3): the reopen -- redb's repair of the
//!   file and the schema check, as at a start -- runs on a thread of its own,
//!   one at a time, never on a caller's, which may be an async runtime's
//!   worker. Callers meanwhile get the poisoned generation: its transactions
//!   fail at once (an `Io` failure kind), though what its cache holds still
//!   reads.
//! - **The poisoned generation goes once unused** (review LOW-4): callers
//!   hold a generation through a [`DatabaseRef`], and the handle lets the
//!   poisoned one go as it publishes the next, so its redb database and cache
//!   are freed with the last caller's reference; any number of reopens
//!   follow one another. Its close writes nothing: redb refuses every
//!   transaction of a poisoned database.
//! - **The file lock**: redb's file backend holds an exclusive lock on its
//!   handle, which the new backend's handle could not take. The poisoned
//!   generation's lock is released first ([`BackendControl::release`]); the
//!   store's own instance lock (`.hub.lock`) still keeps other processes out,
//!   and the handle waits for a reopen still running before the store lets
//!   it go.
//! - **What it loses**: the new generation reads the file as the last
//!   durable commit left it. redb's `Durability::None` commits only move the
//!   failed generation's in-memory header, so every one since that commit is
//!   gone, as after a crash -- but the process runs on. A [`DatabaseRef`]
//!   names its generation, and the store forgets what it keeps in memory of
//!   such commits before anyone uses a new one (`Store::database`, review
//!   HIGH-1).
//! - **What it costs**: as at a restart, redb repairs the file when the
//!   failed commit left it marked unclean. While the disk is still full the
//!   reopen fails as well; the next one starts at the first call after a
//!   backoff ([`FIRST_RETRY`] doubling to [`LAST_RETRY`]).

use std::{
    fmt, io,
    marker::PhantomData,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use hub_crypto::{DataAtRestKey, DataPurpose, data_at_rest::EncryptedFileBackend};
use redb::StorageBackend;

use crate::{StoreError, StoreResult, schema_init};

/// The first wait before another reopen when one failed.
const FIRST_RETRY: Duration = Duration::from_millis(250);
/// The longest wait between reopens that keep failing.
const LAST_RETRY: Duration = Duration::from_secs(15);

/// The main database's page cache on a desktop: redb's read cache and its
/// write buffer together (the buffer takes at most half). redb's default is
/// 1 GiB, which a long-running app with a few hundred MB of history fills
/// with pages it rarely reads again; 64 MiB keeps the hot tables and indexes
/// cached while the process stays small.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) const MAIN_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// The main database's page cache on a phone: half the desktop's, as the
/// system ends a background app that holds much memory sooner.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) const MAIN_CACHE_BYTES: usize = 32 * 1024 * 1024;

pub(crate) struct DatabaseHandle {
    shared: Arc<Shared>,
    /// The thread opening the database again: while it runs, and once it
    /// ended until the next one starts.
    reopener: Mutex<Option<JoinHandle<()>>>,
}

/// What the handle shares with its reopen thread.
struct Shared {
    path: PathBuf,
    /// The folder's data-at-rest key: every generation's sectors are encrypted under it.
    key: DataAtRestKey,
    current: RwLock<Arc<Generation>>,
    retry: Mutex<Retry>,
    reopens: AtomicU64,
    /// Whether redb repaired the file at an open of this handle: the store was not closed
    /// cleanly, so the checks after open run in full (see `store_health`).
    repaired: AtomicBool,
    /// Test support: the switch that makes every write of every generation
    /// fail as on a full disk.
    #[cfg(any(test, feature = "test-support"))]
    write_fault: Arc<AtomicBool>,
    /// Test-only: every generation opened, to tell which are still alive.
    #[cfg(test)]
    opened: Mutex<Vec<std::sync::Weak<Generation>>>,
    /// Test-only: the thread each reopen ran on.
    #[cfg(test)]
    reopened_on: Mutex<Vec<std::thread::ThreadId>>,
}

struct Generation {
    /// 0 for the first, one more for each reopen.
    number: u64,
    /// redb repaired the file when it opened this generation.
    repaired: bool,
    database: redb::Database,
    control: Arc<BackendControl>,
}

/// One generation of the database, as a caller uses it: derefs to its
/// `redb::Database` and names it ([`Self::generation`]). It keeps the
/// generation alive -- a poisoned one goes with the last reference -- and
/// never outlives the store.
pub(crate) struct DatabaseRef<'a> {
    generation: Arc<Generation>,
    _handle: PhantomData<&'a DatabaseHandle>,
}

impl DatabaseRef<'_> {
    /// Which generation this is: 0 for the first, one more for each reopen.
    pub(crate) fn generation(&self) -> u64 {
        self.generation.number
    }

    /// redb's `begin_write` with quick repair on. redb drops its saved
    /// allocator state at every durable commit and saves it again only with
    /// quick repair, so a crash right after one durable commit without it
    /// leaves the next open to a full repair of the file, which takes long on
    /// a big one; a commit that does not wait for the disk ignores it. It
    /// stands in for the method this derefs to, so every
    /// `store.database().begin_write()` has it without a change at its call
    /// site, and with `swarm-hooks` the bot swarm's write churn
    /// (`swarm_hooks`) counts it at its caller.
    #[cfg_attr(feature = "swarm-hooks", track_caller)]
    pub(crate) fn begin_write(&self) -> Result<redb::WriteTransaction, redb::TransactionError> {
        #[cfg(feature = "swarm-hooks")]
        let site = std::panic::Location::caller();
        let mut write = self.generation.database.begin_write()?;
        #[cfg(feature = "swarm-hooks")]
        crate::swarm_hooks::write_began(site);
        write.set_quick_repair(true);
        Ok(write)
    }
}

impl Deref for DatabaseRef<'_> {
    type Target = redb::Database;

    fn deref(&self) -> &redb::Database {
        &self.generation.database
    }
}

#[derive(Default)]
struct Retry {
    not_before: Option<Instant>,
    delay: Option<Duration>,
    last_error: Option<String>,
}

impl DatabaseHandle {
    pub(crate) fn open(path: PathBuf, progress: Option<&dyn Fn(bool)>) -> StoreResult<Self> {
        Self::open_inner(
            path,
            progress,
            #[cfg(any(test, feature = "test-support"))]
            Arc::new(AtomicBool::new(false)),
        )
    }

    /// Test-only: [`Self::open`], every write failing while `write_fault` is
    /// on.
    #[cfg(test)]
    pub(crate) fn open_with_write_fault(
        path: PathBuf,
        progress: Option<&dyn Fn(bool)>,
        write_fault: Arc<AtomicBool>,
    ) -> StoreResult<Self> {
        Self::open_inner(path, progress, write_fault)
    }

    fn open_inner(
        path: PathBuf,
        progress: Option<&dyn Fn(bool)>,
        #[cfg(any(test, feature = "test-support"))] write_fault: Arc<AtomicBool>,
    ) -> StoreResult<Self> {
        let key = crate::data_key::for_data_dir(path.parent().unwrap_or(Path::new(".")))?;
        let open = || {
            open_generation(
                &path,
                &key,
                0,
                #[cfg(any(test, feature = "test-support"))]
                Arc::clone(&write_fault),
            )
        };
        let mut first = open()?;
        let initially_repaired = first.repaired;
        if let Some(progress) = progress
            && let Err(error) = crate::startup_compaction::run(&mut first.database, &path, progress)
        {
            tracing::warn!(%error, "optional compaction unavailable; opening normally");
            drop(first);
            first = open()?;
        }
        // M5: the weekly unused-space walk holds redb's only writer, so it runs here, while
        // this start still owns the file, and only records the decision for the next start.
        if let Err(error) = crate::startup_compaction::check_at_start(&first.database, &path) {
            tracing::warn!(%error, "startup compaction check failed");
        }
        let first = Arc::new(first);
        let repaired = AtomicBool::new(initially_repaired || first.repaired);
        Ok(Self {
            shared: Arc::new(Shared {
                path,
                key,
                repaired,
                #[cfg(test)]
                opened: Mutex::new(vec![Arc::downgrade(&first)]),
                #[cfg(test)]
                reopened_on: Mutex::new(Vec::new()),
                current: RwLock::new(first),
                retry: Mutex::new(Retry::default()),
                reopens: AtomicU64::new(0),
                #[cfg(any(test, feature = "test-support"))]
                write_fault,
            }),
            reopener: Mutex::new(None),
        })
    }

    /// The database to use now: the current generation. When it failed, a
    /// reopen starts on its own thread -- unless one runs, or the backoff
    /// after a failed one has not passed -- and this call does not wait for
    /// it.
    pub(crate) fn get(&self) -> DatabaseRef<'_> {
        let generation = Arc::clone(
            &self
                .shared
                .current
                .read()
                .unwrap_or_else(PoisonError::into_inner),
        );
        if generation.control.failed() {
            self.start_reopen(generation.number);
        }
        DatabaseRef {
            generation,
            _handle: PhantomData,
        }
    }

    /// Whether redb repaired the file at any open of this handle.
    pub(crate) fn repaired(&self) -> bool {
        self.shared.repaired.load(Ordering::Acquire)
    }

    /// How many times the database was opened again after an I/O error.
    pub(crate) fn reopens(&self) -> u64 {
        self.shared.reopens.load(Ordering::Acquire)
    }

    /// Test support: every write of every generation fails as on a full disk
    /// while `full`.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_write_fault(&self, full: bool) {
        self.shared.write_fault.store(full, Ordering::Release);
    }

    /// Why the last reopen failed, while none succeeded since.
    pub(crate) fn last_reopen_error(&self) -> Option<String> {
        self.shared.retry().last_error.clone()
    }

    /// Starts opening the database again in place of generation `failed` on
    /// a thread of its own, unless a reopen runs or the backoff after a
    /// failed one has not passed. Never waits: a caller that finds another
    /// one starting it leaves it to that one.
    fn start_reopen(&self, failed: u64) {
        let Ok(mut reopener) = self.reopener.try_lock() else {
            return;
        };
        if reopener
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
        {
            return;
        }
        if let Some(finished) = reopener.take() {
            let _ = finished.join();
        }
        if self
            .shared
            .retry()
            .not_before
            .is_some_and(|at| Instant::now() < at)
        {
            return;
        }
        let shared = Arc::clone(&self.shared);
        match std::thread::Builder::new()
            .name("hub-store-reopen".to_owned())
            .spawn(move || shared.reopen(failed))
        {
            Ok(thread) => *reopener = Some(thread),
            Err(error) => self
                .shared
                .reopen_failed(format!("starting the reopen thread failed: {error}")),
        }
    }

    /// Test-only: how many generations are still alive, the current one
    /// included.
    #[cfg(test)]
    fn live_generations(&self) -> usize {
        self.shared
            .opened
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|generation| generation.strong_count() > 0)
            .count()
    }

    /// Test-only: the thread each reopen ran on.
    #[cfg(test)]
    fn reopened_on(&self) -> Vec<std::thread::ThreadId> {
        self.shared
            .reopened_on
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Test-only: waits for the reopen thread, if one runs.
    #[cfg(test)]
    fn join_reopen(&self) {
        let thread = self
            .reopener
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

impl Drop for DatabaseHandle {
    /// A reopen still running ends first, so the database is closed before
    /// the store lets its instance lock go.
    fn drop(&mut self) {
        let thread = self
            .reopener
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

impl Shared {
    fn retry(&self) -> MutexGuard<'_, Retry> {
        self.retry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The reopen thread: opens the database again in place of generation
    /// `failed`, still current, and publishes it; a failure starts the
    /// backoff.
    fn reopen(&self, failed: u64) {
        #[cfg(test)]
        self.reopened_on
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(std::thread::current().id());
        let old = Arc::clone(&self.current.read().unwrap_or_else(PoisonError::into_inner));
        if old.number != failed {
            return;
        }
        // The failed generation is poisoned (redb answers every transaction
        // with `PreviousIo` from its first error on), so it never writes the
        // file again: its lock can go to the new handle. Should the unlock
        // fail, the new backend cannot lock the file and the open fails, to
        // be tried again.
        let _ = old.control.release();
        match open_generation(
            &self.path,
            &self.key,
            failed + 1,
            #[cfg(any(test, feature = "test-support"))]
            Arc::clone(&self.write_fault),
        ) {
            Ok(generation) => {
                if generation.repaired {
                    self.repaired.store(true, Ordering::Release);
                }
                let generation = Arc::new(generation);
                #[cfg(test)]
                self.opened
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(Arc::downgrade(&generation));
                *self.current.write().unwrap_or_else(PoisonError::into_inner) = generation;
                self.reopens.fetch_add(1, Ordering::AcqRel);
                *self.retry() = Retry::default();
            }
            Err(error) => self.reopen_failed(format!("{error:?}")),
        }
    }

    fn reopen_failed(&self, error: String) {
        let mut retry = self.retry();
        retry.last_error = Some(error);
        let delay = retry
            .delay
            .map_or(FIRST_RETRY, |delay| (delay * 2).min(LAST_RETRY));
        retry.delay = Some(delay);
        retry.not_before = Some(Instant::now() + delay);
    }
}

fn open_generation(
    path: &Path,
    key: &DataAtRestKey,
    number: u64,
    #[cfg(any(test, feature = "test-support"))] write_fault: Arc<AtomicBool>,
) -> StoreResult<Generation> {
    let open_error = |source: redb::DatabaseError| StoreError::DatabaseOpen {
        path: path.to_path_buf(),
        source,
    };
    // As `redb::Database::create` opens it.
    let file = crate::data_dir::private_file_options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|error| open_error(error.into()))?;
    let control = Arc::new(BackendControl {
        file: EncryptedFileBackend::new(file, database_cipher(key)).map_err(open_error)?,
        operations: RwLock::new(()),
        failed: AtomicBool::new(false),
        released: AtomicBool::new(false),
    });
    let backend = WatchedBackend {
        control: Arc::clone(&control),
        #[cfg(any(test, feature = "test-support"))]
        write_fault,
    };
    let repaired = Arc::new(AtomicBool::new(false));
    let database = {
        let repaired = Arc::clone(&repaired);
        let mut builder = redb::Builder::new();
        builder
            .set_cache_size(MAIN_CACHE_BYTES)
            .set_repair_callback(move |_| repaired.store(true, Ordering::Release));
        builder.create_with_backend(backend).map_err(open_error)?
    };
    schema_init::initialize(&database)?;
    Ok(Generation {
        number,
        repaired: repaired.load(Ordering::Acquire),
        database,
        control,
    })
}

/// Opens the `hub.redb` at `path` outside a [`crate::Store`], under the key of its folder
/// (`path`'s parent). A `snapshot` open never changes the file: what redb writes while it opens
/// stays in memory. A writable one repairs an unclean file as the store's open does.
pub fn open_database_file(path: impl AsRef<Path>, snapshot: bool) -> StoreResult<redb::Database> {
    let path = path.as_ref();
    let open_error = |source: redb::DatabaseError| StoreError::DatabaseOpen {
        path: path.to_path_buf(),
        source,
    };
    let key = crate::data_key::for_data_dir(path.parent().unwrap_or(Path::new(".")))?;
    let file = crate::data_dir::private_file_options()
        .read(true)
        .write(true)
        .create(!snapshot)
        .truncate(false)
        .open(path)
        .map_err(|error| open_error(error.into()))?;
    let builder = redb::Builder::new();
    if snapshot {
        builder.create_with_backend(
            hub_crypto::data_at_rest::SnapshotBackend::new(file, database_cipher(&key))
                .map_err(open_error)?,
        )
    } else {
        builder.create_with_backend(
            EncryptedFileBackend::new(file, database_cipher(&key)).map_err(open_error)?,
        )
    }
    .map_err(open_error)
}

/// Test-only: changes the decrypted bytes of the `hub.redb` at `path` in place, as damage to a
/// plain file would (the file's own folder key).
#[cfg(any(test, feature = "test-support"))]
pub fn patch_database_bytes_for_test(path: &Path, offset: u64, patch: impl FnOnce(&mut [u8])) {
    let key = crate::data_key::for_data_dir(path.parent().unwrap_or(Path::new("."))).unwrap();
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let backend = EncryptedFileBackend::new(file, database_cipher(&key)).unwrap();
    let mut bytes = vec![0_u8; hub_crypto::data_at_rest::SECTOR_BYTES];
    backend.read(offset, &mut bytes).unwrap();
    patch(&mut bytes);
    backend.write(offset, &bytes).unwrap();
    backend.close().unwrap();
}

/// The sector cipher of `hub.redb`.
pub(crate) fn database_cipher(key: &DataAtRestKey) -> hub_crypto::data_at_rest::SectorCipher {
    key.sector_cipher(DataPurpose::DbPages, "hub.redb")
}

/// A generation's file backend, shared between redb (through
/// [`WatchedBackend`]) and the handle, which may let its lock go.
pub(crate) struct BackendControl {
    file: EncryptedFileBackend,
    /// Releasing the file lock joins every operation that already passed
    /// its live check. Later operations see `released` under this same gate.
    operations: RwLock<()>,
    /// Set at the backend's first error, when redb poisons the database.
    failed: AtomicBool,
    /// Set once the file's lock was let go; the backend does nothing more.
    released: AtomicBool,
}

impl BackendControl {
    fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    /// Unlocks the file for the next generation, once.
    fn release(&self) -> io::Result<()> {
        let _operations = self
            .operations
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.released.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        self.file.close()
    }
}

/// The encrypted file backend, noting its first error (when redb poisons the
/// database) and doing nothing once its lock went to a new generation.
pub(crate) struct WatchedBackend {
    control: Arc<BackendControl>,
    #[cfg(any(test, feature = "test-support"))]
    write_fault: Arc<AtomicBool>,
}

impl fmt::Debug for WatchedBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WatchedBackend")
            .field("failed", &self.control.failed())
            .finish_non_exhaustive()
    }
}

impl WatchedBackend {
    fn live(&self) -> io::Result<()> {
        if self.control.released.load(Ordering::Acquire) {
            return Err(io::Error::other("the store opened its database again"));
        }
        Ok(())
    }

    fn watch<T>(&self, result: io::Result<T>) -> io::Result<T> {
        if result.is_err() {
            self.control.failed.store(true, Ordering::Release);
        }
        result
    }

    fn with_operation<T>(&self, operation: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let _operation = self
            .control
            .operations
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.live()?;
        self.watch(operation())
    }

    /// The test and bot-swarm full disk.
    fn refuse_write(&self) -> io::Result<()> {
        #[cfg(any(test, feature = "test-support"))]
        if self.write_fault.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "test fault: the disk is full",
            ));
        }
        #[cfg(feature = "swarm-hooks")]
        crate::swarm_hooks::refuse_write()?;
        Ok(())
    }
}

impl StorageBackend for WatchedBackend {
    fn len(&self) -> io::Result<u64> {
        self.with_operation(|| {
            let len = self.control.file.len()?;
            #[cfg(feature = "swarm-hooks")]
            crate::swarm_hooks::file_len(len);
            Ok(len)
        })
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        self.with_operation(|| self.control.file.read(offset, out))
    }

    fn set_len(&self, len: u64) -> io::Result<()> {
        self.with_operation(|| {
            self.refuse_write()?;
            self.control.file.set_len(len)?;
            #[cfg(feature = "swarm-hooks")]
            crate::swarm_hooks::file_len(len);
            Ok(())
        })
    }

    fn sync_data(&self) -> io::Result<()> {
        self.with_operation(|| {
            self.refuse_write()?;
            self.control.file.sync_data()?;
            #[cfg(feature = "swarm-hooks")]
            crate::swarm_hooks::backend_synced();
            Ok(())
        })
    }

    fn write(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        self.with_operation(|| {
            self.refuse_write()?;
            self.control.file.write(offset, data)?;
            #[cfg(feature = "swarm-hooks")]
            crate::swarm_hooks::backend_wrote(data.len());
            Ok(())
        })
    }

    fn close(&self) -> io::Result<()> {
        self.control.release()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    use redb::{ReadableDatabase, ReadableTable};

    use super::*;
    use crate::Store;

    /// The rows [`write`] commits, one per key.
    const WRITE_TABLE: redb::TableDefinition<u64, u64> =
        redb::TableDefinition::new("database_handle_write_fixture");

    /// A reopen may not unlock the old file while an operation that passed
    /// its live check can still write it, including the gap before the new
    /// generation acquires the file lock. Exercise the real operation wrapper
    /// with the write deliberately held in that gap.
    #[test]
    fn a_backend_release_waits_for_its_in_flight_write() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("backend.bin");
        let key = DataAtRestKey::generate(&mut hub_crypto::OsEntropy).unwrap();
        let control = Arc::new(BackendControl {
            file: EncryptedFileBackend::new(
                crate::data_dir::private_file_options()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(&path)
                    .unwrap(),
                database_cipher(&key),
            )
            .unwrap(),
            operations: RwLock::new(()),
            failed: AtomicBool::new(false),
            released: AtomicBool::new(false),
        });
        let backend = Arc::new(WatchedBackend {
            control: Arc::clone(&control),
            write_fault: Arc::new(AtomicBool::new(false)),
        });
        let (entered, entered_rx) = std::sync::mpsc::channel();
        let (resume, resume_rx) = std::sync::mpsc::channel();
        let writing = Arc::clone(&backend);
        let writer = std::thread::spawn(move || {
            writing.with_operation(|| {
                entered.send(()).unwrap();
                resume_rx.recv_timeout(Duration::from_secs(30)).unwrap();
                writing.control.file.write(0, b"old1")
            })
        });
        entered_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        // A concurrent read reports an I/O failure while this write has
        // already passed its live check. That is when get() permits a reopen.
        assert!(
            backend
                .watch::<()>(Err(io::Error::other("read failed")))
                .is_err()
        );
        assert!(control.failed());
        let (released, released_rx) = std::sync::mpsc::channel();
        let releasing = Arc::clone(&control);
        let closer = std::thread::spawn(move || {
            released.send(releasing.release()).unwrap();
        });
        let unlocked_before_write = match released_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(result) => {
                result.unwrap();
                true
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => false,
            Err(error) => panic!("the release worker disappeared: {error:?}"),
        };
        // Unblock and join both workers even on the old, unsafe ordering.
        resume.send(()).unwrap();
        writer.join().unwrap().unwrap();
        if !unlocked_before_write {
            released_rx
                .recv_timeout(Duration::from_secs(30))
                .unwrap()
                .unwrap();
        }
        closer.join().unwrap();
        assert!(
            !unlocked_before_write,
            "the old file was unlocked while an admitted write could still touch it"
        );
        assert!(backend.write(0, b"late").is_err());
        let replacement = EncryptedFileBackend::new(
            crate::data_dir::private_file_options()
                .read(true)
                .write(true)
                .open(&path)
                .unwrap(),
            database_cipher(&key),
        )
        .unwrap();
        replacement.write(0, b"new1").unwrap();
        let mut bytes = [0; 4];
        replacement.read(0, &mut bytes).unwrap();
        assert_eq!(&bytes, b"new1");
        replacement.close().unwrap();
    }

    /// One small durable write: the fixture row `key`.
    fn write(store: &Store, key: u64) -> Result<(), StoreError> {
        let write = crate::durable_write(&store.database())?;
        write.open_table(WRITE_TABLE)?.insert(key, key)?;
        write.commit()?;
        Ok(())
    }

    /// Every fixture row's key, ascending.
    fn keys(store: &Store) -> Vec<u64> {
        let database = store.database();
        let read = database.begin_read().unwrap();
        let table = read.open_table(WRITE_TABLE).unwrap();
        let mut keys = Vec::new();
        for row in table.iter().unwrap() {
            keys.push(row.unwrap().0.value());
        }
        keys
    }

    /// SW-16: a write that failed on a full disk poisons redb's database; once
    /// space returns, writes work again without a restart, and nothing written
    /// before was lost or half-written.
    #[test]
    fn writes_work_again_once_the_disk_has_space_without_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let full = Arc::new(AtomicBool::new(false));
        let store = Store::open_with_write_fault(directory.path(), Arc::clone(&full)).unwrap();
        write(&store, 1).unwrap();

        full.store(true, Ordering::Release);
        let refused = write(&store, 2).unwrap_err();
        assert_eq!(
            refused.failure_kind(),
            crate::StoreFailureKind::DiskFull,
            "{refused:?}"
        );
        // While the disk stays full, every write fails at once, the reopens
        // with it, and reads of what was written before still work.
        for key in 3..6 {
            assert!(write(&store, key).is_err());
        }

        full.store(false, Ordering::Release);
        // A reopen that failed waits its backoff (250 ms at first): bounded.
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut outcome = write(&store, 6);
        while outcome.is_err() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            outcome = write(&store, 6);
        }
        outcome.unwrap_or_else(|error| {
            panic!(
                "writes never worked again: {error:?}; last reopen error {:?}, reopens {}",
                store.database_reopen_error(),
                store.database_reopens()
            )
        });
        write(&store, 7).unwrap();
        assert_eq!(keys(&store), vec![1, 6, 7]);
        assert!(store.database_reopens() >= 1);

        // And it starts again from what it wrote.
        drop(store);
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(keys(&store), vec![1, 6, 7]);
        assert_eq!(store.database_reopens(), 0);
    }

    /// Fills the disk until a write fails, frees it, and waits (bounded) until
    /// writes work again, the database opened again in place.
    fn fail_and_reopen(store: &Store, full: &AtomicBool, key: u64) {
        full.store(true, Ordering::Release);
        assert!(write(store, key).is_err());
        full.store(false, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(10);
        while let Err(error) = write(store, key) {
            assert!(
                Instant::now() < deadline,
                "writes never worked again after reopen {}: {error:?}; last reopen error {:?}",
                store.database_reopens(),
                store.database_reopen_error()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Review MEDIUM-3: the reopen -- redb's repair and the schema check --
    /// never runs on a caller's thread, which may be an async runtime's
    /// worker.
    #[test]
    fn the_reopen_never_runs_on_a_callers_thread() {
        let directory = tempfile::tempdir().unwrap();
        let full = Arc::new(AtomicBool::new(false));
        let store = Store::open_with_write_fault(directory.path(), Arc::clone(&full)).unwrap();
        write(&store, 1).unwrap();
        fail_and_reopen(&store, &full, 2);
        let reopened_on = store.database_handle().reopened_on();
        assert!(!reopened_on.is_empty());
        assert!(
            !reopened_on.contains(&std::thread::current().id()),
            "a caller ran the reopen"
        );
    }

    /// Review LOW-4: a poisoned generation goes once nothing uses it, and
    /// reopens go on for as long as the disk keeps failing and recovering.
    #[test]
    fn poisoned_generations_go_once_unused_however_many_reopens_follow() {
        let directory = tempfile::tempdir().unwrap();
        let full = Arc::new(AtomicBool::new(false));
        let store = Store::open_with_write_fault(directory.path(), Arc::clone(&full)).unwrap();
        for round in 0..10 {
            fail_and_reopen(&store, &full, round);
            store.database_handle().join_reopen();
            assert_eq!(
                store.database_handle().live_generations(),
                1,
                "after reopen {round}"
            );
        }
        assert_eq!(store.database_reopens(), 10);
        assert_eq!(keys(&store), (0..10).collect::<Vec<_>>());
    }

    /// The cache-cap fixture: `rows` values of [`CACHE_VALUE_BYTES`].
    #[cfg(feature = "swarm-hooks")]
    const CACHE_TABLE: redb::TableDefinition<u64, &[u8]> =
        redb::TableDefinition::new("cache_cap_fixture");
    /// Just under 64 KiB, so each leaf with its key fits one 64 KiB page.
    #[cfg(feature = "swarm-hooks")]
    const CACHE_VALUE_BYTES: usize = 60 * 1024;

    /// What one read of every fixture row left in the page cache.
    #[cfg(feature = "swarm-hooks")]
    struct CacheRead {
        used_bytes: u64,
        /// Pages the read evicted.
        evictions: u64,
    }

    /// Reads every one of the fixture's `rows` through the store's current
    /// generation; the page cache as redb counts it then.
    #[cfg(feature = "swarm-hooks")]
    fn read_all(store: &Store, rows: u64) -> CacheRead {
        let before = crate::swarm_hooks::cache_stats(store).evictions;
        let database = store.database();
        let read = database.begin_read().unwrap();
        let mut seen = 0;
        for row in read.open_table(CACHE_TABLE).unwrap().iter().unwrap() {
            let (_, value) = row.unwrap();
            assert_eq!(value.value().len(), CACHE_VALUE_BYTES);
            seen += 1;
        }
        assert_eq!(seen, rows);
        let after = crate::swarm_hooks::cache_stats(store);
        CacheRead {
            used_bytes: after.used_bytes,
            evictions: after.evictions - before,
        }
    }

    /// redb's 1 GiB default cache never applies to the main database: reading
    /// twice the platform's cap through the store, the first generation and a
    /// reopened one, keeps redb's own count of the cache at or under the cap
    /// and evicts pages to stay there.
    #[cfg(feature = "swarm-hooks")]
    #[test]
    fn every_generation_keeps_its_cache_under_the_platform_cap() {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        assert_eq!(MAIN_CACHE_BYTES, 64 * 1024 * 1024);
        #[cfg(any(target_os = "android", target_os = "ios"))]
        assert_eq!(MAIN_CACHE_BYTES, 32 * 1024 * 1024);
        let cap = u64::try_from(MAIN_CACHE_BYTES).unwrap();
        let rows = 2 * cap / u64::try_from(CACHE_VALUE_BYTES).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let full = Arc::new(AtomicBool::new(false));
        let store = Store::open_with_write_fault(directory.path(), Arc::clone(&full)).unwrap();
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write.open_table(CACHE_TABLE).unwrap();
            for key in 0..rows {
                let value = vec![key as u8; CACHE_VALUE_BYTES];
                table.insert(key, value.as_slice()).unwrap();
            }
        }
        write.commit().unwrap();
        let first = read_all(&store, rows);
        assert!(
            first.used_bytes <= cap,
            "the first generation's cache holds {} bytes",
            first.used_bytes
        );
        assert!(first.evictions > 0, "reading twice the cap evicts pages");
        // A poisoned database may need a full repair. Join the real
        // background reopen before checking writes, so decrypting twice
        // the cache budget does not consume a small-write retry deadline.
        full.store(true, Ordering::Release);
        let error = write(&store, 2).unwrap_err();
        assert_eq!(error.failure_kind(), crate::StoreFailureKind::DiskFull);
        full.store(false, Ordering::Release);
        drop(store.database());
        store.database_handle().join_reopen();
        assert_eq!(
            store.database_reopens(),
            1,
            "{:?}",
            store.database_reopen_error()
        );
        write(&store, 2).unwrap();
        assert!(store.database_handle().get().generation() >= 1);
        let reopened = read_all(&store, rows);
        assert!(
            reopened.used_bytes <= cap,
            "a reopened generation's cache holds {} bytes",
            reopened.used_bytes
        );
        assert!(reopened.evictions > 0, "reading twice the cap evicts pages");
    }

    /// A store whose disk never fills never opens its database again.
    #[test]
    fn a_healthy_store_keeps_its_first_generation() {
        let directory = tempfile::tempdir().unwrap();
        let full = Arc::new(AtomicBool::new(false));
        let store = Store::open_with_write_fault(directory.path(), full).unwrap();
        for key in 0..20 {
            write(&store, key).unwrap();
        }
        assert_eq!(store.database_reopens(), 0);
        assert_eq!(keys(&store).len(), 20);
    }
}
