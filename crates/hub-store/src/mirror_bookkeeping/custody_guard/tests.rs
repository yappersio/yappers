//! Tests of final conditional retention/CAS, not ACL proof fabrication.
//! Synthetic rows/ledger fixtures are never asserted to grant a read or GET.
use super::*;
use crate::{PhysicalBlobOwnerKind, RoomScopedIndexDelta, RoomScopedIndexTable};
fn target() -> MirrorSourceTarget {
    MirrorSourceTarget {
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        local_account_id: AccountId::from_bytes([3; 32]),
        create_operation_id: RoomOperationId::from_bytes([4; 32]),
        origin_operation_id: RoomOperationId::from_bytes([5; 32]),
    }
}
fn binding() -> MirrorContentBinding {
    MirrorContentBinding {
        content_id: ContentId::from_bytes([6; 32]),
        blob: PhysicalBlobKey::from_bytes([7; 32]),
        exact_bytes: 100,
    }
}
fn topic() -> hub_core::ids::RoomScopeId {
    derive_room_scope_id(&RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        room_id: target().room_id,
        channel_id: Some(target().channel_id),
        subject_account_id: None,
        authority_grant_id: None,
    })
    .unwrap()
}
fn sources(store: &Store) {
    let t = target();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::GOVERNANCE_FRONTIER)
        .unwrap()
        .insert(
            t.local_account_id.as_bytes().as_slice(),
            b"authority-input".as_slice(),
        )
        .unwrap();
    for (kind, key, value) in [
        (
            InputTable::Content,
            content_key(t.create_operation_id).to_vec(),
            b"target".to_vec(),
        ),
        (
            InputTable::Content,
            content_key(t.origin_operation_id).to_vec(),
            b"origin".to_vec(),
        ),
        (
            InputTable::Messages,
            messages_key(t.create_operation_id).to_vec(),
            b"current".to_vec(),
        ),
        (
            InputTable::PayloadRefs,
            message_payload_refs_key(t.create_operation_id).to_vec(),
            b"refs".to_vec(),
        ),
        (
            InputTable::AttachmentRefs,
            attachment_refs_key(topic(), t.origin_operation_id, t.create_operation_id).to_vec(),
            Vec::new(),
        ),
    ] {
        let physical = kind.physical();
        physical
            .insert(
                &mut write.open_table(physical.definition()).unwrap(),
                &key,
                &value,
            )
            .unwrap();
    }
    write.commit().unwrap();
}
fn copy(store: &Store) {
    let b = binding();
    store
        .physical_blobs()
        .add_owner(
            b.blob,
            b.exact_bytes,
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(b.content_id),
            },
            10,
        )
        .unwrap();
}
fn revision(store: &Store) -> u64 {
    store
        .physical_blobs()
        .get(binding().blob)
        .unwrap()
        .unwrap()
        .revision
}
/// The room's admission revision, which a fence bootstrap compares.
fn admission_revision(store: &Store) -> u64 {
    let read = store.database().begin_read().unwrap();
    crate::room_scoped_admission::room_revision(
        &read.open_table(schema::ROOM_SCOPED_CHAIN_ROWS).unwrap(),
        target().room_id,
    )
    .unwrap()
}
/// Bootstraps the room's fences as the cached worker does at an epoch start.
fn bootstrap(store: &Store, progress: &MirrorRoomProgress) -> Result<(), MirrorBookkeepingError> {
    store
        .bootstrap_cached_mirror_fences(target().room_id, progress, admission_revision(store))
        .map(|_| ())
}
fn snapshot(store: &Store) -> MirrorCustodySourceSnapshot {
    store
        .capture_mirror_custody_source(target(), binding(), &[])
        .unwrap()
}
fn fixture() -> (tempfile::TempDir, Store, u64) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    sources(&store);
    copy(&store);
    let epoch = store
        .begin_mirror_epoch(target().room_id, 0, true)
        .unwrap()
        .epoch;
    (dir, store, epoch)
}

#[test]
fn source_capture_is_not_a_grant_and_each_exact_derived_row_is_rechecked() {
    for kind in [
        InputTable::Content,
        InputTable::Messages,
        InputTable::PayloadRefs,
        InputTable::AttachmentRefs,
    ] {
        let (_dir, store, epoch) = fixture();
        let before = snapshot(&store);
        let row = before
            .rows
            .iter()
            .find(|row| row.table == kind)
            .unwrap()
            .clone();
        // Deliberately bypass the index hook to prove exact-row CAS independently.
        let write = store.database().begin_write().unwrap();
        let physical = kind.physical();
        physical
            .insert(
                &mut write.open_table(physical.definition()).unwrap(),
                &row.key,
                b"changed",
            )
            .unwrap();
        write.commit().unwrap();
        assert!(matches!(
            store.promote_cached_mirror_interest_guarded(
                target().room_id,
                epoch,
                None,
                &before,
                revision(&store),
                11,
                true
            ),
            Err(MirrorBookkeepingError::SourceChanged)
        ));
        assert!(
            store
                .mirror_interest_page(target().room_id, None, 1)
                .unwrap()
                .interests
                .is_empty()
        );
        assert!(
            store
                .physical_blobs()
                .owners(binding().blob, 10)
                .unwrap()
                .iter()
                .any(|owner| owner.kind
                    == PhysicalBlobOwnerKind::ScopedAttachmentCopy(binding().content_id))
        );
    }
}

#[test]
fn epoch_change_and_physical_cas_failure_cannot_leak_a_promoted_owner_or_interest() {
    let (_dir, store, epoch) = fixture();
    let source = snapshot(&store);
    assert!(
        store
            .promote_cached_mirror_interest_guarded(
                target().room_id,
                epoch,
                None,
                &source,
                revision(&store) + 1,
                11,
                true
            )
            .is_err()
    );
    assert!(
        store
            .mirror_interest_page(target().room_id, None, 1)
            .unwrap()
            .interests
            .is_empty()
    );
    store
        .begin_mirror_epoch(target().room_id, epoch, false)
        .unwrap();
    assert!(matches!(
        store.promote_cached_mirror_interest_guarded(
            target().room_id,
            epoch,
            None,
            &source,
            revision(&store),
            11,
            true
        ),
        Err(MirrorBookkeepingError::Conflict)
    ));
    assert!(
        store
            .mirror_interest_page(target().room_id, None, 1)
            .unwrap()
            .interests
            .is_empty()
    );
}

