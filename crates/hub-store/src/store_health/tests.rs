use hub_core::ids::{CiphertextBlobHash, ContentId};
use redb::ReadableDatabase;

use super::*;
use crate::{
    ContentPinOwnerId, ContentPinReason, ContentPinRecord, ContentPinReference,
    ContentResourcePolicyRecord, PhysicalBlobOwner, PhysicalBlobOwnerKind,
};

const NOW_MS: u64 = 1_784_067_201_000;

fn indexed(tag: u8, index: u32) -> [u8; 32] {
    let mut bytes = [tag; 32];
    bytes[1..5].copy_from_slice(&index.to_be_bytes());
    bytes
}

fn copy_owner(content: [u8; 32]) -> PhysicalBlobOwner {
    PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(ContentId::from_bytes(content)),
    }
}

fn user_reference() -> ContentPinReference {
    ContentPinReference {
        owner_id: ContentPinOwnerId::from_bytes([1; 16]),
        reason: ContentPinReason::User,
        created_at_ms: 1,
        expires_at_ms: None,
        retain_until_ms: 1,
    }
}

fn insert_raw(
    store: &Store,
    table: redb::TableDefinition<'static, &'static [u8], &'static [u8]>,
    key: &[u8],
) {
    let write = store.database().begin_write().unwrap();
    write
        .open_table(table)
        .unwrap()
        .insert(key, [7_u8; 3].as_slice())
        .unwrap();
    write.commit().unwrap();
}

/// Writes `count` held copies of other people's files, the least recently
/// used first, without one write per blob.
fn seed_copies(store: &Store, count: u32, bytes: u64) {
    let write = store.database().begin_write().unwrap();
    for index in 0..count {
        budget::seed_held_in_write(
            &write,
            PhysicalBlobKey::from_bytes(indexed(3, index)),
            bytes,
            &copy_owner(indexed(4, index)),
            u64::from(index) + 1,
        )
        .unwrap();
    }
    write.commit().unwrap();
}

fn scans(store: &Store) -> u64 {
    store.store_health.budget_scans.load(Ordering::Relaxed)
}

#[test]
fn a_refused_copy_commits_reclamation_and_only_then_throttles_the_scan() {
    use crate::{
        PhysicalBlobLeaseInput, PhysicalBlobLeaseKind, PhysicalBlobLeaseScope,
        PhysicalBlobLeaseToken,
    };
    for lease in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        seed_copies(&store, 4, 50);
        store.set_storage_budget(StorageBudget::FreeSpace(
            CONTENT_STORAGE_FREE_RESERVE_BYTES - 100,
        ));
        let key = PhysicalBlobKey::from_bytes([88; 32]);
        for _ in 0..2 {
            let refused = if lease {
                store
                    .physical_blobs()
                    .acquire_lease(PhysicalBlobLeaseInput {
                        key,
                        exact_bytes: 1,
                        token: PhysicalBlobLeaseToken::from_bytes([89; 16]),
                        scope: PhysicalBlobLeaseScope::ScopedAttachment(ContentId::from_bytes(
                            [90; 32],
                        )),
                        kind: PhysicalBlobLeaseKind::Download,
                        now_ms: NOW_MS,
                        ttl_ms: 1000,
                    })
                    .map(|_| ())
            } else {
                store
                    .physical_blobs()
                    .add_owner(key, 1, copy_owner([90; 32]), NOW_MS)
                    .map(|_| ())
            };
            assert!(matches!(refused, Err(PhysicalBlobStoreError::StorageFull)));
            assert!(store.physical_blobs().get(key).unwrap().is_none());
            assert!(
                !store
                    .physical_blobs()
                    .is_held(PhysicalBlobKey::from_bytes(indexed(3, 0)))
                    .unwrap()
            );
            assert!(
                !store
                    .physical_blobs()
                    .is_held(PhysicalBlobKey::from_bytes(indexed(3, 1)))
                    .unwrap()
            );
            assert!(
                store
                    .physical_blobs()
                    .is_held(PhysicalBlobKey::from_bytes(indexed(3, 2)))
                    .unwrap()
            );
            assert_eq!(scans(&store), 1);
            assert!(
                store
                    .store_health
                    .budget_scan_after_ms
                    .load(Ordering::Relaxed)
                    > store.content_lease_now_ms()
            );
        }
        drop(store);
        let reopened = Store::open(Some(directory.path())).unwrap();
        assert!(
            !reopened
                .physical_blobs()
                .is_held(PhysicalBlobKey::from_bytes(indexed(3, 0)))
                .unwrap()
        );
    }
}

