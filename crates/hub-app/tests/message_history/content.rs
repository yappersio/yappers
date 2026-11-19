//! Message history content contracts through current real application gates.
use super::*;

#[tokio::test]
async fn delete_draft_cancels_own_pending_dm_only() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing("pending outgoing", 2_800, 100);
    fixture
        .receive_incoming("received incoming", 41, 2_900)
        .await;
    let local = fixture.local_account_id();
    let peer = fixture.peer_account_id();
    let pending = fixture
        .app
        .store()
        .outbox()
        .pending_due_for_route(u64::MAX, local, peer, 100)
        .unwrap();
    let outgoing = pending
        .iter()
        .find(|delivery| delivery.envelope.content_type.as_str() == DIRECT_MESSAGE_CONTENT_TYPE)
        .unwrap()
        .envelope
        .delivery_id;
    let history = fixture.app.message_history();
    assert!(matches!(
        history
            .delete_draft(local, AccountId::from_bytes([0xfd; 32]), outgoing)
            .await,
        Err(hub_app::MessageHistoryError::ChangeTargetUnavailable)
    ));
    assert!(matches!(
        history
            .delete_draft(local, peer, DeliveryId::from_bytes([41; 16]))
            .await,
        Err(hub_app::MessageHistoryError::ChangeTargetUnavailable)
    ));
    assert_eq!(
        fixture
            .app
            .store()
            .outbox()
            .status(outgoing)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Pending
    );
    let draft = history.delete_draft(local, peer, outgoing).await.unwrap();
    assert_eq!(
        draft.content_type.as_str(),
        hub_core::direct_message::DIRECT_MESSAGE_DELETE_CONTENT_TYPE
    );
    assert_eq!(
        fixture
            .app
            .store()
            .outbox()
            .status(outgoing)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Cancelled
    );
}

#[tokio::test]
async fn replies_resolve_their_target_and_mention_only_the_answered_author() {
    let fixture = Fixture::new().await;
    let lunch = DeliveryId::from_bytes([61; 16]);
    fixture.receive_incoming("lunch?\nat noon", 61, 2_800).await;
    let draft = fixture
        .app
        .message_history()
        .direct_message(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            "on my way",
            Some(lunch),
        )
        .unwrap();
    assert_eq!(draft.content_type.as_str(), DIRECT_MESSAGE_CONTENT_TYPE);
    fixture.send_outgoing_as(draft.content_type.as_str(), &draft.payload, 2_900, 140);

    let messages = conversation(&fixture);
    assert_eq!(messages[0].text, "on my way");
    assert_eq!(
        messages[0].reply_to,
        Some(ConversationReply {
            delivery_id: lunch,
            state: ConversationReplyState::Available {
                author_account_id: fixture.peer_account_id(),
                excerpt: "lunch?".to_owned(),
                mentions_reader: false,
            },
        })
    );
    assert_eq!(messages[1].reply_to, None);
    let on_my_way = messages[0].delivery_id;

    fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_CONTENT_TYPE,
            &reply_body(on_my_way, "see you"),
            62,
            3_000,
        )
        .await;
    fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_CONTENT_TYPE,
            &reply_body(DeliveryId::from_bytes([0x77; 16]), "about that"),
            63,
            3_100,
        )
        .await;

    let messages = conversation(&fixture);
    assert_eq!(
        messages[0].reply_to,
        Some(ConversationReply {
            delivery_id: DeliveryId::from_bytes([0x77; 16]),
            state: ConversationReplyState::Missing,
        })
    );
    assert_eq!(messages[1].text, "see you");
    assert_eq!(
        messages[1].reply_to,
        Some(ConversationReply {
            delivery_id: on_my_way,
            state: ConversationReplyState::Available {
                author_account_id: fixture.local_account_id(),
                excerpt: "on my way".to_owned(),
                mentions_reader: true,
            },
        })
    );
}

#[tokio::test]
async fn direct_message_frames_plain_text_without_a_reply_and_refuses_another_conversation() {
    let fixture = Fixture::new().await;
    let history = fixture.app.message_history();
    let plain = history
        .direct_message(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            "plain",
            None,
        )
        .unwrap();
    assert_eq!(plain.content_type.as_str(), DIRECT_MESSAGE_CONTENT_TYPE);
    assert_eq!(
        plain.payload,
        DirectMessage::encode_text("plain", None).unwrap()
    );

    let other = content_friend::establish_accepted_peer_account_with(
        &fixture.app,
        &fixture.local,
        THIRD_MNEMONIC,
        120,
        51,
    )
    .await;
    fixture
        .receive_from(
            &other,
            DIRECT_MESSAGE_CONTENT_TYPE,
            &DirectMessage::encode_text("away", None).unwrap(),
            71,
            2_800,
        )
        .await;
    assert!(matches!(
        history.direct_message(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            "wrong place",
            Some(DeliveryId::from_bytes([71; 16])),
        ),
        Err(MessageHistoryError::ReplyTargetOutsideConversation)
    ));
    let unheld = history
        .direct_message(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            "kept",
            Some(DeliveryId::from_bytes([0x44; 16])),
        )
        .unwrap();
    assert_eq!(
        unheld.payload,
        reply_body(DeliveryId::from_bytes([0x44; 16]), "kept")
    );
}

