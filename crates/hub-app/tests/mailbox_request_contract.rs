//! Current first-contact contract across real application instances, without network receipts.
//! Requests publish nodes; only the matching signed decision establishes requester consent.
#![allow(clippy::unwrap_used)]
use hub_app::FriendRequestIngress;
use hub_core::{
    friend::FriendDisplayName,
    sender_authority::{ArtifactAuthorityPageSequence, FinalizedArtifactAuthorityEvidence},
    wire::ContactState,
};
use hub_net::FriendControlBody;
use hub_store::mailbox_next::test_support::Entropy;
use std::sync::Arc;
#[path = "support/request_admission.rs"]
mod admission;
#[path = "support/current_account.rs"]
mod current_account;
use current_account::Account;
#[path = "mailbox_request_contract/receipt_policy.rs"]
mod receipt_policy;

const ALICE: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const BOB: &str = "legal winner thank year wave sausage worth useful legal winner thank yellow";

fn finalize(decision: &hub_app::AcceptedFriendRequest) -> FinalizedArtifactAuthorityEvidence {
    let mut sequence = ArtifactAuthorityPageSequence::new(&decision.decision.authority).unwrap();
    decision
        .authority_plan
        .for_each_page(|page| sequence.accept_page(page).unwrap())
        .unwrap();
    sequence.accept_eof().unwrap();
    sequence.finalize().unwrap()
}

