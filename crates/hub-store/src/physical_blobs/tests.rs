use super::{
    GC_CLAIMS, LEASE_BLOBS, LEASE_EXPIRIES, LEASES, MAX_PHYSICAL_BLOB_CLAIMS_PAGE,
    MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM, OWNERS, PHYSICAL_BLOB_GC_GRACE_MS, PhysicalBlobApply,
    PhysicalBlobGcClaimToken, PhysicalBlobKey, PhysicalBlobLease, PhysicalBlobLeaseKind,
    PhysicalBlobLeaseScope, PhysicalBlobLeaseToken, PhysicalBlobOwner, PhysicalBlobOwnerKind,
    PhysicalBlobRecord, PhysicalBlobTag, RECORDS, gc, transaction,
};
use hub_core::ids::ContentId;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

fn setup() -> (tempfile::TempDir, redb::Database) {
    let directory = tempfile::tempdir().unwrap();
    let database = redb::Database::create(directory.path().join("physical.redb")).unwrap();
    let write = database.begin_write().unwrap();
    write.open_table(RECORDS).unwrap();
    write.open_table(OWNERS).unwrap();
    write.open_table(LEASES).unwrap();
    write.open_table(GC_CLAIMS).unwrap();
    write.commit().unwrap();
    (directory, database)
}

fn key(byte: u8) -> PhysicalBlobKey {
    PhysicalBlobKey::from_bytes([byte; 32])
}
fn content_scope(byte: u8) -> PhysicalBlobLeaseScope {
    PhysicalBlobLeaseScope::Content(ContentId::from_bytes([byte; 32]))
}
fn scoped_scope(byte: u8) -> PhysicalBlobLeaseScope {
    PhysicalBlobLeaseScope::ScopedAttachment(ContentId::from_bytes([byte; 32]))
}
fn content(byte: u8) -> PhysicalBlobOwner {
    PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::Content(ContentId::from_bytes([byte; 32])),
    }
}
fn scoped(byte: u8) -> PhysicalBlobOwner {
    PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachment(ContentId::from_bytes([byte; 32])),
    }
}
fn active_leases(
    database: &redb::Database,
    blob: PhysicalBlobKey,
    now_ms: u64,
) -> Vec<PhysicalBlobLease> {
    let read = database.begin_read().unwrap();
    let table = read.open_table(LEASES).unwrap();
    table
        .iter()
        .unwrap()
        .map(|row| {
            let (key, value) = row.unwrap();
            let token = super::codec::decode_lease_key(key.value()).unwrap();
            super::codec::decode_lease(token, value.value()).unwrap()
        })
        .filter(|lease| lease.key == blob && lease.expires_at_ms > now_ms)
        .collect()
}

#[test]
fn claim_listing_accepts_the_full_claim_page() {
    let (_directory, database) = setup();
    let read = database.begin_read().unwrap();
    assert!(
        transaction::claims_in_read(&read, MAX_PHYSICAL_BLOB_CLAIMS_PAGE)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        transaction::claims_in_read(&read, MAX_PHYSICAL_BLOB_CLAIMS_PAGE + 1),
        Err(super::PhysicalBlobStoreError::InvalidLimit)
    ));
}

#[test]
fn content_owners_share_custody_but_space_and_non_space_serve_classes_conflict() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    let (record, _) = transaction::add_owner_in_write(&write, key(1), 100, content(2), 1).unwrap();
    assert_eq!(
        record.serve_class,
        Some(super::PhysicalBlobServeClass::Generic)
    );
    transaction::add_owner_in_write(&write, key(1), 100, content(3), 1).unwrap();
    assert!(matches!(
        transaction::add_owner_in_write(&write, key(1), 100, scoped(5), 1),
        Err(super::PhysicalBlobStoreError::OwnerConflict)
    ));
    write.commit().unwrap();
    let read = database.begin_read().unwrap();
    assert_eq!(read.open_table(RECORDS).unwrap().len().unwrap(), 1);
    assert_eq!(
        transaction::owners_in_read(&read, key(1), 2).unwrap().len(),
        2
    );
}

#[test]
fn serve_class_tracks_last_authorizing_owner_and_audit_rejects_drift() {
    let (_directory, database) = setup();
    let pin = scoped(5);
    let write = database.begin_write().unwrap();
    let (record, _) = transaction::add_owner_in_write(&write, key(1), 100, pin.clone(), 1).unwrap();
    assert_eq!(
        record.serve_class,
        Some(super::PhysicalBlobServeClass::Space)
    );
    let (record, _) = transaction::remove_owner_in_write(&write, key(1), 100, &pin, 2, 2).unwrap();
    assert_eq!(record.serve_class, None);
    let (record, _) = transaction::add_owner_in_write(&write, key(1), 100, content(2), 2).unwrap();
    assert_eq!(
        record.serve_class,
        Some(super::PhysicalBlobServeClass::Generic)
    );
    write.commit().unwrap();
    gc::audit(&database).unwrap();

    let read = database.begin_read().unwrap();
    let mut corrupt = transaction::get_in_read(&read, key(1)).unwrap().unwrap();
    drop(read);
    corrupt.serve_class = Some(super::PhysicalBlobServeClass::Space);
    let encoded = super::codec::encode_record(&corrupt).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(RECORDS)
        .unwrap()
        .insert(key(1).as_bytes().as_slice(), encoded.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        gc::audit(&database),
        Err(super::PhysicalBlobStoreError::InvalidRecord)
    ));
}

#[test]
fn corrupt_serve_class_fails_idempotent_owner_and_lease_paths() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, content(2), 1).unwrap();
    write.commit().unwrap();
    let read = database.begin_read().unwrap();
    let mut corrupt = transaction::get_in_read(&read, key(1)).unwrap().unwrap();
    drop(read);
    corrupt.serve_class = Some(super::PhysicalBlobServeClass::Space);
    let write = database.begin_write().unwrap();
    write
        .open_table(RECORDS)
        .unwrap()
        .insert(
            key(1).as_bytes().as_slice(),
            super::codec::encode_record(&corrupt).unwrap().as_slice(),
        )
        .unwrap();
    write.commit().unwrap();

    let write = database.begin_write().unwrap();
    assert!(matches!(
        transaction::admit_unowned_in_write(&write, key(1), 100, 2),
        Err(super::PhysicalBlobStoreError::InvalidRecord)
    ));
    assert!(matches!(
        transaction::remove_owner_in_write(&write, key(1), 100, &content(99), 2, 2),
        Err(super::PhysicalBlobStoreError::InvalidRecord)
    ));
    assert!(matches!(
        transaction::acquire_lease_in_write(
            &write,
            super::PhysicalBlobLeaseInput {
                key: key(1),
                exact_bytes: 100,
                token: PhysicalBlobLeaseToken::from_bytes([0xe1; 16]),
                scope: PhysicalBlobLeaseScope::Content(ContentId::from_bytes([2; 32])),
                kind: PhysicalBlobLeaseKind::Serve,
                now_ms: 2,
                ttl_ms: 10,
            },
            2,
        ),
        Err(super::PhysicalBlobStoreError::InvalidRecord)
    ));
}

