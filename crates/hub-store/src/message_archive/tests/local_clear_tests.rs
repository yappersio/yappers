use super::*;
use std::{sync::Arc, time::Duration};

#[test]
fn large_clear_is_bounded_allows_other_writers_and_resumes_after_restart() {
    const COUNT: u64 = 5_000;
    const PROBE: redb::TableDefinition<u64, u64> = redb::TableDefinition::new("clear-test-writer");
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(Some(directory.path())).unwrap());
    let device = test_device(201);
    let (account, peer) = (test_account(201), test_account(202));
    let mut old = None;
    for index in 1..=COUNT {
        let mut packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 1);
        let mut id = [0; 16];
        id[..8].copy_from_slice(&index.to_be_bytes());
        packet.delivery_id = bound_id_with_salt(account, id);
        packet.created_at_ms = if index == COUNT {
            1_000_000
        } else {
            1000 + index
        };
        refresh_packet_id(&mut packet);
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            &text_body("history"),
            10_000,
        )
        .unwrap();
        old = Some(packet);
    }
    let old = old.unwrap();
    super::super::codec::take_records_decoded();
    assert_eq!(
        store
            .message_archive()
            .clear_conversation_with_outcome_at(account, peer, 20_000)
            .unwrap(),
        (COUNT, true)
    );
    assert!(
        super::super::codec::take_records_decoded() <= 128,
        "clear must not decode the whole conversation"
    );
    assert!(
        store
            .message_archive()
            .page_at(account, peer, None, 64, 2_000_000)
            .unwrap()
            .messages
            .is_empty()
    );
    assert!(
        store
            .message_archive()
            .message(account, old.delivery_id)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .message_archive()
            .reclaim_cleared_batch(account)
            .unwrap()
            .1
    );
    let (done, received) = std::sync::mpsc::channel();
    let other = Arc::clone(&store);
    let writer = std::thread::spawn(move || {
        let write = other.database().begin_write().unwrap();
        write.open_table(PROBE).unwrap().insert(1, 1).unwrap();
        write.commit().unwrap();
        done.send(()).unwrap();
    });
    received
        .recv_timeout(Duration::from_secs(10))
        .expect("another writer runs between batches");
    writer.join().unwrap();
    let mut fresh = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 231);
    fresh.created_at_ms = 20_001;
    refresh_packet_id(&mut fresh);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &fresh,
        &text_body("after clear"),
        20_001,
    )
    .unwrap();
    drop(store);
    let store = Store::open(Some(directory.path())).unwrap();
    let mut reclaimed = 128;
    loop {
        let (removed, more) = store
            .message_archive()
            .reclaim_cleared_batch(account)
            .unwrap();
        assert!(removed <= 64);
        reclaimed += removed;
        let write = store.database().begin_write().unwrap();
        write
            .open_table(PROBE)
            .unwrap()
            .insert(1, reclaimed as u64)
            .unwrap();
        write.commit().unwrap();
        if !more {
            break;
        }
    }
    assert_eq!(reclaimed as u64, COUNT);
    assert_eq!(
        store
            .message_archive()
            .usage(account, peer)
            .unwrap()
            .conversation_messages,
        1
    );
    assert!(
        store
            .message_archive()
            .message(account, fresh.delivery_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .message_archive()
            .admit_copied(
                &device,
                account,
                crate::CopiedArchiveMessage {
                    sibling_device_id: DeviceId::from_bytes([203; 32]),
                    sibling_device_generation: 1,
                    peer_account_id: peer,
                    direction: LocalMessageDirection::Outgoing,
                    delivery_id: old.delivery_id,
                    packet_id: old.packet_id,
                    created_at_ms: old.created_at_ms,
                    content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    body: &salted(
                        old.delivery_id,
                        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                        &text_body("history")
                    ),
                },
                2_000_000,
                &mut TestEntropy(90)
            )
            .unwrap(),
        MessageArchiveInsertOutcome::Deleted
    );
    assert_eq!(
        store
            .message_archive()
            .page_at(account, peer, None, 64, 2_000_000)
            .unwrap()
            .messages
            .len(),
        1
    );
    super::super::audit::audit(&store.database()).unwrap();
}

/// A DM the peer wrote before our newest one, still on its way when we cleared the
/// conversation, was never shown and never cleared. It must arrive, not vanish receipted.
#[test]
fn a_dm_still_on_its_way_at_a_clear_is_kept() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(211);
    let (account, peer) = (test_account(211), test_account(212));
    let own = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 20);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &own,
        &text_body("ours"),
        20_000,
    )
    .unwrap();
    assert_eq!(
        store
            .message_archive()
            .clear_conversation(account, peer)
            .unwrap(),
        1
    );

    // Written ten milliseconds before ours, delivered after the clear.
    let late = envelope(&device, account, peer, LocalMessageDirection::Incoming, 10);
    assert!(late.created_at_ms < own.created_at_ms);
    let outcome = insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &late,
        &text_body("never seen"),
        30_000,
    )
    .unwrap();
    assert!(
        matches!(outcome, MessageArchiveInsertOutcome::Inserted { .. }),
        "a DM this device never held was dropped by the clear: {outcome:?}"
    );
}