/// P-FORWARD-COMPAT D9: a DM of a content type this build does not know is
/// receipted, never refused, and parked; one of a visible kind shows a
/// placeholder row, another type stays silent, and neither reaches the
/// archive.
#[tokio::test]
async fn an_unknown_dm_type_is_receipted_parked_and_shown_only_when_visible() {
    let fixture = Fixture::new().await;
    let visible = "application/vnd.hub.direct-message.poll.v1";
    fixture
        .receive_from(&fixture.peer, visible, b"a newer kind", 73, 2_900)
        .await;
    fixture
        .receive_from(
            &fixture.peer,
            "application/vnd.hub.sticker.v1",
            b"silent",
            74,
            3_000,
        )
        .await;

    let placeholders = fixture
        .app
        .message_history()
        .placeholders(fixture.local_account_id(), fixture.peer_account_id())
        .unwrap();
    assert_eq!(placeholders.len(), 1, "only the visible kind shows");
    assert_eq!(placeholders[0].content_type, visible);
    assert_eq!(
        placeholders[0].delivery_id,
        DeliveryId::from_bytes([73; 16])
    );
    assert_eq!(placeholders[0].created_at_ms, 2_900);
    let parked = fixture
        .app
        .store()
        .parked_unknown(
            ParkedUnknownCategory::DirectMessageContent,
            fixture.peer_account_id(),
        )
        .unwrap();
    assert_eq!(parked.len(), 2, "both are kept for a newer build");
    assert!(
        parked
            .iter()
            .all(|row| row.format_level == hub_core::FORMAT_LEVEL)
    );
    for row in &parked {
        let packet_id = hub_core::ids::PacketId::from_bytes(row.key.item);
        assert!(
            fixture
                .app
                .store()
                .inbox()
                .lookup_receipt(packet_id)
                .unwrap()
                .is_some(),
            "the sender's delivery completes"
        );
    }
    assert!(conversation(&fixture).is_empty(), "nothing is archived");
}

/// An even payload class this build does not know, under a known packet kind, is still
/// receipted and parked: a future class never drops the packet before its receipt.
#[tokio::test]
async fn an_unknown_payload_class_under_a_known_kind_is_receipted_and_parked() {
    let fixture = Fixture::new().await;
    let visible = "application/vnd.hub.direct-message.poll.v1";
    let body = fixture
        .try_receive_from_role(
            &fixture.peer,
            PacketRole {
                kind: PacketKind::GENERIC,
                payload_class: PayloadClass::from_code(4).expect("a future payload class"),
            },
            visible,
            b"a newer payload class",
            76,
            3_200,
        )
        .await
        .expect("an unknown payload class under a known kind is parked");
    assert!(
        fixture
            .app
            .store()
            .inbox()
            .lookup_receipt(body.packet.packet_id)
            .unwrap()
            .is_some(),
        "the sender's delivery completes"
    );

    let parked = fixture
        .app
        .store()
        .parked_unknown(
            ParkedUnknownCategory::DirectMessageContent,
            fixture.peer_account_id(),
        )
        .unwrap();
    assert_eq!(parked.len(), 1, "the packet is kept for a newer build");
    assert_eq!(parked[0].format_level, hub_core::FORMAT_LEVEL);
    let placeholders = fixture
        .app
        .message_history()
        .placeholders(fixture.local_account_id(), fixture.peer_account_id())
        .unwrap();
    assert_eq!(
        placeholders.len(),
        1,
        "the visible kind shows an update row"
    );
    assert_eq!(placeholders[0].content_type, visible);
    assert!(conversation(&fixture).is_empty(), "nothing is archived");
}

/// FC-16 / test 9: a packet-level kind this build does not know is receipted and parked, so the
/// sender's outbox resolves, and a visible DM type shows the update row.
#[tokio::test]
async fn an_unknown_packet_kind_is_receipted_parked_and_shown_as_newer() {
    let fixture = Fixture::new().await;
    let visible = "application/vnd.hub.direct-message.poll.v1";
    let body = fixture
        .try_receive_from_kind(
            &fixture.peer,
            PacketKind::from_code(9).expect("a future packet kind"),
            visible,
            b"a newer packet semantic",
            75,
            3_100,
        )
        .await
        .expect("an unknown packet kind is accepted as opaque content");
    assert!(
        fixture
            .app
            .store()
            .inbox()
            .lookup_receipt(body.packet.packet_id)
            .unwrap()
            .is_some(),
        "the sender's delivery completes"
    );

    let parked = fixture
        .app
        .store()
        .parked_unknown(
            ParkedUnknownCategory::DirectMessageContent,
            fixture.peer_account_id(),
        )
        .unwrap();
    assert_eq!(parked.len(), 1, "the packet is kept for a newer build");
    assert_eq!(parked[0].format_level, hub_core::FORMAT_LEVEL);
    let placeholders = fixture
        .app
        .message_history()
        .placeholders(fixture.local_account_id(), fixture.peer_account_id())
        .unwrap();
    assert_eq!(
        placeholders.len(),
        1,
        "the visible kind shows an update row"
    );
    assert_eq!(placeholders[0].content_type, visible);
    assert!(conversation(&fixture).is_empty(), "nothing is archived");
}