#[test]
fn orphan_owner_or_lease_rows_never_synthesize_a_record() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, content(2), 1).unwrap();
    write
        .open_table(RECORDS)
        .unwrap()
        .remove(key(1).as_bytes().as_slice())
        .unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(2),
            exact_bytes: 100,
            token: PhysicalBlobLeaseToken::from_bytes([0xe2; 16]),
            scope: PhysicalBlobLeaseScope::Content(ContentId::from_bytes([3; 32])),
            kind: PhysicalBlobLeaseKind::Serve,
            now_ms: 1,
            ttl_ms: 10,
        },
        1,
    )
    .unwrap();
    write
        .open_table(RECORDS)
        .unwrap()
        .remove(key(2).as_bytes().as_slice())
        .unwrap();
    write.commit().unwrap();

    let write = database.begin_write().unwrap();
    for blob in [key(1), key(2)] {
        assert!(matches!(
            transaction::add_owner_in_write(&write, blob, 100, content(4), 2),
            Err(super::PhysicalBlobStoreError::InvalidRecord)
        ));
        assert!(matches!(
            transaction::admit_unowned_in_write(&write, blob, 100, 2),
            Err(super::PhysicalBlobStoreError::InvalidRecord)
        ));
        assert!(matches!(
            transaction::acquire_lease_in_write(
                &write,
                super::PhysicalBlobLeaseInput {
                    key: blob,
                    exact_bytes: 100,
                    token: PhysicalBlobLeaseToken::from_bytes([0xe3; 16]),
                    scope: PhysicalBlobLeaseScope::Content(ContentId::from_bytes([4; 32])),
                    kind: PhysicalBlobLeaseKind::Serve,
                    now_ms: 2,
                    ttl_ms: 10,
                },
                2,
            ),
            Err(super::PhysicalBlobStoreError::InvalidRecord)
        ));
    }
}

#[test]
fn adding_non_space_serve_owner_to_space_hash_conflicts() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, scoped(5), 1).unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, scoped(6), 1).unwrap();
    assert!(matches!(
        transaction::add_owner_in_write(&write, key(1), 100, content(2), 1),
        Err(super::PhysicalBlobStoreError::OwnerConflict)
    ));
}

#[test]
fn distinct_content_owners_share_one_hash() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, content(2), 1).unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, content(3), 1).unwrap();
    write.commit().unwrap();
    let read = database.begin_read().unwrap();
    assert_eq!(
        transaction::owners_in_read(&read, key(1), 1).unwrap().len(),
        1
    );
}

#[test]
fn exact_binding_and_logical_owner_conflicts_fail_closed() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, content(2), 1).unwrap();
    assert!(matches!(
        transaction::add_owner_in_write(&write, key(1), 99, content(3), 1),
        Err(super::PhysicalBlobStoreError::HashSizeConflict)
    ));
    assert!(matches!(
        transaction::add_owner_in_write(&write, key(3), 100, content(2), 1),
        Err(super::PhysicalBlobStoreError::OwnerConflict)
    ));
}

#[test]
fn unowned_admission_arms_neutral_grace_without_fabricating_an_owner() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    let (record, apply) = transaction::admit_unowned_in_write(&write, key(11), 100, 10).unwrap();
    assert_eq!(apply, PhysicalBlobApply::Inserted);
    assert_eq!(
        record.eligible_after_ms,
        Some(10 + PHYSICAL_BLOB_GC_GRACE_MS)
    );
    assert_eq!(write.open_table(OWNERS).unwrap().len().unwrap(), 0);
    let (duplicate, apply) = transaction::admit_unowned_in_write(&write, key(11), 100, 11).unwrap();
    assert_eq!(apply, PhysicalBlobApply::Duplicate);
    assert_eq!(duplicate, record);
    assert!(matches!(
        transaction::admit_unowned_in_write(&write, key(11), 99, 11),
        Err(super::PhysicalBlobStoreError::HashSizeConflict)
    ));
    write.commit().unwrap();
    gc::audit(&database).unwrap();
}

#[test]
fn unowned_admission_never_disarms_live_custody() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    let (owned, _) =
        transaction::add_owner_in_write(&write, key(12), 100, content(12), 10).unwrap();
    let (unchanged, apply) = transaction::admit_unowned_in_write(&write, key(12), 100, 11).unwrap();
    assert_eq!(apply, PhysicalBlobApply::Duplicate);
    assert_eq!(unchanged, owned);
    assert_eq!(write.open_table(OWNERS).unwrap().len().unwrap(), 1);
    write.commit().unwrap();
    gc::audit(&database).unwrap();
}

#[test]
fn unowned_admission_leaves_expired_lease_rows_for_authoritative_sweep() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    let token = PhysicalBlobLeaseToken::from_bytes([13; 16]);
    let (_, _) = transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(13),
            exact_bytes: 100,
            token,
            scope: content_scope(13),
            kind: PhysicalBlobLeaseKind::Download,
            now_ms: 10,
            ttl_ms: 1,
        },
        10,
    )
    .unwrap();
    let (unchanged, apply) = transaction::admit_unowned_in_write(&write, key(13), 100, 11).unwrap();
    assert_eq!(apply, PhysicalBlobApply::Duplicate);
    assert_eq!(write.open_table(LEASES).unwrap().len().unwrap(), 1);
    assert!(unchanged.eligible_after_ms.is_none());
    write.commit().unwrap();
    assert_eq!(
        transaction::get_in_read(&database.begin_read().unwrap(), key(13))
            .unwrap()
            .unwrap(),
        unchanged
    );
    gc::audit(&database).unwrap();
}

#[test]
fn one_scoped_attachment_identity_cannot_move_between_physical_hashes() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, scoped(9), 1).unwrap();
    assert!(matches!(
        transaction::add_owner_in_write(&write, key(3), 100, scoped(9), 1),
        Err(super::PhysicalBlobStoreError::OwnerConflict)
    ));
    write.commit().unwrap();
    assert!(
        transaction::get_in_read(&database.begin_read().unwrap(), key(3))
            .unwrap()
            .is_none()
    );
}

#[test]
fn duplicate_owner_and_global_claim_freeze_are_exact() {
    let (_directory, database) = setup();
    let owner = content(2);
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, owner.clone(), 1).unwrap();
    let (_, apply) =
        transaction::add_owner_in_write(&write, key(1), 100, owner.clone(), 1).unwrap();
    assert_eq!(apply, PhysicalBlobApply::Duplicate);
    let (record, _) =
        transaction::remove_owner_in_write(&write, key(1), 100, &owner, 2, 2).unwrap();
    let eligible = record.eligible_after_ms.unwrap();
    let token = PhysicalBlobGcClaimToken::from_bytes([4; 16]);
    transaction::claim_in_write(
        &write,
        super::PhysicalBlobClaimInput {
            key: key(1),
            exact_bytes: 100,
            record_revision: record.revision,
            token,
            expected_tags: Vec::new(),
            now_ms: eligible,
        },
        2,
    )
    .unwrap();
    let (_, retry) = transaction::claim_in_write(
        &write,
        super::PhysicalBlobClaimInput {
            key: key(1),
            exact_bytes: 100,
            record_revision: record.revision,
            token,
            expected_tags: Vec::new(),
            now_ms: eligible + 1,
        },
        2,
    )
    .unwrap();
    assert_eq!(retry, PhysicalBlobApply::Duplicate);
    assert!(matches!(
        transaction::add_owner_in_write(&write, key(1), 100, content(3), eligible),
        Err(super::PhysicalBlobStoreError::ClaimConflict)
    ));
    write.commit().unwrap();
    assert_eq!(eligible, 2 + PHYSICAL_BLOB_GC_GRACE_MS);
}

