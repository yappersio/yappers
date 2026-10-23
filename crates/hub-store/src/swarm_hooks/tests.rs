use super::*;
use crate::Store;

const ROWS: redb::TableDefinition<u64, &[u8]> = redb::TableDefinition::new("write_churn_fixture");

fn store() -> (tempfile::TempDir, Store) {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    (directory, store)
}

/// The counters of the site at `line` of this file, if it began a write.
fn site(churn: &WriteChurn, line: u32) -> Option<WriteCounters> {
    churn
        .sites
        .iter()
        .find(|site| site.file == file!() && site.line == line)
        .map(|site| site.counters)
}

/// One committed 4 KiB row in a transaction begun at the line it returns; only
/// the call site test writes through it.
fn write_row(store: &Store, key: u64) -> u32 {
    let (line, write) = (line!(), store.database().begin_write().unwrap());
    write
        .open_table(ROWS)
        .unwrap()
        .insert(key, [7_u8; 4096].as_slice())
        .unwrap();
    write.commit().unwrap();
    line
}

/// [`write_row`] at a call site of its own, so a test of the per-thread
/// counters never writes at the site another test reads process-wide.
fn write_thread_row(store: &Store, key: u64) -> u32 {
    let (line, write) = (line!(), store.database().begin_write().unwrap());
    write
        .open_table(ROWS)
        .unwrap()
        .insert(key, [8_u8; 4096].as_slice())
        .unwrap();
    write.commit().unwrap();
    line
}

#[test]
fn a_write_transaction_counts_at_its_call_site_with_its_bytes_and_syncs() {
    let (_directory, store) = store();
    let line = write_row(&store, 0);
    assert_eq!(write_row(&store, 1), line);
    assert_eq!(write_row(&store, 2), line);
    let counters = site(&write_churn(), line).expect("the call site was counted");
    assert_eq!(counters.transactions, 3);
    // Each commit is durable: its pages reach the file and the file is synced.
    assert!(counters.backend_writes >= 3, "{counters:?}");
    assert!(counters.bytes_written >= 3 * 4096, "{counters:?}");
    assert!(counters.syncs >= 3, "{counters:?}");
}

#[test]
fn durable_writes_count_at_the_caller_of_their_helpers() {
    let (_directory, store) = store();
    let (direct, write) = (line!(), crate::durable_write(&store.database()).unwrap());
    write
        .open_table(ROWS)
        .unwrap()
        .insert(1, [1_u8; 64].as_slice())
        .unwrap();
    write.commit().unwrap();
    let (wrapped, write) = (line!(), store.begin_durable_write().unwrap());
    write
        .open_table(ROWS)
        .unwrap()
        .insert(2, [2_u8; 64].as_slice())
        .unwrap();
    write.commit().unwrap();
    let churn = write_churn();
    for line in [direct, wrapped] {
        let counters = site(&churn, line).expect("the helper's caller was counted");
        assert_eq!(counters.transactions, 1, "line {line}");
        assert!(counters.bytes_written > 0, "line {line}: {counters:?}");
        assert!(counters.syncs > 0, "line {line}: {counters:?}");
    }
}

#[test]
fn a_thread_takes_only_its_own_writes_and_forgets_them() {
    let (_directory, store) = store();
    let _ = take_thread_writes();
    let line = write_thread_row(&store, 0);
    write_thread_row(&store, 1);
    std::thread::scope(|scope| {
        scope.spawn(|| write_thread_row(&store, 2));
    });
    let taken = take_thread_writes();
    let own = taken
        .iter()
        .find(|site| site.file == file!() && site.line == line)
        .expect("this thread's site was taken")
        .counters;
    assert_eq!(own.transactions, 2, "the other thread's write is its own");
    assert!(own.bytes_written >= 2 * PAGE_BYTES, "{own:?}");
    assert!(own.syncs >= 2, "{own:?}");
    assert!(
        take_thread_writes().is_empty(),
        "a take forgets what it took"
    );
}

#[test]
fn the_file_length_and_the_space_measures_are_kept() {
    let (_directory, store) = store();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(ROWS)
        .unwrap()
        .insert(0, [3_u8; 64].as_slice())
        .unwrap();
    write.commit().unwrap();
    let space = database_space(&store).unwrap();
    assert!(space.file_bytes > 0);
    assert!(space.allocated_bytes > 0);
    assert_eq!(
        space.free_bytes,
        space.file_bytes.saturating_sub(space.allocated_bytes)
    );
    let churn = write_churn();
    assert!(churn.space_samples.contains(&space));
    assert!(
        churn
            .file_samples
            .iter()
            .any(|sample| sample.file_bytes > 0)
    );
}
