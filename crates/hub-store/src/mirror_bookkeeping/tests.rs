//! Bookkeeping/retention tests, not fabricated download or membership authority.
//! Physical owners are test-ledger fixtures; no blob GET or producer starts.
use super::*;
use crate::{PhysicalBlobOwner, PhysicalBlobOwnerKind};
fn room(n: u8) -> RoomId {
    RoomId::from_bytes([n; 32])
}
fn binding(n: u8) -> MirrorContentBinding {
    MirrorContentBinding {
        content_id: ContentId::from_bytes([n; 32]),
        blob: PhysicalBlobKey::from_bytes([n; 32]),
        exact_bytes: 100,
    }
}
fn cursor(n: u8) -> ScopedAttachmentReferenceCursor {
    let mut raw = [n; 98];
    raw[..2].copy_from_slice(&1u16.to_be_bytes());
    ScopedAttachmentReferenceCursor::decode(&raw).unwrap()
}
fn observed(epoch: u64, value: MirrorContentBinding) -> MirrorInterestObservation {
    MirrorInterestObservation {
        epoch,
        binding: value,
    }
}
fn physical(store: &Store, binding: MirrorContentBinding) {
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
}
fn revision(store: &Store, value: MirrorContentBinding) -> u64 {
    store
        .physical_blobs()
        .get(value.blob)
        .unwrap()
        .unwrap()
        .revision
}

#[test]
fn restart_and_cancellation_epochs_reject_stale_workers_and_preserve_interests() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let first = store.begin_mirror_epoch(room(1), 0, true).unwrap();
    store
        .put_mirror_interest(room(1), first.epoch, None, binding(1))
        .unwrap();
    store
        .advance_mirror_progress(room(1), first.epoch, None, cursor(1))
        .unwrap();
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    assert_eq!(
        store.mirror_room_progress(room(1)).unwrap().cursor,
        Some(cursor(1))
    );
    let restarted = store
        .begin_mirror_epoch(room(1), first.epoch, true)
        .unwrap();
    assert!(restarted.cursor.is_none());
    assert_eq!(
        store
            .mirror_interest_page(room(1), None, 64)
            .unwrap()
            .interests,
        vec![observed(first.epoch, binding(1))]
    );
    assert!(matches!(
        store.remove_mirror_interest(room(1), first.epoch, observed(first.epoch, binding(1))),
        Err(MirrorBookkeepingError::Conflict)
    ));
    assert!(matches!(
        store.advance_mirror_progress(room(1), first.epoch, Some(cursor(1)), cursor(2)),
        Err(MirrorBookkeepingError::Conflict)
    ));
    let off = store
        .begin_mirror_epoch(room(1), restarted.epoch, false)
        .unwrap();
    assert!(matches!(
        store.put_mirror_interest(
            room(1),
            off.epoch,
            Some(observed(first.epoch, binding(1))),
            binding(1)
        ),
        Err(MirrorBookkeepingError::Closed)
    ));
    store
        .remove_mirror_interest(room(1), off.epoch, observed(first.epoch, binding(1)))
        .unwrap();
}

#[test]
fn shared_room_interest_and_new_unreconciled_rooms_prevent_early_downgrade() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let value = binding(1);
    physical(&store, value);
    for r in [room(1), room(2)] {
        let epoch = store.begin_mirror_epoch(r, 0, true).unwrap().epoch;
        store.put_mirror_interest(r, epoch, None, value).unwrap();
        store.finish_mirror_reconcile(r, epoch, None).unwrap();
    }
    let off = store.begin_mirror_epoch(room(1), 1, false).unwrap();
    store
        .remove_mirror_interest(room(1), off.epoch, observed(1, value))
        .unwrap();
    assert!(matches!(
        store.try_downgrade_uninterested_mirror(value, revision(&store, value), 11),
        Err(MirrorBookkeepingError::Retained)
    ));
    let off = store.begin_mirror_epoch(room(2), 1, false).unwrap();
    store
        .remove_mirror_interest(room(2), off.epoch, observed(1, value))
        .unwrap();
    let new = store.begin_mirror_epoch(room(3), 0, true).unwrap();
    // This room's references have not been enumerated: even no known interest
    // is not yet permission to remove the physical mirror owner.
    assert!(matches!(
        store.try_downgrade_uninterested_mirror(value, revision(&store, value), 11),
        Err(MirrorBookkeepingError::Retained)
    ));
    store
        .finish_mirror_reconcile(room(3), new.epoch, None)
        .unwrap();
    store
        .try_downgrade_uninterested_mirror(value, revision(&store, value), 11)
        .unwrap();
    let owners = store.physical_blobs().owners(value.blob, 10).unwrap();
    assert!(
        owners.iter().any(
            |owner| owner.kind == PhysicalBlobOwnerKind::ScopedAttachmentCopy(value.content_id)
        )
    );
    assert!(
        !owners
            .iter()
            .any(|owner| owner.kind
                == PhysicalBlobOwnerKind::ScopedAttachmentMirror(value.content_id))
    );
}

