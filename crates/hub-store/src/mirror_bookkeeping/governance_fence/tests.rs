//! Stamp invalidation tests; no actor/ACL permission is asserted.
use super::*;
use crate::{RoomScopedIndexDelta, RoomScopedIndexTable as T};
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
fn unknown_room_governance_writes_cover_both_but_never_mirrored_and_decrypt_writes_do_not() {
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
        if context.is_none() {
            assert_ne!(store.mirror_governance_stamp(room(1)).unwrap(), one);
            assert_ne!(store.mirror_governance_stamp(room(2)).unwrap(), two);
            continue;
        }
        // A room never mirrored has no stamp to cover; a busy one never disturbs the others.
        assert_eq!(store.mirror_governance_stamp(room(1)).unwrap(), one);
        assert_eq!(store.mirror_governance_stamp(room(2)).unwrap(), two);
        // Its first mirror epoch creates its counter and covers every earlier stamp once.
        store.begin_mirror_epoch(room(3), 0, true).unwrap();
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
