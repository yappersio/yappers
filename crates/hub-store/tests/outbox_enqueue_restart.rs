use std::sync::{Arc, Barrier};

use hub_core::ids::DeliveryId;
use hub_store::{OutboxStoreError, Store, StoreError};
use redb::{ReadableTable, TableDefinition};

#[path = "support/migration.rs"]
mod migration_support;
mod support;

use migration_support::remove_v12_tables;
use support::outbox::{ConstantEntropy, TwoFillEntropy, build_envelope, recipient, sender};

#[test]
fn outbox_enqueue_restart_preserves_exact_envelope() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(20, 21);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
        .unwrap();
    assert_eq!(queued.envelope.packet_seq, 1);
    let delivery_id = queued.envelope.delivery_id;
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(reopened.outbox().get(delivery_id).unwrap(), Some(queued));
}

#[test]
fn failed_build_does_not_advance_sequence_or_leave_delivery() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut bad_entropy = TwoFillEntropy::new(30, 31);
    let error = store
        .outbox()
        .enqueue_new(
            sender(),
            recipient(),
            &mut bad_entropy,
            |allocation, entropy| {
                let mut envelope = build_envelope(allocation, entropy)?;
                envelope.packet_seq += 1;
                Ok(envelope)
            },
        )
        .unwrap_err();
    assert!(matches!(error, OutboxStoreError::EnvelopeMismatch));
    drop(store);

    let store = Store::open(Some(temp.path())).unwrap();
    let mut good_entropy = TwoFillEntropy::new(32, 33);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut good_entropy, build_envelope)
        .unwrap();
    assert_eq!(queued.envelope.packet_seq, 1);
}

#[test]
fn missing_allocator_usage_or_nonce_index_fails_closed() {
    const ALLOCATORS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_allocators_v1");
    const USAGE: TableDefinition<&str, &[u8]> = TableDefinition::new("outbox_usage_v1");
    const NONCES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_nonces_v1");

    for missing in ["allocator", "usage", "nonce"] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let mut entropy = TwoFillEntropy::new(70, 71);
        let queued = store
            .outbox()
            .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
            .unwrap();
        let database_path = store.database_path();
        drop(store);

        let database = redb::Database::open(database_path).unwrap();
        let write = database.begin_write().unwrap();
        match missing {
            "allocator" => {
                let mut table = write.open_table(ALLOCATORS).unwrap();
                table.remove(sender_storage_key().as_slice()).unwrap();
            }
            "usage" => {
                let mut table = write.open_table(USAGE).unwrap();
                table.remove("pending").unwrap();
            }
            "nonce" => {
                let mut table = write.open_table(NONCES).unwrap();
                let mut key = sender_storage_key();
                key.extend_from_slice(queued.envelope.nonce.as_bytes());
                table.remove(key.as_slice()).unwrap();
            }
            _ => unreachable!(),
        }
        write.commit().unwrap();
        drop(database);

        assert!(matches!(
            Store::open(Some(temp.path())),
            Err(StoreError::Corrupt(_))
        ));
    }
}

