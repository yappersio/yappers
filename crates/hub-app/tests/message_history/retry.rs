//! Message history retry contracts through current real application gates.
use super::*;

#[tokio::test]
async fn later_retry_proof_failure_preserves_queued_text_across_revoke_and_restart() {
    let Fixture {
        _directory: _owner_directory,
        app,
        local,
        peer,
    } = Fixture::new().await;
    let account_id = local.root.account_id();
    let peer_account_id = peer.root.account_id();
    let owner = app;
    let (directory, app, device_d2) =
        paired::join(&owner, &VaultPassword::new("message-history-test")).await;
    let authority = app.current_manifest_authority(account_id).unwrap();
    app.rebuild_account(account_id, &[]).unwrap();
    app.rebuild_account_view(account_id).unwrap();
    let sender_manifest = authority.manifest().clone();
    let d2_source = SourceSelector {
        account_id,
        device_id: device_d2.device_id(),
        device_generation: device_d2.generation(),
    };
    assert_eq!(app.store().local_sources().head(d2_source).unwrap(), None);
    let pending_before = pending_identity_set(&app);
    let archive_before = archive_identity_set(&app, account_id, peer_account_id);
    let text = "queued before later retry proof failure";
    let payload = DirectMessage::encode_text(
        text,
        None,
        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
    )
    .unwrap();

    let delivery: hub_store::OutboxDelivery = app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&device_d2),
            authority.clone(),
            peer_account_id,
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &payload,
            3_400,
            &mut PatternEntropy(182),
        )
        .unwrap();
    assert_eq!(delivery.state, OutboxState::Pending);
    assert_eq!(delivery.envelope.from_account, account_id);
    assert_eq!(delivery.envelope.to_account, peer_account_id);
    assert_eq!(delivery.envelope.from_device, device_d2.device_id());
    // Packet outbox/archive acceptance is not an account source-chain write.
    // This newly authorized D2 has no activity publication descriptor, so the
    // best-effort activity projection cannot create a source operation.
    assert_eq!(app.store().local_sources().head(d2_source).unwrap(), None);
    assert_eq!(
        decrypt_packet(
            &peer.device,
            &peer.manifest,
            &sender_manifest,
            &delivery.envelope,
        )
        .unwrap(),
        payload
    );
    let mut expected_pending = pending_before.clone();
    assert!(expected_pending.insert((
        *delivery.envelope.delivery_id.as_bytes(),
        delivery.envelope.delivery_revision,
        *delivery.envelope.packet_id.as_bytes(),
    )));
    let mut expected_archive = archive_before.clone();
    assert!(expected_archive.insert((
        *delivery.envelope.delivery_id.as_bytes(),
        *delivery.envelope.packet_id.as_bytes(),
        LocalMessageDirection::Outgoing as u8,
    )));
    assert_eq!(pending_identity_set(&app), expected_pending);
    assert_eq!(
        archive_identity_set(&app, account_id, peer_account_id),
        expected_archive
    );
    let page = app
        .message_history()
        .page(&device_d2, account_id, peer_account_id, None, 100)
        .unwrap();
    assert_eq!(
        page.messages
            .iter()
            .filter(|message| message.delivery_id == delivery.envelope.delivery_id)
            .count(),
        1
    );
    let queued_message = page
        .messages
        .iter()
        .find(|message| message.delivery_id == delivery.envelope.delivery_id)
        .unwrap();
    assert_eq!(queued_message.text, text);
    assert_eq!(queued_message.direction, LocalMessageDirection::Outgoing);

    let prepared = owner
        .devices()
        .prepare_revoke(device_d2.device_id(), device_d2.generation())
        .unwrap();
    assert_eq!(prepared.frozen_seq(), 0);
    assert_eq!(prepared.frozen_head(), None);
    let root = owner
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(account_id, VaultRecordKind::Root),
            &VaultPassword::new("message-history-test"),
            0,
        )
        .unwrap();
    let revoked = owner.devices().commit_revoke(root, prepared).unwrap();
    let current = owner.current_manifest_authority(account_id).unwrap();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(current.manifest(), current.operations())
        .unwrap();
    app.store()
        .append_governance_with_manifest(
            current
                .operations()
                .iter()
                .find(|operation| operation.unsigned.governance_op_id == revoked.governance_op_id)
                .unwrap(),
            authority.manifest().id_body.governance_heads.as_slice(),
            &catalog
                .validated_manifest(current.manifest().manifest_id)
                .unwrap(),
        )
        .unwrap();
    app.rebuild_current_account_authority(account_id).unwrap();
    let current = app.current_manifest_authority(account_id).unwrap();
    assert!(
        current
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == local.device.device_id()
                    && entry.device_generation == local.device.generation()
            })
    );
    assert!(matches!(
        app.prepare_packet_authority(&delivery.envelope, &device_d2),
        Err(PacketRetryAuthorityError::HistoricalAuthor(
            HistoricalPacketAuthorError::CurrentAuthorInactive
        ))
    ));
    assert_eq!(pending_identity_set(&app), expected_pending);
    assert_eq!(
        archive_identity_set(&app, account_id, peer_account_id),
        expected_archive
    );

    drop(page);
    drop(current);
    drop(authority);
    drop(app);
    let reopened = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    assert_eq!(pending_identity_set(&reopened), expected_pending);
    assert_eq!(
        reopened
            .store()
            .outbox()
            .get(delivery.envelope.delivery_id)
            .unwrap(),
        Some(delivery.clone())
    );
    assert_eq!(
        archive_identity_set(&reopened, account_id, peer_account_id),
        expected_archive
    );
    let reopened_page = reopened
        .message_history()
        .page(&device_d2, account_id, peer_account_id, None, 100)
        .unwrap();
    assert_eq!(
        reopened_page
            .messages
            .iter()
            .filter(|message| message.delivery_id == delivery.envelope.delivery_id)
            .count(),
        1
    );
    let reopened_message = reopened_page
        .messages
        .iter()
        .find(|message| message.delivery_id == delivery.envelope.delivery_id)
        .unwrap();
    assert_eq!(reopened_message.text, text);
    assert_eq!(reopened_message.packet_id, delivery.envelope.packet_id);
    assert_eq!(reopened_message.direction, LocalMessageDirection::Outgoing);
}

