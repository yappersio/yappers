//! Test-only storage faults for the bot swarm's fault schedule
//! (`apps/yappers-swarm`, audit assurance item AS-2), compiled only with the
//! `swarm-hooks` feature, which no shipped build enables.
//!
//! The database opens on redb's own file backend behind a switch: while the
//! swarm turns it on, every write, length change and sync fails as on a
//! full disk (`ErrorKind::StorageFull`); reads still work. Off, which it is
//! until the swarm says otherwise, the backend is the file backend
//! `redb::Database::create` uses.

use std::{
    fmt,
    fs::OpenOptions,
    io,
    path::Path,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

use redb::{StorageBackend, backends::FileBackend};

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

fn refuse() -> io::Result<()> {
    if STORAGE_FULL.load(Ordering::Acquire) {
        REFUSED_WRITES.fetch_add(1, Ordering::AcqRel);
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            "swarm fault: the disk is full",
        ));
    }
    Ok(())
}

/// The file backend behind the switch.
struct FullDiskBackend(FileBackend);

impl fmt::Debug for FullDiskBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FullDiskBackend")
    }
}

impl StorageBackend for FullDiskBackend {
    fn len(&self) -> io::Result<u64> {
        self.0.len()
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        self.0.read(offset, out)
    }

    fn set_len(&self, len: u64) -> io::Result<()> {
        refuse()?;
        self.0.set_len(len)
    }

    fn sync_data(&self) -> io::Result<()> {
        refuse()?;
        self.0.sync_data()
    }

    fn write(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        refuse()?;
        self.0.write(offset, data)
    }

    fn close(&self) -> io::Result<()> {
        self.0.close()
    }
}

/// `redb::Database::create(path)`, on the file backend behind the switch.
pub(crate) fn create_database(path: &Path) -> Result<redb::Database, redb::DatabaseError> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    redb::Builder::new().create_with_backend(FullDiskBackend(FileBackend::new(file)?))
}