#[test]
fn an_aborted_eviction_does_not_delay_the_next_budget_scan() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    seed_copies(&store, 1, 50);
    store.set_storage_budget(StorageBudget::Fixed(1));
    let write = store.database().begin_write().unwrap();
    assert!(
        store
            .make_room_in_write(&write, 0, NOW_MS, None, false)
            .unwrap()
            .is_some()
    );
    drop(write);
    assert_eq!(
        store
            .store_health
            .budget_scan_after_ms
            .load(Ordering::Relaxed),
        0
    );
    store
        .physical_blobs()
        .add_owner(
            PhysicalBlobKey::from_bytes([91; 32]),
            1,
            own_owner([92; 32]),
            NOW_MS,
        )
        .unwrap();
    assert_eq!(scans(&store), 2);
    assert!(
        !store
            .physical_blobs()
            .is_held(PhysicalBlobKey::from_bytes(indexed(3, 0)))
            .unwrap()
    );
}

#[test]
fn a_corrupt_setting_opens_and_is_repaired_after_open() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::CONTENT_RESOURCE_POLICY)
        .unwrap()
        .insert("local", [7_u8; 12].as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    assert!(store.health().unwrap().tables.is_empty());
    let findings = store.run_deferred_audits();

    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].table, "content_resource_policy");
    assert_eq!(findings[0].state, StoreTableState::Repaired);
    assert!(store.health().unwrap().deferred_audits_done);
    assert_eq!(
        store.content_resource_policy().get().unwrap(),
        ContentResourcePolicyRecord::default()
    );
}

/// Authoritative rows are never dropped: the store opens, the pass after
/// open reports the table, and the row is still there.
#[test]
fn a_corrupt_authoritative_row_opens_degraded_and_is_kept() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    insert_raw(&store, schema::ACCOUNT_BLOCKS, &[9; 3]);
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    store.run_deferred_audits();

    assert_eq!(
        store.table_state("account_blocks"),
        Some(StoreTableState::Degraded)
    );
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::ACCOUNT_BLOCKS).unwrap();
    assert!(table.get([9_u8; 3].as_slice()).unwrap().is_some());
}

#[test]
fn a_corrupt_identity_marker_still_fails_the_open() {
    let directory = tempfile::tempdir().unwrap();
    drop(Store::open(Some(directory.path())).unwrap());
    std::fs::write(
        directory.path().join("identity.current"),
        b"not an identity",
    )
    .unwrap();

    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::IdentityInitCorrupt(_))
    ));
}

#[test]
fn the_deferred_audits_do_not_run_at_open_and_run_once() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    assert_eq!(store.store_health.deferred_runs.load(Ordering::Relaxed), 0);
    assert!(!store.health().unwrap().deferred_audits_done);

    store.run_deferred_audits();
    store.run_deferred_audits();

    assert_eq!(store.store_health.deferred_runs.load(Ordering::Relaxed), 1);
    assert!(store.health().unwrap().deferred_audits_done);
}

/// The application cancels the pass when it closes: the pass stops before its
/// next check and is not marked done, so a later pass runs it all.
#[test]
fn a_cancelled_deferred_pass_stops_and_is_not_done() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();

    store.run_deferred_audits_until(&AtomicBool::new(true));
    assert!(!store.health().unwrap().deferred_audits_done);

    store.run_deferred_audits();
    assert!(store.health().unwrap().deferred_audits_done);
    assert_eq!(store.store_health.deferred_runs.load(Ordering::Relaxed), 2);
}

