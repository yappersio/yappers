//! Derived-index tests: no producer, network or read authority is enabled.
use super::*;
use crate::physical_blobs::{PhysicalBlobOwnerKind, budget, transaction};
use hub_core::ids::ContentId;
use redb::ReadableDatabase;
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
fn fixture(count: u32) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    store.set_storage_budget(budget::StorageBudget::FreeSpace(u64::MAX));
    {
        let write = store.database().begin_write().unwrap();
        for n in 1..=count {
            budget::seed_held_in_write(&write, blob(n), 100, &owner(n), 10).unwrap();
        }
        crate::schema_init::rewind_in_write(&write, 109);
        write.commit().unwrap();
    }
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    store.set_storage_budget(budget::StorageBudget::FreeSpace(u64::MAX));
    (dir, store)
}
fn build(store: &Store, chunk: usize) {
    for _ in 0..10_000 {
        if store.backfill_owner_locator_index(chunk).unwrap().phase == OwnerLocatorIndexPhase::Ready
        {
            return;
        }
    }
    panic!("bounded index failed to converge");
}
fn map_key(n: u32) -> Vec<u8> {
    owner_locator(&owner(n)).unwrap()
}

#[test]
fn startup_is_empty_then_bounded_backfill_resumes_without_losing_forward_owners() {
    let (dir, store) = fixture(20);
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::PHYSICAL_OWNER_LOCATORS)
            .unwrap()
            .len()
            .unwrap(),
        17
    );
    assert_eq!(read.open_table(OWNERS).unwrap().len().unwrap(), 20);
    drop(read);
    let first = store.backfill_owner_locator_index(3).unwrap();
    assert_eq!(first.visited_rows, 3);
    assert_eq!(first.phase, OwnerLocatorIndexPhase::Building);
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    assert_eq!(
        store.backfill_owner_locator_index(3).unwrap().visited_rows,
        3
    );
    build(&store, 3);
    let read = store.database().begin_read().unwrap();
    assert_eq!(read.open_table(OWNERS).unwrap().len().unwrap(), 20);
    assert_eq!(
        read.open_table(schema::PHYSICAL_OWNER_LOCATORS)
            .unwrap()
            .len()
            .unwrap(),
        37
    );
}

