//! Measures state-fold rows through public custody operations, not elapsed time.
//! The separate global locator-uniqueness pass in add_owner is intentionally
//! unchanged; these counts do NOT claim every part of a mutation is bounded.
use super::{
    OWNERS, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind, PhysicalBlobServeClass,
    PhysicalBlobStoreError, budget, codec, gc, transaction,
};
use crate::Store;
use hub_core::ids::ContentId;
use redb::{ReadableDatabase, ReadableTable};

fn blob() -> PhysicalBlobKey {
    PhysicalBlobKey::from_bytes([0x80; 32])
}
fn cid(byte: u8) -> ContentId {
    ContentId::from_bytes([byte; 32])
}
fn own() -> PhysicalBlobOwner {
    PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachment(cid(0x55)),
    }
}
fn copy() -> PhysicalBlobOwner {
    PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(cid(0x44)),
    }
}
fn fixture(unrelated: u32) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    store.set_storage_budget(budget::StorageBudget::FreeSpace(u64::MAX));
    let write = store.database().begin_write().unwrap();
    budget::seed_held_in_write(&write, blob(), 100, &copy(), 10).unwrap();
    for n in 1..=unrelated {
        let mut hash = [0; 32];
        hash[0] = if n % 2 == 0 { 0x11 } else { 0xee };
        hash[1..5].copy_from_slice(&n.to_be_bytes());
        let mut id = [0; 32];
        id[..4].copy_from_slice(&n.to_be_bytes());
        budget::seed_held_in_write(
            &write,
            PhysicalBlobKey::from_bytes(hash),
            100,
            &PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachment(ContentId::from_bytes(id)),
            },
            10,
        )
        .unwrap();
    }
    write.commit().unwrap();
    (dir, store)
}

#[test]
fn public_add_swap_remove_state_visits_ignore_4096_unrelated_blob_owners() {
    let mut samples = Vec::new();
    for unrelated in [0, 4096] {
        let (_dir, store) = fixture(unrelated);
        transaction::reset_owner_state_visited_rows();
        store
            .physical_blobs()
            .add_owner(blob(), 100, own(), 11)
            .unwrap();
        let add = transaction::owner_state_visited_rows();
        let record = store.physical_blobs().get(blob()).unwrap().unwrap();
        transaction::reset_owner_state_visited_rows();
        store
            .physical_blobs()
            .swap_scoped_attachment_mirror(blob(), 100, cid(0x44), record.revision, true, 12)
            .unwrap();
        let swap = transaction::owner_state_visited_rows();
        transaction::reset_owner_state_visited_rows();
        store
            .physical_blobs()
            .remove_owner(blob(), 100, &own(), 13)
            .unwrap();
        let remove = transaction::owner_state_visited_rows();
        samples.push((add, swap, remove));
        let owners = store.physical_blobs().owners(blob(), 10).unwrap();
        assert_eq!(
            owners,
            vec![PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachmentMirror(cid(0x44)),
            }]
        );
        assert_eq!(
            store
                .physical_blobs()
                .get(blob())
                .unwrap()
                .unwrap()
                .serve_class,
            Some(PhysicalBlobServeClass::Space)
        );
        gc::audit(store.database()).unwrap();
    }
    // Independently counted target rows: add folds1; transfer folds2+3+3;
    // removing Own folds2+2. The unrelated table population changes none.
    assert_eq!(samples, vec![(1, 8, 4), (1, 8, 4)]);
}

#[test]
fn malformed_matching_prefix_keys_and_owner_value_binding_never_get_skipped() {
    for bad in 0..4 {
        let (_dir, store) = fixture(0);
        let before = store.physical_blobs().get(blob()).unwrap();
        let mut key = blob().as_bytes().to_vec();
        let value = match bad {
            0 => Vec::new(), // bare32-byte queried prefix
            1 => {
                key.push(9);
                key.extend([1; 32]);
                Vec::new()
            } // unknown kind
            2 => {
                key.extend([u8::MAX; 100]);
                Vec::new()
            } // beyond any65-byte upper bound
            _ => {
                key = codec::owner_key(blob(), &copy()).unwrap();
                codec::encode_owner(blob(), &own()).unwrap() // key/value owner mismatch
            }
        };
        let write = store.database().begin_write().unwrap();
        write
            .open_table(OWNERS)
            .unwrap()
            .insert(key.as_slice(), value.as_slice())
            .unwrap();
        write.commit().unwrap();
        assert!(matches!(
            store
                .physical_blobs()
                .remove_owner(blob(), 100, &copy(), 11),
            Err(PhysicalBlobStoreError::InvalidRecord)
        ));
        assert_eq!(store.physical_blobs().get(blob()).unwrap(), before);
        let read = store.database().begin_read().unwrap();
        assert_eq!(
            read.open_table(OWNERS)
                .unwrap()
                .get(key.as_slice())
                .unwrap()
                .unwrap()
                .value(),
            value
        );
        assert!(gc::audit(store.database()).is_err());
    }
}

#[test]
fn all_ff_blob_prefix_does_not_wrap_and_still_rejects_malformed_suffixes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let max = PhysicalBlobKey::from_bytes([u8::MAX; 32]);
    store
        .physical_blobs()
        .add_owner(max, 100, own(), 10)
        .unwrap();
    transaction::reset_owner_state_visited_rows();
    store
        .physical_blobs()
        .add_owner(
            max,
            100,
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachment(cid(0x66)),
            },
            11,
        )
        .unwrap();
    assert_eq!(transaction::owner_state_visited_rows(), 1);
    let mut bad = max.as_bytes().to_vec();
    bad.extend([u8::MAX; 80]);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(OWNERS)
        .unwrap()
        .insert(bad.as_slice(), &[][..])
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        store.physical_blobs().remove_owner(max, 100, &own(), 12),
        Err(PhysicalBlobStoreError::InvalidRecord)
    ));
}

#[test]
fn matching_blob_serve_class_conflict_is_rejected_before_owner_removal() {
    let (_dir, store) = fixture(0);
    let other = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::Content(cid(0x77)),
    };
    let key = codec::owner_key(blob(), &other).unwrap();
    let value = codec::encode_owner(blob(), &other).unwrap();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(OWNERS)
        .unwrap()
        .insert(key.as_slice(), value.as_slice())
        .unwrap();
    write.commit().unwrap();
    let before = store.physical_blobs().get(blob()).unwrap();
    assert!(matches!(
        store
            .physical_blobs()
            .remove_owner(blob(), 100, &copy(), 11),
        Err(PhysicalBlobStoreError::InvalidRecord)
    ));
    assert_eq!(store.physical_blobs().get(blob()).unwrap(), before);
}

#[test]
fn global_audit_still_reports_corruption_outside_a_queried_blob_prefix() {
    let (_dir, store) = fixture(0);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(OWNERS)
        .unwrap()
        .insert(&[0x22][..], b"malformed-unrelated".as_slice())
        .unwrap();
    write.commit().unwrap();
    // A healthy target mutation no longer decodes all unrelated keys.
    store
        .physical_blobs()
        .remove_owner(blob(), 100, &copy(), 11)
        .unwrap();
    assert!(matches!(
        gc::audit(store.database()),
        Err(PhysicalBlobStoreError::InvalidRecord)
    ));
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(OWNERS)
            .unwrap()
            .get(&[0x22][..])
            .unwrap()
            .unwrap()
            .value(),
        b"malformed-unrelated"
    );
}
