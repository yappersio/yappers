//! Refuse clean unsupported images without a writable redb open or allocator rewrite.

use super::*;

/// An unopened message image must not be touched when its independent ledger is gone.
/// Clean images can prove their application format without any physical writes.
pub(super) fn validate_paths(message: &Path, ledger: &Path, config: &StoreConfig) -> Result<()> {
    let message_length = length(message)?;
    let ledger_length = length(ledger)?;
    if message_length.is_some_and(|length| length > 0)
        && ledger_length.is_none_or(|length| length == 0)
    {
        return Err(StoreError::LedgerMissing);
    }
    for (path, length, definitions) in [
        (ledger, ledger_length, schema::LEDGER_TABLES),
        (message, message_length, schema::MESSAGE_TABLES),
    ] {
        if length.is_none_or(|length| length == 0) {
            continue;
        }
        let mut builder = Database::builder();
        builder.set_cache_size(config.cache_bytes);
        match builder.open_read_only(path) {
            Ok(database) => {
                // A newly created redb image can have headers and allocator state
                // but no application tables if initialization was interrupted.
                if database.begin_read()?.list_tables()?.next().is_some() {
                    validate_existing(&database, config, definitions)?;
                }
            }
            // A real crash can leave no usable quick-repair allocator snapshot.
            // The ordinary writable open repairs redb, then validates the current
            // application marker before initialization or any mailbox mutation.
            Err(redb::DatabaseError::RepairAborted) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn length(path: &Path) -> Result<Option<u64>> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata.len())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}
