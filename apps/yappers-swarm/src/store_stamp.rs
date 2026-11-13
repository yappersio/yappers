//! Test tool for the runtime harness: stamp an existing store as another build wrote it.
//!
//! The regression harness stops a client, runs
//! `yappers-swarm --write-store-stamp <hub.redb> --schema-version <n> [--min-reader <n>]`, and
//! starts the client again to read the startup-recovery code it shows. The store's `meta` table
//! is the same one `hub-store` opens; this tool writes only the two stamp rows.

use std::path::Path;

use redb::{Database, TableDefinition};

/// `hub-store`'s meta table: string key, `u64` value.
const META: TableDefinition<&str, u64> = TableDefinition::new("meta");
const SCHEMA_VERSION_KEY: &str = "schema_version";
const MIN_READER_KEY: &str = "min_reader_level";

/// Writes the stamp rows the caller names and leaves every other row untouched.
pub fn write(path: &Path, version: Option<u64>, min_reader: Option<u64>) -> Result<(), String> {
    if version.is_none() && min_reader.is_none() {
        return Err("name --schema-version or --min-reader".into());
    }
    let database = Database::open(path).map_err(|error| error.to_string())?;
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

    #[test]
    fn stamps_the_two_meta_rows_and_leaves_others_alone() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hub.redb");
        {
            let database = Database::create(&path).unwrap();
            let write = database.begin_write().unwrap();
            {
                let mut meta = write.open_table(META).unwrap();
                meta.insert(SCHEMA_VERSION_KEY, 138_u64).unwrap();
                meta.insert(MIN_READER_KEY, 138_u64).unwrap();
                meta.insert("other", 7_u64).unwrap();
            }
            write.commit().unwrap();
        }
        write(&path, Some(139), Some(139)).unwrap();
        let database = Database::open(&path).unwrap();
        let read = database.begin_read().unwrap();
        let meta = read.open_table(META).unwrap();
        assert_eq!(meta.get(SCHEMA_VERSION_KEY).unwrap().unwrap().value(), 139);
        assert_eq!(meta.get(MIN_READER_KEY).unwrap().unwrap().value(), 139);
        assert_eq!(meta.get("other").unwrap().unwrap().value(), 7);
    }

    #[test]
    fn refuses_a_run_that_names_no_stamp() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hub.redb");
        Database::create(&path).unwrap();
        assert_eq!(
            write(&path, None, None),
            Err("name --schema-version or --min-reader".into())
        );
    }
}