#[test]
fn claim_tag_snapshot_is_canonical_immutable_and_restart_safe() {
    let (_directory, database) = setup();
    let owner = content(2);
    let token = PhysicalBlobGcClaimToken::from_bytes([4; 16]);
    let content_tag = PhysicalBlobTag::Content(ContentId::from_bytes([7; 32]));
    let scoped_tag = PhysicalBlobTag::ScopedAttachment(ContentId::from_bytes([8; 32]));
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, owner.clone(), 1).unwrap();
    let (record, _) =
        transaction::remove_owner_in_write(&write, key(1), 100, &owner, 2, 2).unwrap();
    let eligible = record.eligible_after_ms.unwrap();
    let (claim, apply) = transaction::claim_in_write(
        &write,
        super::PhysicalBlobClaimInput {
            key: key(1),
            exact_bytes: 100,
            record_revision: record.revision,
            token,
            expected_tags: vec![scoped_tag, content_tag],
            now_ms: eligible,
        },
        2,
    )
    .unwrap();
    assert_eq!(apply, PhysicalBlobApply::Inserted);
    assert_eq!(claim.expected_tags, vec![content_tag, scoped_tag]);
    let (retry, apply) = transaction::claim_in_write(
        &write,
        super::PhysicalBlobClaimInput {
            key: key(1),
            exact_bytes: 100,
            record_revision: record.revision,
            token,
            expected_tags: vec![scoped_tag, content_tag],
            now_ms: eligible + 1,
        },
        2,
    )
    .unwrap();
    assert_eq!(apply, PhysicalBlobApply::Duplicate);
    assert_eq!(retry.expected_tags, claim.expected_tags);
    assert!(matches!(
        transaction::claim_in_write(
            &write,
            super::PhysicalBlobClaimInput {
                key: key(1),
                exact_bytes: 100,
                record_revision: record.revision,
                token,
                expected_tags: vec![content_tag],
                now_ms: eligible + 1,
            },
            2,
        ),
        Err(super::PhysicalBlobStoreError::ClaimConflict)
    ));
    assert!(matches!(
        transaction::claim_in_write(
            &write,
            super::PhysicalBlobClaimInput {
                key: key(1),
                exact_bytes: 100,
                record_revision: record.revision,
                token,
                expected_tags: vec![content_tag, content_tag],
                now_ms: eligible + 1,
            },
            2,
        ),
        Err(super::PhysicalBlobStoreError::InvalidTag)
    ));
    assert!(matches!(
        transaction::claim_in_write(
            &write,
            super::PhysicalBlobClaimInput {
                key: key(1),
                exact_bytes: 100,
                record_revision: record.revision,
                token,
                expected_tags: vec![PhysicalBlobTag::Content(ContentId::from_bytes([0; 32]))],
                now_ms: eligible + 1,
            },
            2,
        ),
        Err(super::PhysicalBlobStoreError::InvalidTag)
    ));
    write.commit().unwrap();

    gc::audit(&database).unwrap();
    let claims = transaction::claims_in_read(&database.begin_read().unwrap(), 1).unwrap();
    assert_eq!(claims, vec![claim.clone()]);

    let write = database.begin_write().unwrap();
    let completed =
        transaction::complete_claim_in_write(&write, key(1), token, eligible + 1, 2).unwrap();
    write.commit().unwrap();
    assert_eq!(completed.expected_tags, claim.expected_tags);
}

#[test]
fn claim_tags_are_unique_across_claims_and_bounded() {
    let (_directory, database) = setup();
    let shared = PhysicalBlobTag::Content(ContentId::from_bytes([9; 32]));
    let write = database.begin_write().unwrap();
    let mut records = Vec::new();
    for (blob, owner_byte) in [(1, 2), (3, 4)] {
        let owner = content(owner_byte);
        transaction::add_owner_in_write(&write, key(blob), 100, owner.clone(), 1).unwrap();
        let (record, _) =
            transaction::remove_owner_in_write(&write, key(blob), 100, &owner, 2, 2).unwrap();
        records.push(record);
    }
    transaction::claim_in_write(
        &write,
        super::PhysicalBlobClaimInput {
            key: key(1),
            exact_bytes: 100,
            record_revision: records[0].revision,
            token: PhysicalBlobGcClaimToken::from_bytes([5; 16]),
            expected_tags: vec![shared],
            now_ms: records[0].eligible_after_ms.unwrap(),
        },
        2,
    )
    .unwrap();
    assert!(matches!(
        transaction::claim_in_write(
            &write,
            super::PhysicalBlobClaimInput {
                key: key(3),
                exact_bytes: 100,
                record_revision: records[1].revision,
                token: PhysicalBlobGcClaimToken::from_bytes([6; 16]),
                expected_tags: vec![shared],
                now_ms: records[1].eligible_after_ms.unwrap(),
            },
            2,
        ),
        Err(super::PhysicalBlobStoreError::TagConflict)
    ));
    let maximum = (0..MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM)
        .map(|index| {
            let mut id = [0_u8; 32];
            id[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
            PhysicalBlobTag::ScopedAttachment(ContentId::from_bytes(id))
        })
        .collect();
    assert!(matches!(
        transaction::claim_in_write(
            &write,
            super::PhysicalBlobClaimInput {
                key: key(3),
                exact_bytes: 100,
                record_revision: records[1].revision,
                token: PhysicalBlobGcClaimToken::from_bytes([6; 16]),
                expected_tags: maximum,
                now_ms: records[1].eligible_after_ms.unwrap(),
            },
            2,
        ),
        Err(super::PhysicalBlobStoreError::TagQuota)
    ));
    let oversized = (0..=MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM)
        .map(|index| {
            let mut id = [0_u8; 32];
            id[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
            PhysicalBlobTag::ScopedAttachment(ContentId::from_bytes(id))
        })
        .collect();
    assert!(matches!(
        transaction::claim_in_write(
            &write,
            super::PhysicalBlobClaimInput {
                key: key(3),
                exact_bytes: 100,
                record_revision: records[1].revision,
                token: PhysicalBlobGcClaimToken::from_bytes([6; 16]),
                expected_tags: oversized,
                now_ms: records[1].eligible_after_ms.unwrap(),
            },
            2,
        ),
        Err(super::PhysicalBlobStoreError::TagQuota)
    ));
}

#[test]
fn active_lease_blocks_collection_until_released() {
    let (_directory, database) = setup();
    let owner = content(2);
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, owner.clone(), 1).unwrap();
    let (record, _) =
        transaction::remove_owner_in_write(&write, key(1), 100, &owner, 2, 2).unwrap();
    let lease = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: lease,
            scope: scoped_scope(43),
            kind: PhysicalBlobLeaseKind::Download,
            now_ms: 3,
            ttl_ms: 10,
        },
        3,
    )
    .unwrap();
    assert!(matches!(
        transaction::claim_in_write(
            &write,
            super::PhysicalBlobClaimInput {
                key: key(1),
                exact_bytes: 100,
                record_revision: record.revision,
                token: PhysicalBlobGcClaimToken::from_bytes([6; 16]),
                expected_tags: Vec::new(),
                now_ms: record.eligible_after_ms.unwrap(),
            },
            3,
        ),
        Err(super::PhysicalBlobStoreError::GcNotEligible)
    ));
    transaction::release_lease_in_write(&write, lease, 4, 4).unwrap();
}

