use super::*;
use crate::message_archive::{
    admission::{apply_prepared_direct_message_in_write, prepare_direct_message},
    changes::ChangeOutcome,
    model::MessageArchiveHistoryEntry,
    polls::{self, MAX_DM_POLL_VOTES},
};
use hub_core::direct_message::{
    DIRECT_MESSAGE_POLL_CONTENT_TYPE, DIRECT_MESSAGE_POLL_END_CONTENT_TYPE,
    DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE, DirectMessagePoll, DirectMessagePollEnd,
    DirectMessagePollVote, PollExt, poll_fallback_text,
};

pub(super) fn poll_packet(
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    direction: LocalMessageDirection,
    content_type: &str,
    delivery: [u8; 16],
    created_at_ms: u64,
) -> PacketEnvelope {
    let marker = delivery
        .iter()
        .copied()
        .find(|byte| *byte != 0)
        .unwrap_or(1);
    let mut packet = envelope(device, account, peer, direction, marker);
    packet.content_type = ContentType::new(content_type.to_owned()).unwrap();
    packet.delivery_id = fixture_delivery(packet.from_account, content_type, delivery);
    packet.created_at_ms = created_at_ms;
    refresh_packet_id(&mut packet);
    packet
}

pub(super) fn admit(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    direction: LocalMessageDirection,
    packet: &PacketEnvelope,
    plaintext: &[u8],
    admitted_at_ms: u64,
) -> ChangeOutcome {
    let prepared = prepare_direct_message(
        store,
        device,
        account,
        direction,
        packet,
        &salted_for(packet, plaintext),
        admitted_at_ms,
        &mut TestEntropy(91),
    )
    .unwrap();
    let write = store.database().begin_write().unwrap();
    let outcome = apply_prepared_direct_message_in_write(&write, &prepared).unwrap();
    write.commit().unwrap();
    outcome
}

pub(super) fn definition(
    target: DeliveryId,
    question: &str,
    options: &[&str],
    multiple: bool,
    ends_at_ms: Option<u64>,
) -> Vec<u8> {
    encode_canonical_body(&DirectMessagePoll {
        version: WireVersion::new(),
        target,
        question: question.to_owned().try_into().unwrap(),
        options: options
            .iter()
            .map(|option| (*option).to_owned().try_into().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap(),
        multiple,
        show_voters: true,
        ends_at_ms,
        ext: PollExt::default(),
    })
    .unwrap()
}

pub(super) fn vote(target: DeliveryId, choices: u16) -> Vec<u8> {
    encode_canonical_body(&DirectMessagePollVote {
        version: WireVersion::new(),
        target,
        choices,
        ext: Default::default(),
    })
    .unwrap()
}

pub(super) fn end(target: DeliveryId) -> Vec<u8> {
    encode_canonical_body(&DirectMessagePollEnd {
        version: WireVersion::new(),
        target,
        ext: Default::default(),
    })
    .unwrap()
}

pub(super) fn insert_poll_message(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    direction: LocalMessageDirection,
    delivery: [u8; 16],
    question: &str,
) -> DeliveryId {
    let packet = poll_packet(
        device,
        account,
        peer,
        direction,
        DIRECT_MESSAGE_CONTENT_TYPE,
        delivery,
        10_000,
    );
    let text = poll_fallback_text(question);
    assert_eq!(
        admit(
            store,
            device,
            account,
            direction,
            &packet,
            &text_body(&text),
            10_000,
        ),
        ChangeOutcome::Applied
    );
    packet.delivery_id
}

fn assert_tally_matches_votes(
    store: &Store,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
) {
    let votes = store
        .message_archive()
        .poll_votes(account, peer, target)
        .unwrap();
    let mut counts = [0_u32; 10];
    let mut voters = 0_u32;
    for vote in &votes {
        let choices = vote.choices();
        for (option, count) in counts.iter_mut().enumerate() {
            if choices & (1 << option) != 0 {
                *count += 1;
            }
        }
        if choices != 0 {
            voters += 1;
        }
    }
    let tally = store
        .message_archive()
        .poll_tally(account, peer, target)
        .unwrap()
        .unwrap();
    assert_eq!(*tally.counts(), counts);
    assert_eq!(tally.voters(), voters);
    assert!(votes.len() <= MAX_DM_POLL_VOTES);
}

#[test]
fn poll_definition_waits_for_its_message_and_applies_after() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(1);
    let account = test_account(1);
    let peer = test_account(2);
    let delivery = [21; 16];
    let target = bound_id_with_salt(account, delivery);
    let question = "Which one?";

    let before = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        [31; 16],
        9_000,
    );
    assert_eq!(
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &before,
            &definition(target, question, &["One", "Two"], false, None),
            9_000,
        ),
        ChangeOutcome::Pending
    );
    assert!(
        store
            .message_archive()
            .poll_definition(account, peer, target)
            .unwrap()
            .is_none()
    );

    insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        delivery,
        question,
    );
    let stored = store
        .message_archive()
        .poll_definition(account, peer, target)
        .unwrap()
        .expect("the waiting definition applies with its message");
    assert_eq!(stored.official_question(), question);
    assert_eq!(stored.poll().options.len(), 2);
    let tally = store
        .message_archive()
        .poll_tally(account, peer, target)
        .unwrap()
        .unwrap();
    assert_eq!(tally.counts(), &[0; 10]);
    assert_eq!(tally.voters(), 0);

    let after = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        [32; 16],
        11_000,
    );
    assert_eq!(
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &after,
            &definition(target, question, &["One", "Two"], false, None),
            11_000,
        ),
        ChangeOutcome::Applied
    );
    let history = store
        .message_archive()
        .history_page(account, 0, 64, usize::MAX)
        .unwrap();
    assert!(
        history
            .entries
            .iter()
            .any(|entry| matches!(entry, MessageArchiveHistoryEntry::Poll { .. }))
    );
}