#[test]
fn physical_revision_race_cannot_remove_custody_or_other_upload_owners() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let value = binding(1);
    physical(&store, value);
    let old = revision(&store, value);
    let other = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachment(ContentId::from_bytes([2; 32])),
    };
    store
        .physical_blobs()
        .add_owner(value.blob, value.exact_bytes, other.clone(), 11)
        .unwrap();
    let before = store.physical_blobs().owners(value.blob, 10).unwrap();
    assert!(matches!(
        store.try_downgrade_uninterested_mirror(value, old, 12),
        Err(MirrorBookkeepingError::Physical(_))
    ));
    assert_eq!(
        store.physical_blobs().owners(value.blob, 10).unwrap(),
        before
    );
    store
        .try_downgrade_uninterested_mirror(value, revision(&store, value), 12)
        .unwrap();
    assert!(
        store
            .physical_blobs()
            .owners(value.blob, 10)
            .unwrap()
            .contains(&other)
    );
}

#[test]
fn exact_binding_progress_and_finish_cas_are_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let epoch = store.begin_mirror_epoch(room(1), 0, true).unwrap().epoch;
    store
        .put_mirror_interest(room(1), epoch, None, binding(1))
        .unwrap();
    let mut collision = binding(1);
    collision.exact_bytes = 101;
    let other = store.begin_mirror_epoch(room(2), 0, true).unwrap().epoch;
    assert!(matches!(
        store.put_mirror_interest(room(2), other, None, collision),
        Err(MirrorBookkeepingError::Conflict)
    ));
    assert!(
        store
            .mirror_interest_page(room(2), None, 64)
            .unwrap()
            .interests
            .is_empty()
    );
    assert!(matches!(
        store.remove_mirror_interest(room(1), epoch, observed(epoch, collision)),
        Err(MirrorBookkeepingError::Conflict)
    ));
    store
        .advance_mirror_progress(room(1), epoch, None, cursor(2))
        .unwrap();
    assert!(matches!(
        store.advance_mirror_progress(room(1), epoch, Some(cursor(2)), cursor(1)),
        Err(MirrorBookkeepingError::Conflict)
    ));
    assert!(matches!(
        store.finish_mirror_reconcile(room(1), epoch, None),
        Err(MirrorBookkeepingError::Conflict)
    ));
    store
        .finish_mirror_reconcile(room(1), epoch, Some(cursor(2)))
        .unwrap();
    assert!(matches!(
        store.put_mirror_interest(
            room(1),
            epoch,
            Some(observed(epoch, binding(1))),
            binding(1)
        ),
        Err(MirrorBookkeepingError::Closed)
    ));
    assert!(matches!(
        store.remove_mirror_interest(room(1), epoch, observed(epoch, binding(1))),
        Err(MirrorBookkeepingError::Closed)
    ));
}

#[test]
fn cleanup_pages_are_bounded_and_resume_after_deleted_interests() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let epoch = store.begin_mirror_epoch(room(1), 0, true).unwrap().epoch;
    for n in 1..=70 {
        store
            .put_mirror_interest(room(1), epoch, None, binding(n))
            .unwrap();
    }
    let off = store
        .begin_mirror_epoch(room(1), epoch, false)
        .unwrap()
        .epoch;
    let first = store
        .mirror_interest_page(room(1), None, usize::MAX)
        .unwrap();
    assert_eq!(first.interests.len(), 64);
    assert!(first.has_more);
    for value in &first.interests {
        store.remove_mirror_interest(room(1), off, *value).unwrap();
    }
    let last = store
        .mirror_interest_page(room(1), first.after, 64)
        .unwrap();
    assert_eq!(last.interests.len(), 6);
    assert!(!last.has_more);
    assert_eq!(last.interests[0], observed(epoch, binding(65)));
}

