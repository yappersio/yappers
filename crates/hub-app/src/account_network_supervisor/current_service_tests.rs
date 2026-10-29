//! Real supervisor actions and current custody work after the accepting root device is offline.
use super::*;
use crate::paired_account_test_support as paired;
use crate::{
    FriendDeliveryPath,
    service_test_support::{ACCOUNT_PASSWORD, CurrentService},
};
use hub_core::{
    friend::FriendDisplayName,
    ids::AccountId,
    wire::{ContactState, ContentType},
};
use hub_crypto::{OsEntropy, VaultPassword};
use std::time::Duration;

#[tokio::test]
async fn actual_supervisors_accept_offline_with_the_root_absent_and_deliver_both_directions() {
    tokio::time::timeout(Duration::from_secs(90), run())
        .await
        .expect("current supervisor flow is bounded");
}

async fn run() {
    let service = CurrentService::new(None).await;
    let (_a_dir, alice, a_node) = service.account().await;
    let (_b_dir, bob_root, b_node) = service.account().await;
    alice.mailbox_resources.close_from(a_node.endpoint().id());
    bob_root
        .mailbox_resources
        .close_from(b_node.endpoint().id());
    a_node.shutdown().await;
    b_node.shutdown().await;
    let (_paired_dir, bob, _) =
        paired::join(&bob_root, &VaultPassword::new(ACCOUNT_PASSWORD)).await;
    assert!(
        !bob.has_local_root(bob.store().local_identity().unwrap().unwrap().account_id())
            .unwrap()
    );
    service.configure(&bob);
    let mut a = start(&alice, &service).await;
    let mut b = start(&bob, &service).await;
    let alice_id = a.identity().unwrap().account_id();
    let bob_id = b.identity().unwrap().account_id();
    publish(&alice, &a).await;
    publish(&bob, &b).await;
    let invite = b.prepare_friend_invite(now()).await.unwrap().friend_invite;
    let requested = a
        .request_friend_invite(
            invite,
            FriendDisplayName::new("Alice".into()).unwrap(),
            None,
            now(),
        )
        .await
        .unwrap();
    assert!(requested.delivery.packet_id.is_none());
    publish(&alice, &a).await;
    wait_contact(&bob, &mut b, alice_id, ContactState::PENDING).await;
    assert!(
        bob.store()
            .mailbox()
            .load_ticket(bob_id, alice_id)
            .unwrap()
            .is_none()
    );
    a.shutdown().await.unwrap();
    let accepted = b
        .accept_friend(requested.delivery.request_id, now())
        .await
        .unwrap();
    assert_eq!(accepted.delivery.path, FriendDeliveryPath::MailboxSubmitted);
    publish(&bob, &b).await;
    b.refresh_after_mutation().await.unwrap();
    let mut a = start(&alice, &service).await;
    wait_contact(&alice, &mut a, bob_id, ContactState::ACCEPTED).await;
    let inbox = crate::MailboxInbox::new(
        Arc::clone(&alice),
        alice_id,
        a.active_runtime().unwrap().signing_device(),
    );
    tokio::time::timeout(Duration::from_secs(20), async {
        while alice
            .store()
            .mailbox()
            .load_ticket(alice_id, bob_id)
            .unwrap()
            .is_none()
        {
            b.refresh_after_mutation().await.unwrap();
            let _ = inbox.fetch(a.active_runtime().unwrap().endpoint()).await;
            a.refresh_after_mutation().await.unwrap();
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("foreground fetch and verified ticket control must converge");
    assert!(
        alice
            .store()
            .mailbox()
            .load_ticket(alice_id, bob_id)
            .unwrap()
            .is_some()
    );
    for (app, network, peer, bytes) in [
        (&alice, &a, bob_id, b"Alice DM".as_slice()),
        (&bob, &b, alice_id, b"Bob DM".as_slice()),
    ] {
        let runtime = network.active_runtime().unwrap();
        let packet = app
            .friend_packet_authoring()
            .enqueue(
                runtime.signing_device(),
                app.current_manifest_authority(runtime.identity().account_id())
                    .unwrap(),
                peer,
                ContentType::new(hub_store::MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
                bytes,
                now(),
                &mut OsEntropy,
            )
            .unwrap();
        let delivered = network
            .retry_delivery(peer, packet.envelope.delivery_id, now())
            .await
            .unwrap();
        assert_eq!(delivered.delivered, 1);
    }
    b.shutdown().await.unwrap();
    let runtime = a.active_runtime().unwrap();
    let queued = alice
        .friend_packet_authoring()
        .enqueue(
            runtime.signing_device(),
            alice.current_manifest_authority(alice_id).unwrap(),
            bob_id,
            ContentType::new(hub_store::MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
            b"both recipient devices offline",
            now(),
            &mut OsEntropy,
        )
        .unwrap();
    assert_eq!(queued.envelope.recipient_key_slots.len(), 2);
    let stored = a
        .retry_delivery(bob_id, queued.envelope.delivery_id, now())
        .await
        .unwrap();
    assert_eq!(stored.mailbox_acknowledged, 1);
    let mut b = start(&bob, &service).await;
    let runtime = b.active_runtime().unwrap();
    let inbox = crate::MailboxInbox::new(Arc::clone(&bob), bob_id, runtime.signing_device());
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match inbox.fetch(runtime.endpoint()).await {
                Ok(_) => break,
                Err(crate::MailboxInboxError::Busy) => {}
                Err(crate::MailboxInboxError::Fetch(error))
                    if matches!(error.as_ref(), crate::mailbox::fetch::FetchError::Busy) => {}
                Err(error) => panic!("foreground receive failed: {error}"),
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the shared receive allowance must become available");
    b.refresh_after_mutation().await.unwrap();
    let history = bob
        .message_history()
        .page(
            &b.active_runtime().unwrap().signing_device(),
            bob_id,
            alice_id,
            None,
            64,
        )
        .unwrap();
    assert_eq!(
        history
            .messages
            .iter()
            .filter(|message| message.delivery_id == queued.envelope.delivery_id)
            .count(),
        1
    );
    a.shutdown().await.unwrap();
    b.shutdown().await.unwrap();
    service.shutdown().await;
}

async fn start(app: &Arc<HubApp>, service: &CurrentService) -> AccountNetworkSupervisor {
    app.short_codes().use_registry(Arc::new(
        hub_net::short_code_registry::MemoryShortCodeRegistry::default(),
    ));
    match app
        .unlock_app_password(VaultPassword::new(ACCOUNT_PASSWORD), now())
        .await
    {
        Ok(_) | Err(crate::AppPasswordError::NotSet) => {}
        Err(error) => panic!("fixture unlock failed: {error}"),
    }
    let mut network = AccountNetworkSupervisor::start(Arc::clone(app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    service.lookup(network.active_runtime().unwrap().endpoint());
    network.refresh_after_mutation().await.unwrap();
    network
}
async fn publish(app: &HubApp, network: &AccountNetworkSupervisor) {
    let runtime = network.active_runtime().unwrap();
    let until = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let now = now();
        let card = app.prepared_local_hub_card(now).unwrap().unwrap();
        if app
            .publish_local_hub_card_for_active_device(
                runtime.identity(),
                runtime.endpoint(),
                &runtime.signing_device(),
                &card,
                now,
            )
            .await
            .is_ok()
        {
            return;
        }
        assert!(
            tokio::time::Instant::now() < until,
            "actual publication must converge"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
async fn wait_contact(
    app: &HubApp,
    network: &mut AccountNetworkSupervisor,
    peer: AccountId,
    state: ContactState,
) {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            network.refresh_after_mutation().await.unwrap();
            match app.rebuild_account_view(network.identity().unwrap().account_id()) {
                Ok(view)
                    if view
                        .snapshot
                        .id_body
                        .contacts
                        .as_slice()
                        .iter()
                        .any(|contact| contact.peer_account == peer && contact.state == state) =>
                {
                    break;
                }
                Ok(_)
                | Err(crate::RebuildAccountViewError::Store(
                    hub_store::AccountViewCheckpointStoreError::CandidateChanged,
                )) => {}
                Err(crate::RebuildAccountViewError::Prepare(error))
                    if matches!(
                        error.as_ref(),
                        crate::AccountViewPublicationError::Store(
                            hub_store::AccountViewEvidenceStoreError::PublicationInFlight,
                        )
                    ) => {}
                Err(error) => panic!("peer projection failed: {error}"),
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("current peer state must converge");
}
fn now() -> u64 {
    hub_core::time::unix_now_ms_saturating()
}