#[test]
fn poll_definition_with_another_question_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(2);
    let account = test_account(3);
    let peer = test_account(4);
    let delivery = [41; 16];
    let target = bound_id_with_salt(account, delivery);
    insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        delivery,
        "Real question",
    );
    let packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        [42; 16],
        11_000,
    );
    assert_eq!(
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            &definition(target, "Other question", &["One", "Two"], false, None),
            11_000,
        ),
        ChangeOutcome::Dropped
    );
    assert!(
        store
            .message_archive()
            .poll_definition(account, peer, target)
            .unwrap()
            .is_none()
    );
}

#[test]
fn poll_vote_before_definition_waits_then_changes_and_removes() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(3);
    let account = test_account(5);
    let peer = test_account(6);
    let delivery = [51; 16];
    let target = bound_id_with_salt(account, delivery);
    insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        delivery,
        "Vote here",
    );
    let vote_packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
        [52; 16],
        20_000,
    );
    assert_eq!(
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &vote_packet,
            &vote(target, 0b01),
            20_000,
        ),
        ChangeOutcome::Pending
    );
    assert!(
        store
            .message_archive()
            .poll_vote(account, peer, target, peer)
            .unwrap()
            .is_none()
    );

    let definition_packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        [53; 16],
        21_000,
    );
    assert_eq!(
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &definition_packet,
            &definition(target, "Vote here", &["One", "Two"], false, None),
            21_000,
        ),
        ChangeOutcome::Applied
    );
    assert_eq!(
        store
            .message_archive()
            .poll_vote(account, peer, target, peer)
            .unwrap()
            .unwrap()
            .choices(),
        0b01
    );
    assert_tally_matches_votes(&store, account, peer, target);

    let change_packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
        [54; 16],
        22_000,
    );
    assert_eq!(
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &change_packet,
            &vote(target, 0b10),
            22_000,
        ),
        ChangeOutcome::Applied
    );
    assert_tally_matches_votes(&store, account, peer, target);
    assert_eq!(
        *store
            .message_archive()
            .poll_tally(account, peer, target)
            .unwrap()
            .unwrap()
            .counts(),
        [0, 1, 0, 0, 0, 0, 0, 0, 0, 0]
    );

    let remove_packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
        [55; 16],
        23_000,
    );
    assert_eq!(
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &remove_packet,
            &vote(target, 0),
            23_000,
        ),
        ChangeOutcome::Applied
    );
    let tally = store
        .message_archive()
        .poll_tally(account, peer, target)
        .unwrap()
        .unwrap();
    assert_eq!(tally.counts(), &[0; 10]);
    assert_eq!(tally.voters(), 0);
    assert_eq!(
        store
            .message_archive()
            .poll_vote(account, peer, target, peer)
            .unwrap()
            .unwrap()
            .choices(),
        0
    );
}