#[test]
fn orphan_delivery_history_rows_block_store_open() {
    const REVISIONS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("outbox_revisions_v1");
    const ATTEMPTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("outbox_attempts_v1");
    const RECEIPTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("outbox_receipts_v1");

    for orphan in ["revision", "attempt", "receipt"] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let database_path = store.database_path();
        drop(store);

        let database = redb::Database::open(database_path).unwrap();
        let write = database.begin_write().unwrap();
        match orphan {
            "revision" => {
                let mut key = [0_u8; 20];
                key[..16].copy_from_slice(DeliveryId::from_bytes([91; 16]).as_bytes());
                let mut table = write.open_table(REVISIONS).unwrap();
                table.insert(key.as_slice(), [1_u8; 6].as_slice()).unwrap();
            }
            "attempt" => {
                let mut key = [0_u8; 20];
                key[..16].copy_from_slice(DeliveryId::from_bytes([92; 16]).as_bytes());
                key[16..].copy_from_slice(&1_u32.to_be_bytes());
                let mut value = [0_u8; 18];
                value[..2].copy_from_slice(&1_u16.to_be_bytes());
                value[2..10].copy_from_slice(&1_000_u64.to_be_bytes());
                value[10..].copy_from_slice(&2_000_u64.to_be_bytes());
                let mut table = write.open_table(ATTEMPTS).unwrap();
                table.insert(key.as_slice(), value.as_slice()).unwrap();
            }
            "receipt" => {
                let mut key = [0_u8; 52];
                key[..16].copy_from_slice(DeliveryId::from_bytes([93; 16]).as_bytes());
                let mut table = write.open_table(RECEIPTS).unwrap();
                table.insert(key.as_slice(), [1_u8; 1].as_slice()).unwrap();
            }
            _ => unreachable!(),
        }
        write.commit().unwrap();
        drop(database);

        assert!(matches!(
            Store::open(Some(temp.path())),
            Err(StoreError::Corrupt("outbox delivery history audit failed"))
        ));
    }
}

#[test]
fn latest_attempt_metadata_mismatch_blocks_store_open() {
    const ATTEMPTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("outbox_attempts_v1");

    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(74, 75);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
        .unwrap();
    store
        .outbox()
        .record_attempt(queued.envelope.delivery_id, 2_000, 3_000)
        .unwrap();
    let database_path = store.database_path();
    drop(store);

    let database = redb::Database::open(database_path).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut key = [0_u8; 20];
        key[..16].copy_from_slice(queued.envelope.delivery_id.as_bytes());
        key[16..].copy_from_slice(&1_u32.to_be_bytes());
        let mut value = [0_u8; 18];
        value[..2].copy_from_slice(&1_u16.to_be_bytes());
        value[2..10].copy_from_slice(&1_999_u64.to_be_bytes());
        value[10..].copy_from_slice(&3_000_u64.to_be_bytes());
        let mut attempts = write.open_table(ATTEMPTS).unwrap();
        attempts.insert(key.as_slice(), value.as_slice()).unwrap();
    }
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::Corrupt("outbox delivery history audit failed"))
    ));
}

#[test]
fn sequence_gap_blocks_store_open() {
    const ALLOCATORS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_allocators_v1");
    const SEQUENCES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_sequences_v1");
    const NONCES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_nonces_v1");

    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(80, 81);
    let first = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
        .unwrap();
    let database_path = store.database_path();
    drop(store);

    let database = redb::Database::open(database_path).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut table = write.open_table(ALLOCATORS).unwrap();
        let mut exhausted = [0_u8; 10];
        exhausted[..2].copy_from_slice(&1_u16.to_be_bytes());
        exhausted[2..].copy_from_slice(&1_000_000_u64.to_be_bytes());
        table
            .insert(sender_storage_key().as_slice(), exhausted.as_slice())
            .unwrap();
    }
    {
        let mut table = write.open_table(SEQUENCES).unwrap();
        let mut key = sender_storage_key();
        key.extend_from_slice(&1_000_000_u64.to_be_bytes());
        let mut evidence = [0_u8; 58];
        evidence[..2].copy_from_slice(&1_u16.to_be_bytes());
        evidence[2..26].copy_from_slice(&[200; 24]);
        evidence[26..].copy_from_slice(&[201; 32]);
        table.insert(key.as_slice(), evidence.as_slice()).unwrap();
    }
    {
        let mut table = write.open_table(NONCES).unwrap();
        let mut key = sender_storage_key();
        key.extend_from_slice(&[200; 24]);
        let mut evidence = [0_u8; 42];
        evidence[..2].copy_from_slice(&1_u16.to_be_bytes());
        evidence[2..10].copy_from_slice(&1_000_000_u64.to_be_bytes());
        evidence[10..].copy_from_slice(&[201; 32]);
        table.insert(key.as_slice(), evidence.as_slice()).unwrap();
    }
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::Corrupt("packet sequence evidence has a gap"))
    ));
    let _ = first;
}