#[test]
fn local_and_declared_peer_authority_input_races_do_not_reuse_proof_capture() {
    for peer in [false, true] {
        let (_dir, store, epoch) = fixture();
        let account = AccountId::from_bytes([8; 32]);
        let source = store
            .capture_mirror_custody_source(
                target(),
                binding(),
                if peer {
                    std::slice::from_ref(&account)
                } else {
                    &[]
                },
            )
            .unwrap();
        let write = store.database().begin_write().unwrap();
        if peer {
            write
                .open_table(schema::PEER_GOVERNANCE_FRONTIER)
                .unwrap()
                .insert(
                    crate::peer_governance::frontier_key(target().local_account_id, account)
                        .as_slice(),
                    b"new-peer-input".as_slice(),
                )
                .unwrap();
        } else {
            write
                .open_table(schema::GOVERNANCE_FRONTIER)
                .unwrap()
                .insert(
                    target().local_account_id.as_bytes().as_slice(),
                    b"new-local-input".as_slice(),
                )
                .unwrap();
        }
        write.commit().unwrap();
        assert!(matches!(
            store.promote_cached_mirror_interest_guarded(
                target().room_id,
                epoch,
                None,
                &source,
                revision(&store),
                11,
                true
            ),
            Err(MirrorBookkeepingError::SourceChanged)
        ));
    }
}

#[test]
fn ordinary_index_only_commit_changes_fence_and_refuses_stale_scan_finish() {
    let (_dir, store, epoch) = fixture();
    let source = snapshot(&store);
    let room_before = store.room_scoped_revision(target().room_id).unwrap();
    let mut delta = RoomScopedIndexDelta::default();
    delta.put(
        RoomScopedIndexTable::AttachmentRefs,
        attachment_refs_key(
            topic(),
            RoomOperationId::from_bytes([19; 32]),
            RoomOperationId::from_bytes([20; 32]),
        )
        .as_slice(),
        &[],
    );
    store.commit_room_scoped_index_deferred(&delta).unwrap();
    assert_eq!(
        store.room_scoped_revision(target().room_id).unwrap(),
        room_before
    );
    assert!(matches!(
        store.finish_mirror_reconcile_guarded(target().room_id, epoch, None, &source),
        Err(MirrorBookkeepingError::SourceChanged)
    ));
    assert!(
        !store
            .mirror_room_progress(target().room_id)
            .unwrap()
            .complete
    );
}

#[test]
fn current_room_revision_is_checked_inside_the_final_writer() {
    let (_dir, store, epoch) = fixture();
    let before = snapshot(&store);
    let write = store.database().begin_write().unwrap();
    crate::room_scoped_admission::set_room_revision(
        &mut write.open_table(schema::ROOM_SCOPED_CHAIN_ROWS).unwrap(),
        target().room_id,
        before.room_revision + 1,
    )
    .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        store.promote_cached_mirror_interest_guarded(
            target().room_id,
            epoch,
            None,
            &before,
            revision(&store),
            11,
            true
        ),
        Err(MirrorBookkeepingError::SourceChanged),
    ));
    assert!(
        store
            .mirror_interest_page(target().room_id, None, 1)
            .unwrap()
            .interests
            .is_empty()
    );
}

#[test]
fn cached_promotion_renews_existing_mirror_and_guarded_off_downgrade_rechecks_epoch() {
    let (_dir, store, epoch) = fixture();
    let source = snapshot(&store);
    store
        .promote_cached_mirror_interest_guarded(
            target().room_id,
            epoch,
            None,
            &source,
            revision(&store),
            11,
            true,
        )
        .unwrap();
    let old = store
        .mirror_interest_page(target().room_id, None, 1)
        .unwrap()
        .interests[0];
    let next = store
        .begin_mirror_epoch(target().room_id, epoch, true)
        .unwrap()
        .epoch;
    let same_revision = revision(&store);
    store
        .promote_cached_mirror_interest_guarded(
            target().room_id,
            next,
            Some(old),
            &snapshot(&store),
            same_revision,
            12,
            true,
        )
        .unwrap();
    assert_eq!(
        revision(&store),
        same_revision,
        "renewal leaves existing physical Mirror custody intact"
    );
    let fresh = store
        .mirror_interest_page(target().room_id, None, 1)
        .unwrap()
        .interests[0];
    let off = store
        .begin_mirror_epoch(target().room_id, next, false)
        .unwrap()
        .epoch;
    store
        .remove_mirror_interest(target().room_id, off, fresh)
        .unwrap();
    let source = snapshot(&store);
    let replacement = store
        .begin_mirror_epoch(target().room_id, off, true)
        .unwrap()
        .epoch;
    assert!(matches!(
        store.downgrade_uninterested_mirror_guarded(
            target().room_id,
            off,
            &source,
            revision(&store),
            13
        ),
        Err(MirrorBookkeepingError::Conflict)
    ));
    let final_off = store
        .begin_mirror_epoch(target().room_id, replacement, false)
        .unwrap()
        .epoch;
    store
        .downgrade_uninterested_mirror_guarded(
            target().room_id,
            final_off,
            &snapshot(&store),
            revision(&store),
            13,
        )
        .unwrap();
    assert!(
        store
            .physical_blobs()
            .owners(binding().blob, 10)
            .unwrap()
            .iter()
            .any(|owner| owner.kind
                == PhysicalBlobOwnerKind::ScopedAttachmentCopy(binding().content_id))
    );
}