#[test]
fn poll_same_time_tie_is_won_by_the_later_delivery() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(4);
    let account = test_account(7);
    let peer = test_account(8);
    let delivery = [61; 16];
    let target = bound_id_with_salt(account, delivery);
    insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        delivery,
        "Tie",
    );
    let definition_packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        [62; 16],
        20_000,
    );
    admit(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &definition_packet,
        &definition(target, "Tie", &["One", "Two"], true, None),
        20_000,
    );
    for (marker, choices) in [20_u8, 21_u8].into_iter().zip([0b01_u16, 0b10_u16]) {
        let packet = poll_packet(
            &device,
            account,
            peer,
            LocalMessageDirection::Incoming,
            DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
            [marker; 16],
            30_000,
        );
        assert_eq!(
            admit(
                &store,
                &device,
                account,
                LocalMessageDirection::Incoming,
                &packet,
                &vote(target, choices),
                30_000,
            ),
            ChangeOutcome::Applied
        );
    }
    assert_eq!(
        store
            .message_archive()
            .poll_vote(account, peer, target, peer)
            .unwrap()
            .unwrap()
            .choices(),
        0b10
    );
    let older = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
        [19; 16],
        30_000,
    );
    assert_eq!(
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &older,
            &vote(target, 0b01),
            31_000,
        ),
        ChangeOutcome::Applied
    );
    assert_eq!(
        store
            .message_archive()
            .poll_vote(account, peer, target, peer)
            .unwrap()
            .unwrap()
            .choices(),
        0b10
    );
    assert_tally_matches_votes(&store, account, peer, target);
}

#[test]
fn poll_vote_bits_must_fit_the_definition() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(5);
    let account = test_account(9);
    let peer = test_account(10);
    let delivery = [71; 16];
    let target = bound_id_with_salt(account, delivery);
    insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        delivery,
        "Bits",
    );
    let definition_packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        [72; 16],
        20_000,
    );
    admit(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &definition_packet,
        &definition(target, "Bits", &["One", "Two"], false, None),
        20_000,
    );
    for (marker, choices) in [73_u8, 74_u8].into_iter().zip([0b100_u16, 0b011_u16]) {
        let packet = poll_packet(
            &device,
            account,
            peer,
            LocalMessageDirection::Incoming,
            DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
            [marker; 16],
            30_000,
        );
        assert_eq!(
            admit(
                &store,
                &device,
                account,
                LocalMessageDirection::Incoming,
                &packet,
                &vote(target, choices),
                30_000,
            ),
            ChangeOutcome::Dropped
        );
    }
    assert!(
        store
            .message_archive()
            .poll_vote(account, peer, target, peer)
            .unwrap()
            .is_none()
    );
}

#[test]
fn poll_earliest_end_wins_and_closes_late_votes() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(6);
    let account = test_account(11);
    let peer = test_account(12);
    let delivery = [81; 16];
    let target = bound_id_with_salt(account, delivery);
    insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        delivery,
        "Closed",
    );
    let definition_packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        [82; 16],
        20_000,
    );
    admit(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &definition_packet,
        &definition(target, "Closed", &["One", "Two"], false, None),
        20_000,
    );
    let vote_packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
        [83; 16],
        900_000,
    );
    assert_eq!(
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &vote_packet,
            &vote(target, 0b01),
            900_000,
        ),
        ChangeOutcome::Applied
    );
    let end_packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_END_CONTENT_TYPE,
        [84; 16],
        1_000_000,
    );
    assert_eq!(
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &end_packet,
            &end(target),
            1_000_000,
        ),
        ChangeOutcome::Applied
    );
    let tally = store
        .message_archive()
        .poll_tally(account, peer, target)
        .unwrap()
        .unwrap();
    assert_eq!(tally.counts()[0], 1);
    assert_eq!(tally.ended_at_ms(), 1_000_000);

    let later = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_END_CONTENT_TYPE,
        [85; 16],
        1_500_000,
    );
    assert_eq!(
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &later,
            &end(target),
            1_500_000,
        ),
        ChangeOutcome::Applied
    );
    assert_eq!(
        store
            .message_archive()
            .poll_end(account, peer, target)
            .unwrap()
            .unwrap()
            .ended_at_ms(),
        1_000_000
    );

    let late_vote = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
        [86; 16],
        2_000_000,
    );
    assert_eq!(
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &late_vote,
            &vote(target, 0b10),
            2_000_000,
        ),
        ChangeOutcome::Applied
    );
    assert_eq!(
        store
            .message_archive()
            .poll_vote(account, peer, target, peer)
            .unwrap()
            .unwrap()
            .choices(),
        0b10,
        "the newest vote is kept by order alone"
    );
    let tally = store
        .message_archive()
        .poll_tally(account, peer, target)
        .unwrap()
        .unwrap();
    assert_eq!(
        tally.counts(),
        &[0; 10],
        "a vote cast after the end does not count"
    );
    assert_eq!(tally.voters(), 0);

    let earlier = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_END_CONTENT_TYPE,
        [87; 16],
        100_000,
    );
    assert_eq!(
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &earlier,
            &end(target),
            100_000,
        ),
        ChangeOutcome::Applied
    );
    let tally = store
        .message_archive()
        .poll_tally(account, peer, target)
        .unwrap()
        .unwrap();
    assert_eq!(tally.ended_at_ms(), 100_000);
    assert_eq!(tally.counts(), &[0; 10]);
    assert_eq!(tally.voters(), 0);
    assert!(
        store
            .message_archive()
            .poll_vote(account, peer, target, peer)
            .unwrap()
            .is_some(),
        "the late vote row stays as evidence"
    );
}