fn sender_storage_key() -> Vec<u8> {
    let sender = sender();
    let mut key = Vec::with_capacity(68);
    key.extend_from_slice(sender.account_id.as_bytes());
    key.extend_from_slice(sender.device_id.as_bytes());
    key.extend_from_slice(&sender.device_generation.to_be_bytes());
    key
}

#[test]
fn v2_to_v3_migration_rebuilds_existing_evidence_usage() {
    const META: TableDefinition<&str, u64> = TableDefinition::new("meta_v1");
    const EVIDENCE_USAGE: TableDefinition<&str, &[u8]> =
        TableDefinition::new("packet_evidence_usage_v1");

    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(84, 85);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
        .unwrap();
    let database_path = store.database_path();
    drop(store);

    let database = redb::Database::open(database_path).unwrap();
    let write = database.begin_write().unwrap();
    remove_v12_tables(&write);
    {
        let mut meta = write.open_table(META).unwrap();
        meta.insert("schema_version", 2).unwrap();
        let mut usage = write.open_table(EVIDENCE_USAGE).unwrap();
        usage.remove("count").unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let migrated = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        migrated.outbox().get(queued.envelope.delivery_id).unwrap(),
        Some(queued)
    );
}

#[test]
fn v3_outbox_metadata_migrates_to_history_layout() {
    const META: TableDefinition<&str, u64> = TableDefinition::new("meta_v1");
    const OUTBOX: TableDefinition<&[u8], &[u8]> = TableDefinition::new("outbox_v1");
    const ATTEMPTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("outbox_attempts_v1");

    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(86, 87);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
        .unwrap();
    let delivery_id = queued.envelope.delivery_id;
    store
        .outbox()
        .record_attempt(delivery_id, 2_000, 3_000)
        .unwrap();
    store
        .outbox()
        .record_attempt(delivery_id, 3_000, 4_000)
        .unwrap();
    let database_path = store.database_path();
    drop(store);

    let database = redb::Database::open(database_path).unwrap();
    let write = database.begin_write().unwrap();
    remove_v12_tables(&write);
    {
        let mut outbox = write.open_table(OUTBOX).unwrap();
        let mut legacy = outbox
            .get(delivery_id.as_bytes().as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        legacy.truncate(135);
        outbox
            .insert(delivery_id.as_bytes().as_slice(), legacy.as_slice())
            .unwrap();
        let mut attempts = write.open_table(ATTEMPTS).unwrap();
        for attempt_number in 1..=2_u32 {
            let mut key = [0_u8; 20];
            key[..16].copy_from_slice(delivery_id.as_bytes());
            key[16..].copy_from_slice(&attempt_number.to_be_bytes());
            attempts.remove(key.as_slice()).unwrap().unwrap();
        }
        let mut meta = write.open_table(META).unwrap();
        meta.insert("schema_version", 3).unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let migrated = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        migrated.outbox().get(delivery_id).unwrap(),
        Some(hub_store::OutboxDelivery {
            attempt_count: 2,
            next_retry_at_ms: 4_000,
            ..queued
        })
    );
    assert_eq!(
        migrated
            .outbox()
            .attempt_history(delivery_id, 10)
            .unwrap()
            .len(),
        2
    );
    assert!(
        temp.path()
            .join("backups")
            .join("hub.redb.pre-v3.bak")
            .is_file()
    );
}

#[test]
fn orphan_nonce_and_zero_allocator_block_store_open() {
    const ALLOCATORS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_allocators_v1");
    const NONCES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_nonces_v1");

    for corruption in ["orphan_nonce", "zero_allocator"] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let database_path = store.database_path();
        drop(store);
        let database = redb::Database::open(database_path).unwrap();
        let write = database.begin_write().unwrap();
        if corruption == "orphan_nonce" {
            let mut table = write.open_table(NONCES).unwrap();
            let mut key = sender_storage_key();
            key.extend_from_slice(&[86; 24]);
            let mut evidence = [0_u8; 42];
            evidence[..2].copy_from_slice(&1_u16.to_be_bytes());
            evidence[2..10].copy_from_slice(&1_u64.to_be_bytes());
            evidence[10..].copy_from_slice(&[87; 32]);
            table.insert(key.as_slice(), evidence.as_slice()).unwrap();
        } else {
            let mut table = write.open_table(ALLOCATORS).unwrap();
            let mut zero = [0_u8; 10];
            zero[..2].copy_from_slice(&1_u16.to_be_bytes());
            table
                .insert(sender_storage_key().as_slice(), zero.as_slice())
                .unwrap();
        }
        write.commit().unwrap();
        drop(database);
        assert!(matches!(
            Store::open(Some(temp.path())),
            Err(StoreError::Corrupt(_))
        ));
    }
}