#[test]
fn physical_lease_exclusivity_is_exactly_scoped() {
    let (_directory, database) = setup();
    let content_serve = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let scoped_serve = PhysicalBlobLeaseToken::from_bytes([6; 16]);
    let import = PhysicalBlobLeaseToken::from_bytes([7; 16]);
    let download = PhysicalBlobLeaseToken::from_bytes([8; 16]);
    let write = database.begin_write().unwrap();

    for scope in [
        PhysicalBlobLeaseScope::Content(ContentId::from_bytes([0; 32])),
        PhysicalBlobLeaseScope::ScopedAttachment(ContentId::from_bytes([0; 32])),
    ] {
        assert!(matches!(
            transaction::acquire_lease_in_write(
                &write,
                super::PhysicalBlobLeaseInput {
                    key: key(1),
                    exact_bytes: 100,
                    token: content_serve,
                    scope,
                    kind: PhysicalBlobLeaseKind::Serve,
                    now_ms: 1,
                    ttl_ms: 10,
                },
                1,
            ),
            Err(super::PhysicalBlobStoreError::InvalidRecord)
        ));
    }
    assert_eq!(write.open_table(RECORDS).unwrap().len().unwrap(), 0);
    assert_eq!(write.open_table(LEASES).unwrap().len().unwrap(), 0);
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: content_serve,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Serve,
            now_ms: 1,
            ttl_ms: 10,
        },
        1,
    )
    .unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: scoped_serve,
            scope: scoped_scope(43),
            kind: PhysicalBlobLeaseKind::Serve,
            now_ms: 1,
            ttl_ms: 10,
        },
        1,
    )
    .unwrap();
    for (token, kind) in [
        (import, PhysicalBlobLeaseKind::Import),
        (download, PhysicalBlobLeaseKind::Download),
    ] {
        assert!(matches!(
            transaction::acquire_lease_in_write(
                &write,
                super::PhysicalBlobLeaseInput {
                    key: key(1),
                    exact_bytes: 100,
                    token,
                    scope: content_scope(42),
                    kind,
                    now_ms: 1,
                    ttl_ms: 10,
                },
                1,
            ),
            Err(super::PhysicalBlobStoreError::LeaseConflict)
        ));
    }

    transaction::release_lease_in_write(&write, content_serve, 2, 2).unwrap();
    transaction::release_lease_in_write(&write, scoped_serve, 2, 2).unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: import,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Import,
            now_ms: 2,
            ttl_ms: 10,
        },
        2,
    )
    .unwrap();
    for (token, class, kind) in [
        (
            content_serve,
            content_scope(42),
            PhysicalBlobLeaseKind::Serve,
        ),
        (download, content_scope(42), PhysicalBlobLeaseKind::Download),
    ] {
        assert!(matches!(
            transaction::acquire_lease_in_write(
                &write,
                super::PhysicalBlobLeaseInput {
                    key: key(1),
                    exact_bytes: 100,
                    token,
                    scope: class,
                    kind,
                    now_ms: 2,
                    ttl_ms: 10,
                },
                2,
            ),
            Err(super::PhysicalBlobStoreError::LeaseConflict)
        ));
    }
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: scoped_serve,
            scope: scoped_scope(43),
            kind: PhysicalBlobLeaseKind::Download,
            now_ms: 2,
            ttl_ms: 10,
        },
        2,
    )
    .unwrap();
}

#[test]
fn expired_writer_does_not_block_a_new_physical_lease() {
    let (_directory, database) = setup();
    let expired = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let replacement = PhysicalBlobLeaseToken::from_bytes([6; 16]);
    let write = database.begin_write().unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: expired,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Download,
            now_ms: 1,
            ttl_ms: 1,
        },
        1,
    )
    .unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: replacement,
            scope: scoped_scope(43),
            kind: PhysicalBlobLeaseKind::Serve,
            now_ms: 2,
            ttl_ms: 10,
        },
        2,
    )
    .unwrap();
    write.commit().unwrap();

    let leases = active_leases(&database, key(1), 2);
    assert_eq!(leases.len(), 1);
    assert_eq!(leases[0].token, replacement);
}

#[test]
fn physical_lease_retry_is_stable_and_expired_token_can_reacquire() {
    let (_directory, database) = setup();
    let token = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let write = database.begin_write().unwrap();
    let (first, apply) = transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Download,
            now_ms: 1,
            ttl_ms: 2,
        },
        1,
    )
    .unwrap();
    assert_eq!(apply, PhysicalBlobApply::Inserted);

    let (retry, apply) = transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Download,
            now_ms: 2,
            ttl_ms: 10,
        },
        2,
    )
    .unwrap();
    assert_eq!(apply, PhysicalBlobApply::Duplicate);
    assert_eq!(retry, first);
    assert!(matches!(
        transaction::acquire_lease_in_write(
            &write,
            super::PhysicalBlobLeaseInput {
                key: key(1),
                exact_bytes: 100,
                token,
                scope: scoped_scope(43),
                kind: PhysicalBlobLeaseKind::Download,
                now_ms: 2,
                ttl_ms: 10,
            },
            2,
        ),
        Err(super::PhysicalBlobStoreError::LeaseConflict)
    ));

    let (reacquired, apply) = transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Download,
            now_ms: 3,
            ttl_ms: 10,
        },
        3,
    )
    .unwrap();
    assert_eq!(apply, PhysicalBlobApply::Inserted);
    assert_eq!(reacquired.acquired_at_ms, 3);
    assert_eq!(reacquired.expires_at_ms, 13);
    write.commit().unwrap();

    let leases = active_leases(&database, key(1), 3);
    assert_eq!(leases, vec![reacquired]);
}

