//! Test-only storage faults for the bot swarm's fault schedule
//! (`apps/yappers-swarm`, audit assurance item AS-2), compiled only with the
//! `swarm-hooks` feature, which no shipped build enables.
//!
//! While the swarm turns the switch on, every write, length change and sync
//! of the database's backend ([`crate::database_handle`]) fails as on a full
//! disk (`ErrorKind::StorageFull`); reads still work. It is off until the
//! swarm says otherwise.

use std::{
    io,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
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