#[tokio::test]
async fn later_retry_without_a_route_card_uses_current_authority_and_entropy_errors_are_effect_free()
 {
    let route_fixture = Fixture::new().await;
    route_fixture
        .app
        .store()
        .hub_cards()
        .remove_account(route_fixture.peer_account_id())
        .unwrap();
    let cardless = route_fixture
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&route_fixture.local.device),
            route_fixture
                .app
                .current_manifest_authority(route_fixture.local_account_id())
                .unwrap(),
            route_fixture.peer_account_id(),
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "current authority without route card",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            3_500,
            &mut PatternEntropy(191),
        )
        .unwrap();
    assert_eq!(
        cardless.envelope.recipient_manifest_id,
        route_fixture.peer.manifest.manifest_id
    );
    assert!(
        route_fixture
            .app
            .store()
            .hub_cards()
            .current(route_fixture.peer_account_id())
            .unwrap()
            .is_none()
    );
    assert!(pending_identity_set(&route_fixture.app).contains(&(
        *cardless.envelope.delivery_id.as_bytes(),
        cardless.envelope.delivery_revision,
        *cardless.envelope.packet_id.as_bytes(),
    )));
    assert!(
        archive_identity_set(
            &route_fixture.app,
            route_fixture.local_account_id(),
            route_fixture.peer_account_id(),
        )
        .contains(&(
            *cardless.envelope.delivery_id.as_bytes(),
            *cardless.envelope.packet_id.as_bytes(),
            LocalMessageDirection::Outgoing as u8,
        ))
    );

    let entropy_fixture = Fixture::new().await;
    let entropy_pending = pending_identity_set(&entropy_fixture.app);
    let entropy_archive = archive_identity_set(
        &entropy_fixture.app,
        entropy_fixture.local_account_id(),
        entropy_fixture.peer_account_id(),
    );
    let mut entropy = FailOnSecondEntropy { calls: 0 };
    let entropy_error = entropy_fixture
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&entropy_fixture.local.device),
            entropy_fixture
                .app
                .current_manifest_authority(entropy_fixture.local_account_id())
                .unwrap(),
            entropy_fixture.peer_account_id(),
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "entropy precommit failure",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            3_600,
            &mut entropy,
        )
        .unwrap_err();
    assert!(
        matches!(
            entropy_error,
            FriendPacketAuthoringError::Outbox(hub_store::OutboxStoreError::Entropy(
                EntropyError::Unavailable
            ))
        ),
        "unexpected authoring failure: {entropy_error:?}"
    );
    assert_eq!(entropy.calls, 2);
    assert_eq!(pending_identity_set(&entropy_fixture.app), entropy_pending);
    assert_eq!(
        archive_identity_set(
            &entropy_fixture.app,
            entropy_fixture.local_account_id(),
            entropy_fixture.peer_account_id(),
        ),
        entropy_archive
    );
}
