use super::*;
use crate::message_archive::{
    CopiedHistorySource, apply_copied_history_in_write, polls, prepare_copied_history,
};
use hub_core::dm_history::{
    DecodedDmHistoryEntry, DmHistoryPoll, DmHistoryPollEnd, DmHistoryPollVote,
};
use redb::{ReadableTable, ReadableTableMetadata};

fn corrupt_byte(
    store: &Store,
    key: &[u8],
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
) {
    let write = store.database().begin_write().unwrap();
    let mut value = {
        let read = write.open_table(table).unwrap();
        read.get(key).unwrap().unwrap().value().to_vec()
    };
    *value.last_mut().unwrap() ^= 1;
    write
        .open_table(table)
        .unwrap()
        .insert(key, value.as_slice())
        .unwrap();
    write.commit().unwrap();
}

#[test]
fn poll_restart_audit_recounts_and_quarantines_unreadable_votes() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(20);
    let account = test_account(21);
    let peer = test_account(22);
    let delivery = [121; 16];
    let target = bound_id_with_salt(account, delivery);
    super::polls_tests::insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        delivery,
        "Repair",
    );
    let definition_packet = super::polls_tests::poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        hub_core::direct_message::DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        [122; 16],
        20_000,
    );
    super::polls_tests::admit(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &definition_packet,
        &super::polls_tests::definition(target, "Repair", &["One", "Two"], false, None),
        20_000,
    );
    let vote_packet = super::polls_tests::poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        hub_core::direct_message::DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
        [123; 16],
        30_000,
    );
    super::polls_tests::admit(
        &store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &vote_packet,
        &super::polls_tests::vote(target, 0b01),
        30_000,
    );
    drop(store);

    let store = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        store
            .message_archive()
            .poll_tally(account, peer, target)
            .unwrap()
            .unwrap()
            .counts()[0],
        1
    );

    {
        let write = store.database().begin_write().unwrap();
        write
            .open_table(crate::schema::MESSAGE_ARCHIVE_POLL_TALLIES)
            .unwrap()
            .remove(polls::target_key(account, peer, target).as_slice())
            .unwrap();
        write.commit().unwrap();
    }
    assert!(matches!(
        crate::message_archive::audit(&store.database()),
        Err(MessageArchiveStoreError::Corrupt(_))
    ));
    crate::message_archive::repair(&store).unwrap();
    assert_eq!(
        store
            .message_archive()
            .poll_tally(account, peer, target)
            .unwrap()
            .unwrap()
            .counts()[0],
        1
    );

    corrupt_byte(
        &store,
        &polls::vote_key(account, peer, target, peer),
        crate::schema::MESSAGE_ARCHIVE_POLL_VOTES,
    );
    crate::message_archive::repair(&store).unwrap();
    assert!(
        store
            .message_archive()
            .poll_vote(account, peer, target, peer)
            .unwrap()
            .is_none()
    );
    let read = store.database().begin_read().unwrap();
    assert!(
        read.open_table(crate::schema::MESSAGE_ARCHIVE_QUARANTINE)
            .unwrap()
            .len()
            .unwrap()
            > 0
    );
    assert_eq!(
        store
            .message_archive()
            .poll_tally(account, peer, target)
            .unwrap()
            .unwrap()
            .counts(),
        &[0; 10]
    );
    drop(read);
    drop(store);
    Store::open(Some(directory.path())).unwrap();
}