/// More blobs and pins than the removed count caps allowed (12,256 blobs,
/// 10,000 pins): the store opens, its checks pass, and over budget only the
/// least recently used copies of other people's files are released.
#[test]
fn a_store_past_ten_thousand_pins_opens_and_evicts_only_the_cache() {
    const OWN: u32 = 10_001;
    const COPIES: u32 = 2_300;
    const OWN_BYTES: u64 = 10;
    const COPY_BYTES: u64 = 100;
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let write = store.database().begin_write().unwrap();
    for index in 0..OWN {
        let content_id = ContentId::from_bytes(indexed(1, index));
        let hash = CiphertextBlobHash::from_bytes(indexed(2, index));
        let record = ContentPinRecord {
            revision: 1,
            content_id,
            hash,
            ciphertext_bytes: OWN_BYTES,
            references: vec![user_reference()],
            retained_until_ms: 0,
            eligible_after_ms: None,
            last_used_at_ms: 1,
        };
        crate::pins::persistence::write_pin(&write, &record).unwrap();
        budget::seed_held_in_write(
            &write,
            PhysicalBlobKey::from_bytes(*hash.as_bytes()),
            OWN_BYTES,
            &crate::pins::physical_content_owner(content_id),
            1,
        )
        .unwrap();
    }
    write.commit().unwrap();
    seed_copies(&store, COPIES, COPY_BYTES);
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    let own_bytes = u64::from(OWN) * OWN_BYTES;
    let evicted = 300;
    let kept_cache = u64::from(COPIES - evicted) * COPY_BYTES;
    store.set_storage_budget(StorageBudget::Fixed(own_bytes + kept_cache));
    let findings = store.run_deferred_audits();

    assert!(findings.is_empty(), "{findings:?}");
    let health = store.health().unwrap();
    assert_eq!(health.storage.own_bytes, own_bytes);
    assert_eq!(health.storage.cache_bytes, kept_cache);
    assert!(!health.storage.full);
    let blobs = store.physical_blobs();
    for index in [0, evicted - 1] {
        assert!(
            !blobs
                .is_held(PhysicalBlobKey::from_bytes(indexed(3, index)))
                .unwrap()
        );
    }
    for index in [evicted, COPIES - 1] {
        assert!(
            blobs
                .is_held(PhysicalBlobKey::from_bytes(indexed(3, index)))
                .unwrap()
        );
    }
    for index in [0, OWN - 1] {
        assert!(
            blobs
                .is_held(PhysicalBlobKey::from_bytes(indexed(2, index)))
                .unwrap()
        );
    }
}

