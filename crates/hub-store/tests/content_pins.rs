use hub_core::ids::{CiphertextBlobHash, ContentId};
use hub_store::{
    CONTENT_GC_GRACE_MS, ContentGcClaimToken, ContentLeaseKind, ContentLeaseToken,
    ContentPinOwnerId, ContentPinReason, ContentPinReference, ContentPinStoreError,
    MAX_CONTENT_LEASE_TTL_MS, MAX_PHYSICAL_BLOB_BYTES_TOTAL, PHYSICAL_BLOB_GC_GRACE_MS,
    PhysicalBlobGcClaimToken, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind,
    PhysicalBlobStoreError, Store, StoreError,
};
use redb::{ReadableTable, TableDefinition};

const CONTENT_PINS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("content_pins");
const CONTENT_LEASES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("content_leases");
const CONTENT_GC_CLAIMS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("content_gc_claims");
const CONTENT_QUARANTINES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("content_quarantines");

const NOW_MS: u64 = 1_784_067_201_000;

fn content(byte: u8) -> ContentId {
    ContentId::from_bytes([byte; 32])
}

fn hash(byte: u8) -> CiphertextBlobHash {
    CiphertextBlobHash::from_bytes([byte; 32])
}

fn indexed_content(index: u16) -> ContentId {
    let mut bytes = [0_u8; 32];
    bytes[..2].copy_from_slice(&index.to_le_bytes());
    ContentId::from_bytes(bytes)
}

fn indexed_hash(index: u16) -> CiphertextBlobHash {
    let mut bytes = [0_u8; 32];
    bytes[..2].copy_from_slice(&index.to_be_bytes());
    CiphertextBlobHash::from_bytes(bytes)
}

fn reference(
    owner: u8,
    reason: ContentPinReason,
    expires_at_ms: Option<u64>,
    retain_until_ms: u64,
) -> ContentPinReference {
    ContentPinReference {
        owner_id: ContentPinOwnerId::from_bytes([owner; 16]),
        reason,
        created_at_ms: NOW_MS,
        expires_at_ms,
        retain_until_ms,
    }
}

fn corrupt_row(
    path: &std::path::Path,
    table_definition: TableDefinition<&[u8], &[u8]>,
    key: &[u8],
) {
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    let mut table = write.open_table(table_definition).unwrap();
    let mut value = table.get(key).unwrap().unwrap().value().to_vec();
    let last = value.last_mut().unwrap();
    *last ^= 0xff;
    table.insert(key, value.as_slice()).unwrap();
    drop(table);
    write.commit().unwrap();
}

fn physical_key(blob_hash: CiphertextBlobHash) -> PhysicalBlobKey {
    PhysicalBlobKey::from_bytes(*blob_hash.as_bytes())
}

#[test]
fn startup_rejects_corrupt_content_pin_row() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    store
        .content_pins()
        .add_reference(
            content(20),
            hash(21),
            1_024,
            reference(22, ContentPinReason::User, None, NOW_MS),
            NOW_MS,
        )
        .unwrap();
    let path = store.database_path();
    drop(store);
    corrupt_row(&path, CONTENT_PINS, content(20).as_bytes());

    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::Corrupt("content pin audit failed"))
    ));
}

