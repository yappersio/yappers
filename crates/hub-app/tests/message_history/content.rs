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

/// A GIF DM opens with its validated reference, no text and no files; a
/// reply to it quotes the localized GIF marker, never the GIPHY title.
#[tokio::test]
async fn a_gif_dm_opens_with_its_reference_and_replies_quote_gif() {
    let fixture = Fixture::new().await;
    fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_GIF_CONTENT_TYPE,
            &gif_body(None),
            71,
            3_000,
        )
        .await;
    let messages = conversation(&fixture);
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].text, "");
    assert!(messages[0].attachments.is_empty());
    assert!(!messages[0].gif_invalid);
    let gif = messages[0].gif.as_ref().unwrap();
    assert_eq!(gif.id, "abc123");
    assert_eq!(gif.title, "A waving crab");
    assert_eq!(gif.width, 480);
    assert_eq!(gif.height, 270);

    let target = messages[0].delivery_id;
    let draft = fixture
        .app
        .message_history()
        .direct_message(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            "nice",
            Some(target),
        )
        .unwrap();
    fixture.send_outgoing_as(draft.content_type.as_str(), &draft.payload, 3_100, 141);
    let messages = conversation(&fixture);
    let reply = messages[0].reply_to.as_ref().unwrap();
    assert_eq!(reply.expression, Some(hub_app::ConversationExpression::Gif));
    assert_eq!(
        reply.state,
        ConversationReplyState::Available {
            author_account_id: fixture.peer_account_id(),
            excerpt: String::new(),
            mentions_reader: false,
        }
    );
}

/// The authoring path frames the dotted DM GIF content type and refuses an
/// invalid reference before anything is sent.
#[tokio::test]
async fn a_gif_dm_draft_carries_the_dotted_type_and_validates_its_reference() {
    let fixture = Fixture::new().await;
    let history = fixture.app.message_history();
    let draft = history
        .direct_message_gif(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            gif(None).gif,
            None,
        )
        .unwrap();
    assert_eq!(draft.content_type.as_str(), DIRECT_MESSAGE_GIF_CONTENT_TYPE);

    let mut invalid = gif(None).gif;
    invalid.width = 0;
    assert!(matches!(
        history.direct_message_gif(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            invalid,
            None,
        ),
        Err(hub_app::MessageHistoryError::InvalidGif)
    ));
}

/// Review H1: a GIF the local account sends is archived as its own outgoing
/// message, so the sender's timeline (and its other devices) hold it.
#[tokio::test]
async fn a_sent_gif_dm_is_archived_for_the_sender() {
    let fixture = Fixture::new().await;
    let draft = fixture
        .app
        .message_history()
        .direct_message_gif(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            gif(None).gif,
            None,
        )
        .unwrap();
    fixture.send_outgoing_as(draft.content_type.as_str(), &draft.payload, 3_000, 143);
    let messages = conversation(&fixture);
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].direction, LocalMessageDirection::Outgoing);
    assert_eq!(messages[0].gif.as_ref().unwrap().id, "abc123");
    assert!(!messages[0].gif_invalid);
}

/// A hostile GIF URL decodes but never renders: the row is "GIF
/// unavailable", and a reply to it still quotes the localized marker.
#[tokio::test]
async fn an_invalid_gif_dm_is_marked_instead_of_rendering() {
    let fixture = Fixture::new().await;
    let mut invalid = gif(None);
    invalid.gif.animated_url =
        postcard::from_bytes(&postcard::to_allocvec("https://evil.test/x.gif").unwrap()).unwrap();
    let body = encode_canonical_body(&invalid).unwrap();
    fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_GIF_CONTENT_TYPE,
            &body,
            72,
            3_000,
        )
        .await;
    let messages = conversation(&fixture);
    assert!(messages[0].gif.is_none());
    assert!(messages[0].gif_invalid);
    assert_eq!(messages[0].text, "");

    let draft = fixture
        .app
        .message_history()
        .direct_message(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            "what was that",
            Some(messages[0].delivery_id),
        )
        .unwrap();
    fixture.send_outgoing_as(draft.content_type.as_str(), &draft.payload, 3_100, 142);
    let messages = conversation(&fixture);
    assert_eq!(
        messages[0].reply_to.as_ref().unwrap().expression,
        Some(hub_app::ConversationExpression::Gif)
    );
}

#[tokio::test]
async fn replies_resolve_their_target_and_mention_only_the_answered_author() {
    let fixture = Fixture::new().await;
    let lunch = hub_store::dm_id_fixtures::bound_id(fixture.peer_account_id(), 61);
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
            expression: None,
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
            expression: None,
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
            expression: None,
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
    // A1: the framed DM carries a fresh salt; everything else is the plain text DM.
    let framed = hub_core::codec::decode_canonical_body::<DirectMessage>(&plain.payload).unwrap();
    assert_eq!(
        plain.payload,
        DirectMessage::encode_text("plain", None, framed.id_salt).unwrap()
    );
    let again = history
        .direct_message(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            "plain",
            None,
        )
        .unwrap();
    assert_ne!(again.payload, plain.payload, "every DM draws its own salt");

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
            &DirectMessage::encode_text(
                "away",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            71,
            2_800,
        )
        .await;
    assert!(matches!(
        history.direct_message(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            "wrong place",
            Some(hub_store::dm_id_fixtures::bound_id(
                other.root.account_id(),
                71
            )),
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
    let framed = hub_core::codec::decode_canonical_body::<DirectMessage>(&unheld.payload).unwrap();
    assert_eq!(framed.reply_to, Some(DeliveryId::from_bytes([0x44; 16])));
    assert_eq!(framed.text.as_str(), "kept");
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

/// Review H3: a GIF DM from a newer build that carries a critical (odd) ext
/// field is receipted and parked for a later format level, never an inbox error.
#[tokio::test]
async fn a_gif_dm_with_a_critical_unknown_field_is_parked() {
    let fixture = Fixture::new().await;
    // An empty ext region is left off the body; append one of three bytes:
    // field 1 (odd, critical), length 1, value 0.
    let mut body = gif_body(None);
    body.extend_from_slice(&[3, 1, 1, 0]);
    assert!(matches!(
        hub_core::codec::decode_canonical_body::<DirectMessageGif>(&body),
        Err(hub_core::codec::CanonicalWireError::Unknown(_))
    ));
    fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_GIF_CONTENT_TYPE,
            &body,
            77,
            3_300,
        )
        .await;
    let parked = fixture
        .app
        .store()
        .parked_unknown(
            ParkedUnknownCategory::DirectMessageContent,
            fixture.peer_account_id(),
        )
        .unwrap();
    assert_eq!(parked.len(), 1, "the GIF is kept for a newer build");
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