#[test]
fn mixed_writer_and_serve_rows_in_one_scope_fail_retry_and_audit() {
    let (_directory, database) = setup();
    let writer_token = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let serve_token = PhysicalBlobLeaseToken::from_bytes([6; 16]);
    let write = database.begin_write().unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: writer_token,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Download,
            now_ms: 1,
            ttl_ms: 10,
        },
        1,
    )
    .unwrap();
    let incompatible = PhysicalBlobLease {
        token: serve_token,
        key: key(1),
        exact_bytes: 100,
        scope: content_scope(42),
        kind: PhysicalBlobLeaseKind::Serve,
        acquired_at_ms: 1,
        expires_at_ms: 11,
    };
    let incompatible_key = super::codec::lease_key(serve_token);
    let incompatible_value = super::codec::encode_lease(&incompatible).unwrap();
    write
        .open_table(LEASES)
        .unwrap()
        .insert(incompatible_key.as_slice(), incompatible_value.as_slice())
        .unwrap();
    assert!(matches!(
        transaction::acquire_lease_in_write(
            &write,
            super::PhysicalBlobLeaseInput {
                key: key(1),
                exact_bytes: 100,
                token: writer_token,
                scope: content_scope(42),
                kind: PhysicalBlobLeaseKind::Download,
                now_ms: 2,
                ttl_ms: 10,
            },
            2,
        ),
        Err(super::PhysicalBlobStoreError::InvalidRecord)
    ));
    write.commit().unwrap();
    assert!(matches!(
        gc::audit(&database),
        Err(super::PhysicalBlobStoreError::InvalidRecord)
    ));
}

#[test]
fn lease_reserves_an_unowned_physical_blob_before_transfer() {
    let (_directory, database) = setup();
    let lease = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let write = database.begin_write().unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: lease,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Download,
            now_ms: 1,
            ttl_ms: 10,
        },
        1,
    )
    .unwrap();
    write.commit().unwrap();

    let read = database.begin_read().unwrap();
    let reserved = transaction::get_in_read(&read, key(1)).unwrap().unwrap();
    assert_eq!(reserved.exact_bytes, 100);
    assert_eq!(reserved.revision, 1);
    assert!(reserved.eligible_after_ms.is_none());
    drop(read);

    let write = database.begin_write().unwrap();
    let (released, apply) = transaction::release_lease_in_write(&write, lease, 2, 2).unwrap();
    assert_eq!(released.key, key(1));
    assert_eq!(apply, PhysicalBlobApply::Deleted);
    write.commit().unwrap();
    let read = database.begin_read().unwrap();
    let released = transaction::get_in_read(&read, key(1)).unwrap().unwrap();
    assert_eq!(
        released.eligible_after_ms,
        Some(2 + PHYSICAL_BLOB_GC_GRACE_MS)
    );
}

#[test]
fn final_owner_release_preserves_a_longer_retention_floor() {
    let (_directory, database) = setup();
    let owner = content(2);
    let floor = 2 + PHYSICAL_BLOB_GC_GRACE_MS + 10;
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, owner.clone(), 1).unwrap();
    let (released, _) =
        transaction::remove_owner_with_floor_in_write(&write, key(1), 100, &owner, 2, 2, floor)
            .unwrap();
    assert_eq!(released.eligible_after_ms, Some(floor));
}

#[test]
fn retention_floor_survives_active_lease_release_and_restart() {
    let (_directory, database) = setup();
    let first_owner = content(2);
    let first_lease = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let first_floor = 3 + PHYSICAL_BLOB_GC_GRACE_MS + 10;
    let second_owner = content(3);
    let second_lease = PhysicalBlobLeaseToken::from_bytes([6; 16]);
    let second_floor = first_floor + 10;
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, first_owner.clone(), 1).unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: first_lease,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Serve,
            now_ms: 2,
            ttl_ms: 10,
        },
        2,
    )
    .unwrap();
    let (held, _) = transaction::remove_owner_with_floor_in_write(
        &write,
        key(1),
        100,
        &first_owner,
        3,
        3,
        first_floor,
    )
    .unwrap();
    assert_eq!(held.retain_until_ms, first_floor);
    assert!(held.eligible_after_ms.is_none());
    transaction::release_lease_in_write(&write, first_lease, 4, 4).unwrap();

    transaction::add_owner_in_write(&write, key(2), 100, second_owner.clone(), 1).unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(2),
            exact_bytes: 100,
            token: second_lease,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Download,
            now_ms: 2,
            ttl_ms: 10,
        },
        2,
    )
    .unwrap();
    transaction::remove_owner_with_floor_in_write(
        &write,
        key(2),
        100,
        &second_owner,
        3,
        3,
        second_floor,
    )
    .unwrap();
    write.commit().unwrap();

    gc::recover_process_leases(&database, 4).unwrap();
    let read = database.begin_read().unwrap();
    let released = transaction::get_in_read(&read, key(1)).unwrap().unwrap();
    assert_eq!(released.eligible_after_ms, Some(first_floor));
    let recovered = transaction::get_in_read(&read, key(2)).unwrap().unwrap();
    assert_eq!(recovered.retain_until_ms, second_floor);
    assert_eq!(recovered.eligible_after_ms, Some(second_floor));
}

#[test]
fn retention_floor_survives_expired_lease_pruning() {
    let (_directory, database) = setup();
    let owner = content(2);
    let lease = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let floor = 3 + PHYSICAL_BLOB_GC_GRACE_MS + 10;
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, owner.clone(), 1).unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: lease,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Download,
            now_ms: 2,
            ttl_ms: 1,
        },
        1,
    )
    .unwrap();
    transaction::remove_owner_with_floor_in_write(&write, key(1), 100, &owner, 3, 1, floor)
        .unwrap();
    gc::prune_expired_leases_in_write(&write, 4, 2).unwrap();
    write.commit().unwrap();
    let read = database.begin_read().unwrap();
    let record = transaction::get_in_read(&read, key(1)).unwrap().unwrap();
    assert_eq!(record.retain_until_ms, floor);
    assert_eq!(record.eligible_after_ms, Some(floor));
}

#[test]
fn active_lease_renewal_extends_exact_token_only() {
    let (_directory, database) = setup();
    let lease = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let write = database.begin_write().unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: lease,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Serve,
            now_ms: 1,
            ttl_ms: 10,
        },
        1,
    )
    .unwrap();
    assert!(matches!(
        transaction::renew_lease_in_write(&write, lease, 2, 0, 20),
        Err(super::PhysicalBlobStoreError::InvalidTime)
    ));
    let (renewed, apply) = transaction::renew_lease_in_write(&write, lease, 2, 2, 20).unwrap();
    assert_eq!(apply, PhysicalBlobApply::Updated);
    assert_eq!(renewed.expires_at_ms, 22);
    let (duplicate, apply) = transaction::renew_lease_in_write(&write, lease, 2, 2, 10).unwrap();
    assert_eq!(apply, PhysicalBlobApply::Duplicate);
    assert_eq!(duplicate, renewed);
    assert!(matches!(
        transaction::renew_lease_in_write(
            &write,
            PhysicalBlobLeaseToken::from_bytes([6; 16]),
            2,
            2,
            10,
        ),
        Err(super::PhysicalBlobStoreError::RecordMissing)
    ));
}