#[test]
fn aborted_bidirectional_interest_write_leaves_no_row() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let epoch = store.begin_mirror_epoch(room(1), 0, true).unwrap().epoch;
    {
        let write = store.database().begin_write().unwrap();
        let value = binding(1);
        let key = pair(room(1).as_bytes(), value.content_id.as_bytes());
        let reverse = pair(value.content_id.as_bytes(), room(1).as_bytes());
        let row = InterestRow {
            version: 1,
            epoch,
            binding: value,
        };
        write
            .open_table(schema::MIRROR_ROOM_INTERESTS)
            .unwrap()
            .insert(key.as_slice(), encode(&key, &row).unwrap().as_slice())
            .unwrap();
        write
            .open_table(schema::MIRROR_CONTENT_INTERESTS)
            .unwrap()
            .insert(
                reverse.as_slice(),
                encode(&reverse, &row).unwrap().as_slice(),
            )
            .unwrap();
        // Both tables roll back together.
    }
    assert!(
        store
            .mirror_interest_page(room(1), None, 64)
            .unwrap()
            .interests
            .is_empty()
    );
    store
        .put_mirror_interest(room(1), epoch, None, binding(1))
        .unwrap();
}

#[test]
fn corrupt_or_missing_control_never_silently_allows_downgrade() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let value = binding(1);
    physical(&store, value);
    store.begin_mirror_epoch(room(1), 0, true).unwrap();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MIRROR_ROOM_PROGRESS)
        .unwrap()
        .remove(CONTROL)
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        store.try_downgrade_uninterested_mirror(value, revision(&store, value), 11),
        Err(MirrorBookkeepingError::Corrupt)
    ));
    let encoded = encode(CONTROL, &0u64).unwrap();
    assert!(decode::<u64>(b"other", &encoded).is_err());
    assert!(decode::<u64>(CONTROL, &encoded[..encoded.len() - 1]).is_err());
    assert!(decode::<u64>(CONTROL, &[]).is_err());
}

#[test]
fn renewed_same_binding_interest_rejects_cleanup_using_an_older_observation() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let first = store.begin_mirror_epoch(room(1), 0, true).unwrap();
    store
        .put_mirror_interest(room(1), first.epoch, None, binding(1))
        .unwrap();
    let old = store
        .mirror_interest_page(room(1), None, 1)
        .unwrap()
        .interests[0];
    let next = store
        .begin_mirror_epoch(room(1), first.epoch, true)
        .unwrap();
    store
        .put_mirror_interest(room(1), next.epoch, Some(old), binding(1))
        .unwrap();
    assert!(matches!(
        store.remove_mirror_interest(room(1), next.epoch, old),
        Err(MirrorBookkeepingError::Conflict),
    ));
    assert!(matches!(
        store.put_mirror_interest(room(1), next.epoch, Some(old), binding(1)),
        Err(MirrorBookkeepingError::Conflict),
    ));
    let fresh = store
        .mirror_interest_page(room(1), None, 1)
        .unwrap()
        .interests[0];
    assert_eq!(fresh.epoch, next.epoch);
    assert_eq!(fresh.binding, old.binding);
    let off = store
        .begin_mirror_epoch(room(1), next.epoch, false)
        .unwrap();
    // Off cleanup legitimately consumes a row from the prior enabled epoch,
    // but it must name the exact row that it observed.
    store
        .remove_mirror_interest(room(1), off.epoch, fresh)
        .unwrap();
    assert!(
        store
            .mirror_interest_page(room(1), None, 1)
            .unwrap()
            .interests
            .is_empty()
    );
}

#[test]
fn additive_108_migration_starts_empty_without_resetting_existing_state() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    {
        let write = store.database().begin_write().unwrap();
        crate::schema_init::rewind_in_write(&write, 107);
        // Same opaque diagnostic preservation pattern as schema baseline tests.
        write
            .open_table(schema::LOCAL_DIAGNOSTICS)
            .unwrap()
            .insert(&[251][..], &[9, 8, 7][..])
            .unwrap();
        write.commit().unwrap();
    }
    drop(store);
    crate::schema_init::fail_next_migration();
    assert!(Store::open(Some(dir.path())).is_err());
    let store = Store::open(Some(dir.path())).unwrap();
    assert_eq!(crate::CURRENT_SCHEMA_VERSION, 112);
    assert_eq!(
        store.mirror_room_progress(room(1)).unwrap(),
        MirrorRoomProgress::default()
    );
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::LOCAL_DIAGNOSTICS)
            .unwrap()
            .get(&[251][..])
            .unwrap()
            .unwrap()
            .value(),
        &[9, 8, 7]
    );
}