#[test]
fn own_content_past_the_budget_is_kept_and_storage_is_full() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let copy = PhysicalBlobKey::from_bytes([5; 32]);
    let own = PhysicalBlobKey::from_bytes([6; 32]);
    store.set_storage_budget(StorageBudget::Fixed(1_000));
    store
        .physical_blobs()
        .add_owner(copy, 50, copy_owner([7; 32]), 10)
        .unwrap();

    store.set_storage_budget(StorageBudget::Fixed(100));
    store
        .physical_blobs()
        .add_owner(
            own,
            150,
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachment(ContentId::from_bytes([8; 32])),
            },
            20,
        )
        .unwrap();

    assert!(store.physical_blobs().is_held(own).unwrap());
    assert!(!store.physical_blobs().is_held(copy).unwrap());
    let storage = store.health().unwrap().storage;
    assert_eq!(storage.own_bytes, 150);
    assert_eq!(storage.cache_bytes, 0);
    assert!(storage.full);
    // M2 foundation: a copy becomes protected mirror custody in one CAS write.
    // The setting/prefetch producer is deliberately absent; callers must guard
    // their cross-room interests before removing the final logical mirror tag.
    use crate::{
        PhysicalBlobKey, PhysicalBlobLeaseInput, PhysicalBlobLeaseKind, PhysicalBlobLeaseScope,
        PhysicalBlobLeaseToken, PhysicalBlobStoreError,
    };
    let mirror = PhysicalBlobKey::from_bytes([40; 32]);
    let shared = PhysicalBlobKey::from_bytes([42; 32]);
    let content = ContentId::from_bytes([41; 32]);
    let shared_content = ContentId::from_bytes([43; 32]);
    let other = ContentId::from_bytes([44; 32]);
    store.set_storage_budget(StorageBudget::Fixed(1000));
    let first = store
        .physical_blobs()
        .add_owner(mirror, 150, copy_owner(*content.as_bytes()), 30)
        .unwrap()
        .0;
    let before = (
        store.physical_blobs().get(mirror).unwrap(),
        store.physical_blobs().owners(mirror, 10).unwrap(),
    );
    assert!(matches!(
        store.physical_blobs().swap_scoped_attachment_mirror(
            mirror,
            150,
            content,
            first.revision - 1,
            true,
            31
        ),
        Err(PhysicalBlobStoreError::RevisionConflict { .. })
    ));
    assert!(matches!(
        store.physical_blobs().swap_scoped_attachment_mirror(
            mirror,
            151,
            content,
            first.revision,
            true,
            31
        ),
        Err(PhysicalBlobStoreError::HashSizeConflict)
    ));
    assert!(matches!(
        store.physical_blobs().swap_scoped_attachment_mirror(
            mirror,
            150,
            ContentId::from_bytes([77; 32]),
            first.revision,
            true,
            31
        ),
        Err(PhysicalBlobStoreError::OwnerConflict)
    ));
    assert_eq!(
        (
            store.physical_blobs().get(mirror).unwrap(),
            store.physical_blobs().owners(mirror, 10).unwrap()
        ),
        before
    );
    store
        .physical_blobs()
        .swap_scoped_attachment_mirror(mirror, 150, content, first.revision, true, 32)
        .unwrap();
    store
        .physical_blobs()
        .add_owner(shared, 200, copy_owner(*shared_content.as_bytes()), 33)
        .unwrap();
    store
        .physical_blobs()
        .add_owner(
            shared,
            200,
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachmentMirror(other),
            },
            34,
        )
        .unwrap();
    let token = PhysicalBlobLeaseToken::from_bytes([45; 16]);
    let (lease, _) = store
        .physical_blobs()
        .acquire_lease(PhysicalBlobLeaseInput {
            key: shared,
            exact_bytes: 200,
            token,
            scope: PhysicalBlobLeaseScope::ScopedAttachment(shared_content),
            kind: PhysicalBlobLeaseKind::Serve,
            now_ms: 35,
            ttl_ms: crate::MAX_PHYSICAL_BLOB_LEASE_TTL_MS,
        })
        .unwrap();
    let lease_bytes = {
        let read = store.database().begin_read().unwrap();
        read.open_table(crate::schema::PHYSICAL_BLOB_LEASES)
            .unwrap()
            .get(lease.token.as_bytes().as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec()
    };
    let revision = store
        .physical_blobs()
        .get(shared)
        .unwrap()
        .unwrap()
        .revision;
    let shared_pinned = store
        .physical_blobs()
        .swap_scoped_attachment_mirror(shared, 200, shared_content, revision, true, 36)
        .unwrap();
    store.set_storage_budget(StorageBudget::Fixed(100));
    store.enforce_storage_budget(37).unwrap();
    assert!(store.physical_blobs().is_held(mirror).unwrap());
    assert!(store.physical_blobs().is_held(shared).unwrap());
    assert_eq!(store.health().unwrap().storage.own_bytes, 500);
    let shared_copy = store
        .physical_blobs()
        .swap_scoped_attachment_mirror(
            shared,
            200,
            shared_content,
            shared_pinned.revision,
            false,
            38,
        )
        .unwrap();
    assert!(shared_copy.eligible_after_ms.is_none());
    assert!(
        store
            .physical_blobs()
            .owners(shared, 10)
            .unwrap()
            .iter()
            .any(|owner| owner.kind == PhysicalBlobOwnerKind::ScopedAttachmentMirror(other)),
        "another logical mirror owner still protects shared ciphertext"
    );
    {
        let read = store.database().begin_read().unwrap();
        assert_eq!(
            read.open_table(crate::schema::PHYSICAL_BLOB_LEASES)
                .unwrap()
                .get(token.as_bytes().as_slice())
                .unwrap()
                .unwrap()
                .value(),
            lease_bytes.as_slice()
        );
    }
    crate::physical_blobs::gc::audit(&store.database()).unwrap();
    drop(store);
    let store = Store::open(Some(directory.path())).unwrap();
    store.set_storage_budget(StorageBudget::Fixed(100));
    store.enforce_storage_budget(39).unwrap();
    assert!(
        store
            .physical_blobs()
            .owners(mirror, 10)
            .unwrap()
            .iter()
            .any(|owner| owner.kind == PhysicalBlobOwnerKind::ScopedAttachmentMirror(content))
    );
    assert!(store.physical_blobs().is_held(mirror).unwrap());
    assert!(store.physical_blobs().is_held(shared).unwrap());
    let revision = store
        .physical_blobs()
        .get(mirror)
        .unwrap()
        .unwrap()
        .revision;
    let released = store
        .physical_blobs()
        .swap_scoped_attachment_mirror(mirror, 150, content, revision, false, 40)
        .unwrap();
    assert!(
        released.eligible_after_ms.is_some(),
        "last mirror downgrade returns the copy to ordinary eviction"
    );
    assert!(!store.physical_blobs().is_held(mirror).unwrap());
    assert!(store.physical_blobs().is_held(shared).unwrap());
    assert!(store.physical_blobs().is_held(own).unwrap());
    crate::physical_blobs::gc::audit(&store.database()).unwrap();
}