/// A serve's release and heartbeat read the wall clock before redb orders
/// their write, so a lease write can carry a time behind the last use another
/// writer already committed: it is taken at that last use, never refused, and
/// recency never moves back.
#[test]
fn lease_writes_behind_the_committed_last_use_keep_it() {
    let (_directory, database) = setup();
    let first = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let second = PhysicalBlobLeaseToken::from_bytes([6; 16]);
    let serve = |token: PhysicalBlobLeaseToken, now_ms: u64| super::PhysicalBlobLeaseInput {
        key: key(1),
        exact_bytes: 100,
        token,
        scope: content_scope(42),
        kind: PhysicalBlobLeaseKind::Serve,
        now_ms,
        ttl_ms: 10,
    };
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, content(2), 100).unwrap();
    transaction::acquire_lease_in_write(&write, serve(first, 100), 1).unwrap();
    // The first GET's release read the clock last but committed first ...
    transaction::release_lease_in_write(&write, first, 105, 2).unwrap();
    // ... before the next GET's admission, which read it at 104.
    let (_, apply) = transaction::acquire_lease_in_write(&write, serve(second, 104), 3).unwrap();
    assert_eq!(apply, PhysicalBlobApply::Inserted);
    let (_, apply) = transaction::renew_lease_in_write(&write, second, 103, 4, 10).unwrap();
    assert_eq!(apply, PhysicalBlobApply::Updated);
    transaction::release_lease_in_write(&write, second, 102, 5).unwrap();
    write.commit().unwrap();
    let read = database.begin_read().unwrap();
    let record = transaction::get_in_read(&read, key(1)).unwrap().unwrap();
    assert_eq!(record.last_used_at_ms, 105);
    assert_eq!(record.eligible_after_ms, None);
    assert_eq!(read.open_table(LEASES).unwrap().len().unwrap(), 0);
}

#[test]
fn startup_recovery_preserves_wall_clock_monotonicity() {
    let (_directory, database) = setup();
    let owner = content(2);
    let lease = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, owner.clone(), 100).unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: lease,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Serve,
            now_ms: 100,
            ttl_ms: 10,
        },
        1,
    )
    .unwrap();
    transaction::remove_owner_in_write(&write, key(1), 100, &owner, 101, 2).unwrap();
    write.commit().unwrap();

    gc::recover_process_leases(&database, 50).unwrap();
    let read = database.begin_read().unwrap();
    let record = transaction::get_in_read(&read, key(1)).unwrap().unwrap();
    assert_eq!(record.last_used_at_ms, 101);
    assert_eq!(
        record.eligible_after_ms,
        Some(101 + PHYSICAL_BLOB_GC_GRACE_MS)
    );
    assert_eq!(read.open_table(LEASES).unwrap().len().unwrap(), 0);
}

#[test]
fn expired_lease_sweep_starts_grace_and_reclaims_the_row() {
    let (_directory, database) = setup();
    let owner = content(2);
    let lease = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, owner.clone(), 1).unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: lease,
            scope: scoped_scope(43),
            kind: PhysicalBlobLeaseKind::Download,
            now_ms: 2,
            ttl_ms: 10,
        },
        2,
    )
    .unwrap();
    transaction::remove_owner_in_write(&write, key(1), 100, &owner, 3, 3).unwrap();
    gc::prune_expired_leases_in_write(&write, 50, 12).unwrap();
    write.commit().unwrap();

    let read = database.begin_read().unwrap();
    let record = transaction::get_in_read(&read, key(1)).unwrap().unwrap();
    assert_eq!(
        record.eligible_after_ms,
        Some(50 + PHYSICAL_BLOB_GC_GRACE_MS)
    );
    assert_eq!(read.open_table(LEASES).unwrap().len().unwrap(), 0);
}

#[test]
fn claim_freezes_expired_lease_release_and_completion_cleans_it() {
    let (_directory, database) = setup();
    let owner = content(2);
    let lease = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let claim_token = PhysicalBlobGcClaimToken::from_bytes([6; 16]);
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, owner.clone(), 1).unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: lease,
            scope: scoped_scope(43),
            kind: PhysicalBlobLeaseKind::Download,
            now_ms: 2,
            ttl_ms: 1,
        },
        2,
    )
    .unwrap();
    let (record, _) =
        transaction::remove_owner_in_write(&write, key(1), 100, &owner, 3, 3).unwrap();
    let eligible = record.eligible_after_ms.unwrap();
    transaction::claim_in_write(
        &write,
        super::PhysicalBlobClaimInput {
            key: key(1),
            exact_bytes: 100,
            record_revision: record.revision,
            token: claim_token,
            expected_tags: Vec::new(),
            now_ms: eligible,
        },
        3,
    )
    .unwrap();
    assert!(matches!(
        transaction::release_lease_in_write(&write, lease, eligible, 3),
        Err(super::PhysicalBlobStoreError::ClaimConflict)
    ));
    write.commit().unwrap();
    gc::recover_process_leases(&database, eligible).unwrap();
    gc::audit(&database).unwrap();
    assert_eq!(
        database
            .begin_read()
            .unwrap()
            .open_table(LEASES)
            .unwrap()
            .len()
            .unwrap(),
        0
    );

    let write = database.begin_write().unwrap();
    transaction::complete_claim_in_write(&write, key(1), claim_token, eligible, 0).unwrap();
    write.commit().unwrap();
    let read = database.begin_read().unwrap();
    assert_eq!(read.open_table(RECORDS).unwrap().len().unwrap(), 0);
    assert_eq!(read.open_table(LEASES).unwrap().len().unwrap(), 0);
    assert_eq!(read.open_table(GC_CLAIMS).unwrap().len().unwrap(), 0);
}

#[test]
fn failed_acquire_leaves_unrelated_expired_rows_untouched() {
    let (_directory, database) = setup();
    let owner = content(2);
    let lease = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, owner, 1).unwrap();
    transaction::acquire_lease_in_write(
        &write,
        super::PhysicalBlobLeaseInput {
            key: key(1),
            exact_bytes: 100,
            token: lease,
            scope: content_scope(42),
            kind: PhysicalBlobLeaseKind::Serve,
            now_ms: 2,
            ttl_ms: 1,
        },
        2,
    )
    .unwrap();
    transaction::add_owner_in_write(&write, key(2), 200, content(3), 2).unwrap();
    write.commit().unwrap();

    let write = database.begin_write().unwrap();
    assert!(matches!(
        transaction::acquire_lease_in_write(
            &write,
            super::PhysicalBlobLeaseInput {
                key: key(2),
                exact_bytes: 100,
                token: PhysicalBlobLeaseToken::from_bytes([6; 16]),
                scope: content_scope(42),
                kind: PhysicalBlobLeaseKind::Serve,
                now_ms: 3,
                ttl_ms: 1,
            },
            3,
        ),
        Err(super::PhysicalBlobStoreError::HashSizeConflict)
    ));
    write.commit().unwrap();
    assert_eq!(
        database
            .begin_read()
            .unwrap()
            .open_table(LEASES)
            .unwrap()
            .len()
            .unwrap(),
        1
    );
}

#[test]
fn audit_rejects_corrupt_persisted_rows() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    write
        .open_table(LEASES)
        .unwrap()
        .insert([9_u8; 16].as_slice(), b"corrupt".as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        gc::audit(&database),
        Err(super::PhysicalBlobStoreError::InvalidRecord)
    ));
}

