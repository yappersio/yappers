//! Current signed service records complete live R through account reconciliation.
#![allow(clippy::unwrap_used, clippy::panic)]
use super::*;
use crate::{AccountNetworkRuntime, service_test_support::CurrentService};
use hub_core::{friend::FriendDisplayName, wire::ContactState};
use hub_crypto::VaultPassword;
use hub_net::{EndpointMode, FriendRequestClient};

fn state(app: &HubApp, account: AccountId, peer: AccountId) -> Option<ContactState> {
    app.rebuild_account_view(account)
        .unwrap()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .map(|contact| contact.state)
}

#[tokio::test]
async fn live_eof_then_foreground_reconciliation_publishes_one_pending_node_from_actual_latest() {
    let mut service = CurrentService::new(None).await;
    let (_alice_directory, alice, alice_node) = service.account().await;
    let (_bob_directory, bob, bob_node) = service.account().await;
    let alice_id = alice_node.identity().account_id();
    let bob_id = bob_node.identity().account_id();
    let invite = bob
        .current_friend_invite(bob_node.signing_device(), "Bob")
        .unwrap();
    crate::friend_code_resolution::import_friend_invite_on_endpoint(
        &alice,
        alice_node.endpoint(),
        alice_id,
        &invite,
    )
    .await
    .unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    let alice_card = alice.prepared_local_hub_card(now).unwrap().unwrap();
    let bob_card = bob.prepared_local_hub_card(now).unwrap().unwrap();
    let request = alice
        .friend_authoring()
        .request(
            alice_node.signing_device(),
            alice.current_manifest_authority(alice_id).unwrap(),
            alice_card.card(),
            bob_card.card(),
            FriendDisplayName::new("Alice".into()).unwrap(),
            now,
            &mut OsEntropy,
        )
        .unwrap();
    alice_node
        .publish_local_hub_card(&alice, &alice_card, now)
        .await
        .unwrap();
    bob.mailbox_resources.close_from(bob_node.endpoint().id());
    bob_node.shutdown().await;
    bob.unlock_app_password(
        VaultPassword::new(crate::service_test_support::ACCOUNT_PASSWORD),
        now,
    )
    .await
    .unwrap();
    let mut runtime = AccountNetworkRuntime::start(Arc::clone(&bob), EndpointMode::LocalOnly)
        .await
        .unwrap();
    service.lookup(runtime.endpoint());
    bob.set_mailbox_foreground(false);
    FriendRequestClient::new()
        .send_request(
            alice_node.endpoint(),
            runtime.endpoint_addr(),
            &request.request,
        )
        .await
        .unwrap();
    assert_eq!(
        state(&bob, bob_id, alice_id),
        None,
        "EOF has no projection effect"
    );
    runtime.reconcile_routes().await.unwrap();
    assert_eq!(
        state(&bob, bob_id, alice_id),
        None,
        "background keeps the signed R local"
    );
    assert_eq!(
        bob.complete_incoming_controls(runtime.endpoint(), bob_id, runtime.signing_device())
            .await
            .unwrap()
            .published,
        0
    );
    bob.set_mailbox_foreground(true);
    service.pause().await;
    let deferred = timeout_at(Instant::now() + std::time::Duration::from_secs(20), async {
        loop {
            match bob
                .complete_incoming_controls(runtime.endpoint(), bob_id, runtime.signing_device())
                .await
            {
                Ok(report) => break report,
                Err(ControlError::Busy) => {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await
                }
                Err(error) => panic!("foreground control failed: {error}"),
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(deferred.published, 0);
    assert!(deferred.pending);
    assert_eq!(state(&bob, bob_id, alice_id), None);
    service.resume().await;

    timeout_at(Instant::now() + std::time::Duration::from_secs(30), async {
        loop {
            runtime.reconcile_routes().await.unwrap();
            if state(&bob, bob_id, alice_id) == Some(ContactState::PENDING) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        bob.store()
            .relationships()
            .requested_node(bob_id, alice_id, request.node)
            .unwrap()
            .is_some()
    );
    assert!(
        bob.store()
            .mailbox()
            .load_ticket(bob_id, alice_id)
            .unwrap()
            .is_none()
    );
    runtime.reconcile_routes().await.unwrap();
    assert_eq!(state(&bob, bob_id, alice_id), Some(ContactState::PENDING));
    runtime.shutdown().await.unwrap();
    alice_node.shutdown().await;
    service.shutdown().await;
}
