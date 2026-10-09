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
        write
            .open_table(kind.definition())
            .unwrap()
            .insert(key.as_slice(), value.as_slice())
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
        write
            .open_table(kind.definition())
            .unwrap()
            .insert(row.key.as_slice(), b"changed".as_slice())
            .unwrap();
        write.commit().unwrap();
        assert!(matches!(
            store.promote_cached_mirror_interest_guarded(
                target().room_id,
                epoch,
                None,
                &before,
                revision(&store),
                11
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
                11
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
            11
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
                11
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
    write
        .open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)
        .unwrap()
        .insert(
            target().room_id.as_bytes().as_slice(),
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
            11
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
fn old_108_epochs_interests_and_last_good_custody_survive_109_upgrade_and_restart() {
    for existing in [None, Some(77u64), Some(u64::MAX)] {
        let (dir, store, epoch) = fixture();
        let source = snapshot(&store);
        store
            .promote_cached_mirror_interest_guarded(
                target().room_id,
                epoch,
                None,
                &source,
                revision(&store),
                11,
            )
            .unwrap();
        let before_state = store.mirror_room_progress(target().room_id).unwrap();
        let before_interest = store
            .mirror_interest_page(target().room_id, None, 64)
            .unwrap();
        let before_record = store.physical_blobs().get(binding().blob).unwrap();
        let before_owners = store.physical_blobs().owners(binding().blob, 10).unwrap();
        let expected_fence = existing.map(|value| encode(INDEX_FENCE, &value).unwrap());
        {
            let write = store.database().begin_write().unwrap();
            crate::schema_init::rewind_in_write(&write, 108);
            let mut states = write.open_table(schema::MIRROR_ROOM_PROGRESS).unwrap();
            if let Some(raw) = &expected_fence {
                states.insert(INDEX_FENCE, raw.as_slice()).unwrap();
            } else {
                states.remove(INDEX_FENCE).unwrap();
            }
            drop(states);
            write.commit().unwrap();
        }
        drop(store);
        crate::schema_init::fail_next_migration();
        assert!(Store::open(Some(dir.path())).is_err());
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(store.schema_version().unwrap(), 119);
        assert_eq!(
            store.mirror_room_progress(target().room_id).unwrap(),
            before_state
        );
        assert_eq!(
            store
                .mirror_interest_page(target().room_id, None, 64)
                .unwrap(),
            before_interest
        );
        assert_eq!(
            store.physical_blobs().get(binding().blob).unwrap(),
            before_record
        );
        assert_eq!(
            store.physical_blobs().owners(binding().blob, 10).unwrap(),
            before_owners
        );
        let read = store.database().begin_read().unwrap();
        let table = read.open_table(schema::MIRROR_ROOM_PROGRESS).unwrap();
        assert_eq!(read_fence(&table).unwrap(), existing.unwrap_or(0));
        if let Some(raw) = &expected_fence {
            assert_eq!(table.get(INDEX_FENCE).unwrap().unwrap().value(), raw);
        }
        drop(table);
        drop(read);
        drop(store);
        let reopened = Store::open(Some(dir.path())).unwrap();
        assert_eq!(
            reopened
                .mirror_interest_page(target().room_id, None, 64)
                .unwrap(),
            before_interest
        );
        assert_eq!(
            reopened
                .physical_blobs()
                .owners(binding().blob, 10)
                .unwrap(),
            before_owners
        );
    }
}

#[test]
fn malformed_existing_108_fence_is_poisoned_without_reset_or_startup_failure() {
    let (dir, store, _epoch) = fixture();
    let before = store.physical_blobs().owners(binding().blob, 10).unwrap();
    {
        let write = store.database().begin_write().unwrap();
        crate::schema_init::rewind_in_write(&write, 108);
        write
            .open_table(schema::MIRROR_ROOM_PROGRESS)
            .unwrap()
            .insert(INDEX_FENCE, b"malformed-old-counter".as_slice())
            .unwrap();
        write.commit().unwrap();
    }
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    assert_eq!(store.schema_version().unwrap(), 119);
    assert!(
        store
            .capture_mirror_custody_source(target(), binding(), &[])
            .is_err()
    );
    assert_eq!(
        store.physical_blobs().owners(binding().blob, 10).unwrap(),
        before
    );
    let mut ordinary = RoomScopedIndexDelta::default();
    ordinary.put(
        RoomScopedIndexTable::Messages,
        &messages_key(RoomOperationId::from_bytes([30; 32])),
        b"ordinary",
    );
    store.commit_room_scoped_index(&ordinary).unwrap();
    assert!(
        store
            .capture_mirror_custody_source(target(), binding(), &[])
            .is_err()
    );
    drop(store);
    assert!(Store::open(Some(dir.path())).is_ok());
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
                11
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
fn missing_foreign_counter_and_mixed_delta_keep_global_coverage() {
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
        assert!(matches!(
            store.finish_mirror_reconcile_guarded(target().room_id, epoch, None, &source),
            Err(MirrorBookkeepingError::SourceChanged)
        ));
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
        store.bootstrap_mirror_room_fence(target().room_id, &wrong),
        Err(MirrorBookkeepingError::Conflict)
    ));
    store
        .bootstrap_mirror_room_fence(target().room_id, &progress)
        .unwrap();
    assert!(matches!(
        store.finish_mirror_reconcile_guarded(target().room_id, epoch, None, &old),
        Err(MirrorBookkeepingError::SourceChanged)
    ));
    let current = snapshot(&store);
    store
        .bootstrap_mirror_room_fence(target().room_id, &progress)
        .unwrap();
    assert!(current == snapshot(&store));
    store
        .promote_cached_mirror_interest_guarded(
            target().room_id,
            epoch,
            None,
            &current,
            revision(&store),
            11,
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
    assert!(
        store
            .bootstrap_mirror_room_fence(target().room_id, &progress)
            .is_err()
    );
    let mut delta = RoomScopedIndexDelta::for_room(target().room_id);
    delta.put(
        RoomScopedIndexTable::Messages,
        &messages_key(RoomOperationId::from_bytes([91; 32])),
        b"ordinary",
    );
    store.commit_room_scoped_index(&delta).unwrap();
    let write = store.database().begin_write().unwrap();
    crate::schema_init::rewind_in_write(&write, 111);
    write
        .open_table(schema::MIRROR_ROOM_PROGRESS)
        .unwrap()
        .remove(ROOM_FORMAT)
        .unwrap();
    write.commit().unwrap();
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    assert_eq!(store.schema_version().unwrap(), 119);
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
fn old111_upgrade_preserves_epoch_interest_custody_and_requires_explicit_bootstrap() {
    let (dir, store, epoch) = fixture();
    store
        .promote_cached_mirror_interest_guarded(
            target().room_id,
            epoch,
            None,
            &snapshot(&store),
            revision(&store),
            11,
        )
        .unwrap();
    let progress = store.mirror_room_progress(target().room_id).unwrap();
    let interests = store
        .mirror_interest_page(target().room_id, None, 64)
        .unwrap();
    let record = store.physical_blobs().get(binding().blob).unwrap();
    let owners = store.physical_blobs().owners(binding().blob, 10).unwrap();
    let key = room_fence_key(target().room_id);
    let write = store.database().begin_write().unwrap();
    crate::schema_init::rewind_in_write(&write, 111);
    let mut states = write.open_table(schema::MIRROR_ROOM_PROGRESS).unwrap();
    states.remove(ROOM_FORMAT).unwrap();
    states.remove(key.as_slice()).unwrap();
    drop(states);
    write.commit().unwrap();
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    assert_eq!(store.schema_version().unwrap(), 119);
    assert_eq!(
        store.mirror_room_progress(target().room_id).unwrap(),
        progress
    );
    assert_eq!(
        store
            .mirror_interest_page(target().room_id, None, 64)
            .unwrap(),
        interests
    );
    assert_eq!(store.physical_blobs().get(binding().blob).unwrap(), record);
    assert_eq!(
        store.physical_blobs().owners(binding().blob, 10).unwrap(),
        owners
    );
    assert!(
        store
            .capture_mirror_custody_source(target(), binding(), &[])
            .is_err()
    );
    store
        .bootstrap_mirror_room_fence(target().room_id, &progress)
        .unwrap();
    store
        .finish_mirror_reconcile_guarded(target().room_id, epoch, None, &snapshot(&store))
        .unwrap();
    drop(store);
    let store = Store::open(Some(dir.path())).unwrap();
    assert_eq!(
        store
            .mirror_interest_page(target().room_id, None, 64)
            .unwrap(),
        interests
    );
    assert_eq!(
        store.physical_blobs().owners(binding().blob, 10).unwrap(),
        owners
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
    use hub_core::{
        governance::GovernanceRefs,
        ids::{IrohEndpointId, MailboxInboxId},
    };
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
            MailboxInboxId::from_bytes([35; 32]),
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
            MailboxInboxId::from_bytes([45; 32]),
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
fn v2_same_epoch_provenance_renewal_is_not_removed_by_a_partial_old_observation() {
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
    renewed.provenance.as_mut().unwrap().create_operation_id =
        RoomOperationId::from_bytes([99; 32]);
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
