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
use hub_store::mailbox::test_support::Entropy;
use std::sync::Arc;
#[path = "support/request_admission.rs"]
mod admission;
#[path = "support/current_account.rs"]
mod current_account;
#[path = "mailbox_request_contract/independent.rs"]
mod independent;
use current_account::{Account, mailbox_request};
#[path = "mailbox_request_contract/ownership.rs"]
mod ownership;
#[path = "support/paired_account.rs"]
mod paired;
#[path = "mailbox_request_contract/receipt_policy.rs"]
mod receipt_policy;
#[path = "mailbox_request_contract/renewal.rs"]
mod renewal;
#[path = "mailbox_request_contract/revocation.rs"]
mod revocation;
#[path = "mailbox_request_contract/siblings.rs"]
mod siblings;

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
    let requested = mailbox_request(&alice, &bob, "Alice", 1000, 130);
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
        Some(hub_app::mailbox::request_admission::RequestAdmission::Published { .. })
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
fn unpublished_discovery_advances_while_only_a_direct_invite_is_exposed() {
    let alice = Account::new(ALICE, 33);
    let current = || {
        hub_app::mailbox::codes::own_discovery(alice.app.store(), alice.id, "Alice", |_| {
            Some(hub_store::mailbox::test_support::owner_service().public_key())
        })
        .unwrap()
    };
    let first = current();
    assert_eq!(
        first.mailbox().unwrap().bootstrap.decode().unwrap().epoch,
        1
    );
    current_account::setup::advance_epoch(
        &alice.app,
        &alice.mnemonic,
        &alice.device,
        &alice.operations,
        2,
    );
    let discovery = current();
    assert_eq!(
        discovery
            .mailbox()
            .unwrap()
            .bootstrap
            .decode()
            .unwrap()
            .epoch,
        2
    );
    assert!(
        discovery
            .mailbox()
            .unwrap()
            .authority
            .decode()
            .unwrap()
            .is_latest()
    );
    assert_ne!(
        hub_core::codec::encode_canonical_body(&first).unwrap(),
        hub_core::codec::encode_canonical_body(&discovery).unwrap()
    );
    let direct = alice
        .app
        .current_friend_invite(&alice.device, "Alice")
        .unwrap()
        .discovery()
        .unwrap();
    assert!(direct.ext.direct_card.is_some());
    assert!(direct.ext.mailbox.is_none());
    hub_crypto::mailbox::verify_bootstrap_access(
        alice.id,
        &discovery.mailbox().unwrap().bootstrap.decode().unwrap(),
        &discovery.mailbox().unwrap().authority.decode().unwrap(),
        |_| Some(hub_store::mailbox::test_support::owner_service().public_key()),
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
    assert_eq!(delivered.path, hub_app::FriendDeliveryPath::DirectOnly);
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