/// A DM file pinned through the content pins grows the content as much as a
/// Space upload: it runs the budget too and releases a copy to make room.
#[test]
fn a_pinned_dm_file_runs_the_budget() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    seed_copies(&store, 1, 50);
    store.set_storage_budget(StorageBudget::Fixed(100));

    store
        .content_pins()
        .add_reference(
            ContentId::from_bytes([20; 32]),
            CiphertextBlobHash::from_bytes([21; 32]),
            80,
            ContentPinReference {
                created_at_ms: NOW_MS,
                retain_until_ms: NOW_MS,
                ..user_reference()
            },
            NOW_MS,
        )
        .unwrap();

    assert_eq!(scans(&store), 1);
    assert!(
        !store
            .physical_blobs()
            .is_held(PhysicalBlobKey::from_bytes(indexed(3, 0)))
            .unwrap()
    );
    assert!(
        store
            .physical_blobs()
            .is_held(PhysicalBlobKey::from_bytes([21; 32]))
            .unwrap()
    );
}

/// With room on the volume a write never reads the blobs, however many there
/// are; near the reserve it scans, and then at most once a minute.
#[test]
fn a_write_with_ample_free_space_does_not_scan_the_blobs() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    seed_copies(&store, 2_000, 100);
    store.set_storage_budget(StorageBudget::FreeSpace(u64::MAX));

    store
        .physical_blobs()
        .add_owner(
            PhysicalBlobKey::from_bytes([30; 32]),
            100,
            copy_owner([31; 32]),
            NOW_MS,
        )
        .unwrap();
    assert_eq!(scans(&store), 0);

    store.set_storage_budget(StorageBudget::FreeSpace(0));
    for marker in [32, 34] {
        store
            .physical_blobs()
            .add_owner(
                PhysicalBlobKey::from_bytes([marker; 32]),
                100,
                own_owner([marker + 1; 32]),
                NOW_MS,
            )
            .unwrap();
    }
    assert_eq!(scans(&store), 1);
}