#[test]
fn corrupt_or_missing_fence_disables_mirror_but_ordinary_index_commit_still_succeeds() {
    for absent in [false, true] {
        let (dir, store, _epoch) = fixture();
        let write = store.database().begin_write().unwrap();
        {
            let mut states = write.open_table(schema::MIRROR_ROOM_PROGRESS).unwrap();
            if absent {
                states.remove(INDEX_FENCE).unwrap();
            } else {
                states.insert(INDEX_FENCE, b"corrupt".as_slice()).unwrap();
            }
        }
        write.commit().unwrap();
        let key = messages_key(RoomOperationId::from_bytes([29; 32]));
        let mut delta = RoomScopedIndexDelta::default();
        delta.put(RoomScopedIndexTable::Messages, &key, b"ordinary");
        store.commit_room_scoped_index(&delta).unwrap();
        assert_eq!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::Messages, &key)
                .unwrap(),
            Some(b"ordinary".to_vec())
        );
        assert!(
            store
                .capture_mirror_custody_source(target(), binding(), &[])
                .is_err()
        );
        drop(store);
        let reopened = Store::open(Some(dir.path())).unwrap();
        assert_eq!(
            reopened
                .room_scoped_index_get(RoomScopedIndexTable::Messages, &key)
                .unwrap(),
            Some(b"ordinary".to_vec())
        );
        assert!(
            reopened
                .capture_mirror_custody_source(target(), binding(), &[])
                .is_err()
        );
    }
}

#[test]
fn own_release_does_not_remove_standing_mirror_interest_retention() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    sources(&store);
    store.set_storage_budget(crate::physical_blobs::budget::StorageBudget::Fixed(0));
    let b = binding();
    let own = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachment(b.content_id),
    };
    let mirror = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachmentMirror(b.content_id),
    };
    store
        .physical_blobs()
        .add_owner(b.blob, b.exact_bytes, own.clone(), 10)
        .unwrap();
    let epoch = store
        .begin_mirror_epoch(target().room_id, 0, true)
        .unwrap()
        .epoch;
    let source = snapshot(&store);
    let own_revision = revision(&store);
    // Own+Mirror addition still requires exact physical revision in the writer.
    assert!(
        store
            .promote_cached_mirror_interest_guarded(
                target().room_id,
                epoch,
                None,
                &source,
                own_revision + 1,
                11,
                true
            )
            .is_err()
    );
    assert_eq!(
        store.physical_blobs().owners(b.blob, 10).unwrap(),
        vec![own.clone()]
    );
    assert!(
        store
            .mirror_interest_page(target().room_id, None, 1)
            .unwrap()
            .interests
            .is_empty()
    );
    store
        .promote_cached_mirror_interest_guarded(
            target().room_id,
            epoch,
            None,
            &source,
            own_revision,
            11,
            true,
        )
        .unwrap();
    let owners = store.physical_blobs().owners(b.blob, 10).unwrap();
    assert!(owners.contains(&own) && owners.contains(&mirror));
    let interest = store
        .mirror_interest_page(target().room_id, None, 1)
        .unwrap()
        .interests[0];
    store
        .physical_blobs()
        .remove_owner(b.blob, b.exact_bytes, &own, 12)
        .unwrap();
    store.enforce_storage_budget(13).unwrap();
    assert!(store.physical_blobs().is_held(b.blob).unwrap());
    assert_eq!(
        store.physical_blobs().owners(b.blob, 10).unwrap(),
        vec![mirror]
    );
    assert_eq!(
        store
            .mirror_interest_page(target().room_id, None, 1)
            .unwrap()
            .interests[0],
        interest
    );
    assert!(
        store
            .physical_blobs()
            .get(b.blob)
            .unwrap()
            .unwrap()
            .eligible_after_ms
            .is_none()
    );
    let storage = store.health().unwrap().storage;
    assert_eq!(storage.own_bytes, b.exact_bytes);
    assert_eq!(storage.cache_bytes, 0);
}

#[test]
fn known_foreign_room_writes_do_not_stale_but_same_and_unknown_writes_do() {
    for (context, path, stale) in [
        (Some(RoomId::from_bytes([90; 32])), 0, false),
        (Some(target().room_id), 0, true),
        (Some(target().room_id), 1, true),
        (Some(target().room_id), 2, true),
        (None, 0, true),
    ] {
        let (_dir, store, epoch) = fixture();
        let foreign = RoomId::from_bytes([90; 32]);
        store.begin_mirror_epoch(foreign, 0, true).unwrap();
        let source = snapshot(&store);
        let mut delta = context
            .map(RoomScopedIndexDelta::for_room)
            .unwrap_or_default();
        delta.put(
            RoomScopedIndexTable::Messages,
            &messages_key(RoomOperationId::from_bytes([91; 32])),
            b"index-only",
        );
        match path {
            1 => store.commit_room_scoped_index_deferred(&delta).unwrap(),
            2 => {
                let batch = crate::RoomScopedAdmissionBatch {
                    room_id: target().room_id,
                    operations: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
                    objects: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
                    index: delta,
                    deletion_work: false,
                    key_bundle_listings: Vec::new(),
                };
                let before = store.room_scoped_revision(target().room_id).unwrap();
                store.commit_room_scoped_admission(&batch, 64).unwrap();
                assert_eq!(
                    store.room_scoped_revision(target().room_id).unwrap(),
                    before
                );
            }
            _ => store.commit_room_scoped_index(&delta).unwrap(),
        }
        let result = store.promote_cached_mirror_interest_guarded(
            target().room_id,
            epoch,
            None,
            &source,
            revision(&store),
            11,
            true,
        );
        if stale {
            assert!(matches!(result, Err(MirrorBookkeepingError::SourceChanged)));
            assert!(
                store
                    .mirror_interest_page(target().room_id, None, 64)
                    .unwrap()
                    .interests
                    .is_empty()
            );
        } else {
            result.unwrap();
        }
    }
}

