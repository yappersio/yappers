//! Safe, exclusively locked file backend with injected headroom and crash hooks.
//! Positional I/O keeps concurrent reads independent; opening never truncates.

mod positional;

#[cfg(any(test, feature = "swarm-hooks"))]
use crate::capacity::BackendEvent;
use crate::capacity::{BackendState, CapacityProbe};
use redb::StorageBackend;
use std::{
    fmt,
    fs::{File, OpenOptions, TryLockError},
    io,
    path::Path,
    sync::Arc,
};

/// One exclusive database handle; dropping it releases the operating-system lock.
pub(crate) struct FileBackend {
    file: File,
    state: Arc<BackendState>,
}

impl FileBackend {
    /// Opens without truncation and returns the independent commit-policy control.
    pub(crate) fn open(
        path: &Path,
        probe: Option<CapacityProbe>,
        create: bool,
    ) -> io::Result<(Self, Arc<BackendState>)> {
        let file = OpenOptions::new()
            .create(create)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?;
        file.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => {
                io::Error::new(io::ErrorKind::WouldBlock, "mailbox database is locked")
            }
            TryLockError::Error(error) => error,
        })?;
        if !create && file.metadata()?.len() == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "mailbox database is empty",
            ));
        }
        Ok(Self::from_locked_file(file, path, probe))
    }

    /// Transfers an already exclusively locked existing file without an unlock gap.
    /// Only stopped maintenance calls this after opening with create=false.
    pub(crate) fn from_locked_file(
        file: File,
        path: &Path,
        probe: Option<CapacityProbe>,
    ) -> (Self, Arc<BackendState>) {
        let state = Arc::new(BackendState::new(path.to_path_buf(), probe));
        (
            Self {
                file,
                state: Arc::clone(&state),
            },
            state,
        )
    }
}

impl fmt::Debug for FileBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MailboxFileBackend")
            .finish_non_exhaustive()
    }
}

impl StorageBackend for FileBackend {
    fn len(&self) -> io::Result<u64> {
        self.state.record_io(self.file.metadata().map(|m| m.len()))
    }

    fn read(&self, offset: u64, output: &mut [u8]) -> io::Result<()> {
        self.state
            .record_io(positional::read_exact(&self.file, offset, output))
    }

    fn set_len(&self, length: u64) -> io::Result<()> {
        self.state.record_io((|| {
            self.state
                .check_growth(self.file.metadata()?.len(), length)?;
            #[cfg(any(test, feature = "swarm-hooks"))]
            self.state.notify(BackendEvent::BeforeResize)?;
            self.file.set_len(length)
        })())
    }

    fn sync_data(&self) -> io::Result<()> {
        self.state.record_io((|| {
            #[cfg(any(test, feature = "swarm-hooks"))]
            self.state.notify(BackendEvent::BeforeSync)?;
            self.file.sync_data()?;
            #[cfg(any(test, feature = "swarm-hooks"))]
            self.state.notify(BackendEvent::AfterSync)?;
            Ok(())
        })())
    }

    fn write(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        self.state.record_io((|| {
            if bytes.is_empty() {
                return Ok(());
            }
            let length = u64::try_from(bytes.len()).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "file write length exceeds u64")
            })?;
            let end = offset.checked_add(length).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "file write offset overflows")
            })?;
            self.state.check_growth(self.file.metadata()?.len(), end)?;
            self.state.check_write(length)?;
            #[cfg(any(test, feature = "swarm-hooks"))]
            self.state.notify(BackendEvent::BeforeWrite)?;
            positional::write_all(&self.file, offset, bytes)
        })())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod power_loss;