#[test]
fn concurrent_enqueues_allocate_unique_contiguous_sequences() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(Some(temp.path())).unwrap());
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = [(40, 41), (42, 43)]
        .into_iter()
        .map(|(delivery, nonce)| {
            let store = Arc::clone(&store);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let mut entropy = TwoFillEntropy::new(delivery, nonce);
                barrier.wait();
                store
                    .outbox()
                    .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
                    .unwrap()
                    .envelope
                    .packet_seq
            })
        })
        .collect();
    barrier.wait();
    let mut sequences: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    sequences.sort_unstable();
    assert_eq!(sequences, vec![1, 2]);
}

#[test]
fn wrong_allocated_nonce_is_rejected_without_advancing_sequence() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut first_entropy = TwoFillEntropy::new(50, 99);
    let first = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut first_entropy, build_envelope)
        .unwrap();
    let first_nonce = first.envelope.nonce;
    let mut duplicate_nonce = TwoFillEntropy::new(51, 98);
    assert!(matches!(
        store.outbox().enqueue_new(
            sender(),
            recipient(),
            &mut duplicate_nonce,
            |mut allocation, entropy| {
                allocation.nonce = first_nonce;
                build_envelope(allocation, entropy)
            },
        ),
        Err(OutboxStoreError::EnvelopeMismatch)
    ));
    let mut third_entropy = TwoFillEntropy::new(52, 100);
    let third = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut third_entropy, build_envelope)
        .unwrap();
    assert_eq!(third.envelope.packet_seq, 2);
}

#[test]
fn concurrent_allocations_have_unique_nonces_and_contiguous_sequences() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(Some(temp.path())).unwrap());
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = [90_u8, 91_u8]
        .into_iter()
        .map(|delivery| {
            let store = Arc::clone(&store);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let mut entropy = TwoFillEntropy::new(delivery, delivery.wrapping_add(10));
                barrier.wait();
                store
                    .outbox()
                    .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert!(results.iter().all(Result::is_ok));
    let mut sequences: Vec<_> = results
        .iter()
        .map(|result| result.as_ref().unwrap().envelope.packet_seq)
        .collect();
    sequences.sort_unstable();
    assert_eq!(sequences, vec![1, 2]);
    assert_ne!(
        results[0].as_ref().unwrap().envelope.nonce,
        results[1].as_ref().unwrap().envelope.nonce
    );
    let mut third_entropy = TwoFillEntropy::new(93, 94);
    let third = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut third_entropy, build_envelope)
        .unwrap();
    assert_eq!(third.envelope.packet_seq, 3);
}

#[test]
fn delivery_id_collision_aborts_before_build() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut first = TwoFillEntropy::new(60, 61);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut first, build_envelope)
        .unwrap();
    assert_eq!(
        queued.envelope.delivery_id,
        DeliveryId::from_bytes([60; 16])
    );

    let mut collision = ConstantEntropy(60);
    assert!(matches!(
        store
            .outbox()
            .enqueue_new(sender(), recipient(), &mut collision, build_envelope),
        Err(OutboxStoreError::DeliveryIdCollision)
    ));
}
