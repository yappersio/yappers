use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use redb::{ReadableDatabase, ReadableTable};

use super::*;

const ROWS: redb::TableDefinition<u64, &[u8]> = redb::TableDefinition::new("compaction_fixture");
const NOW: u64 = 20 * WEEK;

fn fixture() -> (tempfile::TempDir, redb::Database) {
    let directory = tempfile::tempdir().unwrap();
    drop(crate::Store::open(Some(directory.path())).unwrap());
    let database = redb::Database::create(directory.path().join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut rows = write.open_table(ROWS).unwrap();
        for key in 0..512 {
            rows.insert(key, vec![key as u8; 8192].as_slice()).unwrap();
        }
    }
    write.commit().unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut rows = write.open_table(ROWS).unwrap();
        // Keep scattered live pages, including the tail, so relocation is needed.
        for key in 0..512 {
            if key % 32 != 31 {
                rows.remove(key).unwrap();
            }
        }
    }
    write.commit().unwrap();
    for _ in 0..2 {
        database.begin_write().unwrap().commit().unwrap();
    }
    (directory, database)
}

fn rows(database: &redb::Database) -> Vec<(u64, Vec<u8>)> {
    let read = database.begin_read().unwrap();
    read.open_table(ROWS)
        .unwrap()
        .iter()
        .unwrap()
        .map(|row| {
            let (key, value) = row.unwrap();
            (key.value(), value.value().to_vec())
        })
        .collect()
}

fn put(database: &redb::Database, key: &str, value: u64) {
    let write = database.begin_write().unwrap();
    write.open_table(META).unwrap().insert(key, value).unwrap();
    write.commit().unwrap();
}

fn get(database: &redb::Database, key: &str) -> Option<u64> {
    database
        .begin_read()
        .unwrap()
        .open_table(META)
        .unwrap()
        .get(key)
        .unwrap()
        .map(|value| value.value())
}

fn size(directory: &tempfile::TempDir) -> u64 {
    std::fs::metadata(directory.path().join("hub.redb"))
        .unwrap()
        .len()
}

#[test]
fn compaction_metadata_does_not_allow_unknown_keys_or_a_missing_schema() {
    let (_directory, database) = fixture();
    put(&database, ATTEMPT, NOW);
    assert_eq!(
        crate::schema_init::read_version(&database).unwrap(),
        crate::Store::supported_schema_version()
    );
    put(&database, "unknown", 0);
    assert!(matches!(
        crate::schema_init::read_version(&database),
        Err(crate::StoreError::MissingSchema)
    ));
    let write = database.begin_write().unwrap();
    {
        let mut meta = write.open_table(META).unwrap();
        meta.remove("unknown").unwrap();
        meta.remove(crate::schema::SCHEMA_VERSION_KEY).unwrap();
    }
    write.commit().unwrap();
    assert!(matches!(
        crate::schema_init::read_version(&database),
        Err(crate::StoreError::MissingSchema)
    ));
}

#[test]
fn allocator_free_pages_shrink_without_changing_rows_and_reopen_normally() {
    let (directory, mut database) = fixture();
    let before = rows(&database);
    let bytes = size(&directory);
    let fragmented = database
        .begin_write()
        .unwrap()
        .stats()
        .unwrap()
        .fragmented_bytes();
    assert!(
        fragmented > bytes / 4,
        "fixture must exercise the database-wide gate"
    );
    let phases = RefCell::new(Vec::new());
    attempt(&mut database, NOW, bytes, &|phase| {
        phases.borrow_mut().push(phase)
    })
    .unwrap();
    assert_eq!(*phases.borrow(), [true, false]);
    assert_eq!(rows(&database), before);
    assert_eq!(get(&database, SUCCESS), Some(NOW));
    assert_eq!(get(&database, OUTCOME), Some(1));
    assert!(size(&directory) < bytes);
    drop(database);
    let store = crate::Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        store.schema_version().unwrap(),
        crate::Store::supported_schema_version()
    );
    assert_eq!(rows(&store.database()), before);
}

#[test]
fn success_three_days_ago_and_clock_rollback_do_not_compact() {
    let (directory, mut database) = fixture();
    for success in [NOW - 3 * 24 * 60 * 60, NOW + WEEK] {
        put(&database, SUCCESS, success);
        attempt(&mut database, NOW, size(&directory), &|_| {
            panic!("no compaction")
        })
        .unwrap();
        assert_eq!(get(&database, SUCCESS), Some(success));
        assert_eq!(get(&database, ATTEMPT), None);
    }
}

#[test]
fn over_two_gb_is_recorded_as_skipped_and_deferred_for_a_week() {
    let (_directory, mut database) = fixture();
    // Supply the measured size to the policy; no multi-GB allocation is needed.
    attempt(&mut database, NOW, MAX_BYTES + 1, &|_| {
        panic!("no compaction")
    })
    .unwrap();
    assert_eq!(get(&database, OUTCOME), Some(2));
    assert_eq!(get(&database, ATTEMPT), Some(NOW));
    assert_eq!(get(&database, SUCCESS), None);
    attempt(&mut database, NOW + WEEK - 1, MAX_BYTES + 1, &|_| {
        panic!("no compaction")
    })
    .unwrap();
    assert_eq!(get(&database, ATTEMPT), Some(NOW));
    attempt(&mut database, NOW + WEEK, MAX_BYTES + 1, &|_| {
        panic!("no compaction")
    })
    .unwrap();
    assert_eq!(get(&database, ATTEMPT), Some(NOW + WEEK));
}

#[test]
fn compaction_write_failure_still_opens_store_with_rows_and_cooldown() {
    let (directory, database) = fixture();
    let before = rows(&database);
    drop(database);
    let fault = Arc::new(AtomicBool::new(false));
    let phases = RefCell::new(Vec::new());
    let progress = |active| {
        phases.borrow_mut().push(active);
        // The attempt marker is durable before this callback. Only compact's writes fail.
        fault.store(active, Ordering::Release);
        assert!(matches!(
            crate::Store::open(Some(directory.path())),
            Err(crate::StoreError::DataDirLocked(_))
        ));
    };
    let store = crate::Store::open_with_compaction_fault(
        directory.path(),
        Some(&progress),
        Arc::clone(&fault),
    )
    .unwrap();
    assert_eq!(*phases.borrow(), [true, false]);
    assert_eq!(rows(&store.database()), before);
    assert_eq!(get(&store.database(), SUCCESS), None);
    let attempted = get(&store.database(), ATTEMPT).unwrap();
    assert!(attempted > 0);
    assert_eq!(
        store.schema_version().unwrap(),
        crate::Store::supported_schema_version()
    );
    drop(store);
    let reopened = crate::Store::open_with_compaction(
        Some(directory.path()),
        Some(&|_| panic!("cooldown must survive failure")),
    )
    .unwrap();
    assert_eq!(rows(&reopened.database()), before);
    assert_eq!(get(&reopened.database(), ATTEMPT), Some(attempted));
}