#[test]
fn poll_tally_moves_by_the_old_new_difference() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(7);
    let account = test_account(13);
    let peer = test_account(14);
    let delivery = [91; 16];
    let target = bound_id_with_salt(account, delivery);
    insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        delivery,
        "Diff",
    );
    let definition_packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        [92; 16],
        20_000,
    );
    admit(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &definition_packet,
        &definition(target, "Diff", &["A", "B", "C"], true, None),
        20_000,
    );
    for (sequence, choices) in [(1_u8, 0b011_u16), (2, 0b110), (3, 0)] {
        let packet = poll_packet(
            &device,
            account,
            peer,
            LocalMessageDirection::Incoming,
            DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
            [100 + sequence; 16],
            30_000 + u64::from(sequence),
        );
        admit(
            &store,
            &device,
            account,
            LocalMessageDirection::Incoming,
            &packet,
            &vote(target, choices),
            30_000 + u64::from(sequence),
        );
        assert_tally_matches_votes(&store, account, peer, target);
    }
    let tally = store
        .message_archive()
        .poll_tally(account, peer, target)
        .unwrap()
        .unwrap();
    assert_eq!(tally.counts(), &[0; 10]);
    assert_eq!(tally.voters(), 0);
}

#[test]
fn poll_target_removal_deletes_every_poll_row_and_subject() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(8);
    let account = test_account(15);
    let peer = test_account(16);
    let delivery = [111; 16];
    let target = bound_id_with_salt(account, delivery);
    insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        delivery,
        "Delete",
    );
    let definition_packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        [112; 16],
        20_000,
    );
    admit(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &definition_packet,
        &definition(target, "Delete", &["One", "Two"], false, None),
        20_000,
    );
    let vote_packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
        [113; 16],
        30_000,
    );
    admit(
        &store,
        &device,
        account,
        LocalMessageDirection::Incoming,
        &vote_packet,
        &vote(target, 0b01),
        30_000,
    );
    let end_packet = poll_packet(
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_END_CONTENT_TYPE,
        [114; 16],
        40_000,
    );
    admit(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &end_packet,
        &end(target),
        40_000,
    );

    let write = store.database().begin_write().unwrap();
    polls::remove_target_in_write(&write, account, peer, target).unwrap();
    write.commit().unwrap();

    assert!(
        store
            .message_archive()
            .poll_definition(account, peer, target)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .message_archive()
            .poll_votes(account, peer, target)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .message_archive()
            .poll_tally(account, peer, target)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .message_archive()
            .poll_end(account, peer, target)
            .unwrap()
            .is_none()
    );
    let history = store
        .message_archive()
        .history_page(account, 0, 64, usize::MAX)
        .unwrap();
    assert!(!history.entries.iter().any(|entry| matches!(
        entry,
        MessageArchiveHistoryEntry::Poll { .. }
            | MessageArchiveHistoryEntry::PollVote { .. }
            | MessageArchiveHistoryEntry::PollEnd { .. }
    )));
}

/// Admits one poll packet of `content_type` from `direction` with `body`.
#[allow(clippy::too_many_arguments)]
fn admit_poll(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    direction: LocalMessageDirection,
    content_type: &str,
    marker: u8,
    at_ms: u64,
    body: &[u8],
) -> ChangeOutcome {
    let packet = poll_packet(
        device,
        account,
        peer,
        direction,
        content_type,
        [marker; 16],
        at_ms,
    );
    admit(store, device, account, direction, &packet, body, at_ms)
}