#[test]
fn content_aliases_share_one_physical_record_and_release_exact_owners() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let shared_hash = hash(30);
    let first_id = content(31);
    let second_id = content(32);
    let first_reference = reference(31, ContentPinReason::User, None, NOW_MS);
    let second_reference = reference(32, ContentPinReason::Reseed, None, NOW_MS);

    store
        .content_pins()
        .add_reference(
            first_id,
            shared_hash,
            1_024,
            first_reference.clone(),
            NOW_MS,
        )
        .unwrap();
    store
        .content_pins()
        .add_reference(
            second_id,
            shared_hash,
            1_024,
            second_reference.clone(),
            NOW_MS,
        )
        .unwrap();

    let key = physical_key(shared_hash);
    assert_eq!(
        store
            .physical_blobs()
            .get(key)
            .unwrap()
            .unwrap()
            .exact_bytes,
        1_024
    );
    let owners = store.physical_blobs().owners(key, 4).unwrap();
    assert_eq!(owners.len(), 2);
    assert!(
        owners
            .iter()
            .any(|owner| owner.kind == PhysicalBlobOwnerKind::Content(first_id))
    );
    assert!(
        owners
            .iter()
            .any(|owner| owner.kind == PhysicalBlobOwnerKind::Content(second_id))
    );

    store
        .content_pins()
        .remove_reference(first_id, &first_reference, NOW_MS + 1)
        .unwrap();
    let owners = store.physical_blobs().owners(key, 4).unwrap();
    assert_eq!(
        owners,
        vec![PhysicalBlobOwner {
            kind: PhysicalBlobOwnerKind::Content(second_id)
        }]
    );
    assert!(
        store
            .physical_blobs()
            .get(key)
            .unwrap()
            .unwrap()
            .eligible_after_ms
            .is_none()
    );

    store
        .content_pins()
        .remove_reference(second_id, &second_reference, NOW_MS + 2)
        .unwrap();
    assert!(store.physical_blobs().owners(key, 4).unwrap().is_empty());
    assert_eq!(
        store
            .physical_blobs()
            .get(key)
            .unwrap()
            .unwrap()
            .eligible_after_ms,
        Some(NOW_MS + 2 + PHYSICAL_BLOB_GC_GRACE_MS)
    );
}

#[test]
fn physical_binding_conflict_rolls_back_logical_reference() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let shared_hash = hash(33);
    let key = physical_key(shared_hash);
    store
        .physical_blobs()
        .add_owner(
            key,
            100,
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::Content(content(34)),
            },
            NOW_MS,
        )
        .unwrap();

    assert!(matches!(
        store.content_pins().add_reference(
            content(35),
            shared_hash,
            101,
            reference(35, ContentPinReason::User, None, NOW_MS),
            NOW_MS,
        ),
        Err(ContentPinStoreError::PhysicalBlob(
            PhysicalBlobStoreError::HashSizeConflict
        ))
    ));
    assert!(store.content_pins().get(content(35)).unwrap().is_none());
    assert_eq!(store.physical_blobs().owners(key, 4).unwrap().len(), 1);
}

#[test]
fn startup_cross_audit_rejects_missing_or_extra_content_owner() {
    for missing in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let content_id = content(if missing { 38 } else { 39 });
        let blob_hash = hash(if missing { 40 } else { 41 });
        let key = physical_key(blob_hash);
        if missing {
            store
                .content_pins()
                .add_reference(
                    content_id,
                    blob_hash,
                    100,
                    reference(38, ContentPinReason::User, None, NOW_MS),
                    NOW_MS,
                )
                .unwrap();
            store
                .physical_blobs()
                .remove_owner(
                    key,
                    100,
                    &PhysicalBlobOwner {
                        kind: PhysicalBlobOwnerKind::Content(content_id),
                    },
                    NOW_MS + 1,
                )
                .unwrap();
        } else {
            store
                .physical_blobs()
                .add_owner(
                    key,
                    100,
                    PhysicalBlobOwner {
                        kind: PhysicalBlobOwnerKind::Content(content_id),
                    },
                    NOW_MS,
                )
                .unwrap();
        }
        drop(store);

        assert!(matches!(
            Store::open(Some(directory.path())),
            Err(StoreError::Corrupt("content pin audit failed"))
        ));
    }
}

