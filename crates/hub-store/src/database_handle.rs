//! The store's redb database, opened again in place after an I/O error
//! (SW-16).
//!
//! redb poisons a database at its first I/O error: every later transaction
//! fails with `PreviousIo` until the database is closed and opened again. A
//! disk that was full for a moment would otherwise leave the running app
//! unable to write anything until it restarts. Every database here opens on
//! [`WatchedBackend`], redb's own file backend that also notes that it
//! failed; the next [`DatabaseHandle::get`] after a failure opens the file
//! again as a new generation, and every later caller gets that one.
//!
//! - **The poisoned generation stays alive** for whoever still holds a
//!   reference to it (callers borrow `&redb::Database` for as long as the
//!   store lives), but it can do nothing more: redb refuses its reads,
//!   writes and commits once it failed, and its close writes nothing.
//!   [`MAX_GENERATIONS`] bounds them; past the last one a restart is
//!   needed, as before.
//! - **The file lock**: redb's file backend holds an exclusive lock on its
//!   handle, which the new backend's handle could not take. The poisoned
//!   generation's lock is released first ([`BackendControl::release`]); the
//!   store's own instance lock (`.hub.lock`) still keeps other processes out.
//! - **What it loses**: the new generation reads the file as the last
//!   durable commit left it. redb's `Durability::None` commits only move the
//!   failed generation's in-memory header, so every one since that commit is
//!   gone, as after a crash -- but the process runs on. [`DatabaseHandle::get`]
//!   names the generation it hands out, and the store forgets what it keeps
//!   in memory of such commits before anyone uses a new one
//!   (`Store::database`, review HIGH-1).
//! - **What it costs**: as at a restart, redb repairs the file when the
//!   failed commit left it marked unclean. While the disk is still full the
//!   reopen fails as well; it is tried again after a backoff
//!   ([`FIRST_RETRY`] doubling to [`LAST_RETRY`]), and callers meanwhile get
//!   the poisoned generation's error at once (an `Io` failure kind).
//! - **Never blocking**: one caller reopens at a time; one that finds a
//!   reopen in progress gets the current generation instead of waiting.

use std::{
    fmt,
    fs::OpenOptions,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use redb::{StorageBackend, backends::FileBackend};

use crate::{StoreError, StoreResult, schema_init};

/// The most generations one store opens: the first and up to seven reopens.
const MAX_GENERATIONS: usize = 8;
/// The first wait before another reopen when one failed.
const FIRST_RETRY: Duration = Duration::from_millis(250);
/// The longest wait between reopens that keep failing.
const LAST_RETRY: Duration = Duration::from_secs(15);

pub(crate) struct DatabaseHandle {
    path: PathBuf,
    generations: [OnceLock<Generation>; MAX_GENERATIONS],
    current: AtomicUsize,
    retry: Mutex<Retry>,
    reopens: AtomicU64,
    /// Test support: the switch that makes every write of every generation
    /// fail as on a full disk.
    #[cfg(any(test, feature = "test-support"))]
    write_fault: Arc<AtomicBool>,
}

struct Generation {
    database: redb::Database,
    control: Arc<BackendControl>,
}

#[derive(Default)]
struct Retry {
    not_before: Option<Instant>,
    delay: Option<Duration>,
    last_error: Option<String>,
}

impl DatabaseHandle {
    pub(crate) fn open(path: PathBuf) -> StoreResult<Self> {
        Self::open_inner(
            path,
            #[cfg(any(test, feature = "test-support"))]
            Arc::new(AtomicBool::new(false)),
        )
    }

    /// Test-only: [`Self::open`], every write failing while `write_fault` is
    /// on.
    #[cfg(test)]
    pub(crate) fn open_with_write_fault(
        path: PathBuf,
        write_fault: Arc<AtomicBool>,
    ) -> StoreResult<Self> {
        Self::open_inner(path, write_fault)
    }

    fn open_inner(
        path: PathBuf,
        #[cfg(any(test, feature = "test-support"))] write_fault: Arc<AtomicBool>,
    ) -> StoreResult<Self> {
        let first = open_generation(
            &path,
            #[cfg(any(test, feature = "test-support"))]
            Arc::clone(&write_fault),
        )?;
        let handle = Self {
            path,
            generations: Default::default(),
            current: AtomicUsize::new(0),
            retry: Mutex::new(Retry::default()),
            reopens: AtomicU64::new(0),
            #[cfg(any(test, feature = "test-support"))]
            write_fault,
        };
        let _ = handle.generations[0].set(first);
        Ok(handle)
    }

    /// The database to use now, and its generation (0 for the first): the
    /// current generation, or a new one when the current one failed and the
    /// file opens again.
    pub(crate) fn get(&self) -> (u64, &redb::Database) {
        let mut index = self.current.load(Ordering::Acquire);
        if self.generation(index).control.failed()
            && let Some(reopened) = self.reopen(index)
        {
            index = reopened;
        }
        (index as u64, &self.generation(index).database)
    }

    /// How many times the database was opened again after an I/O error.
    pub(crate) fn reopens(&self) -> u64 {
        self.reopens.load(Ordering::Acquire)
    }

    /// Test support: every write of every generation fails as on a full disk
    /// while `full`.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_write_fault(&self, full: bool) {
        self.write_fault.store(full, Ordering::Release);
    }

    /// Why the last reopen failed, while none succeeded since.
    pub(crate) fn last_reopen_error(&self) -> Option<String> {
        self.retry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last_error
            .clone()
    }

    fn generation(&self, index: usize) -> &Generation {
        self.generations[index]
            .get()
            .unwrap_or_else(|| unreachable!("generation {index} is published before it is current"))
    }

    fn reopen(&self, failed: usize) -> Option<usize> {
        let Ok(mut retry) = self.retry.try_lock() else {
            // Another caller is reopening: this one uses what is current.
            return None;
        };
        let current = self.current.load(Ordering::Acquire);
        if current != failed {
            return Some(current);
        }
        let next = failed + 1;
        let now = Instant::now();
        if next >= MAX_GENERATIONS || retry.not_before.is_some_and(|at| now < at) {
            return None;
        }
        // The failed generation is poisoned (redb answers everything with
        // `PreviousIo` from its first error on), so it never touches the
        // file again: its lock can go to the new handle. Should the unlock
        // fail, the new backend cannot lock the file and the open fails,
        // to be tried again.
        let _ = self.generation(failed).control.release();
        match open_generation(
            &self.path,
            #[cfg(any(test, feature = "test-support"))]
            Arc::clone(&self.write_fault),
        ) {
            Ok(generation) => {
                let _ = self.generations[next].set(generation);
                self.current.store(next, Ordering::Release);
                self.reopens.fetch_add(1, Ordering::AcqRel);
                *retry = Retry::default();
                Some(next)
            }
            Err(error) => {
                retry.last_error = Some(format!("{error:?}"));
                let delay = retry
                    .delay
                    .map_or(FIRST_RETRY, |delay| (delay * 2).min(LAST_RETRY));
                retry.delay = Some(delay);
                retry.not_before = Some(now + delay);
                None
            }
        }
    }
}

