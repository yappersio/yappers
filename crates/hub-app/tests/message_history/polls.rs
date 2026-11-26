//! DM poll contracts through the real application gates: the marker, the
//! definition, latest-state votes, the tally, the author's end and its fence.
use super::*;
use hub_core::direct_message::{
    DIRECT_MESSAGE_POLL_END_CONTENT_TYPE, DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
    DirectMessagePollVote, poll_fallback_text,
};

/// Sends the fallback message of a poll with `options`, keeping the
/// definition it owes in the message's own commit.
#[allow(clippy::too_many_arguments)]
fn poll_message(
    fixture: &Fixture,
    question: &str,
    options: &[&str],
    multiple: bool,
    ends_at_ms: Option<u64>,
    now_ms: u64,
    entropy: u8,
) -> DeliveryId {
    let draft = fixture
        .app
        .message_history()
        .poll_message_draft(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            question,
            options.iter().map(|option| (*option).to_owned()).collect(),
            multiple,
            true,
            ends_at_ms,
        )
        .unwrap();
    fixture
        .app
        .friend_packet_authoring()
        .enqueue_owing_poll(
            &fixture.local.device,
            proof_bytes(&fixture.local),
            fixture.peer_account_id(),
            draft.message.content_type.clone(),
            &draft.message.payload,
            now_ms,
            &draft.owed,
            &mut PatternEntropy(entropy),
        )
        .unwrap();
    conversation(fixture)
        .into_iter()
        .find(|message| message.text == poll_fallback_text(question))
        .expect("the fallback message is archived")
        .delivery_id
}

/// Sends the definition the own poll message `target` owes.
fn send_definition(fixture: &Fixture, target: DeliveryId, now_ms: u64, entropy: u8) {
    let draft = fixture
        .app
        .message_history()
        .poll_definition_draft(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
        )
        .unwrap();
    fixture.send_outgoing_as(draft.content_type.as_str(), &draft.payload, now_ms, entropy);
}

async fn receive_vote(
    fixture: &Fixture,
    target: DeliveryId,
    choices: u16,
    marker: u8,
    now_ms: u64,
) -> hub_core::ids::PacketId {
    let body = DirectMessagePollVote {
        version: WireVersion::new(),
        target,
        choices,
        ext: Default::default(),
    };
    fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_POLL_VOTE_CONTENT_TYPE,
            &encode_canonical_body(&body).unwrap(),
            marker,
            now_ms,
        )
        .await
}

fn poll_of(fixture: &Fixture) -> Option<hub_app::ConversationPoll> {
    conversation(fixture)
        .into_iter()
        .find_map(|message| message.poll)
}

#[tokio::test]
async fn the_fallback_shows_until_the_definition_arrives_and_a_vote_waits_for_it() {
    let fixture = Fixture::new().await;
    let target = poll_message(
        &fixture,
        "Lunch?",
        &["Pizza", "Sushi"],
        false,
        None,
        2000,
        91,
    );
    let marked = conversation(&fixture)
        .into_iter()
        .find(|message| message.delivery_id == target)
        .unwrap();
    assert_eq!(marked.text, poll_fallback_text("Lunch?"));
    assert!(marked.poll.is_none());

    // The peer votes before its definition was admitted: it waits, and the
    // marked message keeps showing only its fallback text.
    receive_vote(&fixture, target, 0b1, 70, 2500).await;
    assert!(poll_of(&fixture).is_none());

    send_definition(&fixture, target, 3000, 5);
    let poll = poll_of(&fixture).expect("the late definition opens the poll card");
    assert_eq!(poll.question, "Lunch?");
    assert_eq!(poll.options, vec!["Pizza", "Sushi"]);
    assert!(!poll.multiple);
    assert_eq!(poll.counts, vec![1, 0]);
    assert_eq!(poll.total_votes, 1);
    assert_eq!(poll.my_choices, 0);
    assert!(poll.can_vote);
    assert!(poll.can_end);
}

#[tokio::test]
async fn a_vote_changes_and_withdraws_and_the_author_end_fences_later_votes() {
    let fixture = Fixture::new().await;
    let target = poll_message(
        &fixture,
        "Where?",
        &["Beach", "Mountains", "City"],
        true,
        None,
        2000,
        91,
    );
    send_definition(&fixture, target, 3000, 5);
    receive_vote(&fixture, target, 0b001, 70, 4000).await;
    assert_eq!(poll_of(&fixture).unwrap().counts, vec![1, 0, 0]);

    // A later signed vote replaces the whole choice set, never adds to it.
    receive_vote(&fixture, target, 0b011, 71, 4500).await;
    let poll = poll_of(&fixture).unwrap();
    assert_eq!(poll.counts, vec![1, 1, 0]);
    assert_eq!(poll.total_votes, 1);

    // An empty set is a withdrawal and stays as the latest state.
    receive_vote(&fixture, target, 0, 72, 5000).await;
    let poll = poll_of(&fixture).unwrap();
    assert_eq!(poll.counts, vec![0, 0, 0]);
    assert_eq!(poll.total_votes, 0);

    receive_vote(&fixture, target, 0b100, 73, 5100).await;
    assert_eq!(poll_of(&fixture).unwrap().counts, vec![0, 0, 1]);

    let end = fixture
        .app
        .message_history()
        .poll_end_draft(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
        )
        .unwrap();
    assert_eq!(
        end.content_type.as_str(),
        DIRECT_MESSAGE_POLL_END_CONTENT_TYPE
    );
    fixture.send_outgoing_as(end.content_type.as_str(), &end.payload, 6000, 6);
    let poll = poll_of(&fixture).unwrap();
    assert_eq!(poll.ended_at_ms, Some(6000));
    assert!(!poll.can_vote);
    assert!(!poll.can_end);
    assert_eq!(poll.counts, vec![0, 0, 1]);

    // A vote signed past the effective end plus the accepted skew is kept as
    // the newest state by order alone and counts nothing, so the tally is
    // the same whichever of the end and the change arrived first
    // (opus-branch-polls H2).
    receive_vote(&fixture, target, 0b010, 74, 6000 + 300_001).await;
    let poll = poll_of(&fixture).unwrap();
    assert_eq!(poll.counts, vec![0, 0, 0]);
    assert_eq!(poll.total_votes, 0);

    let refused = fixture
        .app
        .message_history()
        .poll_vote_draft(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
            0b010,
        )
        .unwrap_err();
    assert!(matches!(refused, MessageHistoryError::PollClosed));

    let ended_again = fixture
        .app
        .message_history()
        .poll_end_draft(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
        )
        .unwrap_err();
    assert!(matches!(ended_again, MessageHistoryError::PollAlreadyEnded));
}

