use hub_store::{CURRENT_SCHEMA_VERSION, Store, StoreError};
use redb::TableDefinition;
use std::{
    process::Command,
    thread,
    time::{Duration, Instant},
};

const CHILD_DATA_DIR: &str = "HUB_STORE_LOCK_TEST_DATA_DIR";
const CHILD_READY: &str = "HUB_STORE_LOCK_TEST_READY";
const CHILD_STOP: &str = "HUB_STORE_LOCK_TEST_STOP";

/// Both processes of a test open the folder under one key: test builds keep keys in memory.
fn share_test_key(data_dir: &std::path::Path) {
    hub_store::data_key::use_key_for_test(
        data_dir,
        &hub_crypto::DataAtRestKey::from_bytes_for_test([7; 32]),
    );
}

#[test]
fn lock_holder_child() {
    let Some(data_dir) = std::env::var_os(CHILD_DATA_DIR) else {
        return;
    };
    share_test_key(std::path::Path::new(&data_dir));
    let ready = std::path::PathBuf::from(std::env::var_os(CHILD_READY).expect("ready path"));
    let stop = std::path::PathBuf::from(std::env::var_os(CHILD_STOP).expect("stop path"));
    let _store = Store::open(Some(std::path::Path::new(&data_dir))).expect("child store");
    std::fs::write(&ready, b"ready").expect("signal ready");
    while !stop.exists() {
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn same_directory_is_exclusive_and_reopens_after_drop() {
    let temp = tempfile::tempdir().expect("tempdir");
    let first = Store::open(Some(temp.path())).expect("first store");
    let error = Store::open(Some(temp.path()))
        .err()
        .expect("second open must fail");
    assert!(matches!(error, StoreError::DataDirLocked(path) if path == first.data_dir()));

    drop(first);
    let reopened = Store::open(Some(temp.path())).expect("reopen after lock release");
    assert_eq!(reopened.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
}

#[test]
fn distinct_directories_can_open_together() {
    let first_dir = tempfile::tempdir().expect("first tempdir");
    let second_dir = tempfile::tempdir().expect("second tempdir");
    let first = Store::open(Some(first_dir.path())).expect("first store");
    let second = Store::open(Some(second_dir.path())).expect("second store");

    assert_ne!(first.data_dir(), second.data_dir());
    assert_eq!(first.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    assert_eq!(second.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
}

#[test]
fn empty_redb_file_from_interrupted_creation_is_initialized_on_reopen() {
    let directory = tempfile::tempdir().expect("temporary data directory");
    let database = hub_store::open_database_file(directory.path().join("hub.redb"), false)
        .expect("empty redb");
    drop(database);

    let store = Store::open(Some(directory.path())).expect("recover empty database");
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
}

#[test]
fn nonempty_database_without_schema_metadata_still_fails_closed() {
    const ORPHAN: TableDefinition<&str, &str> = TableDefinition::new("orphan_table");
    let directory = tempfile::tempdir().expect("temporary data directory");
    let database =
        hub_store::open_database_file(directory.path().join("hub.redb"), false).expect("redb");
    let write = database.begin_write().expect("write transaction");
    {
        let mut table = write.open_table(ORPHAN).expect("orphan table");
        table.insert("key", "value").expect("orphan row");
    }
    write.commit().expect("commit orphan database");
    drop(database);

    assert!(Store::open(Some(directory.path())).is_err());
}

#[test]
fn relative_and_absolute_paths_share_one_canonical_lock() {
    let temp = tempfile::tempdir().expect("tempdir");
    let absolute = temp.path().canonicalize().expect("canonical tempdir");
    let relative = absolute.join("child").join("..");
    std::fs::create_dir_all(absolute.join("child")).expect("child");

    let first = Store::open(Some(&absolute)).expect("first store");
    let error = Store::open(Some(&relative)).err().expect("alias must fail");
    assert!(matches!(error, StoreError::DataDirLocked(path) if path == first.data_dir()));
}

#[test]
fn second_process_cannot_open_the_same_directory() {
    let temp = tempfile::tempdir().expect("tempdir");
    share_test_key(temp.path());
    let ready = temp.path().join("child.ready");
    let stop = temp.path().join("child.stop");
    let mut child = Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", "lock_holder_child", "--nocapture"])
        .env(CHILD_DATA_DIR, temp.path())
        .env(CHILD_READY, &ready)
        .env(CHILD_STOP, &stop)
        .spawn()
        .expect("spawn lock holder");

    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.exists() && Instant::now() < deadline {
        assert!(
            child.try_wait().expect("child status").is_none(),
            "child exited before ready"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert!(ready.exists(), "child did not acquire lock");

    let error = Store::open(Some(temp.path()))
        .err()
        .expect("parent open must fail");
    assert!(matches!(error, StoreError::DataDirLocked(_)));

    std::fs::write(stop, b"stop").expect("stop child");
    assert!(child.wait().expect("wait child").success());
    Store::open(Some(temp.path())).expect("open after child exit");
}