/// P-5: the pass after open reads the blobs and returns while a writer is
/// still held elsewhere, so it never makes the first user action queue.
#[test]
fn an_under_budget_pass_never_takes_the_writer() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let store = &store;
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (result_tx, result_rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            store
                .hold_writer_until(&held_tx, &release_rx)
                .expect("the writer is held");
        });
        held_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the writer is held");
        scope.spawn(move || {
            let status = store.enforce_storage_budget(NOW_MS);
            result_tx.send(status).expect("the result is received");
        });
        let status = result_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the under-budget pass does not wait for the writer");
        assert!(!status.unwrap().full);
        release_tx.send(()).expect("the writer is released");
    });
}

fn own_owner(content: [u8; 32]) -> PhysicalBlobOwner {
    PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachment(ContentId::from_bytes(content)),
    }
}

/// R-STORE-6: with the volume below its reserve, eviction releases only what the shortfall needs,
/// due for collection at once; copies still in their collection grace count as used, so repeated
/// writes release no more; and no new copy is kept until the disk recovers. Own content is still
/// kept.
#[test]
fn repeated_evictions_under_a_short_volume_release_only_the_shortfall() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    seed_copies(&store, 4, 50);
    let shortfall = 100;
    let budget = StorageBudget::FreeSpace(CONTENT_STORAGE_FREE_RESERVE_BYTES - shortfall);
    let evicted = |store: &Store| {
        (0..4)
            .filter(|index| {
                !store
                    .physical_blobs()
                    .is_held(PhysicalBlobKey::from_bytes(indexed(3, *index)))
                    .unwrap()
            })
            .count()
    };

    for marker in [40_u8, 42] {
        store.set_storage_budget(budget);
        store
            .physical_blobs()
            .add_owner(
                PhysicalBlobKey::from_bytes([marker; 32]),
                1,
                own_owner([marker + 1; 32]),
                NOW_MS,
            )
            .unwrap();
        assert_eq!(evicted(&store), 2, "only the shortfall is released, once");
    }
    let due = store
        .physical_blobs()
        .get(PhysicalBlobKey::from_bytes(indexed(3, 0)))
        .unwrap()
        .unwrap();
    assert!(due.eligible_after_ms.is_some_and(|at| at <= NOW_MS));

    store.set_storage_budget(budget);
    assert!(matches!(
        store.physical_blobs().add_owner(
            PhysicalBlobKey::from_bytes([50; 32]),
            1,
            copy_owner([51; 32]),
            NOW_MS,
        ),
        Err(crate::PhysicalBlobStoreError::StorageFull)
    ));
}

/// A checkpoint is derived from the account's sources: a bad one is dropped
/// with its evidence, and reading the view then finds none to rebuild from
/// instead of failing.
#[test]
fn a_corrupt_account_view_checkpoint_is_dropped_for_a_rebuild() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let account = hub_core::ids::AccountId::from_bytes([40; 32]);
    insert_raw(&store, schema::ACCOUNT_VIEW_HEADER, account.as_bytes());
    assert!(
        store
            .account_views()
            .materialize_current_checkpoint(account)
            .is_err()
    );
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    store.run_deferred_audits();

    assert_eq!(
        store.table_state("account_views"),
        Some(StoreTableState::Repaired)
    );
    assert!(
        store
            .account_views()
            .materialize_current_checkpoint(account)
            .unwrap()
            .is_none()
    );
}

/// A refresh marker is tied to its peer frontier's fail-closed flag, so an
/// unreadable one is reported and kept, never dropped.
#[test]
fn a_corrupt_peer_governance_refresh_marker_opens_degraded_and_is_kept() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    insert_raw(&store, schema::PEER_GOVERNANCE_REFRESH, &[41; 3]);
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    store.run_deferred_audits();

    assert_eq!(
        store.table_state("peer_governance_refresh"),
        Some(StoreTableState::Degraded)
    );
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::PEER_GOVERNANCE_REFRESH).unwrap();
    assert!(table.get([41_u8; 3].as_slice()).unwrap().is_some());
}