#[test]
fn timed_reference_expiry_releases_physical_owner_with_retention_floor() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let content_id = content(36);
    let blob_hash = hash(37);
    let key = physical_key(blob_hash);
    let expires_at = NOW_MS + 1;
    let retain_until = NOW_MS + PHYSICAL_BLOB_GC_GRACE_MS + 50;
    store
        .content_pins()
        .add_reference(
            content_id,
            blob_hash,
            100,
            reference(
                36,
                ContentPinReason::RoomHistory,
                Some(expires_at),
                retain_until,
            ),
            NOW_MS,
        )
        .unwrap();

    assert_eq!(store.physical_blobs().owners(key, 4).unwrap().len(), 1);
    store.content_gc().refresh_eligibility(expires_at).unwrap();
    assert!(store.physical_blobs().owners(key, 4).unwrap().is_empty());
    let physical = store.physical_blobs().get(key).unwrap().unwrap();
    assert_eq!(physical.retain_until_ms, retain_until);
    assert_eq!(physical.eligible_after_ms, Some(retain_until));
}

#[test]
fn removing_final_live_reference_prunes_expired_floor_and_reopens() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let content_id = content(42);
    let blob_hash = hash(43);
    let key = physical_key(blob_hash);
    let expired_floor = NOW_MS + PHYSICAL_BLOB_GC_GRACE_MS + 500;
    let expired = reference(
        42,
        ContentPinReason::RoomHistory,
        Some(NOW_MS + 1),
        expired_floor,
    );
    let live = reference(43, ContentPinReason::User, None, NOW_MS);
    store
        .content_pins()
        .add_reference(content_id, blob_hash, 100, expired, NOW_MS)
        .unwrap();
    store
        .content_pins()
        .add_reference(content_id, blob_hash, 100, live.clone(), NOW_MS)
        .unwrap();

    let record = store
        .content_pins()
        .remove_reference(content_id, &live, NOW_MS + 2)
        .unwrap()
        .unwrap();
    assert!(record.references.is_empty());
    assert_eq!(record.retained_until_ms, expired_floor);
    let physical = store.physical_blobs().get(key).unwrap().unwrap();
    assert_eq!(physical.retain_until_ms, expired_floor);
    assert_eq!(physical.eligible_after_ms, Some(expired_floor));
    drop(store);
    Store::open(Some(directory.path())).unwrap();
}

#[test]
fn legacy_lease_holds_physical_owner_until_final_release_and_restart() {
    for restart in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let marker = if restart { 44 } else { 45 };
        let content_id = content(marker);
        let blob_hash = hash(marker + 2);
        let key = physical_key(blob_hash);
        let owner = reference(marker, ContentPinReason::User, None, NOW_MS);
        let token = ContentLeaseToken::from_bytes([marker; 16]);
        store
            .content_pins()
            .add_reference(content_id, blob_hash, 100, owner.clone(), NOW_MS)
            .unwrap();
        store
            .content_pins()
            .acquire_lease(
                content_id,
                blob_hash,
                100,
                token,
                ContentLeaseKind::Serve,
                NOW_MS,
                MAX_CONTENT_LEASE_TTL_MS,
            )
            .unwrap();
        store
            .content_pins()
            .remove_reference(content_id, &owner, NOW_MS + 1)
            .unwrap();
        assert_eq!(store.physical_blobs().owners(key, 4).unwrap().len(), 1);
        assert!(
            store
                .physical_blobs()
                .get(key)
                .unwrap()
                .unwrap()
                .eligible_after_ms
                .is_none()
        );

        if restart {
            drop(store);
            let reopened = Store::open(Some(directory.path())).unwrap();
            assert!(reopened.physical_blobs().owners(key, 4).unwrap().is_empty());
        } else {
            store
                .content_pins()
                .release_lease(content_id, token, NOW_MS + 2)
                .unwrap();
            assert!(store.physical_blobs().owners(key, 4).unwrap().is_empty());
            assert!(
                store
                    .physical_blobs()
                    .get(key)
                    .unwrap()
                    .unwrap()
                    .eligible_after_ms
                    .is_some()
            );
        }
    }
}

