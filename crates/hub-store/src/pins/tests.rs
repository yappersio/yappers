use super::*;

fn content(byte: u8) -> ContentId {
    ContentId::from_bytes([byte; 32])
}

fn hash(byte: u8) -> CiphertextBlobHash {
    CiphertextBlobHash::from_bytes([byte; 32])
}

fn owner(byte: u8, expires_at_ms: Option<u64>) -> ContentPinReference {
    ContentPinReference {
        owner_id: ContentPinOwnerId::from_bytes([byte; 16]),
        reason: ContentPinReason::User,
        created_at_ms: 10,
        expires_at_ms,
        retain_until_ms: 10,
    }
}

fn store() -> (tempfile::TempDir, Store) {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    (directory, store)
}

#[test]
fn local_ids_have_redacted_debug_and_exact_bytes() {
    let owner = ContentPinOwnerId::from_bytes([7; 16]);
    let lease = ContentLeaseToken::from_bytes([8; 16]);
    assert_eq!(owner.as_bytes(), &[7; 16]);
    assert_eq!(format!("{owner:?}"), "ContentPinOwnerId([REDACTED])");
    assert_eq!(format!("{lease:?}"), "ContentLeaseToken([REDACTED])");
}

#[test]
fn reference_add_remove_is_exact_idempotent_and_arms_grace() {
    let (_directory, store) = store();
    let repository = ContentPinRepository::new(&store);
    let reference = owner(1, None);
    let first = repository
        .add_reference(content(1), hash(2), 1_024, reference.clone(), 20)
        .unwrap();
    let duplicate = repository
        .add_reference(content(1), hash(2), 1_024, reference.clone(), 30)
        .unwrap();
    assert_eq!(duplicate, first);
    assert!(matches!(
        repository.add_reference(content(1), hash(3), 1_024, owner(2, None), 30),
        Err(ContentPinStoreError::BindingConflict)
    ));

    let removed = repository
        .remove_reference(content(1), &reference, 40)
        .unwrap()
        .unwrap();
    assert!(removed.references.is_empty());
    assert_eq!(removed.eligible_after_ms, Some(40 + CONTENT_GC_GRACE_MS));
    assert_eq!(
        repository
            .remove_reference(content(1), &reference, 50)
            .unwrap()
            .unwrap(),
        removed
    );
}

#[test]
fn lease_exclusivity_ttl_and_concurrent_serves_are_enforced() {
    // Leases expire on the store's real lease clock; these two must outlive a loaded machine.
    const LIVE_LEASE_TTL_MS: u64 = 60_000;
    let (_directory, store) = store();
    let repository = ContentPinRepository::new(&store);
    let first = repository
        .acquire_lease(
            content(1),
            hash(2),
            1_024,
            ContentLeaseToken::from_bytes([1; 16]),
            ContentLeaseKind::Serve,
            100,
            LIVE_LEASE_TTL_MS,
        )
        .unwrap();
    repository
        .acquire_lease(
            content(1),
            hash(2),
            1_024,
            ContentLeaseToken::from_bytes([2; 16]),
            ContentLeaseKind::Serve,
            100,
            LIVE_LEASE_TTL_MS,
        )
        .unwrap();
    assert!(matches!(
        repository.acquire_lease(
            content(1),
            hash(2),
            1_024,
            ContentLeaseToken::from_bytes([3; 16]),
            ContentLeaseKind::Download,
            100,
            100,
        ),
        Err(ContentPinStoreError::LeaseUnavailable)
    ));
    assert!(matches!(
        repository.acquire_lease(
            content(2),
            hash(3),
            1_024,
            ContentLeaseToken::from_bytes([4; 16]),
            ContentLeaseKind::Import,
            100,
            MAX_CONTENT_LEASE_TTL_MS + 1,
        ),
        Err(ContentPinStoreError::InvalidLease)
    ));
    repository
        .release_lease(content(1), first.token, 150)
        .unwrap();
    assert_eq!(repository.list_active_leases(content(1)).unwrap().len(), 1);
}

#[test]
fn pin_codec_rejects_tamper_and_noncanonical_reference_order() {
    let mut record = ContentPinRecord {
        revision: 1,
        content_id: content(1),
        hash: hash(2),
        ciphertext_bytes: 10,
        references: vec![owner(1, None)],
        retained_until_ms: 0,
        eligible_after_ms: None,
        last_used_at_ms: 10,
    };
    let mut encoded = encode_pin(&record).unwrap();
    encoded[0] ^= 1;
    assert!(matches!(
        decode_pin(content(1), &encoded),
        Err(ContentPinStoreError::InvalidRecord)
    ));
    record.references = vec![owner(2, None), owner(1, None)];
    assert!(matches!(
        encode_pin(&record),
        Err(ContentPinStoreError::InvalidRecord)
    ));
}

