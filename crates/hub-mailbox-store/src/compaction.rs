//! Stopped compaction keeps the same current image and verifies every row byte.
//! I15/I30: unknown extensions and signed ciphertexts survive without rewriting.

mod backup;
mod pressure;
mod reconcile;

/// Test oracle: the full stopped-image semantic check on a live store.
#[cfg(test)]
pub(crate) fn verify_live(store: &crate::Store) -> crate::Result<()> {
    reconcile::verify(&store.db, &store.ledger, &store.config)
}
pub use pressure::CompactionPressure;

use redb::{ReadableDatabase, ReadableTable, TableHandle};
use std::path::{Path, PathBuf};

use crate::{Result, Store, StoreError, schema, tables};

/// Measured file sizes and byte-preserving verification for stopped compaction.
pub struct CompactionReport {
    /// Message database file size before compaction, in bytes.
    pub message_before: u64,
    /// Message database file size after compaction, in bytes.
    pub message_after: u64,
    /// Independent admission ledger file size before compaction, in bytes.
    pub ledger_before: u64,
    /// Independent admission ledger file size after compaction, in bytes.
    pub ledger_after: u64,
    /// BLAKE3 over exact named-table keys and values, equal before and after.
    /// Both images also passed bounded semantic checks of custody and control.
    pub verified_digest: [u8; 32],
    /// Fsynced and current-format-verified message image copied before compaction.
    pub backup_message: PathBuf,
    /// Fsynced and current-format-verified admission ledger copied with the message image.
    pub backup_ledger: PathBuf,
}

impl Store {
    /// Consumes the stopped store, verifies a fresh backup, and compacts the originals in place.
    ///
    /// Ownership prevents active callers from retaining the handle. No file is
    /// moved aside. `backup_dir` must be empty and must not contain either original.
    /// Active database handles close before copying; exclusive file locks span
    /// the copy and transfer directly to the maintenance database handles.
    /// The free-space probe must cover two source-sized allowances (backup and
    /// temporary compaction work) plus the inbox margin on every affected path.
    /// Failure leaves original paths and any partial backup files intact.
    pub fn compact_stopped(mut self, backup_dir: impl AsRef<Path>) -> Result<CompactionReport> {
        self.writer.get_mut().map_err(|_| StoreError::Poisoned)?;
        crate::db::validate_image(&self.db, &self.config, schema::MESSAGE_TABLES)?;
        crate::db::validate_image(&self.ledger, &self.config, schema::LEDGER_TABLES)?;
        reconcile::verify(&self.db, &self.ledger, &self.config)?;
        let digest = combined_digest(&self.db, &self.ledger)?;
        #[cfg(test)]
        let hook = self.test_hook.clone();
        #[cfg(test)]
        let disk_hooks = (
            self.message_disk.fault_hook()?,
            self.ledger_disk.fault_hook()?,
        );
        let destination = backup::Destination::prepare(
            backup_dir.as_ref(),
            &self.message_path,
            &self.ledger_path,
        )?;
        backup::headroom(
            &self.config,
            &self.message_path,
            &self.ledger_path,
            &destination,
        )?;
        let Self {
            db,
            ledger,
            config,
            message_path,
            ledger_path,
            ..
        } = self;
        drop(db);
        drop(ledger);
        let originals = backup::LockedImages::open(&message_path, &ledger_path)?;
        // Closing redb can change physical length; recheck the actual stopped files.
        backup::headroom(&config, &message_path, &ledger_path, &destination)?;
        let (message_before, ledger_before) = originals.lengths()?;
        originals.copy_to(&destination)?;
        let saved =
            backup::ReadOnlyImages::open(&destination.message, &destination.ledger, &config)?;
        saved.validate(&config)?;
        reconcile::verify(&saved.message, &saved.ledger, &config)?;
        if combined_digest(&saved.message, &saved.ledger)? != digest {
            return Err(StoreError::Integrity);
        }
        let mut current = originals.into_databases(&message_path, &ledger_path, &config)?;
        current.validate(&config)?;
        // Reject an intervening writer in the close/reacquire window, even if its
        // files remain perfectly valid. No stale snapshot is ever activated.
        if combined_digest(&current.message, &current.ledger)? != digest {
            return Err(StoreError::Integrity);
        }
        #[cfg(test)]
        {
            current.message_disk.set_fault_hook(disk_hooks.0)?;
            current.ledger_disk.set_fault_hook(disk_hooks.1)?;
        }
        #[cfg(test)]
        if let Some(hook) = &hook {
            hook(crate::test_hooks::CommitPoint::BeforeCompaction)?;
        }
        let _message_guard = current.message_disk.protect(config.inbox_reserve_bytes);
        let _ledger_guard = current.ledger_disk.protect(config.inbox_reserve_bytes);
        current.message.compact()?;
        current.ledger.compact()?;
        #[cfg(test)]
        if let Some(hook) = &hook {
            hook(crate::test_hooks::CommitPoint::AfterCompaction)?;
        }
        current.validate(&config)?;
        reconcile::verify(&current.message, &current.ledger, &config)?;
        if combined_digest(&current.message, &current.ledger)? != digest
            || combined_digest(&saved.message, &saved.ledger)? != digest
        {
            return Err(StoreError::Integrity);
        }
        Ok(CompactionReport {
            message_before,
            message_after: std::fs::metadata(&message_path)?.len(),
            ledger_before,
            ledger_after: std::fs::metadata(&ledger_path)?.len(),
            verified_digest: digest,
            backup_message: destination.message,
            backup_ledger: destination.ledger,
        })
    }
}

fn combined_digest<D: ReadableDatabase>(message: &D, ledger: &D) -> Result<[u8; 32]> {
    let mut digest = blake3::Hasher::new();
    digest.update(b"mailbox stopped current rows");
    for (label, database) in [
        (b"message".as_slice(), message),
        (b"ledger".as_slice(), ledger),
    ] {
        field(&mut digest, label)?;
        let read = database.begin_read()?;
        let mut names = read
            .list_tables()?
            .map(|table| table.name().to_owned())
            .collect::<Vec<_>>();
        names.sort();
        digest.update(
            &u64::try_from(names.len())
                .map_err(|_| StoreError::Integrity)?
                .to_be_bytes(),
        );
        for name in names {
            field(&mut digest, name.as_bytes())?;
            let table = read.open_table(redb::TableDefinition::<&[u8], &[u8]>::new(&name))?;
            for row in table.iter()? {
                let (key, value) = row?;
                tables::validate_disk_row(key.value(), value.value())?;
                digest.update(&[1]);
                field(&mut digest, key.value())?;
                field(&mut digest, value.value())?;
            }
            digest.update(&[0]);
        }
    }
    Ok(*digest.finalize().as_bytes())
}

#[cfg(test)]
mod tests;

fn field(digest: &mut blake3::Hasher, bytes: &[u8]) -> Result<()> {
    digest.update(
        &u64::try_from(bytes.len())
            .map_err(|_| StoreError::Integrity)?
            .to_be_bytes(),
    );
    digest.update(bytes);
    Ok(())
}

#[cfg(test)]
mod reconcile_tests;