/// One HubCard row that does not decode is dropped by the pass after open, and the check passes
/// again; it never fails the open.
#[test]
fn an_unreadable_hub_card_row_is_dropped_after_open() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    insert_raw(&store, schema::HUB_CARDS, &[5; 100]);
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    store.run_deferred_audits();

    assert_eq!(
        store.table_state("hub_cards"),
        Some(StoreTableState::Repaired)
    );
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::HUB_CARDS).unwrap();
    assert!(table.get([5_u8; 100].as_slice()).unwrap().is_none());
}

/// One route row that does not decode is dropped by the pass after open; it never fails the
/// open or another account's dial.
#[test]
fn an_unreadable_device_route_row_is_dropped_after_open() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    insert_raw(&store, schema::DEVICE_ROUTES, &[5; 10]);
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    store.run_deferred_audits();

    assert_eq!(
        store.table_state("device_routes"),
        Some(StoreTableState::Repaired)
    );
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::DEVICE_ROUTES).unwrap();
    assert!(table.get([5_u8; 10].as_slice()).unwrap().is_none());
}

/// A pairing bootstrap row that does not check out is reported by the open, which succeeds, and
/// the row is kept: it is signed install evidence.
#[test]
fn an_unreadable_pairing_bootstrap_row_opens_degraded_and_is_kept() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    insert_raw(&store, schema::PAIRING_BOOTSTRAPS, &[5; 32]);
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();

    assert_eq!(
        store.table_state("pairing_bootstraps"),
        Some(StoreTableState::Degraded)
    );
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::PAIRING_BOOTSTRAPS).unwrap();
    assert!(table.get([5_u8; 32].as_slice()).unwrap().is_some());
}

fn set_last_full_audit(store: &Store, at_ms: u64) {
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::STORE_AUDIT_STATE)
        .unwrap()
        .insert(FULL_AUDIT_KEY, at_ms)
        .unwrap();
    write.commit().unwrap();
}

/// A clean store that ran the full pass lately skips it at the next launch; once the interval
/// passed, it runs again and finds what changed meanwhile.
#[test]
fn the_full_pass_runs_again_only_after_its_interval_on_a_clean_store() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    assert!(store.run_deferred_audits().is_empty());
    insert_raw(&store, schema::ACCOUNT_BLOCKS, &[9; 3]);
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    assert!(store.run_deferred_audits().is_empty());
    assert!(store.health().unwrap().deferred_audits_done);
    let now = hub_core::time::unix_now_ms_saturating();
    set_last_full_audit(&store, now - FULL_AUDIT_INTERVAL_MS);
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    store.run_deferred_audits();
    assert_eq!(
        store.table_state("account_blocks"),
        Some(StoreTableState::Degraded)
    );
}

/// A last-pass time in the future (the clock went back) runs the pass.
#[test]
fn a_last_pass_time_in_the_future_runs_the_pass() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    insert_raw(&store, schema::ACCOUNT_BLOCKS, &[9; 3]);
    set_last_full_audit(&store, u64::MAX);
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    store.run_deferred_audits();
    assert_eq!(
        store.table_state("account_blocks"),
        Some(StoreTableState::Degraded)
    );
}