#[tokio::test]
async fn only_the_author_defines_and_ends_and_choices_stay_inside_the_poll() {
    let fixture = Fixture::new().await;
    let target = poll_message(&fixture, "Pick", &["A", "B"], false, None, 2000, 91);

    let peer_fallback = DirectMessage {
        version: WireVersion::new(),
        id_salt: hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        reply_to: None,
        text: DirectMessageText::new(poll_fallback_text("Peer")).unwrap(),
        ext: hub_core::direct_message::DirectMessageExt {
            poll: Some(hub_core::direct_message::PollMarker {
                version: WireVersion::new(),
            }),
            ..Default::default()
        },
    };
    fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_CONTENT_TYPE,
            &encode_canonical_body(&peer_fallback).unwrap(),
            200,
            2100,
        )
        .await;
    let peer_target = conversation(&fixture)
        .into_iter()
        .find(|message| message.text == poll_fallback_text("Peer"))
        .unwrap()
        .delivery_id;
    let refused = fixture
        .app
        .message_history()
        .poll_definition_draft(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            peer_target,
        )
        .unwrap_err();
    assert!(matches!(
        refused,
        MessageHistoryError::PollTargetUnavailable
    ));

    send_definition(&fixture, target, 3000, 5);
    let refused = fixture
        .app
        .message_history()
        .poll_vote_draft(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
            0b100,
        )
        .unwrap_err();
    assert!(matches!(refused, MessageHistoryError::PollInvalidChoices));
    let refused = fixture
        .app
        .message_history()
        .poll_vote_draft(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
            0b011,
        )
        .unwrap_err();
    assert!(matches!(refused, MessageHistoryError::PollInvalidChoices));

    let edit = fixture
        .app
        .message_history()
        .edit_draft(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
            "changed",
        )
        .unwrap_err();
    assert!(matches!(edit, MessageHistoryError::PollMessageNotEditable));

    let defined_again = fixture
        .app
        .message_history()
        .poll_definition_draft(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
        )
        .unwrap_err();
    assert!(matches!(
        defined_again,
        MessageHistoryError::PollAlreadyDefined
    ));
}

#[tokio::test]
async fn a_vote_is_archived_and_encoded_as_a_poll_history_entry() {
    let fixture = Fixture::new().await;
    let target = poll_message(&fixture, "History", &["Yes", "No"], false, None, 2000, 91);
    send_definition(&fixture, target, 3000, 5);
    receive_vote(&fixture, target, 0b1, 70, 4000).await;
    let end = fixture
        .app
        .message_history()
        .poll_end_draft(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
        )
        .unwrap();
    fixture.send_outgoing_as(end.content_type.as_str(), &end.payload, 5000, 6);

    let page = fixture
        .app
        .store()
        .message_archive()
        .history_page(
            fixture.local_account_id(),
            0,
            hub_core::limits::DM_HISTORY_PAGE_ENTRIES,
            1_000_000,
        )
        .unwrap();
    assert!(!page.entries.is_empty());
    assert!(
        page.entries
            .iter()
            .any(|entry| matches!(entry, hub_store::MessageArchiveHistoryEntry::Poll { .. }))
    );
    assert!(page.entries.iter().any(|entry| matches!(
        entry,
        hub_store::MessageArchiveHistoryEntry::PollVote { .. }
    )));
    assert!(
        page.entries
            .iter()
            .any(|entry| matches!(entry, hub_store::MessageArchiveHistoryEntry::PollEnd { .. }))
    );
}

/// M1 (opus-branch-polls): the fallback message keeps the definition it owes
/// in its own commit, so a quit or a failed send between the two packets is
/// finished from the owed row; a held definition settles it.
#[tokio::test]
async fn a_poll_message_keeps_its_owed_definition_until_one_is_held() {
    let fixture = Fixture::new().await;
    let target = poll_message(&fixture, "Owed?", &["A", "B"], false, None, 2000, 91);
    let owed = || {
        fixture
            .app
            .message_history()
            .owed_poll_targets(&fixture.local.device, fixture.local_account_id())
            .unwrap()
    };
    assert_eq!(owed(), vec![(fixture.peer_account_id(), target)]);
    assert!(poll_of(&fixture).is_none());

    send_definition(&fixture, target, 3000, 5);
    assert!(
        owed().is_empty(),
        "the held definition settles what was owed"
    );
    let poll = poll_of(&fixture).expect("the definition from the owed row opens the card");
    assert_eq!(poll.question, "Owed?");
    let again = fixture
        .app
        .message_history()
        .poll_definition_draft(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
        )
        .unwrap_err();
    assert!(matches!(again, MessageHistoryError::PollAlreadyDefined));
}
