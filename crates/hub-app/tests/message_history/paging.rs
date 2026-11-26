//! Message history paging contracts through current real application gates.
use super::*;

#[tokio::test]
async fn page_decrypts_outgoing_and_incoming_in_newest_first_pages() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing("old outgoing", 2_800, 100);
    fixture.receive_incoming("middle incoming", 41, 2_900).await;
    fixture.send_outgoing("new outgoing", 3_000, 110);

    let first = fixture
        .app
        .message_history()
        .page(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            None,
            2,
        )
        .unwrap();
    assert_eq!(
        first
            .messages
            .iter()
            .map(|message| message.text.as_str())
            .collect::<Vec<_>>(),
        ["new outgoing", "middle incoming"]
    );
    assert_eq!(first.messages[0].direction, LocalMessageDirection::Outgoing);
    assert_eq!(first.messages[1].direction, LocalMessageDirection::Incoming);
    assert!(first.next_before.is_some());

    let second = fixture
        .app
        .message_history()
        .page(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            first.next_before.as_deref(),
            2,
        )
        .unwrap();
    assert_eq!(second.messages.len(), 1);
    assert_eq!(second.messages[0].text, "old outgoing");
    assert_eq!(
        second.messages[0].direction,
        LocalMessageDirection::Outgoing
    );
    assert_eq!(second.next_before, None);
}

/// Code review app-sync-dm #4: a DM this device cannot open shows as unreadable in its page;
/// the readable ones around it still open.
#[tokio::test]
async fn an_unreadable_dm_is_a_placeholder_and_the_page_still_opens() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing("before", 2_800, 100);
    let other_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(77)).unwrap();
    fixture
        .app
        .store()
        .message_archive()
        .admit_copied(
            &other_device,
            fixture.local_account_id(),
            hub_store::CopiedArchiveMessage {
                sibling_device_id: other_device.device_id(),
                sibling_device_generation: 1,
                peer_account_id: fixture.peer_account_id(),
                direction: LocalMessageDirection::Outgoing,
                delivery_id: hub_store::dm_id_fixtures::bound_id(fixture.local_account_id(), 77),
                packet_id: hub_core::ids::PacketId::from_bytes([77; 32]),
                created_at_ms: 2_900,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_core::direct_message::DirectMessage::encode_text(
                    "sealed for another device",
                    None,
                    hub_store::dm_id_fixtures::fixture_salt(77),
                )
                .unwrap(),
            },
            2_900,
            &mut PatternEntropy(78),
        )
        .unwrap();
    fixture.send_outgoing("after", 3_000, 110);
    let messages = conversation(&fixture);
    assert_eq!(
        messages
            .iter()
            .map(|message| (message.text.as_str(), message.unreadable))
            .collect::<Vec<_>>(),
        [("after", false), ("", true), ("before", false)]
    );
}

#[tokio::test]
async fn page_around_holds_the_named_message_with_newer_ones_above_it() {
    let fixture = Fixture::new().await;
    for marker in 81..=85_u8 {
        let text = format!("m{marker}");
        fixture
            .receive_incoming(&text, marker, 2_000 + u64::from(marker))
            .await;
    }
    let history = fixture.app.message_history();
    let texts = |messages: &[ConversationMessage]| {
        messages
            .iter()
            .map(|message| message.text.clone())
            .collect::<Vec<_>>()
    };

    let around = history
        .page_around(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            hub_store::dm_id_fixtures::bound_id(fixture.peer_account_id(), 82),
            2,
        )
        .unwrap()
        .unwrap();
    assert_eq!(texts(&around.page.messages), ["m83", "m82"]);
    assert!(around.has_newer);

    let newest = history
        .page_around(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            hub_store::dm_id_fixtures::bound_id(fixture.peer_account_id(), 85),
            4,
        )
        .unwrap()
        .unwrap();
    assert_eq!(texts(&newest.page.messages), ["m85", "m84", "m83", "m82"]);
    assert!(!newest.has_newer);

    assert!(
        history
            .page_around(
                &fixture.local.device,
                fixture.local_account_id(),
                fixture.peer_account_id(),
                hub_store::dm_id_fixtures::bound_id(fixture.peer_account_id(), 0x66),
                4,
            )
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn page_rejects_a_different_local_device() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing("device-bound message", 2_800, 120);
    let wrong_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(121)).unwrap();

    let result = fixture.app.message_history().page(
        &wrong_device,
        fixture.local_account_id(),
        fixture.peer_account_id(),
        None,
        10,
    );
    assert!(matches!(
        result,
        Err(MessageHistoryError::Store(
            MessageArchiveStoreError::WrongDevice
        ))
    ));
}

#[tokio::test]
async fn read_cursor_accepts_only_incoming_and_never_moves_back() {
    let fixture = Fixture::new().await;
    fixture.receive_incoming("first incoming", 51, 2_800).await;
    fixture.send_outgoing("outgoing", 2_900, 130);
    fixture.receive_incoming("second incoming", 52, 3_000).await;
    let page = fixture
        .app
        .message_history()
        .page(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            None,
            10,
        )
        .unwrap();
    let first_incoming = page
        .messages
        .iter()
        .find(|message| message.text == "first incoming")
        .unwrap()
        .archive_seq;
    let outgoing = page
        .messages
        .iter()
        .find(|message| message.text == "outgoing")
        .unwrap()
        .archive_seq;
    let second_incoming = page.messages[0].archive_seq;

    assert!(matches!(
        fixture.app.message_history().mark_read_through(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            outgoing,
        ),
        Err(MessageHistoryError::Store(
            MessageArchiveStoreError::InvalidCursor
        ))
    ));
    assert_eq!(
        fixture
            .app
            .message_history()
            .mark_read_through(
                fixture.local_account_id(),
                fixture.peer_account_id(),
                second_incoming,
            )
            .unwrap(),
        second_incoming
    );
    assert_eq!(
        fixture
            .app
            .message_history()
            .mark_read_through(
                fixture.local_account_id(),
                fixture.peer_account_id(),
                first_incoming,
            )
            .unwrap(),
        second_incoming
    );
}

#[tokio::test]
async fn clear_removes_conversation_rows_and_usage() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing("outgoing", 2_800, 140);
    fixture.receive_incoming("incoming", 61, 2_900).await;

    let usage = fixture
        .app
        .message_history()
        .usage(fixture.local_account_id(), fixture.peer_account_id())
        .unwrap();
    assert_eq!(usage.conversation_messages, 2);
    assert!(usage.conversation_encoded_bytes > 0);
    assert_eq!(
        fixture
            .app
            .message_history()
            .clear_conversation(fixture.local_account_id(), fixture.peer_account_id())
            .unwrap(),
        2
    );
    let cleared = fixture
        .app
        .message_history()
        .usage(fixture.local_account_id(), fixture.peer_account_id())
        .unwrap();
    assert_eq!(cleared.conversation_messages, 0);
    assert_eq!(cleared.conversation_encoded_bytes, 0);
    assert_eq!(cleared.total_messages, 0);
    assert_eq!(cleared.total_encoded_bytes, 0);
}