#[test]
fn download_reservations_admit_before_get_and_commit_without_double_charge() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let reserve = CONTENT_STORAGE_FREE_RESERVE_BYTES;
    store.set_storage_budget(StorageBudget::FreeSpace(reserve + 100));
    let first_key = PhysicalBlobKey::from_bytes([211; 32]);
    let second_key = PhysicalBlobKey::from_bytes([212; 32]);
    let first = store.reserve_blob_download(first_key, 60, 0, true).unwrap();
    assert!(matches!(
        store.reserve_blob_download(second_key, 60, 0, true),
        Err(PhysicalBlobStoreError::StorageFull)
    ));
    let second = store
        .reserve_blob_download(second_key, 40, 0, true)
        .unwrap();
    // Both GETs have now written their admitted bytes. Commit at the reserve.
    store.set_storage_budget(StorageBudget::FreeSpace(reserve));
    store
        .physical_blobs()
        .add_owner_reserved(first_key, 60, copy_owner([213; 32]), NOW_MS, &first)
        .unwrap();
    store
        .physical_blobs()
        .add_owner_reserved(second_key, 40, copy_owner([214; 32]), NOW_MS, &second)
        .unwrap();
    assert_eq!(store.health().unwrap().storage.cache_bytes, 100);
    drop(first);
    drop(second);
    assert_eq!(*store.store_health.download_reserved.lock().unwrap(), 0);
    store.set_storage_budget(StorageBudget::FreeSpace(0));
    let own = store
        .reserve_blob_download(first_key, 50, 0, false)
        .unwrap();
    drop(own);
    store.set_storage_budget(StorageBudget::FreeSpace(reserve + 50));
    let aborted = store.reserve_blob_download(first_key, 50, 0, true).unwrap();
    drop(aborted);
    assert!(store.reserve_blob_download(second_key, 50, 0, true).is_ok());
}

/// A download that goes on reserves the missing bytes and a margin, so a nearly complete file
/// needs no room for all of itself; each download gives back what it wrote, so several at once
/// are not charged for bytes the free space already shows. The reserve holds throughout.
#[test]
fn a_resumed_download_reserves_only_what_it_still_writes() {
    const MIB: u64 = 1024 * 1024;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let free = |bytes: u64| {
        store.set_storage_budget(StorageBudget::FreeSpace(
            CONTENT_STORAGE_FREE_RESERVE_BYTES + bytes,
        ));
    };
    let reserved = || *store.store_health.download_reserved.lock().unwrap();
    let first_key = PhysicalBlobKey::from_bytes([221; 32]);
    let second_key = PhysicalBlobKey::from_bytes([222; 32]);
    let file = 1024 * MIB;
    let margin = file / 256 + RESUMED_DOWNLOAD_MARGIN_BYTES;

    // 896 of 1024 MiB stored: 128 MiB and the margin are enough, one byte less is not.
    free(128 * MIB + margin - 1);
    assert!(matches!(
        store.reserve_blob_download(first_key, file, 896 * MIB, true),
        Err(PhysicalBlobStoreError::StorageFull)
    ));
    free(128 * MIB + margin);
    assert!(
        matches!(
            store.reserve_blob_download(first_key, file, 0, true),
            Err(PhysicalBlobStoreError::StorageFull)
        ),
        "without verified progress the whole file is reserved"
    );
    let first = store
        .reserve_blob_download(first_key, file, 896 * MIB, true)
        .unwrap();
    assert_eq!(reserved(), 128 * MIB + margin);
    assert!(
        store
            .reserve_blob_download(second_key, MIB, 0, true)
            .is_err()
    );

    // The first writes 100 MiB, and 64 MiB come free: only what neither wrote is taken.
    first.note_written(100 * MIB);
    free(28 * MIB + margin + 64 * MIB);
    assert_eq!(reserved(), 28 * MIB + margin);
    assert!(
        store
            .reserve_blob_download(second_key, 64 * MIB + 1, 0, true)
            .is_err()
    );
    let second = store
        .reserve_blob_download(second_key, 64 * MIB, 0, true)
        .unwrap();
    second.note_written(u64::MAX);
    assert_eq!(reserved(), 28 * MIB + margin);
    drop(second);
    drop(first);
    assert_eq!(reserved(), 0);

    // A small file never reserves more than itself, and without the volume's free space stored
    // bytes prove nothing.
    assert_eq!(download_growth(100, 99), 100);
    store.set_storage_budget(StorageBudget::Fixed(file));
    let blind = store
        .reserve_blob_download(first_key, file, 896 * MIB, true)
        .unwrap();
    blind.note_written(file);
    assert_eq!(reserved(), file);
}
