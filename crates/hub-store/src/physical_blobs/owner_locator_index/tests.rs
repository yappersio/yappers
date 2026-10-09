//! Exact owner-locator index: uniqueness, the resumable build and its cost.
use super::*;
use crate::physical_blobs::{PhysicalBlobApply, PhysicalBlobOwnerKind, budget};
use hub_core::ids::ContentId;
use redb::{ReadableDatabase, TableDefinition, TableHandle};
use std::collections::BTreeSet;

fn blob(n: u32) -> PhysicalBlobKey {
    let mut bytes = [0; 32];
    bytes[..4].copy_from_slice(&n.to_be_bytes());
    PhysicalBlobKey::from_bytes(bytes)
}
fn owner(n: u32) -> PhysicalBlobOwner {
    let mut id = [0; 32];
    id[..4].copy_from_slice(&n.to_be_bytes());
    PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachment(ContentId::from_bytes(id)),
    }
}
fn open(dir: &tempfile::TempDir) -> Store {
    let store = Store::open(Some(dir.path())).unwrap();
    store.set_storage_budget(budget::StorageBudget::FreeSpace(u64::MAX));
    store
}
/// Blob `n` held by owner `n` for each `n` in `1..=count`, written at schema
/// 117 and reopened, so the schema 118 step leaves the index to build.
fn fixture(count: u32) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let write = store.database().begin_write().unwrap();
    for n in 1..=count {
        budget::seed_held_in_write(&write, blob(n), 100, &owner(n), 10).unwrap();
    }
    crate::schema_init::rewind_in_write(&write, 117);
    write.commit().unwrap();
    drop(store);
    let store = open(&dir);
    (dir, store)
}
/// Runs the build to its end; the rows it visited.
fn build(store: &Store) -> usize {
    let mut visited = 0;
    for _ in 0..1_000 {
        let progress = store.backfill_owner_locator_index(CHUNK).unwrap();
        visited += progress.visited_rows;
        if progress.phase == OwnerLocatorIndexPhase::Ready {
            return visited;
        }
    }
    panic!("the owner locator index build did not settle");
}
fn phase(store: &Store) -> OwnerLocatorIndexPhase {
    let read = store.database().begin_read().unwrap();
    let index = read
        .open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)
        .unwrap();
    let raw = index.get(CONTROL).unwrap().unwrap().value().to_vec();
    decode_state(&raw).unwrap().phase
}
fn index_rows(store: &Store) -> BTreeSet<Vec<u8>> {
    let read = store.database().begin_read().unwrap();
    let index = read
        .open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)
        .unwrap();
    index
        .iter()
        .unwrap()
        .map(|row| row.unwrap().0.value().to_vec())
        .filter(|key| key.as_slice() != CONTROL)
        .collect()
}
/// Every owner row, keyed as its index row.
fn expected_rows(store: &Store) -> BTreeSet<Vec<u8>> {
    let read = store.database().begin_read().unwrap();
    let owners = read.open_table(OWNERS).unwrap();
    owners
        .iter()
        .unwrap()
        .map(|row| {
            let key = row.unwrap().0.value().to_vec();
            [&key[32..], &key[..32]].concat()
        })
        .collect()
}
fn row_of(n: u32, holder: u32) -> Vec<u8> {
    index_key(&owner_locator(&owner(n)).unwrap(), blob(holder))
}
fn edit_index(store: &Store, edit: impl FnOnce(&mut IndexTable<'_>)) {
    let write = store.database().begin_write().unwrap();
    {
        let mut index = write
            .open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)
            .unwrap();
        edit(&mut index);
    }
    write.commit().unwrap();
}

