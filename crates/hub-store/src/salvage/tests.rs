//! B1 fixtures: whole-file damage, a schema mismatch, a missing table and the untouched
//! original. Each builds a real store in a temporary folder, never a checked-in binary.

use std::{
    fs::{self, OpenOptions},
    io::{Seek, SeekFrom, Write},
    path::Path,
};

use tempfile::tempdir;

use super::{
    decoder::SeedContext,
    reader::{SalvageReader, decode_row},
    seeds::SeedDecoder,
};
use crate::{Store, schema};

fn store_with_rows(data_dir: &Path) {
    let store = Store::open(Some(data_dir)).expect("store");
    let write = store.database().begin_write().expect("write");
    {
        let mut blocks = write.open_table(schema::ACCOUNT_BLOCKS).expect("blocks");
        let mut first = [0_u8; 64];
        first[32..].copy_from_slice(&[1; 32]);
        blocks
            .insert(first.as_slice(), [1_u8; 32].as_slice())
            .expect("row");
        let mut second = [0_u8; 64];
        second[32..].copy_from_slice(&[2; 32]);
        blocks
            .insert(second.as_slice(), [2_u8; 32].as_slice())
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
            .get("account_blocks")
            .expect("blocks report")
            .read,
        2
    );
    assert_eq!(hash(&database), before, "the old file is never written");
}

/// BKP-03: the ignores a restored backup carried are part of the friends a salvage reads.
#[test]
fn restored_ignores_are_a_friends_seed() {
    let directory = tempdir().unwrap();
    let source = directory.path().join("old");
    fs::create_dir_all(&source).unwrap();
    {
        let store = Store::open(Some(&source)).expect("store");
        store
            .keep_restored_ignores(
                hub_core::ids::AccountId::from_bytes([1; 32]),
                &std::collections::BTreeMap::from([(
                    hub_core::ids::AccountId::from_bytes([2; 32]),
                    7,
                )]),
            )
            .expect("row");
    }
    let scan = SalvageReader::new(&source, directory.path().join("work"))
        .scan()
        .expect("scan");
    let table = scan
        .report
        .tables
        .get("restored_ignores")
        .expect("restored ignores report");
    assert_eq!((table.read, table.damaged), (1, 0));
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
    assert!(
        scan.report
            .categories
            .iter()
            .filter(|(category, _)| {
                !matches!(
                    category,
                    super::report::SalvageCategory::Keys
                        | super::report::SalvageCategory::Identity
                        | super::report::SalvageCategory::Settings
                )
            })
            .all(|(_, report)| report.another_version)
    );
    assert!(
        scan.report
            .categories
            .values()
            .any(|report| !report.another_version)
    );
}

#[test]
fn a_higher_reader_stamp_is_another_version_even_at_the_same_version_number() {
    let directory = tempdir().unwrap();
    let source = directory.path().join("old");
    fs::create_dir_all(&source).unwrap();
    store_with_rows(&source);
    let store = Store::open(Some(&source)).unwrap();
    let write = store.database().begin_write().unwrap();
    let mut meta = write.open_table(schema::META).unwrap();
    meta.insert(
        schema::SCHEMA_VERSION_KEY,
        crate::schema_init::CURRENT_SCHEMA_VERSION,
    )
    .unwrap();
    meta.insert(
        schema::MIN_READER_KEY,
        crate::schema_init::CURRENT_SCHEMA_VERSION + 1,
    )
    .unwrap();
    drop(meta);
    write.commit().unwrap();
    drop(store);

    let scan = SalvageReader::new(&source, directory.path().join("work"))
        .scan()
        .expect("scan");
    assert!(scan.report.database.another_version);
    assert!(scan.report.tables.is_empty());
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
fn one_damaged_row_is_dropped_and_the_category_stays_offered() {
    let directory = tempdir().unwrap();
    let source = directory.path().join("old");
    fs::create_dir_all(&source).unwrap();
    let store = Store::open(Some(&source)).unwrap();
    let write = store.database().begin_write().unwrap();
    {
        let mut blocks = write.open_table(schema::ACCOUNT_BLOCKS).unwrap();
        let mut key = [0_u8; 64];
        key[32..].copy_from_slice(&[7; 32]);
        blocks
            .insert(key.as_slice(), [9_u8; 32].as_slice())
            .unwrap();
        let mut second = [0_u8; 64];
        second[32..].copy_from_slice(&[8; 32]);
        blocks
            .insert(second.as_slice(), [10_u8; 32].as_slice())
            .unwrap();
    }
    {
        let mut log = write.open_table(schema::LOCAL_SOURCE_LOG).unwrap();
        log.insert(b"broken".as_slice(), b"not-a-source-row".as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    drop(store);

    let scan = SalvageReader::new(&source, directory.path().join("work"))
        .scan()
        .expect("scan");
    let blocks = scan.report.tables.get("account_blocks").expect("blocks");
    assert_eq!(blocks.read, 2);
    assert_eq!(blocks.damaged, 0);
    let log = scan
        .report
        .tables
        .get("local_source_log")
        .expect("source log");
    assert_eq!(log.read, 0);
    assert_eq!(log.damaged, 1);
    assert!(
        scan.report
            .categories
            .get(&super::report::SalvageCategory::Blocks)
            .expect("blocks category")
            .offered()
    );
}

#[test]
fn a_panicking_decoder_drops_its_row_only() {
    assert!(!decode_row(
        &SeedContext::default(),
        SeedDecoder::Panic,
        b"key",
        b"value",
    ));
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
