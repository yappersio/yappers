use std::{
    cell::{Cell, RefCell},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use redb::{ReadableDatabase, ReadableTable};

use super::*;

const ROWS: redb::TableDefinition<u64, &[u8]> = redb::TableDefinition::new("compaction_fixture");
const NOW: u64 = 20 * AFTER_FAILURE;
/// The unused space the small fixture's policy tests ask for: its file is far below
/// [`MIN_FREE_BYTES`].
const TEST_MIN_FREE: u64 = 1024 * 1024;
/// Rows of the large fixture: 64 MiB of 8 KiB values, so removing 31 rows in 32 leaves
/// more than [`MIN_FREE_BYTES`] unused.
const LARGE_ROWS: u64 = 8_192;

fn fixture() -> (tempfile::TempDir, redb::Database) {
    fixture_with(512)
}

fn fixture_with(count: u64) -> (tempfile::TempDir, redb::Database) {
    let directory = tempfile::tempdir().unwrap();
    drop(crate::Store::open(Some(directory.path())).unwrap());
    let database = crate::open_database_file(directory.path().join("hub.redb"), false).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut rows = write.open_table(ROWS).unwrap();
        for key in 0..count {
            rows.insert(key, vec![key as u8; 8192].as_slice()).unwrap();
        }
    }
    write.commit().unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut rows = write.open_table(ROWS).unwrap();
        // Keep scattered live pages, including the tail, so relocation is needed.
        for key in 0..count {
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

/// What the policy measures of `database`, `bytes` long: its unused bytes.
fn free(database: &redb::Database, bytes: u64) -> u64 {
    free_bytes(bytes, &database.begin_write().unwrap().stats().unwrap())
}

/// A large file whose pages are almost all live: past the length gate, under the unused share.
fn large_live_fixture() -> (tempfile::TempDir, redb::Database) {
    let directory = tempfile::tempdir().unwrap();
    drop(crate::Store::open(Some(directory.path())).unwrap());
    let database = crate::open_database_file(directory.path().join("hub.redb"), false).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut rows = write.open_table(ROWS).unwrap();
        for key in 0..LARGE_ROWS {
            rows.insert(key, vec![key as u8; 8192].as_slice()).unwrap();
        }
    }
    write.commit().unwrap();
    (directory, database)
}

/// The large fixture, closed, with more unused space than the startup threshold asks.
fn large_fixture() -> (tempfile::TempDir, Vec<(u64, Vec<u8>)>) {
    let (directory, database) = fixture_with(LARGE_ROWS);
    let bytes = size(&directory);
    let unused = free(&database, bytes);
    assert!(
        worth_compacting(bytes, unused, MIN_FREE_BYTES),
        "the large fixture must pass the startup threshold: {unused} of {bytes} unused"
    );
    let before = rows(&database);
    drop(database);
    (directory, before)
}

#[test]
fn the_threshold_is_sixty_percent_and_fifty_mib_of_unused_space() {
    const MIB: u64 = 1024 * 1024;
    const MB: u64 = 1_000_000;
    assert_eq!(MIN_FREE_BYTES, 50 * MIB);
    assert_eq!(MIN_FREE_PERCENT, 60);
    // At both bounds.
    assert!(worth_compacting(80 * MIB, 50 * MIB, MIN_FREE_BYTES));
    assert!(worth_compacting(1_000 * MIB, 600 * MIB, MIN_FREE_BYTES));
    // Under the share, however many bytes.
    assert!(!worth_compacting(
        1_000 * MIB,
        600 * MIB - 1,
        MIN_FREE_BYTES
    ));
    assert!(!worth_compacting(84 * MIB, 50 * MIB, MIN_FREE_BYTES));
    // redb's doubling slack alone: a compacted file that grew once is half unused.
    assert!(!worth_compacting(200 * MIB, 100 * MIB, MIN_FREE_BYTES));
    assert!(!worth_compacting(2_000 * MIB, 1_000 * MIB, MIN_FREE_BYTES));
    // The measured store: a 176 MB file holding 44 MB.
    assert!(worth_compacting(176 * MB, 132 * MB, MIN_FREE_BYTES));
    // Under the bytes, however large the share.
    assert!(!worth_compacting(60 * MIB, 50 * MIB - 1, MIN_FREE_BYTES));
    assert!(!worth_compacting(0, 0, MIN_FREE_BYTES));
    // No overflow at the largest sizes.
    assert!(worth_compacting(u64::MAX, u64::MAX, MIN_FREE_BYTES));
}

/// M5: the weekly unused-space walk runs on the start path, which owns the file before the
/// application's writers exist, and the deferred audit pass never takes the writer for it.
#[test]
fn the_weekly_walk_runs_at_start_not_on_the_deferred_audit_pass() {
    let (directory, database) = large_live_fixture();
    assert!(size(&directory) >= MIN_FREE_BYTES);
    drop(database);

    let store = crate::Store::open(Some(directory.path())).unwrap();
    let at_open = get(&store.database(), ATTEMPT);
    assert!(at_open.is_some(), "the start path records the weekly check");
    store.run_deferred_audits();
    assert_eq!(
        get(&store.database(), ATTEMPT),
        at_open,
        "the deferred pass never walks the tables for the check"
    );
}

#[test]
fn a_store_over_the_threshold_is_requested_and_compacts_at_the_next_start() {
    let (directory, before) = large_fixture();
    let bytes = size(&directory);
    // The background check runs after the open and schedules the pass.
    let database = crate::open_database_file(directory.path().join("hub.redb"), false).unwrap();
    check(&database, NOW, bytes, MIN_FREE_BYTES).unwrap();
    assert_eq!(get(&database, REQUESTED), Some(1));
    assert_eq!(get(&database, ATTEMPT), Some(NOW));
    drop(database);

    let phases = RefCell::new(Vec::new());
    let store = crate::Store::open_with_compaction(
        Some(directory.path()),
        Some(&|phase| phases.borrow_mut().push(phase)),
    )
    .unwrap();
    assert_eq!(*phases.borrow(), [true, false]);
    assert_eq!(rows(&store.database()), before);
    assert_eq!(get(&store.database(), OUTCOME), Some(OUTCOME_COMPACTED));
    assert!(get(&store.database(), SUCCESS).is_some());
    assert!(size(&directory) < bytes);
}

#[test]
fn a_store_under_the_threshold_is_not_requested_and_does_not_compact() {
    // Nearly every page is unused, but far fewer bytes than the threshold asks.
    let (directory, database) = fixture();
    let bytes = size(&directory);
    assert!(free(&database, bytes) < MIN_FREE_BYTES);
    check(&database, NOW, bytes, MIN_FREE_BYTES).unwrap();
    assert_eq!(get(&database, REQUESTED), None);
    assert_eq!(get(&database, ATTEMPT), None);
    drop(database);
    let store = crate::Store::open_with_compaction(
        Some(directory.path()),
        Some(&|_| panic!("no compaction under the threshold")),
    )
    .unwrap();
    assert_eq!(get(&store.database(), ATTEMPT), None);
}

/// Compaction times share the meta table with the schema stamp; neither they nor a key a newer
/// build adds refuse a store, while a missing version still does.
#[test]
fn meta_keys_beside_the_stamp_are_tolerated_and_a_missing_schema_is_not() {
    let (_directory, database) = fixture();
    put(&database, ATTEMPT, NOW);
    put(&database, "unknown", 0);
    assert_eq!(
        crate::schema_init::read_version(&database).unwrap(),
        crate::Store::supported_schema_version()
    );
    let write = database.begin_write().unwrap();
    {
        let mut meta = write.open_table(META).unwrap();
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
    assert!(
        worth_compacting(bytes, free(&database, bytes), TEST_MIN_FREE),
        "fixture must exercise the unused-space gate"
    );
    let phases = RefCell::new(Vec::new());
    compact_requested(&mut database, NOW, bytes, &|phase| {
        phases.borrow_mut().push(phase)
    })
    .unwrap();
    assert_eq!(*phases.borrow(), [true, false]);
    assert_eq!(rows(&database), before);
    assert_eq!(get(&database, SUCCESS), Some(NOW));
    assert_eq!(get(&database, OUTCOME), Some(OUTCOME_COMPACTED));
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
fn a_check_within_a_day_and_clock_rollback_do_not_request() {
    let (directory, database) = fixture();
    for success in [NOW - AFTER_SUCCESS + 1, NOW + DAY] {
        put(&database, ATTEMPT, success);
        put(&database, SUCCESS, success);
        check(&database, NOW, size(&directory), TEST_MIN_FREE).unwrap();
        assert_eq!(get(&database, REQUESTED), None);
        assert_eq!(get(&database, SUCCESS), Some(success));
        assert_eq!(get(&database, ATTEMPT), Some(success));
    }
}

/// A clock that was set ahead stamped an attempt or a success more than a day past now:
/// that time is stale, and the threshold alone decides.
#[test]
fn a_time_more_than_a_day_ahead_does_not_switch_compaction_off() {
    for (attempted, succeeded) in [
        (NOW + DAY + 1, NOW + DAY + 1),
        (NOW + AFTER_FAILURE, 0),
        (NOW + AFTER_FAILURE, NOW - AFTER_SUCCESS),
    ] {
        let (directory, database) = fixture();
        put(&database, ATTEMPT, attempted);
        if succeeded > 0 {
            put(&database, SUCCESS, succeeded);
        }
        check(&database, NOW, size(&directory), TEST_MIN_FREE).unwrap();
        assert_eq!(
            get(&database, REQUESTED),
            Some(1),
            "attempted {attempted}, succeeded {succeeded}"
        );
        assert_eq!(get(&database, ATTEMPT), Some(NOW));
    }
}

#[test]
fn a_day_after_a_compaction_the_threshold_alone_decides() {
    let (directory, database) = fixture();
    let success = NOW - AFTER_SUCCESS;
    put(&database, ATTEMPT, success);
    put(&database, SUCCESS, success);
    check(&database, NOW, size(&directory), TEST_MIN_FREE).unwrap();
    assert_eq!(get(&database, REQUESTED), Some(1));
    assert_eq!(get(&database, ATTEMPT), Some(NOW));
}

#[test]
fn over_the_automatic_cap_is_recorded_as_skipped_and_deferred_for_a_week() {
    let (_directory, database) = fixture();
    // Supply the measured size to the policy; no multi-GB allocation is needed.
    check(&database, NOW, AUTO_MAX_BYTES + 1, TEST_MIN_FREE).unwrap();
    assert_eq!(get(&database, OUTCOME), Some(OUTCOME_TOO_LARGE));
    assert_eq!(get(&database, ATTEMPT), Some(NOW));
    assert_eq!(get(&database, SUCCESS), None);
    assert_eq!(get(&database, REQUESTED), None);
    check(
        &database,
        NOW + AFTER_FAILURE - 1,
        AUTO_MAX_BYTES + 1,
        TEST_MIN_FREE,
    )
    .unwrap();
    assert_eq!(get(&database, ATTEMPT), Some(NOW));
    check(
        &database,
        NOW + AFTER_FAILURE,
        AUTO_MAX_BYTES + 1,
        TEST_MIN_FREE,
    )
    .unwrap();
    assert_eq!(get(&database, ATTEMPT), Some(NOW + AFTER_FAILURE));
}

#[test]
fn compaction_write_failure_still_opens_store_with_rows_and_cooldown() {
    let (directory, before) = large_fixture();
    let database = crate::open_database_file(directory.path().join("hub.redb"), false).unwrap();
    put(&database, REQUESTED, 1);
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

/// A file over the cap is skipped by its length alone, whatever its unused share, so the
/// next start waits a week instead of walking every table again.
#[test]
fn over_the_automatic_cap_is_skipped_by_length_alone() {
    let (_directory, database) = fixture();
    // The supplied length leaves less unused than the minimum: the share never qualifies.
    check(&database, NOW, AUTO_MAX_BYTES + 1, AUTO_MAX_BYTES + 1).unwrap();
    assert_eq!(get(&database, OUTCOME), Some(OUTCOME_TOO_LARGE));
    assert_eq!(get(&database, ATTEMPT), Some(NOW));
    assert_eq!(get(&database, REQUESTED), None);
}

/// The user's request ignores the one-day wait, the unused-space threshold and the automatic
/// cap; the flag goes in the same commit that records the attempt, before the pass starts.
#[test]
fn a_requested_compaction_ignores_the_wait_the_threshold_and_the_cap() {
    let (_directory, mut database) = fixture();
    let success = NOW - 1;
    put(&database, ATTEMPT, success);
    put(&database, SUCCESS, success);
    put(&database, REQUESTED, 1);
    let phases = Cell::new(0);
    compact_requested(&mut database, NOW, AUTO_MAX_BYTES + 1, &|_| {
        phases.set(phases.get() + 1)
    })
    .unwrap();
    assert_eq!(phases.get(), 2, "the requested pass must run");
    assert_eq!(get(&database, OUTCOME), Some(OUTCOME_COMPACTED));
    assert_eq!(get(&database, REQUESTED), None);
}

/// Once the flag is gone the ordinary wait applies again: no second pass at the same time.
#[test]
fn a_request_runs_once() {
    let (directory, mut database) = fixture();
    put(&database, REQUESTED, 1);
    let path = directory.path().join("hub.redb");
    run(&mut database, &path, &|_| {}).unwrap();
    assert_eq!(get(&database, REQUESTED), None);
    run(&mut database, &path, &|_| panic!("a request runs once")).unwrap();
}

#[test]
fn request_and_status_round_trip() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let status = store.compaction_status().unwrap();
    assert!(!status.requested);
    assert!(status.file_bytes > 0);
    store.request_compaction().unwrap();
    assert!(store.compaction_status().unwrap().requested);
}

/// A check that finds too little unused space is recorded and waits a week, like a
/// failure, instead of walking every table on each start.
#[test]
fn a_check_under_the_threshold_is_recorded_and_waits_a_week() {
    let (directory, database) = fixture();
    let bytes = size(&directory);
    // Asking for the whole file unused: the fixture passes the length gate, not the share.
    check(&database, NOW, bytes, bytes).unwrap();
    assert_eq!(get(&database, OUTCOME), Some(OUTCOME_NOT_WORTH));
    assert_eq!(get(&database, ATTEMPT), Some(NOW));
    assert_eq!(get(&database, SUCCESS), None);
    assert_eq!(get(&database, REQUESTED), None);
    // Within the week even a qualifying threshold does not check again.
    check(&database, NOW + AFTER_FAILURE - 1, bytes, TEST_MIN_FREE).unwrap();
    assert_eq!(get(&database, ATTEMPT), Some(NOW));
    assert_eq!(get(&database, REQUESTED), None);
    check(&database, NOW + AFTER_FAILURE, bytes, TEST_MIN_FREE).unwrap();
    assert_eq!(get(&database, REQUESTED), Some(1));
}
