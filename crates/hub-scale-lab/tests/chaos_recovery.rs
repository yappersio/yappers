//! Hybrid boundary: real local mailbox ALPN for account evidence/custody,
//! MemoryNetwork only for scoped room convergence. No private backup claim.
#[path = "../../../apps/hub-mailbox/tests/support/mod.rs"]
mod resolver_support;
use hub_app::{
    AccountRestorePhase, AccountRestoreRuntime, HubApp, InitialVaultProtector,
    lab_support::LabSessionRuntime,
};
use hub_core::{
    ids::{DeliveryId, MailboxRequestId},
    limits::DEFAULT_MAILBOX_COPY_TTL_MS,
    mailbox::{
        MailboxFetchIntent, MailboxLeaseAckIntent, MailboxLeaseItemIds, MailboxSubmitRequest,
        mailbox_packet_item_id,
    },
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
    wire::{
        ContentType, MailboxItemKind, MailboxOperation, MailboxOutcome, PacketKind, PayloadClass,
        WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, IrohEndpointSecret, OsEntropy, PacketMetadata, VaultPassword, VaultRecord,
};
use hub_mailbox::{MailboxService, MailboxServiceConfig};
use hub_net::{
    EndpointConfig, EndpointMode, MailboxClient, MailboxItemFrame, MemoryNetwork, ScopedDialer,
    ScopedListener,
};
use hub_scale_lab::{LabClock, device::LabDevice, space};
use resolver_support::ResolverFixture;
use std::{sync::Arc, time::Duration};
const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const SENDER: &str = "legal winner thank year wave sausage worth useful legal winner thank yellow";
const PASSWORD: &str = "chaos-only-public-fixture";

fn seeded(words: &str, marker: u8) -> (LabDevice, ResolverFixture) {
    let mnemonic = AccountMnemonic::import(words).unwrap();
    let inbox = mnemonic
        .derive_recovery_material()
        .unwrap()
        .mailbox_inbox_id();
    let fixture = ResolverFixture::new(words, marker, inbox);
    let dir = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    let password = VaultPassword::new(PASSWORD);
    let mut entropy = OsEntropy;
    let endpoint = IrohEndpointSecret::from_bytes([marker.wrapping_add(20); 32]);
    let root = VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
    let device = VaultRecord::seal_device_password(
        fixture.account_id(),
        fixture.device(),
        &endpoint,
        &password,
        &mut entropy,
    )
    .unwrap();
    // The same real resolver authority is installed; no competing fixture root.
    let initial =
        hub_store::InitialIdentity::new(root, device, fixture.governance_operations()[0].clone())
            .unwrap();
    app.store().install_initial_identity(&initial).unwrap();
    app.activate_local_account().unwrap().unwrap();
    let signing = app
        .unlock_local_device_password(&password, hub_scale_lab::wall_ms())
        .unwrap()
        .into_shared_signing_device();
    (
        LabDevice::adopt(dir, app, signing, fixture.account_id(), PASSWORD.to_owned()),
        fixture,
    )
}
fn scoped(network: &MemoryNetwork, device: &LabDevice) -> LabSessionRuntime {
    let app = device.app().unwrap();
    let identity = app.store().local_identity().unwrap().unwrap();
    LabSessionRuntime::spawn(
        Arc::clone(app),
        identity,
        Arc::clone(device.signing()),
        network.dialer(identity.iroh_endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(identity.iroh_endpoint_id(), ROOM_SCOPED_SESSION_ALPN)
            as Arc<dyn ScopedListener>,
    )
}
async fn wait_record(to: &LabDevice, from: &LabDevice, room: hub_core::ids::RoomId) {
    tokio::time::timeout(Duration::from_secs(60), async {
        while !space::missing(from.app().unwrap(), to.app().unwrap(), room)
            .unwrap()
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the restored/offline device must catch up through scoped sync");
}

#[tokio::test]
async fn lost_device_words_restore_uses_retained_mailbox_then_authorized_known_room_sync() {
    tokio::time::timeout(Duration::from_secs(90), async {
        let service_dir = tempfile::tempdir().unwrap();
        let service = MailboxService::start(
            MailboxServiceConfig::load_or_create(Some(service_dir.path()), EndpointMode::LocalOnly)
                .unwrap(),
        )
        .await
        .unwrap();
        let route =
            hub_app::DefaultMailboxRoute::from_endpoint_addr(service.endpoint_addr()).unwrap();
        let (mut original, _) = seeded(WORDS, 40);
        let holder = LabDevice::create("restore-holder").unwrap();
        let clock = LabClock::following_wall();
        let (room, mut authorities) =
            space::create_space(&clock, &original, "Known authorized room").unwrap();
        space::join_device(&clock, &original, &holder, room, &mut authorities).unwrap();
        let node = original
            .app()
            .unwrap()
            .unlock_local_device_password(&VaultPassword::new(PASSWORD), clock.now())
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let card = node
            .prepare_local_hub_card(original.app().unwrap(), &route, clock.now())
            .unwrap();
        node.publish_local_hub_card(original.app().unwrap(), &route, &card, clock.now())
            .await
            .unwrap();
        node.shutdown().await;
        original.close().unwrap(); // device genuinely absent; no reopen
        let restored_dir = tempfile::tempdir().unwrap();
        let restored_app = Arc::new(HubApp::open(Some(restored_dir.path())).unwrap());
        assert!(
            restored_app
                .import_account(
                    WORDS,
                    InitialVaultProtector::Password(&VaultPassword::new(PASSWORD))
                )
                .unwrap()
                .pending()
                .is_some()
        );
        assert!(restored_app.store().local_identity().unwrap().is_none());
        let runtime = AccountRestoreRuntime::start_with_password(
            Arc::clone(&restored_app),
            EndpointMode::LocalOnly,
            &route,
            VaultPassword::new(PASSWORD),
            clock.now(),
        )
        .await
        .unwrap();
        let mut states = runtime.subscribe();
        while states.borrow().phase != AccountRestorePhase::Ready {
            states.changed().await.unwrap();
        }
        runtime.shutdown().await.unwrap();
        let identity = restored_app.store().local_identity().unwrap().unwrap();
        assert_eq!(identity.account_id(), original.account_id());
        assert_eq!(
            restored_app
                .account_restore_status()
                .unwrap()
                .unwrap()
                .phase,
            AccountRestorePhase::Ready
        );
        let signing = restored_app
            .unlock_local_device_password(&VaultPassword::new(PASSWORD), clock.now())
            .unwrap()
            .into_shared_signing_device();
        let restored = LabDevice::adopt(
            restored_dir,
            restored_app,
            signing,
            identity.account_id(),
            PASSWORD.to_owned(),
        );
        let updated = restored
            .app()
            .unwrap()
            .scoped_rooms()
            .local_account_authority(room)
            .unwrap();
        holder
            .app()
            .unwrap()
            .scoped_rooms()
            .register_account_authority(updated);
        restored.register(&authorities).unwrap();
        // Explicitly known authorized room evidence, not automatic private Space-list backup.
        space::import(
            restored.app().unwrap(),
            room,
            space::missing(holder.app().unwrap(), restored.app().unwrap(), room).unwrap(),
        )
        .unwrap();
        restored
            .app()
            .unwrap()
            .scoped_rooms()
            .rename_space(restored.signing(), room, "Restored owner", clock.now())
            .unwrap();
        restored
            .app()
            .unwrap()
            .scoped_rooms()
            .set_on_screen(Some(room), None)
            .unwrap();
        holder
            .app()
            .unwrap()
            .scoped_rooms()
            .set_on_screen(Some(room), None)
            .unwrap();
        let network = MemoryNetwork::new();
        let a = scoped(&network, &restored);
        let b = scoped(&network, &holder);
        wait_record(&holder, &restored, room).await;
        assert!(a.shutdown().await);
        assert!(b.shutdown().await);
        service.shutdown().await.unwrap();
    })
    .await
    .expect("real restore must not remain silently incomplete");
}

#[tokio::test]
async fn offline_retained_mailbox_packet_and_scoped_history_both_return() {
    let service_dir = tempfile::tempdir().unwrap();
    let service = MailboxService::start(
        MailboxServiceConfig::load_or_create(Some(service_dir.path()), EndpointMode::LocalOnly)
            .unwrap(),
    )
    .await
    .unwrap();
    let route = hub_app::DefaultMailboxRoute::from_endpoint_addr(service.endpoint_addr()).unwrap();
    let (mut recipient, recipient_proof) = seeded(WORDS, 50);
    let sender_proof = ResolverFixture::new(
        SENDER,
        60,
        AccountMnemonic::import(SENDER)
            .unwrap()
            .derive_recovery_material()
            .unwrap()
            .mailbox_inbox_id(),
    );
    let holder = LabDevice::create("offline-holder").unwrap();
    let clock = LabClock::following_wall();
    let (room, mut authorities) = space::create_space(&clock, &recipient, "Offline room").unwrap();
    space::join_device(&clock, &recipient, &holder, room, &mut authorities).unwrap();
    recipient
        .app()
        .unwrap()
        .scoped_rooms()
        .appoint_admin(recipient.signing(), room, holder.account_id(), clock.now())
        .unwrap();
    space::import(
        holder.app().unwrap(),
        room,
        space::missing(recipient.app().unwrap(), holder.app().unwrap(), room).unwrap(),
    )
    .unwrap();
    let node = recipient
        .app()
        .unwrap()
        .unlock_local_device_password(&VaultPassword::new(PASSWORD), clock.now())
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let card = node
        .prepare_local_hub_card(recipient.app().unwrap(), &route, clock.now())
        .unwrap();
    node.publish_local_hub_card(recipient.app().unwrap(), &route, &card, clock.now())
        .await
        .unwrap();
    let secret = card.card().unsigned.friend_submission_secret.clone();
    node.shutdown().await;
    recipient.close().unwrap();
    let sender_endpoint = EndpointConfig::new(
        iroh::SecretKey::from_bytes(&[80; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let now = clock.now();
    let packet = sender_proof.packet_to(
        &recipient_proof,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([91; 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: now,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        b"retained offline payload",
        92,
    );
    let (authority, _, plan) = sender_proof.packet_submission_authority(&packet);
    let item_id = mailbox_packet_item_id(packet.packet_id);
    let client = MailboxClient::new();
    let submit = MailboxSubmitRequest {
        version: WireVersion::new(),
        friend_submission_secret: secret,
        target_inbox_id: recipient_proof.manifest().id_body.mailbox_inbox_id,
        item_kind: MailboxItemKind::PACKET,
        item_id,
        authority,
        requested_copy_expires_at_ms: now + DEFAULT_MAILBOX_COPY_TTL_MS,
        ext: Default::default(),
    };
    assert_eq!(
        client
            .submit(
                &sender_endpoint,
                service.endpoint_addr(),
                MailboxRequestId::from_bytes([93; 16]),
                &submit,
                &MailboxItemFrame::Packet(packet.clone()),
                &plan
            )
            .await
            .unwrap()
            .outcome,
        MailboxOutcome::ACCEPTED
    );
    let offline_operation = holder
        .app()
        .unwrap()
        .scoped_rooms()
        .rename_space(holder.signing(), room, "Still offline", clock.now())
        .unwrap();
    let offline_days = 3 * 24 * 60 * 60 * 1_000;
    service.store().prune_expired(now + offline_days).unwrap(); // real retention API, no server clock injection
    recipient.reopen().unwrap();
    recipient.unlock().unwrap();
    recipient.register(&authorities).unwrap();
    assert!(
        space::missing(holder.app().unwrap(), recipient.app().unwrap(), room)
            .unwrap()
            .iter()
            .any(|(operation, _)| operation.unsigned.operation_id == offline_operation)
    );
    let node = recipient
        .app()
        .unwrap()
        .unlock_local_device_password(&VaultPassword::new(PASSWORD), clock.now())
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let (fetch, _) = recipient_proof.authorized_request(
        MailboxOperation::FETCH,
        94,
        clock.now(),
        clock.now() + 60_000,
        &MailboxFetchIntent {
            ext: Default::default(),
            version: WireVersion::new(),
            max_items: 16,
            lease_duration_ms: 60_000,
        },
    );
    let batch = client
        .fetch(node.endpoint(), service.endpoint_addr(), &fetch)
        .await
        .unwrap();
    assert_eq!(batch.complete.item_count, 1);
    assert_eq!(
        batch.items.as_slice()[0].item,
        MailboxItemFrame::Packet(packet.clone())
    );
    assert_eq!(
        hub_crypto::decrypt_packet(
            recipient_proof.device(),
            recipient_proof.manifest(),
            sender_proof.manifest(),
            &packet
        )
        .unwrap(),
        b"retained offline payload"
    );
    let (ack, _) = recipient_proof.authorized_request(
        MailboxOperation::LEASE_ACK,
        95,
        clock.now(),
        clock.now() + 60_000,
        &MailboxLeaseAckIntent {
            ext: Default::default(),
            version: WireVersion::new(),
            lease_id: batch.complete.lease_id.unwrap(),
            item_ids: MailboxLeaseItemIds::new(vec![item_id]).unwrap(),
        },
    );
    assert_eq!(
        client
            .lease_ack(node.endpoint(), service.endpoint_addr(), &ack)
            .await
            .unwrap()
            .outcome,
        MailboxOutcome::ACCEPTED
    );
    node.shutdown().await;
    let network = MemoryNetwork::new();
    let a = scoped(&network, &recipient);
    let b = scoped(&network, &holder);
    wait_record(&recipient, &holder, room).await;
    recipient
        .app()
        .unwrap()
        .scoped_rooms()
        .rename_space(recipient.signing(), room, "Online again", clock.now())
        .unwrap();
    wait_record(&holder, &recipient, room).await;
    assert!(
        holder
            .app()
            .unwrap()
            .scoped_rooms()
            .list_spaces()
            .unwrap()
            .iter()
            .any(|space| space.room_id == room && space.name.as_str() == "Online again")
    );
    assert!(a.shutdown().await);
    assert!(b.shutdown().await);
    sender_endpoint.close().await;
    service.shutdown().await.unwrap();
}