#[test]
fn missing_foreign_counter_leaves_captures_but_mixed_delta_keeps_global_coverage() {
    for mixed in [false, true] {
        let (_dir, store, epoch) = fixture();
        let foreign = RoomId::from_bytes([90; 32]);
        if mixed {
            store.begin_mirror_epoch(foreign, 0, true).unwrap();
        }
        let source = snapshot(&store);
        let mut delta = RoomScopedIndexDelta::for_room(foreign);
        delta.put(
            RoomScopedIndexTable::Messages,
            &messages_key(RoomOperationId::from_bytes([91; 32])),
            b"foreign",
        );
        if mixed {
            let mut own = RoomScopedIndexDelta::for_room(target().room_id);
            own.put(
                RoomScopedIndexTable::Messages,
                &messages_key(RoomOperationId::from_bytes([92; 32])),
                b"own",
            );
            delta.extend(own);
            assert_eq!(delta.room_context(), None);
        }
        store.commit_room_scoped_index(&delta).unwrap();
        let finished =
            store.finish_mirror_reconcile_guarded(target().room_id, epoch, None, &source);
        if mixed {
            assert!(matches!(
                finished,
                Err(MirrorBookkeepingError::SourceChanged)
            ));
        } else {
            // A room never mirrored has no capture to cover: its writes move no fence.
            finished.unwrap();
        }
    }
}

#[test]
fn bootstrap_requires_exact_progress_and_invalidates_pre_missing_proof() {
    let (_dir, store, epoch) = fixture();
    let old = snapshot(&store);
    let progress = store.mirror_room_progress(target().room_id).unwrap();
    let key = room_fence_key(target().room_id);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MIRROR_ROOM_PROGRESS)
        .unwrap()
        .remove(key.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(
        store
            .capture_mirror_custody_source(target(), binding(), &[])
            .is_err()
    );
    let mut wrong = progress.clone();
    wrong.complete = true;
    assert!(matches!(
        bootstrap(&store, &wrong),
        Err(MirrorBookkeepingError::Conflict)
    ));
    bootstrap(&store, &progress).unwrap();
    assert!(matches!(
        store.finish_mirror_reconcile_guarded(target().room_id, epoch, None, &old),
        Err(MirrorBookkeepingError::SourceChanged)
    ));
    let current = snapshot(&store);
    bootstrap(&store, &progress).unwrap();
    assert!(current == snapshot(&store));
    store
        .promote_cached_mirror_interest_guarded(
            target().room_id,
            epoch,
            None,
            &current,
            revision(&store),
            11,
            true,
        )
        .unwrap();
}

#[test]
fn corrupt_room_counter_never_resets_and_does_not_block_ordinary_index() {
    let (dir, store, _epoch) = fixture();
    let progress = store.mirror_room_progress(target().room_id).unwrap();
    let key = room_fence_key(target().room_id);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MIRROR_ROOM_PROGRESS)
        .unwrap()
        .insert(key.as_slice(), b"malformed-room-counter".as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(bootstrap(&store, &progress).is_err());
    let mut delta = RoomScopedIndexDelta::for_room(target().room_id);
    delta.put(
        RoomScopedIndexTable::Messages,
        &messages_key(RoomOperationId::from_bytes([91; 32])),
        b"ordinary",
    );
    store.commit_room_scoped_index(&delta).unwrap();
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    assert!(
        store
            .capture_mirror_custody_source(target(), binding(), &[])
            .is_err()
    );
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MIRROR_ROOM_PROGRESS)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        b"malformed-room-counter"
    );
}

#[test]
fn contextless_writer_invalidates_captures_for_both_ready_rooms() {
    let (_dir, store, epoch) = fixture();
    let foreign = RoomId::from_bytes([90; 32]);
    let other_epoch = store.begin_mirror_epoch(foreign, 0, true).unwrap().epoch;
    let own = snapshot(&store);
    let foreign_source = store
        .capture_mirror_custody_source(
            MirrorSourceTarget {
                room_id: foreign,
                ..target()
            },
            binding(),
            &[],
        )
        .unwrap();
    let mut unknown = RoomScopedIndexDelta::default();
    unknown.put(
        RoomScopedIndexTable::Messages,
        &messages_key(RoomOperationId::from_bytes([91; 32])),
        b"unannotated",
    );
    store.commit_room_scoped_index(&unknown).unwrap();
    for (room, epoch, source) in [
        (target().room_id, epoch, &own),
        (foreign, other_epoch, &foreign_source),
    ] {
        assert!(matches!(
            store.finish_mirror_reconcile_guarded(room, epoch, None, source),
            Err(MirrorBookkeepingError::SourceChanged)
        ));
    }
}

#[test]
fn cached_cleanup_old_observation_cannot_remove_a_real_renewed_interest() {
    let (_dir, store, epoch) = fixture();
    let source = snapshot(&store);
    store
        .promote_cached_mirror_interest_guarded(
            target().room_id,
            epoch,
            None,
            &source,
            revision(&store),
            11,
            true,
        )
        .unwrap();
    let old = store
        .mirror_interest_observation(target().room_id, binding().content_id)
        .unwrap()
        .unwrap();
    let next = store
        .begin_mirror_epoch(target().room_id, epoch, true)
        .unwrap()
        .epoch;
    let source = snapshot(&store);
    store
        .promote_cached_mirror_interest_guarded(
            target().room_id,
            next,
            Some(old),
            &source,
            revision(&store),
            12,
            true,
        )
        .unwrap();
    store
        .finish_mirror_reconcile_guarded(target().room_id, next, None, &source)
        .unwrap();
    let good = store
        .mirror_interest_observation(target().room_id, binding().content_id)
        .unwrap();
    let owners = store.physical_blobs().owners(binding().blob, 10).unwrap();
    assert!(matches!(
        store.retire_old_cached_mirror_interest_guarded(
            target().room_id,
            next,
            old,
            &source,
            revision(&store),
            13
        ),
        Err(MirrorBookkeepingError::Conflict)
    ));
    assert_eq!(
        store
            .mirror_interest_observation(target().room_id, binding().content_id)
            .unwrap(),
        good
    );
    assert_eq!(
        store.physical_blobs().owners(binding().blob, 10).unwrap(),
        owners
    );
}

