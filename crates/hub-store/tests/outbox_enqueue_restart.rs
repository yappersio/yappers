use std::sync::{Arc, Barrier};

use hub_core::{
    ids::{DeliveryId, DeviceId},
    packet::derive_packet_id,
};
use hub_store::{OutboxStoreError, SenderSelector, Store, StoreError};
use redb::TableDefinition;

mod support;

use support::outbox::{
    ConstantEntropy, TwoFillEntropy, build_friend_request_envelope as build_envelope, recipient,
    sender,
};

#[test]
fn store_atomic_enqueue_restart() {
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
fn missing_generic_delivery_owner_blocks_store_reopen() {
    const OWNERS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("room_invite_deliveries");

    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(22, 23);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
        .unwrap();
    let database_path = store.database_path();
    drop(store);

    let database = redb::Database::open(database_path).unwrap();
    let write = database.begin_write().unwrap();
    let mut owner_key = [0_u8; 49];
    owner_key[32] = 4;
    owner_key[33..].copy_from_slice(queued.envelope.delivery_id.as_bytes());
    write
        .open_table(OWNERS)
        .unwrap()
        .remove(owner_key.as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::Corrupt(
            "generic outbox delivery ownership is missing or mismatched"
        ))
    ));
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
    const ALLOCATORS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_allocators");
    const USAGE: TableDefinition<&str, &[u8]> = TableDefinition::new("outbox_usage");
    const NONCES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_nonces");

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
    const REVISIONS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("outbox_revisions");
    const ATTEMPTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("outbox_attempts");
    const RECEIPTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("outbox_receipts");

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
    const ATTEMPTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("outbox_attempts");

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
    const ALLOCATORS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_allocators");
    const SEQUENCES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_sequences");
    const NONCES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_nonces");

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
fn orphan_nonce_and_zero_allocator_block_store_open() {
    const ALLOCATORS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_allocators");
    const NONCES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_nonces");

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
fn enqueue_retries_when_global_counters_move_before_commit() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let other_sender = SenderSelector {
        device_id: DeviceId::from_bytes([12; 32]),
        ..sender()
    };
    let mut builds = 0;
    let build = |allocation, entropy: &mut TwoFillEntropy| {
        builds += 1;
        if builds == 1 {
            // Another device commits between this preflight and its write.
            store
                .outbox()
                .enqueue_new(
                    other_sender,
                    recipient(),
                    &mut TwoFillEntropy::new(46, 47),
                    |allocation, entropy| {
                        let mut envelope = build_envelope(allocation, entropy)?;
                        envelope.from_device = other_sender.device_id;
                        envelope.packet_id = derive_packet_id(&envelope.packet_id_body()).unwrap();
                        Ok(envelope)
                    },
                )
                .unwrap();
        }
        build_envelope(allocation, entropy)
    };
    let mut entropy = TwoFillEntropy::new(44, 45);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut entropy, build)
        .unwrap();

    assert_eq!(builds, 2);
    assert_eq!(queued.envelope.packet_seq, 1);
    assert_eq!(
        store.outbox().get(queued.envelope.delivery_id).unwrap(),
        Some(queued)
    );
    assert_eq!(store.outbox().pending_due(u64::MAX, 10).unwrap().len(), 2);
    store.outbox().audit(sender()).unwrap();
    store.outbox().audit(other_sender).unwrap();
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
