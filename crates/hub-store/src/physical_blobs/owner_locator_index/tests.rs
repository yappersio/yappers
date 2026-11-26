//! Exact owner-locator index: uniqueness and the exact rows every current
//! owner write keeps.
use super::*;
use crate::Store;
use crate::physical_blobs::{OWNERS, PhysicalBlobApply, PhysicalBlobOwnerKind, budget};
use hub_core::ids::ContentId;
use redb::ReadableDatabase;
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
fn index_rows(store: &Store) -> BTreeSet<Vec<u8>> {
    let read = store.database().begin_read().unwrap();
    let index = read
        .open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)
        .unwrap();
    index
        .iter()
        .unwrap()
        .map(|row| row.unwrap().0.value().to_vec())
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

#[test]
fn every_owner_write_keeps_the_exact_reverse_index() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir);
    let blobs = store.physical_blobs();
    for n in 1..=8 {
        blobs.add_owner(blob(n), 100, owner(n), 10).unwrap();
    }
    assert_eq!(index_rows(&store), expected_rows(&store));
    blobs.add_owner(blob(3), 100, owner(30), 12).unwrap();
    blobs.add_owner(blob(21), 100, owner(31), 12).unwrap();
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
}

#[test]
fn a_duplicate_locator_conflicts_without_replacing_the_holder() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir);
    let blobs = store.physical_blobs();
    blobs.add_owner(blob(1), 100, owner(1), 10).unwrap();
    assert!(matches!(
        blobs.add_owner(blob(2), 100, owner(1), 11),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    assert!(blobs.get(blob(2)).unwrap().is_none());
    assert_eq!(
        blobs.add_owner(blob(1), 100, owner(1), 12).unwrap().1,
        PhysicalBlobApply::Duplicate
    );
    assert_eq!(index_rows(&store), expected_rows(&store));
}

#[test]
fn a_stale_index_row_is_dropped_when_its_locator_is_checked() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir);
    {
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)
            .unwrap()
            .insert(row_of(70, 99).as_slice(), PRESENT)
            .unwrap();
        write.commit().unwrap();
    }
    store
        .physical_blobs()
        .add_owner(blob(11), 100, owner(70), 11)
        .unwrap();
    assert!(!index_rows(&store).contains(&row_of(70, 99)));
    assert_eq!(index_rows(&store), expected_rows(&store));
}