#[test]
fn lease_reacquires_physical_custody_and_rejects_a_physical_claim() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let content_id = content(52);
    let blob_hash = hash(53);
    let key = physical_key(blob_hash);
    let owner = reference(52, ContentPinReason::User, None, NOW_MS);
    store
        .content_pins()
        .add_reference(content_id, blob_hash, 100, owner.clone(), NOW_MS)
        .unwrap();
    store
        .content_pins()
        .remove_reference(content_id, &owner, NOW_MS + 1)
        .unwrap();
    assert!(store.physical_blobs().owners(key, 4).unwrap().is_empty());

    let lease_token = ContentLeaseToken::from_bytes([52; 16]);
    store
        .content_pins()
        .acquire_lease(
            content_id,
            blob_hash,
            100,
            lease_token,
            ContentLeaseKind::Serve,
            NOW_MS + 2,
            MAX_CONTENT_LEASE_TTL_MS,
        )
        .unwrap();
    assert_eq!(store.physical_blobs().owners(key, 4).unwrap().len(), 1);
    let physical = store.physical_blobs().get(key).unwrap().unwrap();
    assert!(physical.eligible_after_ms.is_none());
    assert!(matches!(
        store.physical_blobs().claim(
            key,
            100,
            physical.revision,
            PhysicalBlobGcClaimToken::from_bytes([53; 16]),
            Vec::new(),
            NOW_MS + 2 + PHYSICAL_BLOB_GC_GRACE_MS,
        ),
        Err(PhysicalBlobStoreError::GcNotEligible)
    ));
    store
        .content_pins()
        .release_lease(content_id, lease_token, NOW_MS + 3)
        .unwrap();

    let claimable = store.physical_blobs().get(key).unwrap().unwrap();
    let eligible = claimable.eligible_after_ms.unwrap();
    store
        .physical_blobs()
        .claim(
            key,
            100,
            claimable.revision,
            PhysicalBlobGcClaimToken::from_bytes([54; 16]),
            Vec::new(),
            eligible,
        )
        .unwrap();
    assert!(matches!(
        store.content_pins().acquire_lease(
            content_id,
            blob_hash,
            100,
            ContentLeaseToken::from_bytes([55; 16]),
            ContentLeaseKind::Serve,
            eligible,
            MAX_CONTENT_LEASE_TTL_MS,
        ),
        Err(ContentPinStoreError::PhysicalBlob(
            PhysicalBlobStoreError::ClaimConflict
        ))
    ));
    assert_eq!(
        store
            .content_pins()
            .list_active_leases(content_id)
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn alias_operations_clamp_to_shared_physical_clock() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let blob_hash = hash(48);
    let first_id = content(49);
    store
        .content_pins()
        .add_reference(
            first_id,
            blob_hash,
            100,
            reference(49, ContentPinReason::User, None, NOW_MS),
            NOW_MS,
        )
        .unwrap();
    store
        .content_pins()
        .add_reference(
            content(50),
            blob_hash,
            100,
            reference(50, ContentPinReason::User, None, NOW_MS),
            NOW_MS + 2,
        )
        .unwrap();

    store
        .content_pins()
        .add_reference(
            first_id,
            blob_hash,
            100,
            reference(51, ContentPinReason::Reseed, None, NOW_MS),
            NOW_MS + 1,
        )
        .unwrap();
    assert_eq!(
        store
            .physical_blobs()
            .get(physical_key(blob_hash))
            .unwrap()
            .unwrap()
            .last_used_at_ms,
        NOW_MS + 2
    );
}

#[test]
fn startup_rejects_corrupt_content_lease_row() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let token = ContentLeaseToken::from_bytes([23; 16]);
    store
        .content_pins()
        .acquire_lease(
            content(24),
            hash(25),
            1_024,
            token,
            ContentLeaseKind::Serve,
            NOW_MS,
            100,
        )
        .unwrap();
    let path = store.database_path();
    drop(store);
    corrupt_row(&path, CONTENT_LEASES, token.as_bytes());

    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::Corrupt("content lease recovery failed"))
    ));
}