#[test]
fn audit_rejects_eligibility_before_retention_floor() {
    let (_directory, database) = setup();
    let invalid = PhysicalBlobRecord {
        key: key(1),
        exact_bytes: 100,
        serve_class: None,
        revision: 1,
        retain_until_ms: 100,
        eligible_after_ms: Some(99),
        last_used_at_ms: 1,
    };
    let encoded = super::codec::encode_record(&invalid).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(RECORDS)
        .unwrap()
        .insert(key(1).as_bytes().as_slice(), encoded.as_slice())
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        gc::audit(&database),
        Err(super::PhysicalBlobStoreError::InvalidRecord)
    ));
}

fn scoped_copy(byte: u8) -> PhysicalBlobOwner {
    PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(ContentId::from_bytes([byte; 32])),
    }
}

/// Test round 1, T38: a downloaded copy is its own owner kind, keeps the Space
/// serve class, survives its codec, and custody lists it beside own uploads.
#[test]
fn scoped_copies_are_listed_in_custody_beside_own_uploads() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    let (record, _) =
        transaction::add_owner_in_write(&write, key(1), 100, scoped_copy(2), 10).unwrap();
    assert_eq!(
        record.serve_class,
        Some(super::PhysicalBlobServeClass::Space)
    );
    transaction::add_owner_in_write(&write, key(3), 300, scoped(4), 20).unwrap();
    transaction::add_owner_in_write(&write, key(5), 500, scoped_copy(6), 30).unwrap();
    transaction::remove_owner_in_write(&write, key(5), 500, &scoped_copy(6), 40, 40).unwrap();
    write.commit().unwrap();
    gc::audit(&database).unwrap();

    let read = database.begin_read().unwrap();
    assert_eq!(
        transaction::owners_in_read(&read, key(1), 1).unwrap(),
        vec![scoped_copy(2)]
    );
    let custody = transaction::custody_in_read(&read).unwrap();
    let held = custody
        .iter()
        .map(|entry| {
            (
                entry.record.key,
                entry.record.exact_bytes,
                entry.owners.clone(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        held,
        vec![
            (key(1), 100, vec![scoped_copy(2).kind]),
            (key(3), 300, vec![scoped(4).kind]),
        ],
        "a released copy is no longer held"
    );
}

/// Custody pages walk every held blob once, in key order, each with all its
/// owners, and never hold more blobs than asked.
#[test]
fn custody_pages_list_every_held_blob_once_with_all_its_owners() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    for byte in 1..=5 {
        transaction::add_owner_in_write(&write, key(byte), 100, scoped_copy(byte), 10).unwrap();
    }
    transaction::add_owner_in_write(&write, key(3), 100, scoped(9), 10).unwrap();
    transaction::add_owner_in_write(&write, key(6), 600, scoped_copy(6), 10).unwrap();
    transaction::remove_owner_in_write(&write, key(6), 600, &scoped_copy(6), 20, 20).unwrap();
    write.commit().unwrap();

    let read = database.begin_read().unwrap();
    let mut after = None;
    let mut walked = Vec::new();
    loop {
        let page = transaction::custody_page_in_read(&read, after, 2).unwrap();
        assert!(page.len() <= 2);
        let Some(last) = page.last() else {
            break;
        };
        after = Some(last.record.key);
        walked.extend(page);
    }
    assert_eq!(walked, transaction::custody_in_read(&read).unwrap());
    assert_eq!(walked.len(), 5, "a released blob is no longer held");
    assert_eq!(
        walked[2].owners,
        vec![scoped(9).kind, scoped_copy(3).kind],
        "a page never splits one blob's owners"
    );
    assert!(
        transaction::custody_page_in_read(&read, Some(key(u8::MAX)), 2)
            .unwrap()
            .is_empty()
    );
    for limit in [0, super::MAX_PHYSICAL_BLOB_CUSTODY_PAGE + 1] {
        assert!(matches!(
            transaction::custody_page_in_read(&read, None, limit),
            Err(super::PhysicalBlobStoreError::InvalidLimit)
        ));
    }
}

/// Test round 1, T38: a use moves a held blob's recency forward, never back,
/// and leaves one that only waits for collection alone.
#[test]
fn touch_moves_a_held_blob_forward_only() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, scoped_copy(2), 10).unwrap();
    assert!(transaction::touch_in_write(&write, key(1), 50).unwrap());
    assert!(!transaction::touch_in_write(&write, key(1), 40).unwrap());
    assert!(!transaction::touch_in_write(&write, key(9), 60).unwrap());
    transaction::remove_owner_in_write(&write, key(1), 100, &scoped_copy(2), 60, 60).unwrap();
    assert!(!transaction::touch_in_write(&write, key(1), 70).unwrap());
    write.commit().unwrap();

    let read = database.begin_read().unwrap();
    let record = transaction::get_in_read(&read, key(1)).unwrap().unwrap();
    assert_eq!(record.last_used_at_ms, 60);
    assert!(record.eligible_after_ms.is_some());
}

/// The lease rows a store holds.
fn lease_rows(store: &crate::Store) -> u64 {
    let database = store.database();
    let read = database.begin_read().unwrap();
    read.open_table(LEASES).unwrap().len().unwrap()
}

/// A serve lease of a recorded blob commits without waiting for the disk; one
/// its process never released -- it ended mid-serve -- is gone at the next
/// open: no lease row stays behind, and serving the blob again, under a new
/// token or the old one, is admitted as a fresh lease.
#[test]
fn a_serve_lease_left_behind_neither_blocks_serving_after_reopen_nor_stays() {
    let directory = tempfile::tempdir().unwrap();
    let serve = |token: u8| super::PhysicalBlobLeaseInput {
        key: key(1),
        exact_bytes: 100,
        token: PhysicalBlobLeaseToken::from_bytes([token; 16]),
        scope: scoped_scope(43),
        kind: PhysicalBlobLeaseKind::Serve,
        now_ms: 2,
        ttl_ms: 60_000,
    };
    let store = crate::Store::open(Some(directory.path())).unwrap();
    store
        .physical_blobs()
        .add_owner(key(1), 100, scoped(43), 1)
        .unwrap();
    let (_, applied) = store.physical_blobs().acquire_lease(serve(7)).unwrap();
    assert_eq!(applied, PhysicalBlobApply::Inserted);
    assert_eq!(lease_rows(&store), 1);
    drop(store);

    let store = crate::Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        lease_rows(&store),
        0,
        "the open dropped the lease left behind"
    );
    for token in [8, 7] {
        let (lease, applied) = store.physical_blobs().acquire_lease(serve(token)).unwrap();
        assert_eq!(applied, PhysicalBlobApply::Inserted);
        assert_eq!(lease.kind, PhysicalBlobLeaseKind::Serve);
    }
    for token in [8, 7] {
        store
            .physical_blobs()
            .release_lease(PhysicalBlobLeaseToken::from_bytes([token; 16]), 3)
            .unwrap();
    }
    assert_eq!(lease_rows(&store), 0);
    assert!(store.physical_blobs().is_held(key(1)).unwrap());
}

