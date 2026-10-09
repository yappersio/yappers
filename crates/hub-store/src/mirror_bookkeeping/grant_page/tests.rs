//! Public bounded-reader path tests; synthetic rows carry NO key/ACL authority.
use super::*;
use crate::{RoomScopedIndexDelta, RoomScopedIndexTable as T};
fn fixture() -> (
    tempfile::TempDir,
    Store,
    MirrorCustodySourceSnapshot,
    u64,
    ChannelKeyEpochId,
    DeviceId,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let target = MirrorSourceTarget {
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: hub_core::ids::RoomChannelId::from_bytes([2; 32]),
        local_account_id: hub_core::ids::AccountId::from_bytes([3; 32]),
        create_operation_id: RoomOperationId::from_bytes([4; 32]),
        origin_operation_id: RoomOperationId::from_bytes([5; 32]),
    };
    let setting = store
        .begin_mirror_epoch(target.room_id, 0, true)
        .unwrap()
        .epoch;
    let source = store
        .capture_mirror_custody_source(
            target,
            MirrorContentBinding {
                content_id: hub_core::ids::ContentId::from_bytes([6; 32]),
                blob: crate::PhysicalBlobKey::from_bytes([7; 32]),
                exact_bytes: 17,
            },
            &[],
        )
        .unwrap();
    (
        dir,
        store,
        source,
        setting,
        ChannelKeyEpochId::from_bytes([8; 32]),
        DeviceId::from_bytes([9; 32]),
    )
}
fn operation(n: u64) -> RoomOperationId {
    let mut bytes = [0; 32];
    bytes[24..].copy_from_slice(&n.to_be_bytes());
    RoomOperationId::from_bytes(bytes)
}
fn recapture(store: &Store, source: &MirrorCustodySourceSnapshot) -> MirrorCustodySourceSnapshot {
    store
        .capture_mirror_custody_source(source.target(), source.binding(), &[])
        .unwrap()
}
#[test]
fn exact_epoch_device_prefix_pages_visit65_independent_of_unrelated_rows() {
    let (_dir, store, source, setting, epoch, device) = fixture();
    let mut delta = RoomScopedIndexDelta::for_room(source.target().room_id);
    for n in 0..130 {
        delta.put(
            T::KeyGrants,
            &crate::key_grants_key(epoch, device, operation(n), 0),
            &[0; VALUE_BYTES],
        );
    }
    for n in 0..3000 {
        delta.put(
            T::KeyGrants,
            &crate::key_grants_key(
                ChannelKeyEpochId::from_bytes([20; 32]),
                device,
                operation(n),
                0,
            ),
            &[0; VALUE_BYTES],
        );
        delta.put(
            T::KeyGrants,
            &crate::key_grants_key(epoch, DeviceId::from_bytes([21; 32]), operation(n), 0),
            &[0; VALUE_BYTES],
        );
    }
    store.commit_room_scoped_index(&delta).unwrap();
    let source = recapture(&store, &source);
    let progress = store.mirror_room_progress(source.target().room_id).unwrap();
    take_visits();
    let first = store
        .mirror_key_grant_page(&source, setting, epoch, device, None, CAP)
        .unwrap();
    assert_eq!(take_visits(), 65);
    assert_eq!(first.rows.len(), 64);
    assert!(first.has_more);
    let second = store
        .mirror_key_grant_page(&source, setting, epoch, device, first.after.as_ref(), CAP)
        .unwrap();
    assert_eq!(take_visits(), 65);
    let last = store
        .mirror_key_grant_page(&source, setting, epoch, device, second.after.as_ref(), CAP)
        .unwrap();
    assert_eq!(take_visits(), 2);
    assert_eq!(last.rows.len(), 2);
    assert!(!last.has_more);
    let mut keys = first
        .rows
        .iter()
        .chain(&second.rows)
        .chain(&last.rows)
        .map(|row| *row.key())
        .collect::<Vec<_>>();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), 130);
    assert_eq!(
        store.mirror_room_progress(source.target().room_id).unwrap(),
        progress
    );
}
#[test]
fn budget_malformed_cursor_and_source_changes_never_claim_end() {
    let (_dir, store, source, setting, epoch, device) = fixture();
    let mut delta = RoomScopedIndexDelta::for_room(source.target().room_id);
    for n in 0..65 {
        delta.put(
            T::KeyGrants,
            &crate::key_grants_key(epoch, device, operation(n), 0),
            &[0; VALUE_BYTES],
        );
    }
    store.commit_room_scoped_index(&delta).unwrap();
    let source = recapture(&store, &source);
    assert!(matches!(
        store.mirror_key_grant_page(
            &source,
            setting,
            epoch,
            device,
            None,
            63 * (KEY_BYTES + VALUE_BYTES)
        ),
        Err(MirrorBookkeepingError::EvidenceLimit)
    ));
    let first = store
        .mirror_key_grant_page(&source, setting, epoch, device, None, CAP)
        .unwrap();
    assert!(matches!(
        store.mirror_key_grant_page(
            &source,
            setting,
            ChannelKeyEpochId::from_bytes([22; 32]),
            device,
            first.after.as_ref(),
            CAP
        ),
        Err(MirrorBookkeepingError::Conflict)
    ));
    let mut change = RoomScopedIndexDelta::for_room(source.target().room_id);
    change.put(T::Messages, &[30; 32], b"index-only-source-change");
    store.commit_room_scoped_index(&change).unwrap();
    assert!(matches!(
        store.mirror_key_grant_page(&source, setting, epoch, device, first.after.as_ref(), CAP),
        Err(MirrorBookkeepingError::SourceChanged)
    ));
    let source = recapture(&store, &source);
    let mut bad = RoomScopedIndexDelta::for_room(source.target().room_id);
    let key = crate::key_grants_key(epoch, device, operation(0), 0);
    bad.put(T::KeyGrants, &key, &vec![91; CAP + 1]);
    store.commit_room_scoped_index(&bad).unwrap();
    let source = recapture(&store, &source);
    assert!(matches!(
        store.mirror_key_grant_page(&source, setting, epoch, device, None, CAP),
        Err(MirrorBookkeepingError::Corrupt)
    ));
    assert_eq!(
        store
            .room_scoped_index_get(T::KeyGrants, &key)
            .unwrap()
            .unwrap()
            .len(),
        CAP + 1
    );
    store
        .begin_mirror_epoch(source.target().room_id, setting, false)
        .unwrap();
    assert!(matches!(
        store.mirror_key_grant_page(&source, setting, epoch, device, None, CAP),
        Err(MirrorBookkeepingError::SourceChanged)
    ));
}