#[test]
fn uniqueness_is_exact_and_add_remove_and_eviction_keep_the_index_exact() {
    let (_dir, store) = fixture(8);
    build(&store);
    let blobs = store.physical_blobs();
    assert!(matches!(
        blobs.add_owner(blob(20), 100, owner(3), 11),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    assert!(blobs.get(blob(20)).unwrap().is_none());
    assert_eq!(
        blobs.add_owner(blob(3), 100, owner(3), 11).unwrap().1,
        PhysicalBlobApply::Duplicate
    );
    blobs.add_owner(blob(3), 100, owner(30), 12).unwrap();
    blobs.add_owner(blob(21), 100, owner(31), 12).unwrap();
    assert!(matches!(
        blobs.add_owner(blob(22), 100, owner(30), 12),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    assert_eq!(index_rows(&store), expected_rows(&store));
    // A removed owner is free for another blob at once.
    blobs.remove_owner(blob(3), 100, &owner(30), 13).unwrap();
    assert!(!index_rows(&store).contains(&row_of(30, 3)));
    blobs.add_owner(blob(22), 100, owner(30), 14).unwrap();
    assert_eq!(index_rows(&store), expected_rows(&store));
    // Budget eviction drops the copy's index row with its owner row.
    let copy = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(ContentId::from_bytes([88; 32])),
    };
    blobs.add_owner(blob(23), 100, copy.clone(), 15).unwrap();
    store.set_storage_budget(budget::StorageBudget::Fixed(0));
    store.enforce_storage_budget(16).unwrap();
    assert!(!blobs.owners(blob(23), 10).unwrap().contains(&copy));
    assert_eq!(index_rows(&store), expected_rows(&store));
    store.set_storage_budget(budget::StorageBudget::FreeSpace(u64::MAX));
    blobs.add_owner(blob(24), 100, copy.clone(), 17).unwrap();
    assert_eq!(index_rows(&store), expected_rows(&store));
    // A copy becoming a mirror moves its index row with its owner row.
    let revision = blobs.get(blob(24)).unwrap().unwrap().revision;
    blobs
        .swap_scoped_attachment_mirror(
            blob(24),
            100,
            ContentId::from_bytes([88; 32]),
            revision,
            true,
            18,
        )
        .unwrap();
    let mirror = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachmentMirror(ContentId::from_bytes([88; 32])),
    };
    assert!(blobs.owners(blob(24), 10).unwrap().contains(&mirror));
    assert!(!blobs.owners(blob(24), 10).unwrap().contains(&copy));
    assert_eq!(index_rows(&store), expected_rows(&store));
    assert!(matches!(
        blobs.add_owner(blob(25), 100, mirror, 19),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    assert_eq!(phase(&store), OwnerLocatorIndexPhase::Ready);
}

#[test]
fn build_resumes_after_a_crash_and_covers_live_writes_made_meanwhile() {
    let (dir, store) = fixture(20);
    assert_eq!(phase(&store), OwnerLocatorIndexPhase::Building);
    assert!(index_rows(&store).is_empty());
    assert_eq!(
        store.backfill_owner_locator_index(6).unwrap(),
        OwnerLocatorIndexProgress {
            phase: OwnerLocatorIndexPhase::Building,
            visited_rows: 6,
        }
    );
    // A chunk that dies before its commit leaves nothing of itself behind.
    {
        let write = store.database().begin_write().unwrap();
        let mut index = write
            .open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)
            .unwrap();
        index.insert(row_of(19, 19).as_slice(), PRESENT).unwrap();
        store_state(
            &mut index,
            &State {
                phase: OwnerLocatorIndexPhase::Ready,
                after: None,
            },
        )
        .unwrap();
    }
    drop(store);
    let store = open(&dir);
    assert_eq!(phase(&store), OwnerLocatorIndexPhase::Building);
    assert_eq!(index_rows(&store).len(), 6);
    let blobs = store.physical_blobs();
    // Live writes on both sides of the build cursor (the owner row of blob 6).
    blobs.add_owner(blob(2), 100, owner(40), 11).unwrap();
    blobs.add_owner(blob(30), 100, owner(41), 11).unwrap();
    blobs.remove_owner(blob(15), 100, &owner(15), 11).unwrap();
    blobs.remove_owner(blob(1), 100, &owner(1), 11).unwrap();
    // A holder past the cursor is found by the scan, one before it by the index.
    assert!(matches!(
        blobs.add_owner(blob(31), 100, owner(18), 12),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    assert!(matches!(
        blobs.add_owner(blob(32), 100, owner(40), 12),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    assert!(matches!(
        blobs.add_owner(blob(33), 100, owner(4), 12),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    // The build resumes after blob 6: blobs 7 to 20 but 15, and blob 30.
    assert_eq!(
        store.backfill_owner_locator_index(CHUNK).unwrap(),
        OwnerLocatorIndexProgress {
            phase: OwnerLocatorIndexPhase::Sweeping,
            visited_rows: 14,
        }
    );
    assert_eq!(
        store.backfill_owner_locator_index(CHUNK).unwrap(),
        OwnerLocatorIndexProgress {
            phase: OwnerLocatorIndexPhase::Ready,
            visited_rows: 20,
        }
    );
    assert_eq!(index_rows(&store), expected_rows(&store));
    assert!(index_rows(&store).contains(&row_of(40, 2)));
    assert!(!index_rows(&store).contains(&row_of(1, 1)));
    assert!(!index_rows(&store).contains(&row_of(15, 15)));
}

#[test]
fn ready_index_keeps_fallback_visits_flat_at_4096_unrelated_owners() {
    let (_dir, store) = fixture(4096);
    for _ in 0..15 {
        assert_eq!(
            store
                .backfill_owner_locator_index(CHUNK)
                .unwrap()
                .visited_rows,
            CHUNK
        );
    }
    // Mid-build, only the owner rows past the cursor are scanned.
    reset_fallback_visited_rows();
    store
        .physical_blobs()
        .add_owner(blob(5000), 100, owner(5000), 11)
        .unwrap();
    assert_eq!(fallback_visited_rows(), 256);
    build(&store);
    reset_fallback_visited_rows();
    store
        .physical_blobs()
        .add_owner(blob(5001), 100, owner(5001), 12)
        .unwrap();
    assert!(matches!(
        store
            .physical_blobs()
            .add_owner(blob(5002), 100, owner(2000), 13),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    assert!(matches!(
        store
            .physical_blobs()
            .add_owner(blob(5003), 100, owner(5000), 13),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    assert_eq!(fallback_visited_rows(), 0);
    assert_eq!(phase(&store), OwnerLocatorIndexPhase::Ready);
    assert_eq!(index_rows(&store).len(), 4098);
}

#[test]
fn stale_lost_or_corrupt_index_state_never_decides_uniqueness_wrongly() {
    let (_dir, store) = fixture(10);
    build(&store);
    // A stale row for an owner nobody holds is dropped, never a conflict; the
    // count mismatch it causes restarts the build.
    edit_index(&store, |index| {
        index.insert(row_of(70, 99).as_slice(), PRESENT).unwrap();
    });
    reset_fallback_visited_rows();
    store
        .physical_blobs()
        .add_owner(blob(11), 100, owner(70), 11)
        .unwrap();
    assert!(fallback_visited_rows() > 0);
    assert!(!index_rows(&store).contains(&row_of(70, 99)));
    assert_eq!(phase(&store), OwnerLocatorIndexPhase::Building);
    // A lost row: the scan still finds the holder.
    edit_index(&store, |index| {
        index.remove(row_of(5, 5).as_slice()).unwrap();
    });
    assert!(matches!(
        store
            .physical_blobs()
            .add_owner(blob(12), 100, owner(5), 12),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    build(&store);
    assert_eq!(index_rows(&store), expected_rows(&store));
    // An unreadable progress row restarts the build instead of trusting it.
    edit_index(&store, |index| {
        index.insert(CONTROL, b"corrupt".as_slice()).unwrap();
    });
    reset_fallback_visited_rows();
    assert!(matches!(
        store
            .physical_blobs()
            .add_owner(blob(13), 100, owner(6), 13),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    store
        .physical_blobs()
        .add_owner(blob(13), 100, owner(80), 13)
        .unwrap();
    assert!(fallback_visited_rows() > 0);
    build(&store);
    assert_eq!(index_rows(&store), expected_rows(&store));
}

#[test]
fn schema_118_drops_the_old_index_unread_and_the_deferred_pass_builds_the_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let write = store.database().begin_write().unwrap();
    for n in 1..=5 {
        budget::seed_held_in_write(&write, blob(n), 100, &owner(n), 10).unwrap();
    }
    crate::schema_init::rewind_in_write(&write, 117);
    {
        let mut old = write
            .open_table(TableDefinition::<&[u8], &[u8]>::new(
                "physical_owner_locators",
            ))
            .unwrap();
        old.insert(b"control".as_slice(), b"corrupt".as_slice())
            .unwrap();
        old.insert([7_u8; 3].as_slice(), [1_u8; 600].as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    drop(store);
    let store = open(&dir);
    assert_eq!(store.schema_version().unwrap(), 118);
    let read = store.database().begin_read().unwrap();
    assert!(
        !read
            .list_tables()
            .unwrap()
            .any(|table| table.name() == "physical_owner_locators")
    );
    drop(read);
    assert_eq!(phase(&store), OwnerLocatorIndexPhase::Building);
    assert!(index_rows(&store).is_empty());
    assert!(store.physical_blobs().is_held(blob(5)).unwrap());
    store.run_deferred_audits();
    assert_eq!(phase(&store), OwnerLocatorIndexPhase::Ready);
    assert_eq!(index_rows(&store), expected_rows(&store));
    assert_eq!(index_rows(&store).len(), 5);
    // A fresh store has nothing to build.
    let fresh_dir = tempfile::tempdir().unwrap();
    let fresh = Store::open(Some(fresh_dir.path())).unwrap();
    assert_eq!(phase(&fresh), OwnerLocatorIndexPhase::Ready);
    assert_eq!(
        fresh
            .backfill_owner_locator_index(1)
            .unwrap()
            .visited_rows,
        0
    );
}
