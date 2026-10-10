//! Stamp invalidation and bounded upgrade tests; no actor/ACL permission is asserted.
use super::*;
use crate::{
    PhysicalBlobOwner, PhysicalBlobOwnerKind, RoomScopedIndexDelta, RoomScopedIndexTable as T,
};
fn room(n: u8) -> RoomId {
    RoomId::from_bytes([n; 32])
}
fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    store.begin_mirror_epoch(room(1), 0, true).unwrap();
    store.begin_mirror_epoch(room(2), 0, true).unwrap();
    (dir, store)
}
#[test]
fn all_governance_tables_invalidate_own_stamp_but_not_known_foreign_room() {
    for kind in [
        T::GovRecords,
        T::GovPositions,
        T::GovSubjects,
        T::GovDependents,
        T::GovFrontiers,
        T::GovChains,
        T::GovCheckpoints,
        T::GovMemberCounts,
        T::GovAttestations,
        T::GovStubs,
    ] {
        let (_dir, store) = fixture();
        let one = store.mirror_governance_stamp(room(1)).unwrap();
        let two = store.mirror_governance_stamp(room(2)).unwrap();
        let mut foreign = RoomScopedIndexDelta::for_room(room(2));
        foreign.delete(kind, &[91; 64]);
        store.commit_room_scoped_index(&foreign).unwrap();
        assert_eq!(store.mirror_governance_stamp(room(1)).unwrap(), one);
        assert_ne!(store.mirror_governance_stamp(room(2)).unwrap(), two);
        let mut own = RoomScopedIndexDelta::for_room(room(1));
        own.delete(kind, &[92; 64]);
        store.commit_room_scoped_index_deferred(&own).unwrap();
        assert_ne!(store.mirror_governance_stamp(room(1)).unwrap(), one);
    }
}
#[test]
fn unknown_or_missing_room_governance_writes_cover_both_but_decrypt_writes_do_not() {
    for context in [None, Some(room(3))] {
        let (_dir, store) = fixture();
        let one = store.mirror_governance_stamp(room(1)).unwrap();
        let two = store.mirror_governance_stamp(room(2)).unwrap();
        let mut decrypt = context
            .map(RoomScopedIndexDelta::for_room)
            .unwrap_or_default();
        decrypt.put(T::Messages, &[91; 32], b"derived-current-view");
        store.commit_room_scoped_index(&decrypt).unwrap();
        assert_eq!(store.mirror_governance_stamp(room(1)).unwrap(), one);
        assert_eq!(store.mirror_governance_stamp(room(2)).unwrap(), two);
        let mut gov = context
            .map(RoomScopedIndexDelta::for_room)
            .unwrap_or_default();
        gov.put(
            T::GovSubjects,
            &[92; 64],
            b"external-governance-derived-row",
        );
        store.commit_room_scoped_index(&gov).unwrap();
        assert_ne!(store.mirror_governance_stamp(room(1)).unwrap(), one);
        assert_ne!(store.mirror_governance_stamp(room(2)).unwrap(), two);
    }
}
#[test]
fn bootstrap_exact_progress_and_revision_cas_invalidates_pre_missing_stamp() {
    let (_dir, store) = fixture();
    let old = store.mirror_governance_stamp(room(1)).unwrap();
    let progress = store.mirror_room_progress(room(1)).unwrap();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MIRROR_ROOM_PROGRESS)
        .unwrap()
        .remove(key(room(1)).as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(store.mirror_governance_stamp(room(1)).is_err());
    let mut wrong = progress.clone();
    wrong.complete = true;
    assert!(
        store
            .bootstrap_mirror_governance_fence(room(1), &wrong, 0)
            .is_err()
    );
    assert!(
        store
            .bootstrap_mirror_governance_fence(room(1), &progress, 1)
            .is_err()
    );
    store
        .bootstrap_mirror_governance_fence(room(1), &progress, 0)
        .unwrap();
    let fresh = store.mirror_governance_stamp(room(1)).unwrap();
    assert_ne!(fresh, old);
    store
        .bootstrap_mirror_governance_fence(room(1), &progress, 0)
        .unwrap();
    assert_eq!(store.mirror_governance_stamp(room(1)).unwrap(), fresh);
}
#[test]
fn old112_upgrade_preserves_epoch_interests_and_custody_without_room_scan_or_repair() {
    for corrupt in [false, true] {
        let (dir, store) = fixture();
        let progress = store.mirror_room_progress(room(1)).unwrap();
        let binding = MirrorContentBinding {
            content_id: hub_core::ids::ContentId::from_bytes([4; 32]),
            blob: crate::PhysicalBlobKey::from_bytes([5; 32]),
            exact_bytes: 17,
        };
        store
            .put_mirror_interest(room(1), progress.epoch, None, binding)
            .unwrap();
        store
            .physical_blobs()
            .add_owner(
                binding.blob,
                binding.exact_bytes,
                PhysicalBlobOwner {
                    kind: PhysicalBlobOwnerKind::ScopedAttachmentMirror(binding.content_id),
                },
                10,
            )
            .unwrap();
        let interest = store.mirror_interest_page(room(1), None, 64).unwrap();
        let owners = store.physical_blobs().owners(binding.blob, 10).unwrap();
        let record = store.physical_blobs().get(binding.blob).unwrap();
        let write = store.database().begin_write().unwrap();
        crate::schema_init::rewind_in_write(&write, 112);
        let mut table = write.open_table(schema::MIRROR_ROOM_PROGRESS).unwrap();
        table.remove(FORMAT).unwrap();
        table.remove(UNKNOWN).unwrap();
        table.remove(key(room(1)).as_slice()).unwrap();
        table.remove(key(room(2)).as_slice()).unwrap();
        if corrupt {
            table
                .insert(key(room(1)).as_slice(), b"corrupt-original".as_slice())
                .unwrap();
        }
        drop(table);
        write.commit().unwrap();
        drop(store);
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(store.schema_version().unwrap(), 121);
        assert_eq!(store.mirror_room_progress(room(1)).unwrap(), progress);
        assert_eq!(
            store.mirror_interest_page(room(1), None, 64).unwrap(),
            interest
        );
        assert_eq!(
            store.physical_blobs().owners(binding.blob, 10).unwrap(),
            owners
        );
        assert_eq!(store.physical_blobs().get(binding.blob).unwrap(), record);
        assert!(store.mirror_governance_stamp(room(1)).is_err());
        assert!(store.mirror_governance_stamp(room(2)).is_err());
        let result = store.bootstrap_mirror_governance_fence(room(1), &progress, 0);
        if corrupt {
            assert!(result.is_err());
        } else {
            result.unwrap();
        }
        drop(store);
        let reopened = Store::open(Some(dir.path())).unwrap();
        assert_eq!(
            reopened.mirror_interest_page(room(1), None, 64).unwrap(),
            interest
        );
        assert_eq!(
            reopened.physical_blobs().owners(binding.blob, 10).unwrap(),
            owners
        );
        if corrupt {
            let read = reopened.database().begin_read().unwrap();
            assert_eq!(
                read.open_table(schema::MIRROR_ROOM_PROGRESS)
                    .unwrap()
                    .get(key(room(1)).as_slice())
                    .unwrap()
                    .unwrap()
                    .value(),
                b"corrupt-original"
            );
        }
    }
}