#[tokio::test]
async fn requested_nodes_install_no_ticket_and_only_a_matching_decision_establishes_consent() {
    let alice = Account::new(ALICE, 11);
    let bob = Account::new(BOB, 22);
    alice.knows(&bob);
    bob.knows(&alice);
    let requested = alice
        .app
        .friend_authoring()
        .request(
            alice.device.as_ref(),
            alice.app.current_manifest_authority(alice.id).unwrap(),
            &alice.card,
            &bob.card,
            FriendDisplayName::new("Alice".to_owned()).unwrap(),
            1000,
            &mut Entropy(130),
        )
        .unwrap();
    assert_eq!(alice.state(bob.id), Some(ContactState::PENDING));
    assert!(
        bob.app
            .store()
            .mailbox()
            .load_ticket(bob.id, alice.id)
            .unwrap()
            .is_none()
    );
    let result = admission::admit(
        Arc::clone(&bob.app),
        &bob.device,
        &requested.request,
        &alice.operations,
        1100,
    )
    .await
    .unwrap();
    assert!(matches!(
        result,
        Some(hub_app::mailbox_next::request_admission::RequestAdmission::Published { .. })
    ));
    assert_eq!(bob.state(alice.id), Some(ContactState::PENDING));
    let projected = bob.app.project_account(bob.id, 1100).unwrap();
    let contact = projected
        .contacts
        .iter()
        .find(|contact| contact.account_id == alice.id)
        .unwrap();
    let profile = contact.profile.as_ref().unwrap();
    assert_eq!(profile.display_name, "Alice");
    assert!(!profile.has_avatar);
    assert_eq!(profile.photo_hash, None);
    assert!(bob.app.profile_avatar(alice.id).unwrap().is_none());
    assert!(
        bob.app
            .store()
            .mailbox()
            .load_ticket(bob.id, alice.id)
            .unwrap()
            .is_none()
    );
    let accepted = bob
        .app
        .friend_authoring()
        .accept(
            bob.device.as_ref(),
            bob.app.current_manifest_authority(bob.id).unwrap(),
            &bob.card,
            alice.id,
            requested.request_id,
            1200,
            &mut Entropy(140),
        )
        .unwrap();
    assert_eq!(bob.state(alice.id), Some(ContactState::ACCEPTED));
    assert_eq!(alice.state(bob.id), Some(ContactState::PENDING));
    assert!(
        bob.app
            .store()
            .mailbox()
            .load_ticket(bob.id, alice.id)
            .unwrap()
            .is_some()
    );
    let authority = finalize(&accepted);
    let ingress = FriendRequestIngress::new_with_authority(
        Arc::clone(&alice.app),
        Arc::clone(&alice.device),
        alice.app.current_manifest_authority(alice.id).unwrap(),
    )
    .unwrap();
    ingress
        .receive_from_mailbox_with_finalized_authority(
            FriendControlBody::decision(accepted.decision.clone()),
            &authority,
        )
        .unwrap();
    assert_eq!(alice.state(bob.id), Some(ContactState::ACCEPTED));
    // The decision carries consent. The later TicketExchange still owns Alice's reply capability.
    assert!(
        alice
            .app
            .store()
            .mailbox()
            .load_ticket(alice.id, bob.id)
            .unwrap()
            .is_none()
    );

    let without_request = Account::new(ALICE, 11);
    without_request.knows(&bob);
    let ingress = FriendRequestIngress::new_with_authority(
        Arc::clone(&without_request.app),
        Arc::clone(&without_request.device),
        without_request
            .app
            .current_manifest_authority(without_request.id)
            .unwrap(),
    )
    .unwrap();
    let _ = ingress.receive_from_mailbox_with_finalized_authority(
        FriendControlBody::decision(accepted.decision),
        &authority,
    );
    assert_ne!(without_request.state(bob.id), Some(ContactState::ACCEPTED));
    assert!(
        without_request
            .app
            .store()
            .mailbox()
            .load_ticket(without_request.id, bob.id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn current_discovery_uses_verified_advanced_components_without_replacing_the_live_card() {
    let alice = Account::new(ALICE, 33);
    let first = alice
        .app
        .current_friend_invite(&alice.device, "Alice")
        .unwrap();
    assert_eq!(
        first.discovery().unwrap().bootstrap.decode().unwrap().epoch,
        1
    );
    alice.advance_epoch(2);
    let next = alice
        .app
        .current_friend_invite(&alice.device, "Alice")
        .unwrap();
    let discovery = next.discovery().unwrap();
    assert_eq!(discovery.bootstrap.decode().unwrap().epoch, 2);
    assert!(discovery.authority.decode().unwrap().is_latest());
    assert_ne!(first.discovery_bytes(), next.discovery_bytes());
    hub_crypto::mailbox_next::verify_bootstrap_access(
        alice.id,
        &discovery.bootstrap.decode().unwrap(),
        &discovery.authority.decode().unwrap(),
        |_| Some(hub_store::mailbox_next::test_support::owner_service().public_key()),
    )
    .unwrap();
    assert_eq!(
        alice
            .app
            .store()
            .hub_cards()
            .local_route_for_authority_refresh(alice.id)
            .unwrap(),
        Some(alice.card)
    );
}

#[test]
fn creator_retry_keeps_the_original_signed_node_and_delivery_deadline() {
    let alice = Account::new(ALICE, 51);
    let bob = Account::new(BOB, 61);
    alice.knows(&bob);
    let first = alice
        .app
        .friend_authoring()
        .request(
            alice.device.as_ref(),
            alice.app.current_manifest_authority(alice.id).unwrap(),
            &alice.card,
            &bob.card,
            FriendDisplayName::new("Alice".into()).unwrap(),
            1000,
            &mut Entropy(81),
        )
        .unwrap();
    let retry = alice
        .app
        .friend_authoring()
        .request(
            alice.device.as_ref(),
            alice.app.current_manifest_authority(alice.id).unwrap(),
            &alice.card,
            &bob.card,
            FriendDisplayName::new("Later display name".into()).unwrap(),
            2000,
            &mut Entropy(91),
        )
        .unwrap();
    assert_eq!(first.node, retry.node);
    assert_eq!(first.request_id, retry.request_id);
    assert_eq!(
        first.request.request.as_bytes(),
        retry.request.request.as_bytes()
    );
    assert_eq!(first.intent.seed, retry.intent.seed);
    assert_eq!(first.intent.not_after, retry.intent.not_after);
    assert_eq!(alice.state(bob.id), Some(ContactState::PENDING));
    assert!(
        alice
            .app
            .store()
            .mailbox()
            .load_ticket(alice.id, bob.id)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn unavailable_local_transports_leave_a_durable_request_without_packet_or_receipt_ids() {
    let alice = Account::new(ALICE, 91);
    let bob = Account::new(BOB, 101);
    alice.knows(&bob);
    let node = alice
        .app
        .unlock_local_device_password(
            &hub_crypto::VaultPassword::new("current-first-contact-fixture"),
            1000,
        )
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    let delivered = hub_app::send_friend_request(
        &alice.app,
        &node,
        &bob.card,
        FriendDisplayName::new("Alice".to_owned()).unwrap(),
        None,
        1000,
    )
    .await
    .unwrap();
    node.shutdown().await;
    assert_eq!(delivered.delivery_id, None);
    assert_eq!(delivered.packet_id, None);
    assert_eq!(delivered.path, hub_app::FriendDeliveryPath::Deferred);
    assert_eq!(alice.state(bob.id), Some(ContactState::PENDING));
    let intent = alice
        .app
        .store()
        .mailbox()
        .request_intent(alice.id, *delivered.request_id.as_bytes())
        .unwrap()
        .unwrap();
    assert_eq!(intent.request.decode().unwrap().recipient, bob.id);
    assert!(
        alice
            .app
            .store()
            .mailbox()
            .load_ticket(alice.id, bob.id)
            .unwrap()
            .is_none()
    );
    assert!(
        bob.app
            .store()
            .mailbox()
            .load_ticket(bob.id, alice.id)
            .unwrap()
            .is_none()
    );
}