#[test]
fn malformed_short_and_overlong_max_suffix_exact_prefix_preserve_original_before_copy() {
    for all_ff in [false, true] {
        for long in [false, true] {
            let (_dir, store, source, setting, default_epoch, default_device) = fixture();
            let epoch = if all_ff {
                ChannelKeyEpochId::from_bytes([255; 32])
            } else {
                default_epoch
            };
            let device = if all_ff {
                DeviceId::from_bytes([255; 32])
            } else {
                default_device
            };
            let mut key = epoch.as_bytes().to_vec();
            key.extend_from_slice(device.as_bytes());
            if long {
                key.extend_from_slice(&[255; 34]);
                key.push(255);
            }
            let mut bad = RoomScopedIndexDelta::for_room(source.target().room_id);
            bad.put(T::KeyGrants, &key, &[91; VALUE_BYTES]);
            store.commit_room_scoped_index(&bad).unwrap();
            let source = recapture(&store, &source);
            let progress = store.mirror_room_progress(source.target().room_id).unwrap();
            take_copied();
            assert!(matches!(
                store.mirror_key_grant_page(&source, setting, epoch, device, None, CAP),
                Err(MirrorBookkeepingError::Corrupt)
            ));
            assert_eq!(
                take_copied(),
                0,
                "malformed exact-prefix row must never be copied"
            );
            assert_eq!(
                store
                    .room_scoped_index_get(T::KeyGrants, &key)
                    .unwrap()
                    .unwrap(),
                vec![91; VALUE_BYTES]
            );
            assert_eq!(
                store.mirror_room_progress(source.target().room_id).unwrap(),
                progress
            );
        }
    }
}

#[test]
fn completed_epoch_allows_exact_read_only_source_proof_but_keeps_writers_closed() {
    let (_dir, store, source, setting, epoch, device) = fixture();
    store
        .finish_mirror_reconcile_guarded(source.target().room_id, setting, None, &source)
        .unwrap();
    let complete = store.mirror_room_progress(source.target().room_id).unwrap();
    assert!(complete.enabled && complete.complete);
    let page = store
        .mirror_key_grant_page(&source, setting, epoch, device, None, CAP)
        .unwrap();
    assert!(page.rows.is_empty());
    store
        .mirror_grant_source_is_current(&source, setting)
        .unwrap();
    assert_eq!(
        store.mirror_room_progress(source.target().room_id).unwrap(),
        complete
    );
    assert!(matches!(
        store.put_mirror_interest(source.target().room_id, setting, None, source.binding()),
        Err(MirrorBookkeepingError::Closed)
    ));
    assert_eq!(
        store.mirror_room_progress(source.target().room_id).unwrap(),
        complete
    );
    let off = store
        .begin_mirror_epoch(source.target().room_id, setting, false)
        .unwrap();
    assert!(matches!(
        store.mirror_key_grant_page(&source, setting, epoch, device, None, CAP),
        Err(MirrorBookkeepingError::SourceChanged)
    ));
    assert!(matches!(
        store.mirror_key_grant_page(&source, off.epoch, epoch, device, None, CAP),
        Err(MirrorBookkeepingError::SourceChanged)
    ));
    assert_eq!(
        store.mirror_room_progress(source.target().room_id).unwrap(),
        off
    );
}