#[test]
fn persisted_record_golden_vectors() {
    let pin = ContentPinRecord {
        revision: 7,
        content_id: content(1),
        hash: hash(2),
        ciphertext_bytes: 1_024,
        references: vec![owner(3, Some(30))],
        retained_until_ms: 40,
        eligible_after_ms: None,
        last_used_at_ms: 20,
    };
    let lease = ContentLease {
        content_id: content(1),
        token: ContentLeaseToken::from_bytes([4; 16]),
        kind: ContentLeaseKind::Serve,
        acquired_at_ms: 20,
        expires_at_ms: 30,
    };
    let pin_bytes = encode_pin(&pin).unwrap();
    let lease_bytes = encode_lease(&lease).unwrap();
    let quarantine_bytes = encode_quarantine(content(1), hash(2)).unwrap();
    assert_eq!(
        hex(&pin_bytes),
        "01070101010101010101010101010101010101010101010101010101010101010101020202020202020202020202020202020202020202020202020202020202020280080103030303030303030303030303030303030a011e0a280014a4c15b31e1d16a541ef0badba2625aeb2d7e9fb12ed455d6da93913ab6fc957e"
    );
    assert_eq!(
        hex(&lease_bytes),
        "0101010101010101010101010101010101010101010101010101010101010101010404040404040404040404040404040403141eca596017ff136e77fd52b3cf6515110a67e8af8b160b1f581fe41a65f33bfe20"
    );
    assert_eq!(decode_pin(pin.content_id, &pin_bytes).unwrap(), pin);
    assert_eq!(decode_lease(lease.token, &lease_bytes).unwrap(), lease);
    assert_eq!(
        hex(&quarantine_bytes),
        "01010101010101010101010101010101010101010101010101010101010101010102020202020202020202020202020202020202020202020202020202020202025286bcdca8172105a08e785d9998bc0b64cc7728c8575318408d47b73ec07d9b"
    );
    assert_eq!(
        decode_quarantine(content(1), &quarantine_bytes).unwrap(),
        hash(2)
    );
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A-6: a pin write checks the stored byte total of the pin rows, never the rows: a total at the
/// quota refuses a new pin, and the repair derives a total that disagrees with the rows again.
#[test]
fn pin_metadata_quota_reads_the_byte_total_not_the_rows() {
    let (_directory, store) = store();
    let repository = ContentPinRepository::new(&store);
    repository
        .add_reference(content(1), hash(2), 1_024, owner(1, None), 20)
        .unwrap();
    audit_derived_rows(&store.database()).unwrap();

    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::CONTENT_PIN_USAGE)
        .unwrap()
        .insert(PIN_USAGE_KEY, MAX_CONTENT_PIN_METADATA_BYTES_TOTAL as u64)
        .unwrap();
    write.commit().unwrap();
    assert!(matches!(
        repository.add_reference(content(3), hash(4), 1_024, owner(1, None), 20),
        Err(ContentPinStoreError::MetadataQuota)
    ));
    assert!(audit_derived_rows(&store.database()).is_err());

    rebuild_derived_rows(&store).unwrap();
    audit_derived_rows(&store.database()).unwrap();
    repository
        .add_reference(content(3), hash(4), 1_024, owner(1, None), 20)
        .unwrap();
    audit_derived_rows(&store.database()).unwrap();
}

/// A-6: taking, listing and releasing a lease read the same pin and lease rows with no other
/// lease as with two hundred live leases on other content.
#[test]
fn lease_operations_read_rows_independent_of_other_leases() {
    let (_directory, store) = store();
    let repository = ContentPinRepository::new(&store);
    let acquire = |byte: u8| {
        repository
            .acquire_lease(
                content(byte),
                hash(byte),
                1_024,
                ContentLeaseToken::from_bytes([byte; 16]),
                ContentLeaseKind::Serve,
                20,
                MAX_CONTENT_LEASE_TTL_MS,
            )
            .unwrap();
    };
    let cycle = |byte: u8| {
        ROWS_READ.set(0);
        acquire(byte);
        assert_eq!(
            repository.list_active_leases(content(byte)).unwrap().len(),
            1
        );
        repository
            .release_lease(content(byte), ContentLeaseToken::from_bytes([byte; 16]), 30)
            .unwrap();
        ROWS_READ.get()
    };

    let small = cycle(1);
    for byte in 2..=201 {
        acquire(byte);
    }
    assert_eq!(cycle(250), small);
    assert_eq!(
        repository
            .active_lease_count(ContentLeaseKind::Serve)
            .unwrap(),
        200
    );
    audit_derived_rows(&store.database()).unwrap();
}

/// Schema 87 derives the pin rows' byte total from the rows of a schema-86 store.
#[test]
fn schema_87_migration_derives_the_pin_byte_total() {
    let (directory, store) = store();
    ContentPinRepository::new(&store)
        .add_reference(content(1), hash(2), 1_024, owner(1, None), 20)
        .unwrap();
    let path = store.database_path();
    drop(store);
    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    crate::schema_init::rewind_in_write(&write, 86);
    write.commit().unwrap();
    drop(database);

    let store = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        store.schema_version().unwrap(),
        crate::CURRENT_SCHEMA_VERSION
    );
    audit_derived_rows(&store.database()).unwrap();
    let read = store.database().begin_read().unwrap();
    let usage = read.open_table(schema::CONTENT_PIN_USAGE).unwrap();
    assert!(usage.get(PIN_USAGE_KEY).unwrap().unwrap().value() > 0);
}
