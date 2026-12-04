//! Message history reactions contracts through current real application gates.
use super::*;

#[tokio::test]
async fn reactions_send_for_both_target_directions_receive_peer_receipts_and_open_two_actors() {
    use hub_core::{
        channel_reaction::ChannelReactionEmoji,
        direct_message::{DIRECT_MESSAGE_REACTION_CONTENT_TYPE, DirectMessageReaction},
    };
    let fixture = Fixture::new().await;
    fixture.send_outgoing("outgoing", 2000, 91);
    fixture.receive_incoming("incoming", 80, 2100).await;
    let targets = conversation(&fixture)
        .iter()
        .map(|message| message.delivery_id)
        .collect::<Vec<_>>();
    assert_eq!(targets.len(), 2);
    for (i, target) in targets.iter().copied().enumerate() {
        let draft = fixture
            .app
            .message_history()
            .reaction_draft(
                &fixture.local.device,
                fixture.local_account_id(),
                fixture.peer_account_id(),
                target,
                "👍",
                true,
            )
            .unwrap();
        assert_eq!(
            draft.content_type.as_str(),
            DIRECT_MESSAGE_REACTION_CONTENT_TYPE
        );
        fixture.send_outgoing_as(
            draft.content_type.as_str(),
            &draft.payload,
            3000 + i as u64,
            101 + i as u8,
        );
        let body = DirectMessageReaction {
            version: WireVersion::new(),
            target,
            emojis: vec![ChannelReactionEmoji::new("👍".to_owned()).unwrap()]
                .try_into()
                .unwrap(),
            revision: 1,
            ext: Default::default(),
        };
        let packet_id = fixture
            .receive_from(
                &fixture.peer,
                DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
                &encode_canonical_body(&body).unwrap(),
                110 + i as u8,
                4000 + i as u64,
            )
            .await;
        assert!(
            fixture
                .app
                .store()
                .inbox()
                .lookup_receipt(packet_id)
                .unwrap()
                .is_some(),
            "a supported reaction persists its real peer receipt"
        );
    }
    let messages = conversation(&fixture);
    for message in &messages {
        assert_eq!(message.reactions.len(), 1);
        assert_eq!(message.reactions[0].emoji, "👍");
        let expected = BTreeSet::from([fixture.local_account_id(), fixture.peer_account_id()]);
        assert_eq!(
            message.reactions[0]
                .reactors
                .iter()
                .copied()
                .collect::<BTreeSet<_>>(),
            expected
        );
    }
    assert!(
        fixture
            .app
            .store()
            .parked_unknown(
                ParkedUnknownCategory::DirectMessageContent,
                fixture.peer_account_id()
            )
            .unwrap()
            .is_empty(),
        "supported reactions are not parked placeholders"
    );
    let target = targets[0];
    let remove = fixture
        .app
        .message_history()
        .reaction_draft(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
            "👍",
            false,
        )
        .unwrap();
    fixture.send_outgoing_as(remove.content_type.as_str(), &remove.payload, 5000, 121);
    let opened = conversation(&fixture);
    assert_eq!(
        opened
            .iter()
            .find(|message| message.delivery_id == target)
            .unwrap()
            .reactions[0]
            .reactors,
        vec![fixture.peer_account_id()]
    );
    // A later user action wins even when the local clock moved backwards: the set's revision,
    // not its time, orders it (the draft's add was revision 1, its withdrawal revision 2).
    let after_clock_change = DirectMessageReaction {
        version: WireVersion::new(),
        target,
        emojis: vec![ChannelReactionEmoji::new("👍".to_owned()).unwrap()]
            .try_into()
            .unwrap(),
        revision: 3,
        ext: Default::default(),
    };
    fixture.send_outgoing_as(
        DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
        &encode_canonical_body(&after_clock_change).unwrap(),
        2500,
        122,
    );
    let retained = conversation(&fixture);
    let reactors: BTreeSet<_> = retained
        .iter()
        .find(|message| message.delivery_id == target)
        .unwrap()
        .reactions[0]
        .reactors
        .iter()
        .copied()
        .collect();
    assert_eq!(
        reactors,
        BTreeSet::from([fixture.local_account_id(), fixture.peer_account_id()])
    );
    let own = fixture
        .app
        .store()
        .message_archive()
        .reactions(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
        )
        .unwrap()
        .into_iter()
        .find(|reaction| reaction.reactor() == fixture.local_account_id())
        .unwrap();
    let held = own.open(&fixture.local.device).unwrap();
    assert_eq!(held.revision, 3);
    assert_eq!(
        held.emojis.as_slice(),
        [ChannelReactionEmoji::new("👍".to_owned()).unwrap()]
    );
    assert!(matches!(
        fixture.app.message_history().reaction_draft(
            &fixture.local.device,
            fixture.local_account_id(),
            AccountId::from_bytes([99; 32]),
            target,
            "👍",
            true
        ),
        Err(MessageHistoryError::ReactionTargetUnavailable)
    ));
}
#[tokio::test]
async fn reaction_set_cap_is_atomic_even_when_raw_authoring_bypasses_draft() {
    use hub_core::{channel_reaction::ChannelReactionEmoji, direct_message::DirectMessageReaction};
    let fixture = Fixture::new().await;
    fixture.receive_incoming("target", 80, 2000).await;
    let target = hub_store::dm_id_fixtures::bound_id(fixture.peer_account_id(), 80);
    let emoji = [
        "😀", "😃", "😄", "😁", "😆", "😅", "😂", "🙂", "🙃", "😉", "😊", "😇", "🥰", "😍", "🤩",
        "😘", "😗", "😚", "😙", "🥲", "😋",
    ];
    for (i, emoji) in emoji[..20].iter().enumerate() {
        let draft = fixture
            .app
            .message_history()
            .reaction_draft(
                &fixture.local.device,
                fixture.local_account_id(),
                fixture.peer_account_id(),
                target,
                emoji,
                true,
            )
            .unwrap();
        fixture.send_outgoing_as(
            draft.content_type.as_str(),
            &draft.payload,
            3000 + i as u64,
            101 + i as u8,
        );
    }
    let before = pending_identity_set(&fixture.app);
    assert!(matches!(
        fixture.app.message_history().reaction_draft(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
            emoji[20],
            true
        ),
        Err(MessageHistoryError::ReactionAtCapacity)
    ));
    // The set is the bound, so a raw body cannot carry a 21st emoji, and a malformed set (out
    // of byte order) does not even encode: no raw authoring can carry it.
    let body = DirectMessageReaction {
        version: WireVersion::new(),
        target,
        emojis: vec![
            ChannelReactionEmoji::new(emoji[1].to_owned()).unwrap(),
            ChannelReactionEmoji::new(emoji[0].to_owned()).unwrap(),
        ]
        .try_into()
        .unwrap(),
        revision: 21,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&body).is_err());
    assert_eq!(
        pending_identity_set(&fixture.app),
        before,
        "refusal commits no outbox allocation or packet"
    );
    assert_eq!(conversation(&fixture)[0].reactions.len(), 20);
}
