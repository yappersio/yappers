//! Safe, exclusively locked file backend with injected headroom and crash hooks.
//! The same file mutex serializes seek/read/write/resize/sync; opening never truncates.

#[cfg(test)]
use crate::capacity::BackendEvent;
use crate::capacity::{BackendState, CapacityProbe};
use redb::StorageBackend;
use std::{
    fmt,
    fs::{File, OpenOptions, TryLockError},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
};

/// One exclusive database handle; dropping it releases the operating-system lock.
pub(crate) struct FileBackend {
    file: Mutex<File>,
    state: Arc<BackendState>,
}

impl FileBackend {
    /// Opens without truncation and returns the independent commit-policy control.
    pub(crate) fn open(
        path: &Path,
        probe: Option<CapacityProbe>,
    ) -> io::Result<(Self, Arc<BackendState>)> {
        let file = OpenOptions::new()
            .create(true)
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
                file: Mutex::new(file),
                state: Arc::clone(&state),
            },
            state,
        )
    }

    fn file(&self) -> io::Result<MutexGuard<'_, File>> {
        self.file
            .lock()
            .map_err(|_| io::Error::other("mailbox backend file lock poisoned"))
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
        Ok(self.file()?.metadata()?.len())
    }

    fn read(&self, offset: u64, output: &mut [u8]) -> io::Result<()> {
        let mut file = self.file()?;
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(output)
    }

    fn set_len(&self, length: u64) -> io::Result<()> {
        let file = self.file()?;
        self.state.check_growth(file.metadata()?.len(), length)?;
        #[cfg(test)]
        self.state.notify(BackendEvent::BeforeResize)?;
        file.set_len(length)
    }

    fn sync_data(&self) -> io::Result<()> {
        let file = self.file()?;
        #[cfg(test)]
        self.state.notify(BackendEvent::BeforeSync)?;
        file.sync_data()?;
        #[cfg(test)]
        self.state.notify(BackendEvent::AfterSync)?;
        Ok(())
    }

    fn write(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let mut file = self.file()?;
        let length = u64::try_from(bytes.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "file write length exceeds u64")
        })?;
        let end = offset.checked_add(length).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "file write offset overflows")
        })?;
        self.state.check_growth(file.metadata()?.len(), end)?;
        self.state.check_write(length)?;
        #[cfg(test)]
        self.state.notify(BackendEvent::BeforeWrite)?;
        file.seek(SeekFrom::Start(offset))?;
        file.write_all(bytes)
    }
}

#[cfg(test)]
mod tests;
