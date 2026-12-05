//! Message history replay contracts through current real application gates.
use super::*;

#[tokio::test]
async fn reaction_wrong_payload_class_is_refused_before_receipt_or_archive_mutation() {
    use hub_core::{
        channel_reaction::ChannelReactionEmoji,
        direct_message::{DIRECT_MESSAGE_REACTION_CONTENT_TYPE, DirectMessageReaction},
    };
    let fixture = Fixture::new().await;
    fixture.receive_incoming("target", 80, 2000).await;
    let body = DirectMessageReaction {
        version: WireVersion::new(),
        target: hub_store::dm_id_fixtures::bound_id(fixture.peer_account_id(), 80),
        emojis: vec![ChannelReactionEmoji::new("👍".to_owned()).unwrap()]
            .try_into()
            .unwrap(),
        revision: 1,
        ext: Default::default(),
    };
    let packet = encrypt_packet(
        &fixture.peer.device,
        &fixture.peer.manifest,
        &fixture.local.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([120; 16]),
            delivery_revision: 0,
            packet_seq: 120,
            created_at_ms: 3000,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(DIRECT_MESSAGE_REACTION_CONTENT_TYPE.to_owned())
                .unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::CONTENT_REF,
        },
        &encode_canonical_body(&body).unwrap(),
        &mut PatternEntropy(160),
    )
    .unwrap();
    let packet_id = packet.packet_id;
    let (authority, plan) = content_friend::packet_authority(&fixture.peer, &packet);
    let evidence = content_friend::finalize_authority(&authority, &plan);
    let wire = FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority,
        packet,
    };
    let live = support::live_authenticated_peer(fixture.peer.endpoint_secret.clone()).await;
    let before = conversation(&fixture);
    assert!(matches!(
        FriendPacketIngress::with_clock(
            Arc::clone(&fixture.app),
            Arc::clone(&fixture.local.device),
            proof_bytes(&fixture.local),
            receive_time
        )
        .unwrap()
        .receive_with_finalized_authority(live.peer(), wire, &evidence),
        Err(hub_app::FriendPacketIngressError::Outer(
            hub_core::friend::FriendCarrierError::PacketRoleMismatch
        ))
    ));
    assert!(
        fixture
            .app
            .store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap()
            .is_none()
    );
    assert!(
        fixture
            .app
            .store()
            .parked_unknown(
                ParkedUnknownCategory::DirectMessageContent,
                fixture.peer_account_id()
            )
            .unwrap()
            .is_empty()
    );
    assert!(conversation(&fixture) == before);
}
#[tokio::test]
async fn format_one_parked_reaction_replays_once_at_real_account_network_start() {
    use hub_core::{
        channel_reaction::ChannelReactionEmoji,
        direct_message::{DIRECT_MESSAGE_REACTION_CONTENT_TYPE, DirectMessageReaction},
    };
    use redb::ReadableTable;
    let fixture = Fixture::new().await;
    fixture.receive_incoming("target", 80, 2000).await;
    let body = DirectMessageReaction {
        version: WireVersion::new(),
        target: hub_store::dm_id_fixtures::bound_id(fixture.peer_account_id(), 80),
        emojis: vec![ChannelReactionEmoji::new("👍".to_owned()).unwrap()]
            .try_into()
            .unwrap(),
        revision: 1,
        ext: Default::default(),
    };
    let payload = encode_canonical_body(&body).unwrap();
    let packet_id = fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
            &payload,
            119,
            3000,
        )
        .await;
    let packet = encrypt_packet(
        &fixture.peer.device,
        &fixture.peer.manifest,
        &fixture.local.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([119; 16]),
            delivery_revision: 0,
            packet_seq: 119,
            created_at_ms: 3000,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(DIRECT_MESSAGE_REACTION_CONTENT_TYPE.to_owned())
                .unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &payload,
        &mut PatternEntropy(159),
    )
    .unwrap();
    assert_eq!(packet.packet_id, packet_id);
    assert!(
        fixture
            .app
            .store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap()
            .is_some()
    );
    let database_path = fixture.app.store().database_path();
    let Fixture {
        _directory,
        app,
        local,
        peer,
    } = fixture;
    drop(app);
    // Persist the state an older build kept: the real encrypted, receipted
    // envelope, with no reaction materialization, parked one level below this
    // build. The row is due only while its level is strictly lower than the
    // running FORMAT_LEVEL, so deriving it here keeps the test meaningful
    // after a future level bump instead of assuming a fixed level.
    let database = hub_store::open_database_file(database_path, false).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut reactions = write
            .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(
                "message_archive_reactions",
            ))
            .unwrap();
        let keys = reactions
            .iter()
            .unwrap()
            .map(|row| row.unwrap().0.value().to_vec())
            .collect::<Vec<_>>();
        for key in keys {
            reactions.remove(key.as_slice()).unwrap();
        }
        let mut log = write
            .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(
                "message_archive_log",
            ))
            .unwrap();
        let keys = log
            .iter()
            .unwrap()
            .filter_map(|row| {
                let (key, value) = row.unwrap();
                ((key.value()[0] == 1 && value.value().first() == Some(&6))
                    || (key.value()[0] == 2 && key.value().get(1) == Some(&6)))
                .then(|| key.value().to_vec())
            })
            .collect::<Vec<_>>();
        for key in keys {
            log.remove(key.as_slice()).unwrap();
        }
        let mut key = vec![1];
        key.extend_from_slice(peer.root.account_id().as_bytes());
        key.extend_from_slice(&3000_u64.to_be_bytes());
        key.extend_from_slice(packet_id.as_bytes());
        let mut value = hub_core::FORMAT_LEVEL
            .saturating_sub(1)
            .to_be_bytes()
            .to_vec();
        value.extend_from_slice(&encode_canonical_body(&packet).unwrap());
        write
            .open_table(redb::TableDefinition::<&[u8], &[u8]>::new("parked_unknown"))
            .unwrap()
            .insert(key.as_slice(), value.as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);
    let app = Arc::new(HubApp::open(Some(_directory.path())).unwrap());
    app.unlock_app_password(VaultPassword::new("message-history-test"), 4000)
        .await
        .unwrap();
    let network =
        hub_app::AccountNetworkRuntime::start(Arc::clone(&app), hub_net::EndpointMode::LocalOnly)
            .await
            .unwrap();
    assert!(
        app.store()
            .parked_unknown(
                ParkedUnknownCategory::DirectMessageContent,
                peer.root.account_id()
            )
            .unwrap()
            .is_empty()
    );
    assert!(
        app.store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap()
            .is_some(),
        "the original receipt survives replay"
    );
    let page = app
        .message_history()
        .page(
            &local.device,
            local.root.account_id(),
            peer.root.account_id(),
            None,
            64,
        )
        .unwrap();
    let target = page
        .messages
        .iter()
        .find(|message| message.delivery_id == body.target)
        .unwrap();
    assert_eq!(target.reactions.len(), 1);
    assert_eq!(target.reactions[0].reactors, vec![peer.root.account_id()]);
    let head = app.store().message_archive().history_log().unwrap().1;
    network.shutdown().await.unwrap();
    let network =
        hub_app::AccountNetworkRuntime::start(Arc::clone(&app), hub_net::EndpointMode::LocalOnly)
            .await
            .unwrap();
    assert_eq!(
        app.store().message_archive().history_log().unwrap().1,
        head,
        "the same parked reaction is applied only once"
    );
    network.shutdown().await.unwrap();
}
