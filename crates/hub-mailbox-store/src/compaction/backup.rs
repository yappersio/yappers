//! Exclusive stopped file copies and conservative physical headroom checks.

use crate::{
    Result, StoreConfig, StoreError, backend::FileBackend, capacity::BackendState, schema,
};
use redb::{Database, ReadOnlyDatabase};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) struct Destination {
    pub(super) message: PathBuf,
    pub(super) ledger: PathBuf,
    directory: PathBuf,
}

impl Destination {
    pub(super) fn prepare(directory: &Path, message: &Path, ledger: &Path) -> Result<Self> {
        if directory == message || directory == ledger {
            return Err(StoreError::Malformed);
        }
        fs::create_dir_all(directory)?;
        let directory = fs::canonicalize(directory)?;
        if fs::read_dir(&directory)?.next().transpose()?.is_some() {
            return Err(StoreError::Conflict);
        }
        let destination = Self {
            message: directory.join("messages.redb"),
            ledger: directory.join("ledger.redb"),
            directory,
        };
        for original in [message, ledger] {
            let original = fs::canonicalize(original)?;
            if original == destination.message || original == destination.ledger {
                return Err(StoreError::Malformed);
            }
        }
        Ok(destination)
    }
}

pub(super) fn headroom(
    config: &StoreConfig,
    message: &Path,
    ledger: &Path,
    destination: &Destination,
) -> Result<()> {
    let source = fs::metadata(message)?
        .len()
        .checked_add(fs::metadata(ledger)?.len())
        .ok_or(StoreError::Full)?;
    let required = source
        .checked_mul(2)
        .and_then(|bytes| bytes.checked_add(config.inbox_reserve_bytes))
        .ok_or(StoreError::Full)?;
    let probe = config.capacity_probe.as_ref().ok_or(StoreError::Full)?;
    for path in [message, ledger, destination.directory.as_path()] {
        if probe(path)? < required {
            return Err(StoreError::Full);
        }
    }
    Ok(())
}

pub(super) struct LockedImages {
    message: File,
    ledger: File,
}

impl LockedImages {
    pub(super) fn open(message: &Path, ledger: &Path) -> Result<Self> {
        Ok(Self {
            message: open_existing(message)?,
            ledger: open_existing(ledger)?,
        })
    }

    pub(super) fn lengths(&self) -> Result<(u64, u64)> {
        Ok((
            self.message.metadata()?.len(),
            self.ledger.metadata()?.len(),
        ))
    }

    pub(super) fn copy_to(&self, destination: &Destination) -> Result<()> {
        copy_file(&self.message, &destination.message)?;
        copy_file(&self.ledger, &destination.ledger)?;
        #[cfg(unix)]
        for directory in destination.directory.ancestors() {
            File::open(directory)?.sync_all()?;
        }
        Ok(())
    }

    pub(super) fn into_databases(
        self,
        message: &Path,
        ledger: &Path,
        config: &StoreConfig,
    ) -> Result<DatabaseImages> {
        let (message_backend, message_disk) =
            FileBackend::from_locked_file(self.message, message, config.capacity_probe.clone());
        let (ledger_backend, ledger_disk) =
            FileBackend::from_locked_file(self.ledger, ledger, config.capacity_probe.clone());
        // Original and backup pairs remain locked together; all four caches share the configured cap.
        let mut builder = Database::builder();
        builder.set_cache_size(config.cache_bytes / 4);
        let message = builder.create_with_backend(message_backend)?;
        let mut builder = Database::builder();
        builder.set_cache_size(config.cache_bytes / 4);
        let ledger = builder.create_with_backend(ledger_backend)?;
        Ok(DatabaseImages {
            message,
            ledger,
            message_disk,
            ledger_disk,
        })
    }
}

pub(super) struct DatabaseImages {
    pub(super) message: Database,
    pub(super) ledger: Database,
    pub(super) message_disk: Arc<BackendState>,
    pub(super) ledger_disk: Arc<BackendState>,
}

pub(super) struct ReadOnlyImages {
    pub(super) message: ReadOnlyDatabase,
    pub(super) ledger: ReadOnlyDatabase,
}

impl ReadOnlyImages {
    pub(super) fn open(message: &Path, ledger: &Path, config: &StoreConfig) -> Result<Self> {
        if fs::metadata(message)?.len() == 0 || fs::metadata(ledger)?.len() == 0 {
            return Err(StoreError::Integrity);
        }
        let mut builder = Database::builder();
        builder.set_cache_size(config.cache_bytes / 4);
        let message = builder.open_read_only(message)?;
        let ledger = builder.open_read_only(ledger)?;
        Ok(Self { message, ledger })
    }

    pub(super) fn validate(&self, config: &StoreConfig) -> Result<()> {
        crate::db::validate_image(&self.message, config, schema::MESSAGE_TABLES)?;
        crate::db::validate_image(&self.ledger, config, schema::LEDGER_TABLES)
    }
}

impl DatabaseImages {
    pub(super) fn validate(&self, config: &StoreConfig) -> Result<()> {
        crate::db::validate_image(&self.message, config, schema::MESSAGE_TABLES)?;
        crate::db::validate_image(&self.ledger, config, schema::LEDGER_TABLES)
    }
}

fn open_existing(path: &Path) -> Result<File> {
    let file = OpenOptions::new().read(true).write(true).open(path)?;
    file.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => {
            io::Error::new(io::ErrorKind::WouldBlock, "mailbox image is already open")
        }
        TryLockError::Error(error) => error,
    })?;
    if file.metadata()?.len() == 0 {
        return Err(StoreError::Integrity);
    }
    Ok(file)
}

fn copy_file(mut source: &File, destination: &Path) -> Result<()> {
    source.sync_all()?;
    let expected = source.metadata()?.len();
    let mut target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    source.seek(SeekFrom::Start(0))?;
    if io::copy(&mut source, &mut target)? != expected {
        return Err(StoreError::Integrity);
    }
    target.sync_all()?;
    if target.metadata()?.len() != expected || source.metadata()?.len() != expected {
        return Err(StoreError::Integrity);
    }
    Ok(())
}