fn open_generation(
    path: &Path,
    #[cfg(any(test, feature = "test-support"))] write_fault: Arc<AtomicBool>,
) -> StoreResult<Generation> {
    let open_error = |source: redb::DatabaseError| StoreError::DatabaseOpen {
        path: path.to_path_buf(),
        source,
    };
    // As `redb::Database::create` opens it.
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|error| open_error(error.into()))?;
    let control = Arc::new(BackendControl {
        file: FileBackend::new(file).map_err(open_error)?,
        operations: RwLock::new(()),
        failed: AtomicBool::new(false),
        released: AtomicBool::new(false),
    });
    let backend = WatchedBackend {
        control: Arc::clone(&control),
        #[cfg(any(test, feature = "test-support"))]
        write_fault,
    };
    let database = redb::Builder::new()
        .create_with_backend(backend)
        .map_err(open_error)?;
    schema_init::initialize(&database)?;
    Ok(Generation { database, control })
}

/// A generation's file backend, shared between redb (through
/// [`WatchedBackend`]) and the handle, which may let its lock go.
pub(crate) struct BackendControl {
    file: FileBackend,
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

/// redb's file backend, noting its first error (when redb poisons the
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
        self.with_operation(|| self.control.file.len())
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        self.with_operation(|| self.control.file.read(offset, out))
    }

    fn set_len(&self, len: u64) -> io::Result<()> {
        self.with_operation(|| {
            self.refuse_write()
                .and_then(|()| self.control.file.set_len(len))
        })
    }

    fn sync_data(&self) -> io::Result<()> {
        self.with_operation(|| {
            self.refuse_write()
                .and_then(|()| self.control.file.sync_data())
        })
    }

    fn write(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        self.with_operation(|| {
            self.refuse_write()
                .and_then(|()| self.control.file.write(offset, data))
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

    use hub_core::ids::AccountId;

    use super::*;
    use crate::{
        LocalDiagnosticDirection, LocalDiagnosticObservation, LocalDiagnosticOutcome,
        LocalDiagnosticProtocol, LocalDiagnosticStoreError, Store,
    };

    const ACCOUNT: AccountId = AccountId::from_bytes([7; 32]);

    /// A reopen may not unlock the old file while an operation that passed
    /// its live check can still write it, including the gap before the new
    /// generation acquires the file lock. Exercise the real operation wrapper
    /// with the write deliberately held in that gap.
    #[test]
    fn a_backend_release_waits_for_its_in_flight_write() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("backend.bin");
        let control = Arc::new(BackendControl {
            file: FileBackend::new(
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(&path)
                    .unwrap(),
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
        let replacement = FileBackend::new(
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .unwrap(),
        )
        .unwrap();
        replacement.write(0, b"new1").unwrap();
        let mut bytes = [0; 4];
        replacement.read(0, &mut bytes).unwrap();
        assert_eq!(&bytes, b"new1");
        replacement.close().unwrap();
    }

    /// One small committed write: a local diagnostic record stamped `key`.
    fn write(store: &Store, key: u64) -> Result<(), StoreError> {
        let observation = LocalDiagnosticObservation {
            direction: LocalDiagnosticDirection::Outbound,
            protocol: LocalDiagnosticProtocol::Mailbox,
            outcome: LocalDiagnosticOutcome::Completed,
            room_sync_failure: None,
            byte_count: key,
            provider_detail: None,
            stream_detail: None,
        };
        match store.local_diagnostics().append(ACCOUNT, key, observation) {
            Ok(_) => Ok(()),
            Err(LocalDiagnosticStoreError::Store(error)) => Err(error),
            Err(other) => panic!("not a store error: {other:?}"),
        }
    }

    fn keys(store: &Store) -> Vec<u64> {
        let mut keys: Vec<u64> = store
            .local_diagnostics()
            .recent(ACCOUNT, 50)
            .unwrap()
            .into_iter()
            .map(|record| record.occurred_at_ms)
            .collect();
        keys.sort_unstable();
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
            crate::StoreFailureKind::Io,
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
