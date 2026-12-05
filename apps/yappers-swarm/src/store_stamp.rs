//! Test tool for the runtime harness: stamp an existing store as another build wrote it.
//!
//! The regression harness stops a client, runs
//! `yappers-swarm --write-store-stamp <hub.redb> --schema-version <n> [--min-reader <n>]`, and
//! starts the client again to read the startup-recovery code it shows. The store's `meta` table
//! is the same one `hub-store` opens; this tool writes only the two stamp rows.
//!
//! `hub.redb` is encrypted under its data folder's key (ADR 0067), so the tool opens it the way
//! the store does (`hub_store::open_database_file`): with the OS keystore, or, for a
//! password-sealed bot's folder (`HUB_SWARM_DATA_KEY_PASSWORD`), with that password.

use std::path::Path;

use redb::TableDefinition;

/// `hub-store`'s meta table: string key, `u64` value.
const META: TableDefinition<&str, u64> = TableDefinition::new("meta");
const SCHEMA_VERSION_KEY: &str = "schema_version";
const MIN_READER_KEY: &str = "min_reader_level";

/// The password a password-sealed bot's data folder opens with, as the bot reads it.
pub const DATA_KEY_PASSWORD_ENV: &str = "HUB_SWARM_DATA_KEY_PASSWORD";

/// Writes the stamp rows the caller names and leaves every other row untouched. `password`
/// opens a password-sealed folder's key; without it the OS keystore opens it.
pub fn write(
    path: &Path,
    version: Option<u64>,
    min_reader: Option<u64>,
    password: Option<&hub_crypto::VaultPassword>,
) -> Result<(), String> {
    if version.is_none() && min_reader.is_none() {
        return Err("name --schema-version or --min-reader".into());
    }
    if !path.is_file() {
        return Err(format!("{}: no store to stamp", path.display()));
    }
    let folder = path.parent().unwrap_or(Path::new("."));
    if let Some(password) = password {
        // Only an existing key: a stamp never seals a new one for a folder.
        if hub_store::data_key::read_data_key_record(folder).is_none() {
            return Err(format!("{}: no data key to open", folder.display()));
        }
        hub_store::data_key::unlock_or_create_with_password(folder, password)
            .map_err(|error| format!("data key: {error}"))?;
    }
    let database = hub_store::open_database_file(path, false).map_err(|error| error.to_string())?;
    let write = database.begin_write().map_err(|error| error.to_string())?;
    {
        let mut meta = write.open_table(META).map_err(|error| error.to_string())?;
        if let Some(version) = version {
            meta.insert(SCHEMA_VERSION_KEY, version)
                .map_err(|error| error.to_string())?;
        }
        if let Some(min_reader) = min_reader {
            meta.insert(MIN_READER_KEY, min_reader)
                .map_err(|error| error.to_string())?;
        }
    }
    write.commit().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use redb::ReadableDatabase;

    fn password() -> hub_crypto::VaultPassword {
        hub_crypto::VaultPassword::new("stamp-test-password".to_owned())
    }

    /// A store as a password-sealed bot leaves it: encrypted under its folder's key.
    fn sealed_store(directory: &Path) -> std::path::PathBuf {
        hub_store::data_key::unlock_or_create_with_password(directory, &password()).unwrap();
        let path = directory.join("hub.redb");
        let database = hub_store::open_database_file(&path, false).unwrap();
        let write = database.begin_write().unwrap();
        {
            let mut meta = write.open_table(META).unwrap();
            meta.insert(SCHEMA_VERSION_KEY, 138_u64).unwrap();
            meta.insert(MIN_READER_KEY, 138_u64).unwrap();
            meta.insert("other", 7_u64).unwrap();
        }
        write.commit().unwrap();
        path
    }

    #[test]
    fn stamps_an_encrypted_store_and_leaves_other_rows_alone() {
        let directory = tempfile::tempdir().unwrap();
        let path = sealed_store(directory.path());
        // Before the store was encrypted at rest the tool opened it as a plain redb file,
        // which fails on every store now with "I/O error: invalid data" (rank 35, 2026-12-05).
        assert!(redb::Database::open(&path).is_err());
        write(&path, Some(139), Some(139), Some(&password())).unwrap();
        let database = hub_store::open_database_file(&path, true).unwrap();
        let read = database.begin_read().unwrap();
        let meta = read.open_table(META).unwrap();
        assert_eq!(meta.get(SCHEMA_VERSION_KEY).unwrap().unwrap().value(), 139);
        assert_eq!(meta.get(MIN_READER_KEY).unwrap().unwrap().value(), 139);
        assert_eq!(meta.get("other").unwrap().unwrap().value(), 7);
    }

    #[test]
    fn refuses_a_run_that_names_no_stamp() {
        let directory = tempfile::tempdir().unwrap();
        let path = sealed_store(directory.path());
        assert_eq!(
            write(&path, None, None, Some(&password())),
            Err("name --schema-version or --min-reader".into())
        );
    }

    #[test]
    fn refuses_a_folder_without_a_store_or_key() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hub.redb");
        assert!(write(&path, Some(1), None, Some(&password())).is_err());
        std::fs::write(&path, b"").unwrap();
        assert!(
            write(&path, Some(1), None, Some(&password()))
                .unwrap_err()
                .contains("no data key")
        );
    }
}