#[test]
fn startup_rejects_corrupt_content_gc_claim_row() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let owner = reference(26, ContentPinReason::User, None, NOW_MS);
    store
        .content_pins()
        .add_reference(content(27), hash(28), 1_024, owner.clone(), NOW_MS)
        .unwrap();
    let unpinned = store
        .content_pins()
        .remove_reference(content(27), &owner, NOW_MS + 1)
        .unwrap()
        .unwrap();
    store
        .content_gc()
        .claim(
            content(27),
            unpinned.revision,
            ContentGcClaimToken::from_bytes([29; 16]),
            unpinned.eligible_after_ms.unwrap(),
        )
        .unwrap();
    let path = store.database_path();
    drop(store);
    corrupt_row(&path, CONTENT_GC_CLAIMS, content(27).as_bytes());

    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::Corrupt("content pin audit failed"))
    ));
}

#[test]
fn startup_rejects_corrupt_content_quarantine_row() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    store
        .content_pins()
        .quarantine_orphan(content(30), hash(31), 1_024, NOW_MS)
        .unwrap();
    let path = store.database_path();
    drop(store);
    corrupt_row(&path, CONTENT_QUARANTINES, content(30).as_bytes());

    assert!(matches!(
        Store::open(Some(directory.path())),
        Err(StoreError::Corrupt("content pin audit failed"))
    ));
}

#[test]
fn restart_preserves_exact_gc_claim_and_release() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let first_reference = reference(1, ContentPinReason::User, None, NOW_MS);
    store
        .content_pins()
        .add_reference(content(1), hash(2), 1_024, first_reference.clone(), NOW_MS)
        .unwrap();
    let removed = store
        .content_pins()
        .remove_reference(content(1), &first_reference, NOW_MS + 1)
        .unwrap()
        .unwrap();
    let eligible = removed.eligible_after_ms.unwrap();
    let token = ContentGcClaimToken::from_bytes([3; 16]);
    let claim = store
        .content_gc()
        .claim(content(1), removed.revision, token, eligible)
        .unwrap();
    assert_eq!(
        store
            .content_gc()
            .claim(content(1), removed.revision, token, eligible + 1)
            .unwrap(),
        claim
    );
    let second_reference = reference(5, ContentPinReason::Reseed, None, NOW_MS);
    store
        .content_pins()
        .add_reference(content(5), hash(6), 2_048, second_reference.clone(), NOW_MS)
        .unwrap();
    let second_removed = store
        .content_pins()
        .remove_reference(content(5), &second_reference, NOW_MS + 1)
        .unwrap()
        .unwrap();
    let second_claim = store
        .content_gc()
        .claim(
            content(5),
            second_removed.revision,
            ContentGcClaimToken::from_bytes([6; 16]),
            second_removed.eligible_after_ms.unwrap(),
        )
        .unwrap();
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened.content_gc().list_claims().unwrap(),
        vec![claim.clone(), second_claim]
    );
    assert_eq!(
        reopened.content_gc().get_claim(content(1)).unwrap(),
        Some(claim)
    );
    assert!(matches!(
        reopened
            .content_gc()
            .release_claim(content(1), ContentGcClaimToken::from_bytes([4; 16])),
        Err(ContentPinStoreError::GcClaimMismatch)
    ));
    assert!(
        reopened
            .content_gc()
            .release_claim(content(1), token)
            .unwrap()
    );
    assert!(
        reopened
            .content_gc()
            .get_claim(content(1))
            .unwrap()
            .is_none()
    );
}