#[test]
fn copied_poll_history_applies_definition_vote_and_end() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(23);
    let sibling = test_device(24);
    let account = test_account(25);
    let peer = test_account(26);
    let source = CopiedHistorySource {
        account,
        peer,
        sibling: sibling.device_id(),
        generation: sibling.generation(),
        admitted_at_ms: 100_000,
    };
    let delivery = [131; 16];
    let target = bound_id_with_salt(account, delivery);
    super::polls_tests::insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        delivery,
        "Copied",
    );
    let definition = DecodedDmHistoryEntry::Poll(DmHistoryPoll {
        target,
        definition_delivery_id: DeliveryId::from_bytes([132; 16]),
        author: account,
        question: "Copied".to_owned().try_into().unwrap(),
        options: ["One", "Two"]
            .iter()
            .map(|option| (*option).to_owned().try_into().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap(),
        multiple: false,
        show_voters: true,
        ends_at_ms: None,
        created_at_ms: 20_000,
        ext: Default::default(),
    });
    let prepared = prepare_copied_history(
        &store,
        &device,
        CopiedHistorySource { ..source },
        &definition,
        &mut TestEntropy(93),
    )
    .unwrap();
    let write = store.database().begin_write().unwrap();
    let commit = apply_copied_history_in_write(&store, &write, &prepared).unwrap();
    write.commit().unwrap();
    assert!(commit.changed);
    assert!(
        store
            .message_archive()
            .poll_definition(account, peer, target)
            .unwrap()
            .is_some()
    );

    let vote = DecodedDmHistoryEntry::PollVote(DmHistoryPollVote {
        target,
        vote_delivery_id: DeliveryId::from_bytes([133; 16]),
        voter: peer,
        choices: 0b01,
        voted_at_ms: 30_000,
        ext: Default::default(),
    });
    let prepared = prepare_copied_history(
        &store,
        &device,
        CopiedHistorySource { ..source },
        &vote,
        &mut TestEntropy(94),
    )
    .unwrap();
    let write = store.database().begin_write().unwrap();
    let commit = apply_copied_history_in_write(&store, &write, &prepared).unwrap();
    write.commit().unwrap();
    assert!(commit.changed);
    assert_eq!(
        store
            .message_archive()
            .poll_vote(account, peer, target, peer)
            .unwrap()
            .unwrap()
            .choices(),
        0b01
    );

    let end = DecodedDmHistoryEntry::PollEnd(DmHistoryPollEnd {
        target,
        end_delivery_id: DeliveryId::from_bytes([134; 16]),
        author: account,
        ended_at_ms: 40_000,
        ext: Default::default(),
    });
    let prepared = prepare_copied_history(
        &store,
        &device,
        CopiedHistorySource { ..source },
        &end,
        &mut TestEntropy(95),
    )
    .unwrap();
    let write = store.database().begin_write().unwrap();
    let commit = apply_copied_history_in_write(&store, &write, &prepared).unwrap();
    write.commit().unwrap();
    assert!(commit.changed);
    assert_eq!(
        store
            .message_archive()
            .poll_end(account, peer, target)
            .unwrap()
            .unwrap()
            .ended_at_ms(),
        40_000
    );
}

#[test]
fn friend_shared_poll_rows_admit_through_the_public_copied_repository() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(30);
    let account = test_account(31);
    let peer = test_account(32);
    let delivery = [141; 16];
    let target = bound_id_with_salt(account, delivery);
    super::polls_tests::insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        delivery,
        "Shared",
    );
    let definition = DmHistoryPoll {
        target,
        definition_delivery_id: DeliveryId::from_bytes([142; 16]),
        author: account,
        question: "Shared".to_owned().try_into().unwrap(),
        options: hub_core::bounded::BoundedVec::new(vec![
            hub_core::bounded::BoundedString::new("One".to_owned()).unwrap(),
            hub_core::bounded::BoundedString::new("Two".to_owned()).unwrap(),
        ])
        .unwrap(),
        multiple: false,
        show_voters: true,
        ends_at_ms: None,
        created_at_ms: 20_000,
        ext: Default::default(),
    };
    assert!(
        store
            .message_archive()
            .admit_copied_poll_definition(
                &device,
                account,
                peer,
                &definition,
                20_000,
                &mut TestEntropy(96),
            )
            .unwrap()
    );
    let vote = DmHistoryPollVote {
        target,
        vote_delivery_id: DeliveryId::from_bytes([143; 16]),
        voter: peer,
        choices: 0b10,
        voted_at_ms: 30_000,
        ext: Default::default(),
    };
    assert!(
        store
            .message_archive()
            .admit_copied_poll_vote(&device, account, peer, &vote, 30_000, &mut TestEntropy(97),)
            .unwrap()
    );
    let end = DmHistoryPollEnd {
        target,
        end_delivery_id: DeliveryId::from_bytes([144; 16]),
        author: account,
        ended_at_ms: 40_000,
        ext: Default::default(),
    };
    assert!(
        store
            .message_archive()
            .admit_copied_poll_end(&device, account, peer, &end, 40_000, &mut TestEntropy(98),)
            .unwrap()
    );
    let tally = store
        .message_archive()
        .poll_tally(account, peer, target)
        .unwrap()
        .unwrap();
    assert_eq!(tally.counts(), &[0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(tally.voters(), 1);
    assert_eq!(tally.ended_at_ms(), 40_000);
}

/// M20: a vote row whose key is cut short is corrupt evidence the audit reports, never a panic,
/// and the repair quarantines it so the store opens again.
#[test]
fn a_truncated_poll_vote_key_is_corrupt_not_a_panic() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    {
        let write = store.database().begin_write().unwrap();
        write
            .open_table(crate::schema::MESSAGE_ARCHIVE_POLL_VOTES)
            .unwrap()
            .insert([7_u8; 10].as_slice(), [1_u8; 4].as_slice())
            .unwrap();
        write.commit().unwrap();
    }
    assert!(matches!(
        crate::message_archive::audit(&store.database()),
        Err(MessageArchiveStoreError::Corrupt(_))
    ));
    crate::message_archive::repair(&store).unwrap();
    crate::message_archive::audit(&store.database()).unwrap();
    drop(store);
    Store::open(Some(directory.path())).unwrap();
}
