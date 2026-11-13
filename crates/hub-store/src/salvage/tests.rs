//! B1 fixtures: whole-file damage, a schema mismatch, a missing table and the untouched
//! original. Each builds a real store in a temporary folder, never a checked-in binary.

use std::{
    fs::{self, OpenOptions},
    io::{Seek, SeekFrom, Write},
    path::Path,
};

use tempfile::tempdir;

use super::reader::SalvageReader;
use crate::{Store, schema};

fn store_with_rows(data_dir: &Path) {
    let store = Store::open(Some(data_dir)).expect("store");
    let write = store.database().begin_write().expect("write");
    {
        let mut log = write.open_table(schema::LOCAL_SOURCE_LOG).expect("log");
        log.insert(b"one".as_slice(), b"value-one".as_slice())
            .expect("row");
        log.insert(b"two".as_slice(), b"value-two".as_slice())
            .expect("row");
    }
    {
        let mut archive = write
            .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
            .expect("archive");
        archive
            .insert(b"three".as_slice(), b"value-three".as_slice())
            .expect("row");
    }
    write.commit().expect("commit");
}

fn hash(path: &Path) -> [u8; 32] {
    *blake3::hash(&fs::read(path).expect("read database")).as_bytes()
}

#[test]
fn a_clean_store_is_read_without_touching_the_original() {
    let directory = tempdir().unwrap();
    let source = directory.path().join("old");
    fs::create_dir_all(&source).unwrap();
    store_with_rows(&source);
    let database = source.join("hub.redb");
    let before = hash(&database);

    let scan = SalvageReader::new(&source, directory.path().join("work"))
        .scan()
        .expect("scan");

    assert!(scan.report.database.read_only);
    assert!(!scan.report.database.repaired_copy);
    assert!(!scan.report.database.unreadable);
    assert_eq!(
        scan.report
            .tables
            .get("local_source_log")
            .expect("log report")
            .read,
        2
    );
    assert_eq!(
        scan.report
            .tables
            .get("message_archive_records")
            .expect("archive report")
            .read,
        1
    );
    assert_eq!(hash(&database), before, "the old file is never written");
}

#[test]
fn a_truncated_store_is_reported_without_a_panic() {
    let directory = tempdir().unwrap();
    let source = directory.path().join("old");
    fs::create_dir_all(&source).unwrap();
    store_with_rows(&source);
    let database = source.join("hub.redb");
    let length = fs::metadata(&database).unwrap().len();
    OpenOptions::new()
        .write(true)
        .open(&database)
        .unwrap()
        .set_len(length / 2)
        .unwrap();

    let scan = SalvageReader::new(&source, directory.path().join("work"))
        .scan()
        .expect("scan");
    assert!(scan.report.database.unreadable || scan.report.database.repaired_copy);
}

#[test]
fn a_zeroed_first_page_is_reported_without_a_panic() {
    let directory = tempdir().unwrap();
    let source = directory.path().join("old");
    fs::create_dir_all(&source).unwrap();
    store_with_rows(&source);
    let database = source.join("hub.redb");
    let mut file = OpenOptions::new().write(true).open(&database).unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    file.write_all(&[0_u8; 4096]).unwrap();
    file.sync_all().unwrap();

    let scan = SalvageReader::new(&source, directory.path().join("work"))
        .scan()
        .expect("scan");
    assert!(scan.report.database.unreadable || scan.report.database.repaired_copy);
}

#[test]
fn a_zero_length_file_is_unreadable() {
    let directory = tempdir().unwrap();
    let source = directory.path().join("old");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("hub.redb"), b"").unwrap();

    let scan = SalvageReader::new(&source, directory.path().join("work"))
        .scan()
        .expect("scan");
    assert!(scan.report.database.unreadable);
    assert!(scan.report.database.detail.is_some());
    assert!(scan.report.categories.values().all(|c| !c.offered()));
}

#[test]
fn a_database_replaced_by_a_directory_is_unreadable() {
    let directory = tempdir().unwrap();
    let source = directory.path().join("old");
    fs::create_dir_all(source.join("hub.redb")).unwrap();

    let scan = SalvageReader::new(&source, directory.path().join("work"))
        .scan()
        .expect("scan");
    assert!(scan.report.database.unreadable);
}

#[test]
fn another_schema_stamp_is_another_version_and_no_table_is_opened() {
    let directory = tempdir().unwrap();
    let source = directory.path().join("old");
    fs::create_dir_all(&source).unwrap();
    store_with_rows(&source);
    let store = Store::open(Some(&source)).unwrap();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::META)
        .unwrap()
        .insert(schema::SCHEMA_VERSION_KEY, 136_u64)
        .unwrap();
    write.commit().unwrap();
    drop(store);

    let scan = SalvageReader::new(&source, directory.path().join("work"))
        .scan()
        .expect("scan");
    assert!(scan.report.database.another_version);
    assert_eq!(scan.report.database.schema_version, Some(136));
    assert!(scan.report.tables.is_empty());
    assert!(scan.report.categories.values().all(|c| c.another_version));
}

#[test]
fn a_missing_table_is_not_found_not_an_error() {
    let directory = tempdir().unwrap();
    let source = directory.path().join("old");
    fs::create_dir_all(&source).unwrap();
    store_with_rows(&source);
    let store = Store::open(Some(&source)).unwrap();
    let write = store.database().begin_write().unwrap();
    write.delete_table(schema::OWN_ROOM_LINK_KEYS).unwrap();
    write.commit().unwrap();
    drop(store);

    let scan = SalvageReader::new(&source, directory.path().join("work"))
        .scan()
        .expect("scan");
    assert!(
        scan.report
            .tables
            .get("own_room_link_keys")
            .expect("report")
            .not_found
    );
}

#[test]
fn a_repair_needed_store_is_repaired_on_a_copy_and_the_original_is_unchanged() {
    let directory = tempdir().unwrap();
    let source = directory.path().join("old");
    fs::create_dir_all(&source).unwrap();
    store_with_rows(&source);
    let database = source.join("hub.redb");
    // Cut the last kilobytes rather than a whole page: redb sees an unclean file, not a
    // different file, and the copy's repair decides whether any table still opens.
    let length = fs::metadata(&database).unwrap().len();
    OpenOptions::new()
        .write(true)
        .open(&database)
        .unwrap()
        .set_len(length.saturating_sub(4096))
        .unwrap();
    let before = hash(&database);

    let scan = SalvageReader::new(&source, directory.path().join("work"))
        .scan()
        .expect("scan");
    assert_eq!(hash(&database), before, "the old file is never written");
    if scan.report.database.repaired_copy {
        assert!(scan.repaired_copy.is_some());
        assert!(scan.repaired_copy.unwrap().is_file());
    }
}