#[test]
fn cached_cleanup_keeps_last_durable_candidate_until_other_room_completes() {
    let (_dir, store, epoch) = fixture();
    let source = snapshot(&store);
    store
        .promote_cached_mirror_interest_guarded(
            target().room_id,
            epoch,
            None,
            &source,
            revision(&store),
            11,
            true,
        )
        .unwrap();
    let old = store
        .mirror_interest_observation(target().room_id, binding().content_id)
        .unwrap()
        .unwrap();
    let next = store
        .begin_mirror_epoch(target().room_id, epoch, true)
        .unwrap()
        .epoch;
    let source = snapshot(&store);
    store
        .finish_mirror_reconcile_guarded(target().room_id, next, None, &source)
        .unwrap();
    let other = RoomId::from_bytes([201; 32]);
    let other_epoch = store.begin_mirror_epoch(other, 0, true).unwrap().epoch;
    let source = snapshot(&store); // capture AFTER the legacy-room unknown-fence bootstrap
    let owners = store.physical_blobs().owners(binding().blob, 10).unwrap();
    assert!(matches!(
        store.retire_old_cached_mirror_interest_guarded(
            target().room_id,
            next,
            old,
            &source,
            revision(&store),
            12
        ),
        Err(MirrorBookkeepingError::Retained)
    ));
    assert_eq!(
        store
            .mirror_interest_observation(target().room_id, binding().content_id)
            .unwrap(),
        Some(old)
    );
    assert_eq!(
        store.physical_blobs().owners(binding().blob, 10).unwrap(),
        owners
    );
    // Ending the other room's pending epoch makes this same durable candidate retryable.
    store.begin_mirror_epoch(other, other_epoch, false).unwrap();
    // A V2 enabled interest also needs the exact full-row input. The legacy
    // observation cannot bypass its newer provenance even after that room ends.
    assert!(matches!(
        store.retire_old_cached_mirror_interest_guarded(
            target().room_id,
            next,
            old,
            &source,
            revision(&store),
            13,
        ),
        Err(MirrorBookkeepingError::Retained)
    ));
    assert_eq!(
        store
            .mirror_interest_observation(target().room_id, binding().content_id)
            .unwrap(),
        Some(old)
    );
    assert_eq!(
        store.physical_blobs().owners(binding().blob, 10).unwrap(),
        owners
    );
    let input = store
        .mirror_interest_reproof_input(target().room_id, binding().content_id)
        .unwrap()
        .unwrap();
    store
        .retire_reproved_cached_mirror_interest(
            target().room_id,
            next,
            &input,
            std::slice::from_ref(&source),
            revision(&store),
            13,
        )
        .unwrap();
    assert!(
        store
            .mirror_interest_observation(target().room_id, binding().content_id)
            .unwrap()
            .is_none()
    );
    let owners = store.physical_blobs().owners(binding().blob, 10).unwrap();
    assert!(
        owners
            .iter()
            .any(|o| o.kind == PhysicalBlobOwnerKind::ScopedAttachmentCopy(binding().content_id))
    );
    assert!(
        !owners
            .iter()
            .any(|o| o.kind == PhysicalBlobOwnerKind::ScopedAttachmentMirror(binding().content_id))
    );
}

#[test]
fn cached_page_checkpoint_rejects_same_room_insertion_without_advancing_old_cursor() {
    let (_dir, store, epoch) = fixture();
    let source = snapshot(&store);
    let next = store
        .scoped_attachment_reference_page(topic(), None, 64)
        .unwrap()
        .resume_after
        .unwrap();
    let mut delta = RoomScopedIndexDelta::for_room(target().room_id);
    delta.put(
        RoomScopedIndexTable::AttachmentRefs,
        &attachment_refs_key(
            topic(),
            RoomOperationId::from_bytes([1; 32]),
            RoomOperationId::from_bytes([1; 32]),
        ),
        &[],
    );
    store.commit_room_scoped_index(&delta).unwrap();
    assert!(matches!(
        store.advance_cached_mirror_progress_guarded(target().room_id, epoch, None, next, &source),
        Err(MirrorBookkeepingError::SourceChanged)
    ));
    assert!(
        store
            .mirror_room_progress(target().room_id)
            .unwrap()
            .cursor
            .is_none()
    );
}