#[test]
fn active_serve_lease_blocks_gc_and_restarts_grace_after_release() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let retained_until_ms = NOW_MS + CONTENT_GC_GRACE_MS + 500;
    let reference = reference(1, ContentPinReason::Reseed, None, retained_until_ms);
    store
        .content_pins()
        .add_reference(content(1), hash(2), 1_024, reference.clone(), NOW_MS)
        .unwrap();
    let removed = store
        .content_pins()
        .remove_reference(content(1), &reference, NOW_MS + 1)
        .unwrap()
        .unwrap();
    let original_eligible = removed.eligible_after_ms.unwrap();
    let lease = ContentLeaseToken::from_bytes([5; 16]);
    store
        .content_pins()
        .acquire_lease(
            content(1),
            hash(2),
            1_024,
            lease,
            ContentLeaseKind::Serve,
            NOW_MS + 2,
            100,
        )
        .unwrap();
    assert_eq!(
        store
            .content_pins()
            .active_lease_count(ContentLeaseKind::Serve)
            .unwrap(),
        1
    );
    assert!(
        store
            .content_gc()
            .candidates(original_eligible, 1)
            .unwrap()
            .is_empty()
    );

    store
        .content_pins()
        .release_lease(content(1), lease, NOW_MS + 3)
        .unwrap();
    assert_eq!(
        store
            .content_pins()
            .active_lease_count(ContentLeaseKind::Serve)
            .unwrap(),
        0
    );
    let record = store.content_pins().get(content(1)).unwrap().unwrap();
    assert_eq!(record.retained_until_ms, retained_until_ms);
    assert_eq!(record.eligible_after_ms, Some(retained_until_ms));
}

#[test]
fn retention_may_outlive_reference_expiry() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let expires = NOW_MS + 10;
    let retained = NOW_MS + CONTENT_GC_GRACE_MS + 500;
    store
        .content_pins()
        .add_reference(
            content(1),
            hash(2),
            1_024,
            reference(1, ContentPinReason::RoomHistory, Some(expires), retained),
            NOW_MS,
        )
        .unwrap();
    assert_eq!(store.content_gc().refresh_eligibility(expires).unwrap(), 1);
    let record = store.content_pins().get(content(1)).unwrap().unwrap();
    assert_eq!(record.eligible_after_ms, Some(retained));
}

#[test]
fn lease_renewal_uses_a_fresh_bounded_window() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let token = ContentLeaseToken::from_bytes([5; 16]);
    store
        .content_pins()
        .acquire_lease(
            content(1),
            hash(2),
            1_024,
            token,
            ContentLeaseKind::Download,
            NOW_MS,
            100,
        )
        .unwrap();
    let renewed = store
        .content_pins()
        .renew_lease(content(1), token, NOW_MS + 50, MAX_CONTENT_LEASE_TTL_MS)
        .unwrap();
    assert_eq!(
        renewed.expires_at_ms - renewed.acquired_at_ms,
        MAX_CONTENT_LEASE_TTL_MS
    );
}

#[test]
fn same_window_lease_renewal_is_idempotent() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let token = ContentLeaseToken::from_bytes([6; 16]);
    let acquired = store
        .content_pins()
        .acquire_lease(
            content(1),
            hash(2),
            1_024,
            token,
            ContentLeaseKind::Download,
            NOW_MS,
            100,
        )
        .unwrap();
    let renewed = store
        .content_pins()
        .renew_lease(content(1), token, NOW_MS, 1)
        .unwrap();
    assert_eq!(renewed, acquired);
}

#[test]
fn unresolved_claim_blocks_repin_until_released() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let first = reference(1, ContentPinReason::User, None, NOW_MS);
    store
        .content_pins()
        .add_reference(content(1), hash(2), 1_024, first.clone(), NOW_MS)
        .unwrap();
    let removed = store
        .content_pins()
        .remove_reference(content(1), &first, NOW_MS + 1)
        .unwrap()
        .unwrap();
    let eligible = removed.eligible_after_ms.unwrap();
    store
        .content_gc()
        .claim(
            content(1),
            removed.revision,
            ContentGcClaimToken::from_bytes([3; 16]),
            eligible,
        )
        .unwrap();

    assert!(matches!(
        store.content_pins().add_reference(
            content(1),
            hash(2),
            1_024,
            ContentPinReference {
                created_at_ms: eligible,
                retain_until_ms: eligible,
                ..reference(2, ContentPinReason::User, None, NOW_MS)
            },
            eligible,
        ),
        Err(ContentPinStoreError::GcClaimConflict)
    ));
    store
        .content_gc()
        .release_claim(content(1), ContentGcClaimToken::from_bytes([3; 16]))
        .unwrap();
    store
        .content_pins()
        .add_reference(
            content(1),
            hash(2),
            1_024,
            ContentPinReference {
                created_at_ms: eligible,
                retain_until_ms: eligible,
                ..reference(2, ContentPinReason::User, None, NOW_MS)
            },
            eligible,
        )
        .unwrap();
}

