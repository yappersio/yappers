//! Real current custody/recovery and scoped room convergence share no private backup assumptions.
#[path = "../../hub-app/src/service_test_support.rs"]
mod service;
use hub_app::{
    AccountRestorePhase, AccountRestoreRuntime, HubApp, InitialVaultProtector,
    lab_support::LabSessionRuntime,
};
use hub_core::room_scoped_session::ROOM_SCOPED_SESSION_ALPN;
use hub_crypto::{AccountMnemonic, VaultPassword};
use hub_net::{EndpointMode, MemoryNetwork, ScopedDialer, ScopedListener};
use hub_scale_lab::{LabClock, device::LabDevice, space};
use service::{ACCOUNT_PASSWORD, CurrentService};
use std::{sync::Arc, time::Duration};
const PASSWORD: &str = ACCOUNT_PASSWORD;

async fn account(
    service: &CurrentService,
) -> (LabDevice, hub_app::LocalDeviceNode, AccountMnemonic) {
    let (directory, app, node) = service.account().await;
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(
                node.identity().account_id(),
                hub_crypto::VaultRecordKind::Root,
            ),
            &VaultPassword::new(PASSWORD),
            hub_scale_lab::wall_ms(),
        )
        .unwrap();
    let words = AccountMnemonic::import(root.backup_words().as_str()).unwrap();
    let client = LabDevice::adopt(
        directory,
        app,
        node.shared_signing_device(),
        node.identity().account_id(),
        PASSWORD.into(),
    );
    (client, node, words)
}
async fn wait_restore(runtime: &AccountRestoreRuntime, service: &CurrentService) {
    for _ in 0..180 {
        let status = runtime.status();
        if status.phase == AccountRestorePhase::Ready {
            return;
        }
        assert!(status.retrying, "restore stopped before Ready: {status:?}");
        if let Some(endpoint) = runtime.active_endpoint_for_lab() {
            service.lookup(&endpoint);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("bounded real restore must complete: {:?}", runtime.status());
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

#[path = "chaos_recovery/words.rs"]
mod words;

async fn befriend(
    sender: &LabDevice,
    a: &hub_app::LocalDeviceNode,
    recipient: &LabDevice,
    b: &hub_app::LocalDeviceNode,
) {
    let from = sender.app().unwrap();
    let to = recipient.app().unwrap();
    let invite = to
        .current_friend_invite(b.shared_signing_device().as_ref(), "Recipient")
        .unwrap();
    let resolved =
        hub_app::import_friend_invite_on_endpoint(from, a.endpoint(), sender.account_id(), &invite)
            .await
            .unwrap();
    let requested = hub_app::send_friend_request(
        from,
        a,
        resolved.imported().card(),
        hub_core::friend::FriendDisplayName::new("Sender".into()).unwrap(),
        None,
        hub_scale_lab::wall_ms(),
    )
    .await
    .unwrap();
    let card = a
        .prepare_local_hub_card(from, hub_scale_lab::wall_ms())
        .unwrap();
    a.publish_local_hub_card(from, &card, hub_scale_lab::wall_ms())
        .await
        .unwrap();
    hub_app::MailboxInbox::new(
        Arc::clone(to),
        recipient.account_id(),
        b.shared_signing_device(),
    )
    .fetch(b.endpoint())
    .await
    .unwrap();
    to.complete_incoming_controls(
        b.endpoint(),
        recipient.account_id(),
        b.shared_signing_device(),
    )
    .await
    .unwrap();
    hub_app::send_friend_accept(to, b, requested.request_id, hub_scale_lab::wall_ms())
        .await
        .unwrap();
    let card = b
        .prepare_local_hub_card(to, hub_scale_lab::wall_ms())
        .unwrap();
    b.publish_local_hub_card(to, &card, hub_scale_lab::wall_ms())
        .await
        .unwrap();
    // Acceptance and its signed mailbox ticket are separate durable controls.
    // Run their ordinary producer before taking either participant offline.
    let mut retry = hub_app::DeliveryRetryRuntime::spawn(
        Arc::clone(to),
        b.endpoint().clone(),
        b.shared_signing_device(),
        Vec::new(),
        hub_app::DeliveryRetryRuntimeConfig::default(),
    )
    .unwrap();
    retry.wait_startup().await.unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            hub_app::MailboxInbox::new(
                Arc::clone(from),
                sender.account_id(),
                a.shared_signing_device(),
            )
            .fetch(a.endpoint())
            .await
            .unwrap();
            from.complete_incoming_controls(
                a.endpoint(),
                sender.account_id(),
                a.shared_signing_device(),
            )
            .await
            .unwrap();
            if from
                .store()
                .mailbox()
                .load_ticket(sender.account_id(), recipient.account_id())
                .unwrap()
                .is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("accepted friendship completes its real mailbox capability handoff");
    retry.shutdown().await.unwrap();
}

#[tokio::test]
async fn offline_retained_mailbox_packet_and_scoped_history_both_return() {
    let mut service = CurrentService::new(None).await;
    let (mut recipient, b, _) = account(&service).await;
    let (sender, a, _) = account(&service).await;
    let a_router = service::serve_requests(sender.app().unwrap(), &a);
    let b_router = service::serve_requests(recipient.app().unwrap(), &b);
    befriend(&sender, &a, &recipient, &b).await;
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
    let destination = b.endpoint().addr();
    b_router.shutdown().await.unwrap();
    b.shutdown().await;
    recipient.close().unwrap();
    let from = sender.app().unwrap();
    let packet = from
        .friend_packet_authoring()
        .enqueue(
            a.shared_signing_device(),
            from.current_manifest_authority(sender.account_id())
                .unwrap(),
            recipient.account_id(),
            hub_core::wire::ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.into(),
            )
            .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "retained offline payload",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            clock.now(),
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    let key = a.shared_signing_device();
    let mailbox = hub_app::DeliveryMailboxTarget::new(
        from,
        sender.account_id(),
        recipient.account_id(),
        Arc::clone(&key),
    )
    .unwrap();
    let report = from
        .delivery_retry()
        .flush_route_after_recovery(
            a.endpoint(),
            hub_app::DeliveryRetryTarget {
                destination: &destination,
                mailbox: Some(&mailbox),
                local_device: &key,
                local_account: sender.account_id(),
                peer_account: recipient.account_id(),
            },
            clock.now(),
            16,
        )
        .await
        .unwrap();
    assert_eq!(
        report.mailbox_acknowledged,
        1,
        "offline custody report={report:?}, peer_ticket={}, recovered_ticket={}, own_publication={}",
        from.store()
            .mailbox()
            .load_ticket(sender.account_id(), recipient.account_id())
            .unwrap()
            .is_some(),
        from.store()
            .mailbox()
            .recovered_peer_ticket(sender.account_id(), recipient.account_id())
            .unwrap()
            .is_some(),
        from.store()
            .mailbox()
            .discovery_publication_confirmed(sender.account_id())
            .unwrap()
    );
    let offline_operation = holder
        .app()
        .unwrap()
        .scoped_rooms()
        .rename_space(holder.signing(), room, "Still offline", clock.now())
        .unwrap();
    service.pause().await;
    service.resume().await;
    recipient.reopen().unwrap();
    recipient.unlock().unwrap();
    service.configure(recipient.app().unwrap());
    recipient.register(&authorities).unwrap();
    let node = recipient
        .app()
        .unwrap()
        .unlock_local_device_password(&VaultPassword::new(PASSWORD), clock.now())
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    service.lookup(node.endpoint());
    let report = hub_app::MailboxInbox::new(
        Arc::clone(recipient.app().unwrap()),
        recipient.account_id(),
        node.shared_signing_device(),
    )
    .fetch(node.endpoint())
    .await
    .unwrap();
    assert_eq!(report.bodies, 1);
    let history = recipient
        .app()
        .unwrap()
        .message_history()
        .page(
            recipient.signing(),
            recipient.account_id(),
            sender.account_id(),
            None,
            16,
        )
        .unwrap();
    assert!(
        history
            .messages
            .iter()
            .any(|entry| entry.delivery_id == packet.envelope.delivery_id)
    );
    node.shutdown().await;
    assert!(
        space::missing(holder.app().unwrap(), recipient.app().unwrap(), room)
            .unwrap()
            .iter()
            .any(|(operation, _)| operation.unsigned.operation_id == offline_operation)
    );
    let network = MemoryNetwork::new();
    let a_scoped = scoped(&network, &recipient);
    let b_scoped = scoped(&network, &holder);
    wait_record(&recipient, &holder, room).await;
    recipient
        .app()
        .unwrap()
        .scoped_rooms()
        .rename_space(recipient.signing(), room, "Online again", clock.now())
        .unwrap();
    wait_record(&holder, &recipient, room).await;
    assert!(a_scoped.shutdown().await);
    assert!(b_scoped.shutdown().await);
    a_router.shutdown().await.unwrap();
    a.shutdown().await;
    service.shutdown().await;
}
