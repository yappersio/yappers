use std::sync::{Arc, Barrier};

use hub_core::{
    ids::{DeliveryId, DeviceId},
    packet::derive_packet_id,
};
use hub_store::{OutboxStoreError, SenderSelector, Store};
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
fn missing_allocator_fails_closed() {
    const ALLOCATORS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_allocators");
    const USAGE: TableDefinition<&str, &[u8]> = TableDefinition::new("outbox_usage");

    {
        let missing = "allocator";
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let mut entropy = TwoFillEntropy::new(70, 71);
        store
            .outbox()
            .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
            .unwrap();
        let database_path = store.database_path();
        drop(store);

        let database = hub_store::open_database_file(database_path, false).unwrap();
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
            _ => unreachable!(),
        }
        write.commit().unwrap();
        drop(database);

        assert!(
            Store::open(Some(temp.path()))
                .unwrap()
                .run_deferred_audits()
                .iter()
                .any(|finding| finding.state == hub_store::StoreTableState::Degraded)
        );
    }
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
fn zero_allocator_blocks_store_open() {
    const ALLOCATORS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("packet_allocators");

    {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let database_path = store.database_path();
        drop(store);
        let database = hub_store::open_database_file(database_path, false).unwrap();
        let write = database.begin_write().unwrap();
        {
            let mut table = write.open_table(ALLOCATORS).unwrap();
            let mut zero = [0_u8; 10];
            zero[..2].copy_from_slice(&1_u16.to_be_bytes());
            table
                .insert(sender_storage_key().as_slice(), zero.as_slice())
                .unwrap();
        }
        write.commit().unwrap();
        drop(database);
        assert!(
            Store::open(Some(temp.path()))
                .unwrap()
                .run_deferred_audits()
                .iter()
                .any(|finding| finding.state == hub_store::StoreTableState::Degraded)
        );
    }
}

#[test]
fn another_senders_commit_before_the_write_needs_no_rebuild() {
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
            // Another device commits between this preflight and its write: it moves the global
            // counters only, never this sender's allocation.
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

    assert_eq!(builds, 1);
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