#[test]
fn expired_lease_tokens_are_pruned_before_admission() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    for index in 1_u8..=128 {
        let now_ms = NOW_MS + u64::from(index) * 2;
        std::thread::sleep(std::time::Duration::from_millis(2));
        store
            .content_pins()
            .acquire_lease(
                content(1),
                hash(2),
                1_024,
                ContentLeaseToken::from_bytes([index; 16]),
                ContentLeaseKind::Serve,
                now_ms,
                1,
            )
            .unwrap();
    }
    assert!(
        store
            .content_pins()
            .list_active_leases(content(1))
            .unwrap()
            .len()
            <= 1
    );
}

#[test]
fn restart_invalidates_process_leases_and_rearms_unreferenced_content() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    store
        .content_pins()
        .acquire_lease(
            content(1),
            hash(2),
            1_024,
            ContentLeaseToken::from_bytes([1; 16]),
            ContentLeaseKind::Download,
            NOW_MS,
            MAX_CONTENT_LEASE_TTL_MS,
        )
        .unwrap();
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert!(
        reopened
            .content_pins()
            .list_active_leases(content(1))
            .unwrap()
            .is_empty()
    );
    assert!(
        reopened
            .content_pins()
            .get(content(1))
            .unwrap()
            .unwrap()
            .eligible_after_ms
            .is_some()
    );
}

#[test]
fn refresh_prunes_expired_refs_while_permanent_owner_remains() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    store
        .content_pins()
        .add_reference(
            content(1),
            hash(2),
            1_024,
            reference(1, ContentPinReason::User, None, NOW_MS),
            NOW_MS,
        )
        .unwrap();
    for owner in 2_u8..=32 {
        store
            .content_pins()
            .add_reference(
                content(1),
                hash(2),
                1_024,
                reference(owner, ContentPinReason::Reseed, Some(NOW_MS + 1), NOW_MS),
                NOW_MS,
            )
            .unwrap();
    }
    assert_eq!(
        store.content_gc().refresh_eligibility(NOW_MS + 1).unwrap(),
        1
    );
    let record = store.content_pins().get(content(1)).unwrap().unwrap();
    assert_eq!(record.references.len(), 1);
    assert!(record.eligible_after_ms.is_none());
    store
        .content_pins()
        .add_reference(
            content(1),
            hash(2),
            1_024,
            ContentPinReference {
                owner_id: ContentPinOwnerId::from_bytes([33; 16]),
                reason: ContentPinReason::Reseed,
                created_at_ms: NOW_MS + 1,
                expires_at_ms: None,
                retain_until_ms: NOW_MS + 1,
            },
            NOW_MS + 1,
        )
        .unwrap();
}

#[test]
fn regressing_operation_time_fails_closed() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let reference = reference(1, ContentPinReason::User, None, NOW_MS);
    store
        .content_pins()
        .add_reference(content(1), hash(2), 1_024, reference.clone(), NOW_MS)
        .unwrap();
    assert!(matches!(
        store
            .content_pins()
            .remove_reference(content(1), &reference, NOW_MS - 1),
        Err(ContentPinStoreError::TimeRegression)
    ));
    assert!(matches!(
        store.content_pins().acquire_lease(
            content(1),
            hash(2),
            1_024,
            ContentLeaseToken::from_bytes([2; 16]),
            ContentLeaseKind::Serve,
            NOW_MS - 1,
            1,
        ),
        Err(ContentPinStoreError::TimeRegression)
    ));
}