/// The tally and the stored choices a DM poll ends with when the peer's
/// early vote, its change after the author's end and the end itself arrive
/// in `order` (0 = first vote, 1 = changed vote, 2 = end).
fn dm_tally_after(order: [usize; 3]) -> ([u32; 10], u32, u16) {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(21);
    let account = test_account(41);
    let peer = test_account(42);
    let delivery = [141; 16];
    let target = bound_id_with_salt(account, delivery);
    insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        delivery,
        "Order",
    );
    admit_poll(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Outgoing,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        142,
        20_000,
        &definition(target, "Order", &["One", "Two"], false, None),
    );
    for step in order {
        let outcome = match step {
            0 => admit_poll(
                &store,
                &device,
                account,
                peer,
                LocalMessageDirection::Incoming,
                DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
                143,
                900_000,
                &vote(target, 0b01),
            ),
            1 => admit_poll(
                &store,
                &device,
                account,
                peer,
                LocalMessageDirection::Incoming,
                DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
                144,
                2_000_000,
                &vote(target, 0b10),
            ),
            _ => admit_poll(
                &store,
                &device,
                account,
                peer,
                LocalMessageDirection::Outgoing,
                DIRECT_MESSAGE_POLL_END_CONTENT_TYPE,
                145,
                1_000_000,
                &end(target),
            ),
        };
        assert_eq!(outcome, ChangeOutcome::Applied, "step {step} of {order:?}");
    }
    let tally = store
        .message_archive()
        .poll_tally(account, peer, target)
        .unwrap()
        .unwrap();
    let held = store
        .message_archive()
        .poll_vote(account, peer, target, peer)
        .unwrap()
        .unwrap()
        .choices();
    (*tally.counts(), tally.voters(), held)
}

/// H2 (opus-branch-polls): a vote changed after the author's end gives the
/// same tally whichever arrives first: the newest vote is kept by order
/// alone and counts only if it was cast before the end.
#[test]
fn poll_change_after_the_end_gives_one_tally_in_any_arrival_order() {
    let end_first = dm_tally_after([0, 2, 1]);
    let change_first = dm_tally_after([0, 1, 2]);
    assert_eq!(end_first, change_first);
    assert_eq!(end_first, ([0; 10], 0, 0b10));
}

/// The poll `target` of `peer` after `options` were defined at 20_000 and this account voted
/// `choices` at 30_000, with `later` (a second definition of the same message, signed at
/// 15_000) admitted last; returns the second definition's outcome.
#[allow(clippy::too_many_arguments)]
fn redefine_after_a_vote(
    store: &Store,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    options: &[&str],
    choices: u16,
    later: &[&str],
) -> ChangeOutcome {
    admit_poll(
        store,
        device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        152,
        20_000,
        &definition(target, "Q", options, false, None),
    );
    assert_eq!(
        admit_poll(
            store,
            device,
            account,
            peer,
            LocalMessageDirection::Outgoing,
            DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
            153,
            30_000,
            &vote(target, choices),
        ),
        ChangeOutcome::Applied
    );
    admit_poll(
        store,
        device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        DIRECT_MESSAGE_POLL_CONTENT_TYPE,
        154,
        15_000,
        &definition(target, "Q", later, false, None),
    )
}

/// REL-7: a poll's author cannot swap its options under the other side's vote with a second,
/// earlier-signed definition of the same message: the first definition held stands.
#[test]
fn a_second_definition_never_swaps_the_options_under_a_vote() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(23);
    let account = test_account(45);
    let peer = test_account(46);
    let delivery = [161; 16];
    let target = bound_id_with_salt(peer, delivery);
    insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        delivery,
        "Q",
    );
    assert_eq!(
        redefine_after_a_vote(
            &store,
            &device,
            account,
            peer,
            target,
            &["Yes", "No"],
            0b10,
            &["No", "Yes"],
        ),
        ChangeOutcome::Dropped
    );
    let held = store
        .message_archive()
        .poll_definition(account, peer, target)
        .unwrap()
        .unwrap();
    let options: Vec<_> = held
        .options()
        .as_slice()
        .iter()
        .map(|option| option.as_str().to_owned())
        .collect();
    assert_eq!(
        options,
        ["Yes", "No"],
        "the vote keeps the options it was cast on"
    );
    assert_tally_matches_votes(&store, account, peer, target);
}

/// MEDIA-L4: a smaller second definition never leaves a held vote that no longer fits, so the
/// archive still passes its audit.
#[test]
fn a_smaller_second_definition_leaves_the_archive_passing_its_audit() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(24);
    let account = test_account(47);
    let peer = test_account(48);
    let delivery = [171; 16];
    let target = bound_id_with_salt(peer, delivery);
    insert_poll_message(
        &store,
        &device,
        account,
        peer,
        LocalMessageDirection::Incoming,
        delivery,
        "Q",
    );
    assert_eq!(
        redefine_after_a_vote(
            &store,
            &device,
            account,
            peer,
            target,
            &["One", "Two", "Three"],
            0b100,
            &["One", "Two"],
        ),
        ChangeOutcome::Dropped
    );
    crate::message_archive::audit(&store.database())
        .expect("a peer's smaller definition must not leave the archive failing its audit");
    assert_tally_matches_votes(&store, account, peer, target);
}