#[test]
fn incomplete_index_preserves_legacy_cross_blob_locator_uniqueness() {
    let (_dir, store) = fixture(100);
    transaction::reset_locator_fallback_visited_rows();
    assert!(matches!(
        store
            .physical_blobs()
            .add_owner(blob(101), 100, owner(50), 11),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    assert!(transaction::locator_fallback_visited_rows() > 0);
    assert!(store.physical_blobs().get(blob(101)).unwrap().is_none());
}

#[test]
fn ready_index_positive_conflict_and_definite_new_negative_avoid_global_loop() {
    let (_dir, store) = fixture(4096);
    build(&store, 256);
    transaction::reset_locator_fallback_visited_rows();
    assert!(matches!(
        store
            .physical_blobs()
            .add_owner(blob(5000), 100, owner(2000), 11),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    assert_eq!(transaction::locator_fallback_visited_rows(), 0);
    // Select independently by filter content, not by the implementation's
    // mutation counter: prove an actual definite membership negative exists.
    let n = {
        let read = store.database().begin_read().unwrap();
        let table = read.open_table(schema::PHYSICAL_OWNER_LOCATORS).unwrap();
        (5001..10_000)
            .find(|n| filter_maybe_contains(&table, &map_key(*n)).unwrap() == Some(false))
            .unwrap()
    };
    transaction::reset_locator_fallback_visited_rows();
    store
        .physical_blobs()
        .add_owner(blob(n), 100, owner(n), 12)
        .unwrap();
    assert_eq!(transaction::locator_fallback_visited_rows(), 0);
    assert!(store.physical_blobs().is_held(blob(n)).unwrap());
}

#[test]
fn same_cardinality_reverse_key_relocation_never_creates_false_absence() {
    let (_dir, store) = fixture(10);
    build(&store, 3);
    {
        let write = store.database().begin_write().unwrap();
        let mut index = write.open_table(schema::PHYSICAL_OWNER_LOCATORS).unwrap();
        let bytes = index
            .get(map_key(5).as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        index.remove(map_key(5).as_slice()).unwrap();
        index
            .insert(map_key(200).as_slice(), bytes.as_slice())
            .unwrap();
        drop(index);
        write.commit().unwrap();
    }
    transaction::reset_locator_fallback_visited_rows();
    assert!(matches!(
        store
            .physical_blobs()
            .add_owner(blob(201), 100, owner(5), 11),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    assert!(transaction::locator_fallback_visited_rows() > 0);
    assert!(store.physical_blobs().get(blob(201)).unwrap().is_none());
}

#[test]
fn corrupt_filter_bit_or_missing_required_page_forces_safe_fallback() {
    for missing in [false, true] {
        let (_dir, store) = fixture(10);
        build(&store, 3);
        let page = filter_positions(&map_key(5))[0].0;
        {
            let write = store.database().begin_write().unwrap();
            let mut index = write.open_table(schema::PHYSICAL_OWNER_LOCATORS).unwrap();
            index.remove(map_key(5).as_slice()).unwrap();
            // Preserve locator cardinality but remove its usable mapping.
            index
                .insert(map_key(200).as_slice(), b"corrupt-map".as_slice())
                .unwrap();
            let key = filter_key(page);
            if missing {
                index.remove(key.as_slice()).unwrap();
            } else {
                let mut bytes = index.get(key.as_slice()).unwrap().unwrap().value().to_vec();
                bytes[10] ^= 1; // checksum is not updated
                index.insert(key.as_slice(), bytes.as_slice()).unwrap();
            }
            drop(index);
            write.commit().unwrap();
        }
        assert!(matches!(
            store
                .physical_blobs()
                .add_owner(blob(201), 100, owner(5), 11),
            Err(PhysicalBlobStoreError::OwnerConflict) | Err(PhysicalBlobStoreError::InvalidRecord)
        ));
        assert!(store.physical_blobs().get(blob(201)).unwrap().is_none());
    }
}

#[test]
fn live_add_remove_and_mirror_transfer_maintain_ready_mappings_atomically() {
    let (_dir, store) = fixture(10);
    build(&store, 3);
    let copy = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(ContentId::from_bytes([44; 32])),
    };
    store
        .physical_blobs()
        .add_owner(blob(20), 100, copy.clone(), 11)
        .unwrap();
    let revision = store
        .physical_blobs()
        .get(blob(20))
        .unwrap()
        .unwrap()
        .revision;
    store
        .physical_blobs()
        .swap_scoped_attachment_mirror(
            blob(20),
            100,
            ContentId::from_bytes([44; 32]),
            revision,
            true,
            12,
        )
        .unwrap();
    let mirror = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachmentMirror(ContentId::from_bytes([44; 32])),
    };
    let read = store.database().begin_read().unwrap();
    let index = read.open_table(schema::PHYSICAL_OWNER_LOCATORS).unwrap();
    assert!(
        index
            .get(owner_locator(&copy).unwrap().as_slice())
            .unwrap()
            .is_none()
    );
    assert!(
        index
            .get(owner_locator(&mirror).unwrap().as_slice())
            .unwrap()
            .is_some()
    );
    assert!(ready(&index, &read.open_table(OWNERS).unwrap()).unwrap());
    drop(index);
    drop(read);
    store
        .physical_blobs()
        .remove_owner(blob(20), 100, &mirror, 13)
        .unwrap();
    store
        .physical_blobs()
        .add_owner(blob(21), 100, mirror.clone(), 14)
        .unwrap();
    assert!(
        store
            .physical_blobs()
            .owners(blob(21), 10)
            .unwrap()
            .contains(&mirror)
    );
}

#[test]
fn deletion_never_clears_membership_bits_and_budget_eviction_updates_index() {
    let (_dir, store) = fixture(0);
    build(&store, 3);
    let copy = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(ContentId::from_bytes([88; 32])),
    };
    let locator = owner_locator(&copy).unwrap();
    store
        .physical_blobs()
        .add_owner(blob(22), 100, copy.clone(), 11)
        .unwrap();
    store.set_storage_budget(budget::StorageBudget::Fixed(0));
    store.enforce_storage_budget(12).unwrap();
    let read = store.database().begin_read().unwrap();
    let index = read.open_table(schema::PHYSICAL_OWNER_LOCATORS).unwrap();
    assert!(index.get(locator.as_slice()).unwrap().is_none());
    assert_eq!(filter_maybe_contains(&index, &locator).unwrap(), Some(true));
    assert!(ready(&index, &read.open_table(OWNERS).unwrap()).unwrap());
}

#[test]
fn migration110_is_additive_and_does_not_scan_or_reset_custody() {
    let (dir, store) = fixture(10);
    assert_eq!(store.schema_version().unwrap(), 116);
    assert!(store.physical_blobs().is_held(blob(5)).unwrap());
    drop(store);
    let reopened = Store::open(Some(dir.path())).unwrap();
    assert_eq!(
        reopened
            .backfill_owner_locator_index(1)
            .unwrap()
            .visited_rows,
        1
    );
    assert!(reopened.physical_blobs().is_held(blob(5)).unwrap());
}