#[test]
fn reproved_cleanup_rechecks_actual_peer_frontier_in_the_retirement_writer() {
    use hub_core::{governance::GovernanceRefs, ids::IrohEndpointId};
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
    struct Entropy(u8);
    impl EntropySource for Entropy {
        fn fill(&mut self, out: &mut [u8]) -> Result<(), EntropyError> {
            out.fill(self.0);
            self.0 += 1;
            Ok(())
        }
    }
    let (_dir, store, epoch) = fixture();
    let root = AccountMnemonic::import(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let first_device = DeviceKeyBundle::generate(1, &mut Entropy(31)).unwrap();
    let first = root
        .authorize_device(
            &first_device,
            IrohEndpointId::from_bytes([34; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    store
        .peer_governance()
        .merge_verified_closure(
            target().local_account_id,
            root.account_id(),
            std::slice::from_ref(&first),
        )
        .unwrap();
    let primary = snapshot(&store);
    store
        .promote_cached_mirror_interest_guarded(
            target().room_id,
            epoch,
            None,
            &primary,
            revision(&store),
            11,
            true,
        )
        .unwrap();
    let input = store
        .mirror_interest_reproof_input(target().room_id, binding().content_id)
        .unwrap()
        .unwrap();
    assert_eq!(input.target(), Some(target()));
    let next = store
        .begin_mirror_epoch(target().room_id, epoch, true)
        .unwrap()
        .epoch;
    let baseline = snapshot(&store);
    store
        .finish_mirror_reconcile_guarded(target().room_id, next, None, &baseline)
        .unwrap();
    let negative_source = store
        .capture_mirror_custody_source(target(), binding(), &[root.account_id()])
        .unwrap();
    let interest = store
        .mirror_interest_observation(target().room_id, binding().content_id)
        .unwrap();
    let owners = store.physical_blobs().owners(binding().blob, 10).unwrap();

    // This is an actual verified Root-signed peer frontier update, with no
    // room content/governance change. A room-only baseline still compares equal.
    let second_device = DeviceKeyBundle::generate(2, &mut Entropy(41)).unwrap();
    let second = root
        .authorize_device(
            &second_device,
            IrohEndpointId::from_bytes([44; 32]),
            GovernanceRefs::new(vec![first.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    store
        .peer_governance()
        .merge_verified_closure(
            target().local_account_id,
            root.account_id(),
            &[first, second],
        )
        .unwrap();
    store
        .mirror_grant_source_is_current(&baseline, next)
        .unwrap();
    assert!(matches!(
        store.retire_reproved_cached_mirror_interest(
            target().room_id,
            next,
            &input,
            &[negative_source],
            revision(&store),
            12
        ),
        Err(MirrorBookkeepingError::SourceChanged)
    ));
    assert_eq!(
        store
            .mirror_interest_observation(target().room_id, binding().content_id)
            .unwrap(),
        interest
    );
    assert_eq!(
        store.physical_blobs().owners(binding().blob, 10).unwrap(),
        owners
    );

    // A newly captured exact frontier remains usable; the stale one cannot be
    // blessed with the room-only baseline. Store CAS is not an ACL proof factory.
    let fresh = store
        .capture_mirror_custody_source(target(), binding(), &[root.account_id()])
        .unwrap();
    store
        .retire_reproved_cached_mirror_interest(
            target().room_id,
            next,
            &input,
            &[fresh],
            revision(&store),
            13,
        )
        .unwrap();
    assert!(
        store
            .mirror_interest_observation(target().room_id, binding().content_id)
            .unwrap()
            .is_none()
    );
    assert!(
        !store
            .physical_blobs()
            .owners(binding().blob, 10)
            .unwrap()
            .iter()
            .any(|owner| owner.kind
                == PhysicalBlobOwnerKind::ScopedAttachmentMirror(binding().content_id))
    );
}

#[test]
fn same_epoch_provenance_renewal_is_not_removed_by_a_partial_old_observation() {
    let (_dir, store, epoch) = fixture();
    let source = snapshot(&store);
    store
        .promote_cached_mirror_interest_guarded(
            target().room_id,
            epoch,
            None,
            &source,
            revision(&store),
            11,
            true,
        )
        .unwrap();
    let input = store
        .mirror_interest_reproof_input(target().room_id, binding().content_id)
        .unwrap()
        .unwrap();
    assert!(matches!(
        store.remove_mirror_interest(target().room_id, epoch, input.observation()),
        Err(MirrorBookkeepingError::Retained)
    ));
    assert_eq!(
        store
            .mirror_interest_reproof_input(target().room_id, binding().content_id)
            .unwrap()
            .unwrap()
            .target(),
        input.target()
    );
    let next = store
        .begin_mirror_epoch(target().room_id, epoch, true)
        .unwrap()
        .epoch;
    let source = snapshot(&store);
    store
        .finish_mirror_reconcile_guarded(target().room_id, next, None, &source)
        .unwrap();
    // A repaired data hint keeps epoch+binding identical but changes provenance.
    // It is not authority; even this exact local row renewal must fail old CAS.
    let write = store.database().begin_write().unwrap();
    let mut renewed = input.row.clone();
    renewed.provenance.create_operation_id = RoomOperationId::from_bytes([99; 32]);
    for (table, key) in [
        (
            schema::MIRROR_ROOM_INTERESTS,
            super::super::pair(target().room_id.as_bytes(), binding().content_id.as_bytes()),
        ),
        (
            schema::MIRROR_CONTENT_INTERESTS,
            super::super::pair(binding().content_id.as_bytes(), target().room_id.as_bytes()),
        ),
    ] {
        write
            .open_table(table)
            .unwrap()
            .insert(
                key.as_slice(),
                super::super::encode(&key, &renewed).unwrap().as_slice(),
            )
            .unwrap();
    }
    write.commit().unwrap();
    let owners = store.physical_blobs().owners(binding().blob, 10).unwrap();
    assert!(
        matches!(
            store.retire_old_cached_mirror_interest_guarded(
                target().room_id,
                next,
                input.observation(),
                &source,
                revision(&store),
                12,
            ),
            Err(MirrorBookkeepingError::Retained)
        ),
        "the legacy cleanup token omits renewed provenance and cannot bypass full-row CAS"
    );
    assert_eq!(
        store.physical_blobs().owners(binding().blob, 10).unwrap(),
        owners
    );
    assert!(matches!(
        store.retire_reproved_cached_mirror_interest(
            target().room_id,
            next,
            &input,
            &[source],
            revision(&store),
            12
        ),
        Err(MirrorBookkeepingError::Conflict)
    ));
    assert_eq!(
        store.physical_blobs().owners(binding().blob, 10).unwrap(),
        owners
    );
}

/// Commits one index delete of `kind` in the target's room, as an admission or derive does.
fn delete_in_room(store: &Store, kind: RoomScopedIndexTable, key: u8) {
    let mut delta = RoomScopedIndexDelta::for_room(target().room_id);
    delta.delete(kind, &[key; 64]);
    store.commit_room_scoped_index(&delta).unwrap();
}

/// The target topic's only reference, as a cached page checkpoints it.
fn first_page_cursor(store: &Store) -> ScopedAttachmentReferenceCursor {
    store
        .scoped_attachment_reference_page(topic(), None, 64)
        .unwrap()
        .resume_after
        .unwrap()
}

#[test]
fn only_reference_key_seal_governance_and_unknown_writes_change_the_custody_stamp() {
    use RoomScopedIndexTable as T;
    for (kind, custody) in [
        (T::Messages, false),
        (T::Content, false),
        (T::Timeline, false),
        (T::ReactionStates, false),
        (T::DecryptQueue, false),
        (T::UnreadCounters, false),
        (T::AttachmentRefs, true),
        (T::MessagePayloadRefs, true),
        (T::KeyGrants, true),
        (T::KeyHistoryGrants, true),
        (T::SealRecipients, true),
        (T::SealHolders, true),
        (T::GovRecords, true),
    ] {
        let (_dir, store, epoch) = fixture();
        let before = snapshot(&store);
        delete_in_room(&store, kind, 91);
        assert_eq!(before.same_custody(&snapshot(&store)), !custody, "{kind:?}");
        // Classification never loosens the exact guard: the earlier capture is refused.
        assert!(
            matches!(
                store.promote_cached_mirror_interest_guarded(
                    target().room_id,
                    epoch,
                    None,
                    &before,
                    revision(&store),
                    11,
                    true,
                ),
                Err(MirrorBookkeepingError::SourceChanged)
            ),
            "{kind:?}"
        );
    }
    let (_dir, store, _epoch) = fixture();
    let before = snapshot(&store);
    let mut unknown = RoomScopedIndexDelta::default();
    unknown.delete(T::Messages, &[91; 64]);
    store.commit_room_scoped_index_deferred(&unknown).unwrap();
    assert!(
        !before.same_custody(&snapshot(&store)),
        "a write of no known room may touch anything"
    );
}

#[test]
fn a_resumed_epoch_keeps_progress_proven_under_the_still_current_custody_stamp() {
    let (_dir, store, epoch) = fixture();
    let room = target().room_id;
    let next = first_page_cursor(&store);
    store
        .advance_cached_mirror_progress_proven(room, epoch, None, next, &snapshot(&store))
        .unwrap();
    // A plain message's index write between the epochs is no custody change.
    delete_in_room(&store, RoomScopedIndexTable::Messages, 91);
    let resumed = store
        .resume_mirror_epoch(room, epoch, &snapshot(&store))
        .unwrap();
    assert_eq!(resumed.epoch, epoch + 1);
    assert_eq!(resumed.cursor, Some(next));
    assert!(resumed.enabled && !resumed.complete);
    store
        .finish_mirror_reconcile_proven(room, resumed.epoch, Some(next), &snapshot(&store))
        .unwrap();
    delete_in_room(&store, RoomScopedIndexTable::ReactionStates, 92);
    let finished = store
        .resume_mirror_epoch(room, resumed.epoch, &snapshot(&store))
        .unwrap();
    assert_eq!(finished.cursor, Some(next));
    assert!(finished.complete, "a finished walk resumes finished");
    // A capture that is no longer current in the writer carries nothing, and leaves nothing
    // a later epoch could carry either.
    let stale = snapshot(&store);
    delete_in_room(&store, RoomScopedIndexTable::Messages, 93);
    let restarted = store
        .resume_mirror_epoch(room, finished.epoch, &stale)
        .unwrap();
    assert_eq!((restarted.cursor, restarted.complete), (None, false));
    let again = store
        .resume_mirror_epoch(room, restarted.epoch, &snapshot(&store))
        .unwrap();
    assert_eq!((again.cursor, again.complete), (None, false));
}

/// The `AttachmentRefs` key of a reference in the target topic, `at` filling its origin and
/// create.
fn reference_key(at: u8) -> [u8; 96] {
    let mut key = [at; 96];
    key[..32].copy_from_slice(topic().as_bytes());
    key
}

fn add_references(store: &Store, keys: &[[u8; 96]]) {
    let mut delta = RoomScopedIndexDelta::for_room(target().room_id);
    for key in keys {
        delta.put(RoomScopedIndexTable::AttachmentRefs, key, &[]);
    }
    store.commit_room_scoped_index(&delta).unwrap();
}

/// M10: references added or removed since a prefix was proven keep it: the next epoch resumes
/// at its cursor and judges again only the added references at or before it, still present;
/// those after it are walked. A key or seal change in between restarts from the start, and so
/// does a run of adds the log cannot hold.
#[test]
fn reference_changes_keep_the_proven_prefix_and_judge_only_the_adds_before_it() {
    let (_dir, store, epoch) = fixture();
    let room = target().room_id;
    let next = first_page_cursor(&store);
    store
        .advance_cached_mirror_progress_proven(room, epoch, None, next, &snapshot(&store))
        .unwrap();
    let (before, after, gone) = (
        reference_key(0x01),
        reference_key(0xfe),
        reference_key(0x02),
    );
    assert!(before.as_slice() < &next.encode()[2..] && after.as_slice() > &next.encode()[2..]);
    add_references(&store, &[before, after]);
    add_references(&store, &[gone]);
    let mut removal = RoomScopedIndexDelta::for_room(room);
    removal.delete(RoomScopedIndexTable::AttachmentRefs, &gone);
    store.commit_room_scoped_index(&removal).unwrap();
    delete_in_room(&store, RoomScopedIndexTable::AttachmentRefs, 91);

    let resumed = store
        .resume_mirror_epoch(room, epoch, &snapshot(&store))
        .unwrap();
    assert_eq!(resumed.cursor, Some(next));
    assert!(!resumed.complete);
    let mut parts = [0; 98];
    parts[..2].copy_from_slice(&1u16.to_be_bytes());
    parts[2..].copy_from_slice(&before);
    assert_eq!(
        resumed.rejudge,
        [ScopedAttachmentReferenceCursor::decode(&parts).unwrap()],
        "only the add before the cursor that is still there"
    );
    // Finished under the new stamp, the walk resumes finished with nothing to judge again.
    store
        .finish_mirror_reconcile_proven(room, resumed.epoch, Some(next), &snapshot(&store))
        .unwrap();
    let finished = store
        .resume_mirror_epoch(room, resumed.epoch, &snapshot(&store))
        .unwrap();
    assert!(finished.complete && finished.rejudge.is_empty());

    // A finished walk with an add before its end goes on from its cursor.
    add_references(&store, &[reference_key(0x03)]);
    let reopened = store
        .resume_mirror_epoch(room, finished.epoch, &snapshot(&store))
        .unwrap();
    assert_eq!((reopened.cursor, reopened.complete), (Some(next), false));
    assert_eq!(reopened.rejudge.len(), 1);

    // A seal written since: the prefix proves nothing any more.
    delete_in_room(&store, RoomScopedIndexTable::SealHolders, 91);
    let restarted = store
        .resume_mirror_epoch(room, reopened.epoch, &snapshot(&store))
        .unwrap();
    assert_eq!((restarted.cursor, restarted.rejudge.len()), (None, 0));

    // More adds than the log holds since the proof.
    let (_dir, store, epoch) = fixture();
    store
        .advance_cached_mirror_progress_proven(room, epoch, None, next, &snapshot(&store))
        .unwrap();
    let many: Vec<[u8; 96]> = (0..=REF_LOG_CAP)
        .map(|index| {
            let mut key = reference_key(0x01);
            key[32..34].copy_from_slice(&index.to_be_bytes());
            key
        })
        .collect();
    add_references(&store, &many[..32]);
    add_references(&store, &many[32..]);
    let overflowed = store
        .resume_mirror_epoch(room, epoch, &snapshot(&store))
        .unwrap();
    assert_eq!((overflowed.cursor, overflowed.rejudge.len()), (None, 0));
}

#[test]
fn custody_changes_and_off_epochs_restart_the_next_epoch_from_the_start() {
    for case in 0..3 {
        let (_dir, store, epoch) = fixture();
        let room = target().room_id;
        let next = first_page_cursor(&store);
        store
            .advance_cached_mirror_progress_proven(room, epoch, None, next, &snapshot(&store))
            .unwrap();
        let mut current = epoch;
        match case {
            // A key grant and a key epoch's seal written (a reference change keeps the prefix
            // since M10: `reference_changes_keep_the_proven_prefix_...`).
            0 => delete_in_room(&store, RoomScopedIndexTable::KeyGrants, 91),
            1 => delete_in_room(&store, RoomScopedIndexTable::SealHolders, 91),
            // Turned off between the epochs.
            _ => {
                current = store.begin_mirror_epoch(room, epoch, false).unwrap().epoch;
            }
        }
        let resumed = store
            .resume_mirror_epoch(room, current, &snapshot(&store))
            .unwrap();
        assert_eq!(resumed.epoch, current + 1, "case {case}");
        assert_eq!(
            (resumed.cursor, resumed.complete),
            (None, false),
            "case {case}"
        );
    }
}

/// A cursor past every real topic, as a later page's checkpoint.
fn later_cursor() -> ScopedAttachmentReferenceCursor {
    ScopedAttachmentReferenceCursor::empty_topic(hub_core::ids::RoomScopeId::from_bytes([0xff; 32]))
}

#[test]
fn a_gap_keeps_the_prefix_proven_before_it_for_the_next_epoch() {
    let (_dir, store, epoch) = fixture();
    let room = target().room_id;
    let next = first_page_cursor(&store);
    store
        .advance_cached_mirror_progress_proven(room, epoch, None, next, &snapshot(&store))
        .unwrap();
    // A later page left a readable file unheld, and the walk finished past it unproven.
    store
        .advance_cached_mirror_progress_guarded(
            room,
            epoch,
            Some(next),
            later_cursor(),
            &snapshot(&store),
        )
        .unwrap();
    store
        .finish_mirror_reconcile_guarded(room, epoch, Some(later_cursor()), &snapshot(&store))
        .unwrap();
    assert!(store.mirror_room_progress(room).unwrap().complete);
    let resumed = store
        .resume_mirror_epoch(room, epoch, &snapshot(&store))
        .unwrap();
    assert_eq!(resumed.epoch, epoch + 1);
    assert_eq!(resumed.cursor, Some(next), "the walk resumes at the gap");
    assert!(
        !resumed.complete,
        "a finish past a gap proves no completion"
    );
    // The resumed epoch walks on from the prefix, and its own proof extends it.
    store
        .advance_cached_mirror_progress_proven(
            room,
            resumed.epoch,
            Some(next),
            later_cursor(),
            &snapshot(&store),
        )
        .unwrap();
    store
        .finish_mirror_reconcile_proven(
            room,
            resumed.epoch,
            Some(later_cursor()),
            &snapshot(&store),
        )
        .unwrap();
    let finished = store
        .resume_mirror_epoch(room, resumed.epoch, &snapshot(&store))
        .unwrap();
    assert_eq!(finished.cursor, Some(later_cursor()));
    assert!(finished.complete);
}

#[test]
fn writes_in_a_never_mirrored_room_leave_a_mirrored_rooms_captures_current() {
    use RoomScopedIndexTable as T;
    let (_dir, store, epoch) = fixture();
    let other = RoomId::from_bytes([90; 32]);
    let source = snapshot(&store);
    for kind in [
        T::Messages,
        T::AttachmentRefs,
        T::SealHolders,
        T::GovRecords,
    ] {
        let mut delta = RoomScopedIndexDelta::for_room(other);
        delta.delete(kind, &[91; 64]);
        store.commit_room_scoped_index(&delta).unwrap();
    }
    assert!(
        source == snapshot(&store),
        "chatter in another Space moves nothing this one's capture holds"
    );
    // That room's first mirror epoch covers every capture taken before it once.
    store.begin_mirror_epoch(other, 0, true).unwrap();
    assert!(!source.same_custody(&snapshot(&store)));
    assert!(matches!(
        store.finish_mirror_reconcile_guarded(target().room_id, epoch, None, &source),
        Err(MirrorBookkeepingError::SourceChanged)
    ));
}