fn serve_input(blob: u8, token: [u8; 16], ttl_ms: u64) -> super::PhysicalBlobLeaseInput {
    super::PhysicalBlobLeaseInput {
        key: key(blob),
        exact_bytes: 100,
        token: PhysicalBlobLeaseToken::from_bytes(token),
        scope: scoped_scope(blob),
        kind: PhysicalBlobLeaseKind::Serve,
        now_ms: 2,
        ttl_ms,
    }
}

/// The rows of the lease table and of its two indexes.
fn lease_index_rows(write: &redb::WriteTransaction) -> [u64; 3] {
    [LEASES, LEASE_BLOBS, LEASE_EXPIRIES]
        .map(|table| write.open_table(table).unwrap().len().unwrap())
}

/// Taking, renewing and giving back one blob's serve lease decodes the same rows whether the
/// store holds 8 or 800 leases of other blobs.
#[test]
fn a_serve_lease_reads_rows_independent_of_other_blobs_leases() {
    let measure = |unrelated: u32| {
        let (_directory, database) = setup();
        let write = database.begin_write().unwrap();
        for blob in 1..=41 {
            transaction::add_owner_in_write(&write, key(blob), 100, scoped(blob), 1).unwrap();
        }
        for index in 0..unrelated {
            let mut token = [0xEE; 16];
            token[..4].copy_from_slice(&index.to_be_bytes());
            let blob = 2 + u8::try_from(index % 40).unwrap();
            transaction::acquire_lease_in_write(&write, serve_input(blob, token, 1_000), 1)
                .unwrap();
        }
        super::PHYSICAL_ROWS_READ.set(0);
        let token = PhysicalBlobLeaseToken::from_bytes([7; 16]);
        transaction::acquire_lease_in_write(&write, serve_input(1, [7; 16], 1_000), 1).unwrap();
        transaction::renew_lease_in_write(&write, token, 3, 2, 1_000).unwrap();
        transaction::release_lease_in_write(&write, token, 4, 3).unwrap();
        super::PHYSICAL_ROWS_READ.get()
    };
    assert_eq!(measure(800), measure(8));
}

/// The indexes follow every lease write: one taken, renewed, given back, expired or dropped with
/// its collected blob leaves exactly one index row per lease in each.
#[test]
fn the_lease_indexes_hold_one_row_per_lease() {
    let (_directory, database) = setup();
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, scoped(1), 1).unwrap();
    transaction::add_owner_in_write(&write, key(2), 100, scoped(2), 1).unwrap();
    transaction::acquire_lease_in_write(&write, serve_input(1, [3; 16], 10), 1).unwrap();
    transaction::acquire_lease_in_write(&write, serve_input(1, [4; 16], 50), 1).unwrap();
    transaction::acquire_lease_in_write(&write, serve_input(2, [5; 16], 10), 1).unwrap();
    assert_eq!(lease_index_rows(&write), [3; 3]);

    let renewed = PhysicalBlobLeaseToken::from_bytes([3; 16]);
    transaction::renew_lease_in_write(&write, renewed, 3, 2, 60).unwrap();
    assert_eq!(lease_index_rows(&write), [3; 3]);
    // Only the lease nobody renewed is over at 20.
    gc::prune_expired_leases_in_write(&write, 20, 20).unwrap();
    assert_eq!(lease_index_rows(&write), [2; 3]);
    assert!(
        transaction::blob_leases_in_write(&write, key(2))
            .unwrap()
            .is_empty()
    );
    transaction::release_lease_in_write(&write, renewed, 21, 21).unwrap();
    assert_eq!(lease_index_rows(&write), [1; 3]);
}

/// Leases a build without the indexes wrote still hold their blob: the first operation derives
/// the indexes, so the blob is not collected under them and they can be given back. Index rows
/// whose leases that build dropped are gone as well.
#[test]
fn the_lease_indexes_are_derived_again_when_missing_or_stale() {
    let (_directory, database) = setup();
    let owner = scoped(1);
    let write = database.begin_write().unwrap();
    transaction::add_owner_in_write(&write, key(1), 100, owner.clone(), 1).unwrap();
    transaction::acquire_lease_in_write(&write, serve_input(1, [3; 16], 50), 1).unwrap();
    write.delete_table(LEASE_BLOBS).unwrap();
    write.delete_table(LEASE_EXPIRIES).unwrap();
    write.commit().unwrap();

    let write = database.begin_write().unwrap();
    let (held, _) = transaction::remove_owner_in_write(&write, key(1), 100, &owner, 2, 2).unwrap();
    assert_eq!(
        held.eligible_after_ms, None,
        "the lease still holds the blob"
    );
    assert_eq!(lease_index_rows(&write), [1; 3]);
    let token = PhysicalBlobLeaseToken::from_bytes([3; 16]);
    let (_, applied) = transaction::release_lease_in_write(&write, token, 3, 3).unwrap();
    assert_eq!(applied, PhysicalBlobApply::Deleted);

    transaction::acquire_lease_in_write(&write, serve_input(1, [4; 16], 50), 3).unwrap();
    write
        .open_table(LEASES)
        .unwrap()
        .remove([4_u8; 16].as_slice())
        .unwrap();
    assert_eq!(lease_index_rows(&write), [0, 1, 1]);
    assert!(
        transaction::blob_leases_in_write(&write, key(1))
            .unwrap()
            .is_empty()
    );
    assert_eq!(lease_index_rows(&write), [0; 3]);
}

/// A store the version before wrote has neither index table and may hold the leases of a process
/// that ended mid-serve: it opens with its files, drops those leases and serves again.
#[test]
fn a_store_without_the_lease_indexes_opens_and_serves() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let path = store.database_path();
    store
        .physical_blobs()
        .add_owner(key(1), 100, scoped(1), 1)
        .unwrap();
    store
        .physical_blobs()
        .acquire_lease(serve_input(1, [7; 16], 60_000))
        .unwrap();
    drop(store);
    let database = crate::open_database_file(&path, false).unwrap();
    let write = database.begin_write().unwrap();
    assert!(write.delete_table(LEASE_BLOBS).unwrap());
    assert!(write.delete_table(LEASE_EXPIRIES).unwrap());
    write.commit().unwrap();
    assert_eq!(
        database
            .begin_read()
            .unwrap()
            .open_table(LEASES)
            .unwrap()
            .len()
            .unwrap(),
        1
    );
    drop(database);

    let store = crate::Store::open(Some(directory.path())).unwrap();
    assert_eq!(lease_rows(&store), 0);
    assert!(store.physical_blobs().is_held(key(1)).unwrap());
    for _ in 0..2 {
        store
            .physical_blobs()
            .acquire_lease(serve_input(1, [8; 16], 60_000))
            .unwrap();
        store
            .physical_blobs()
            .release_lease(PhysicalBlobLeaseToken::from_bytes([8; 16]), 3)
            .unwrap();
    }
    assert_eq!(lease_rows(&store), 0);
}