#[test]
fn orphan_quarantine_is_idempotent_and_gc_eligible_after_grace() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();

    let first = store
        .content_pins()
        .quarantine_orphan(content(7), hash(8), 2_048, NOW_MS)
        .unwrap();
    let repeated = store
        .content_pins()
        .quarantine_orphan(content(7), hash(8), 2_048, NOW_MS + 1)
        .unwrap();

    assert_eq!(repeated, first);
    assert_eq!(first.eligible_after_ms, Some(NOW_MS + CONTENT_GC_GRACE_MS));
    assert!(
        store
            .content_gc()
            .candidates(NOW_MS + CONTENT_GC_GRACE_MS - 1, 1)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .content_gc()
            .candidates(NOW_MS + CONTENT_GC_GRACE_MS, 1)
            .unwrap()[0]
            .content_id,
        content(7)
    );
}

#[test]
fn physical_quota_deduplicates_owned_aliases_and_preserves_quarantine_reserve() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let quarter = MAX_PHYSICAL_BLOB_BYTES_TOTAL / 4;
    for marker in 1_u8..=4 {
        store
            .content_pins()
            .add_reference(
                content(marker),
                hash(marker),
                quarter,
                reference(marker, ContentPinReason::User, None, NOW_MS),
                NOW_MS,
            )
            .unwrap();
    }
    store
        .content_pins()
        .add_reference(
            content(10),
            hash(1),
            quarter,
            reference(10, ContentPinReason::User, None, NOW_MS),
            NOW_MS,
        )
        .unwrap();
    assert!(matches!(
        store.content_pins().add_reference(
            content(12),
            hash(12),
            1,
            reference(12, ContentPinReason::User, None, NOW_MS),
            NOW_MS,
        ),
        Err(ContentPinStoreError::PhysicalBlob(
            PhysicalBlobStoreError::ByteQuota
        ))
    ));
    assert!(store.content_pins().get(content(12)).unwrap().is_none());

    store
        .content_pins()
        .quarantine_orphan(content(11), hash(11), 1, NOW_MS)
        .unwrap();
    assert!(matches!(
        store.content_pins().add_reference(
            content(11),
            hash(11),
            1,
            reference(11, ContentPinReason::User, None, NOW_MS),
            NOW_MS,
        ),
        Err(ContentPinStoreError::PhysicalBlob(
            PhysicalBlobStoreError::ByteQuota
        ))
    ));
    drop(store);
    Store::open(Some(directory.path())).unwrap();
}

#[test]
fn orphan_quarantine_count_reserve_is_independent_and_bounded() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    for index in 1..=hub_store::CONTENT_QUARANTINE_RECORD_RESERVE as u16 {
        store
            .content_pins()
            .quarantine_orphan(indexed_content(index), indexed_hash(index), 1, NOW_MS)
            .unwrap();
    }
    let overflow = hub_store::CONTENT_QUARANTINE_RECORD_RESERVE as u16 + 1;
    assert!(matches!(
        store.content_pins().quarantine_orphan(
            indexed_content(overflow),
            indexed_hash(overflow),
            1,
            NOW_MS,
        ),
        Err(ContentPinStoreError::RecordQuota)
    ));
}

#[test]
fn granting_ownership_removes_quarantine_classification() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    store
        .content_pins()
        .quarantine_orphan(content(12), hash(13), 1, NOW_MS)
        .unwrap();
    store
        .content_pins()
        .add_reference(
            content(12),
            hash(13),
            1,
            reference(12, ContentPinReason::User, None, NOW_MS),
            NOW_MS,
        )
        .unwrap();
    drop(store);

    Store::open(Some(directory.path())).unwrap();
}
