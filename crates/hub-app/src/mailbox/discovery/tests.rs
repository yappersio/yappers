//! Actual paged authority installs a verified compact card in an independent receiver.
#![allow(clippy::unwrap_used, clippy::panic)]
use super::*;
use crate::mailbox::acquisition::{
    AcquisitionCoordinator,
    tests::fixture::{latest, publication},
};
use hub_store::mailbox::test_support::{Entropy, Fixture};

#[tokio::test]
async fn complete_latest_authority_installs_a_compact_card_without_accepting_a_friend() {
    let sender = Fixture::with_accounts(11, 22, false);
    let receiver = Fixture::with_accounts(22, 11, false);
    let local = receiver.local.account();
    let peer = sender.local.account();
    let store = Arc::new(receiver.store);
    let (source, locator) = publication(&sender);
    let turn = AcquisitionCoordinator::new()
        .opportunity(
            Arc::clone(&store),
            latest(local, peer, locator, None),
            &[source],
            1000,
            &mut Entropy(10),
        )
        .await
        .unwrap();
    let AcquisitionState::Latest(latest) = turn.state else {
        panic!("complete latest authority")
    };
    let (card, _) = install(&store, local, *latest).unwrap();
    assert_eq!(card.card().unsigned.account_id, peer);
    assert!(card.card().unsigned.inline_manifest_proof.is_none());
    assert_eq!(
        store
            .mailbox()
            .load_control_authority(local, peer)
            .unwrap()
            .unwrap()
            .manifest()
            .unwrap(),
        sender.local.manifest()
    );
    assert!(store.hub_cards().current(peer).unwrap().is_some());
    // Discovery/card import supplies routing, not the user's relationship action.
    let checkpoint = store
        .account_views()
        .materialize_current_checkpoint(local)
        .unwrap();
    assert!(checkpoint.is_none_or(|view| view.snapshot.id_body.contacts.as_slice().is_empty()));
}

#[test]
fn continuation_identity_is_stable_and_scoped_to_exact_discovery_and_local_account() {
    let local = AccountId::from_bytes([1; 32]);
    let other = AccountId::from_bytes([2; 32]);
    let first = attempt_id(local, b"exact signed discovery");
    assert_ne!(first, [0; 16]);
    assert_eq!(first, attempt_id(local, b"exact signed discovery"));
    assert_ne!(first, attempt_id(other, b"exact signed discovery"));
    assert_ne!(first, attempt_id(local, b"changed signed discovery"));
}

#[tokio::test]
async fn complete_import_retains_exact_request_discovery_without_accepting_the_peer() {
    use hub_store::mailbox::test_support::{install_receive_grants, owner_service};
    let sender = Fixture::with_accounts(11, 22, false);
    install_receive_grants(&sender);
    let receiver = Fixture::with_accounts(22, 11, false);
    let local = receiver.local.account();
    let peer = sender.local.account();
    let discovery = super::super::codes::own_discovery(&sender.store, peer, "Sender", |_| {
        Some(owner_service().public_key())
    })
    .unwrap();
    let exact = CanonicalBytes::from_value(&discovery).unwrap();
    let store = Arc::new(receiver.store);
    let (source, locator) = publication(&sender);
    let turn = AcquisitionCoordinator::new()
        .opportunity(
            Arc::clone(&store),
            latest(local, peer, locator, None),
            &[source],
            1000,
            &mut Entropy(21),
        )
        .await
        .unwrap();
    let AcquisitionState::Latest(latest) = turn.state else {
        panic!("complete latest authority");
    };
    install_discovery(&store, local, *latest, &exact, |_| {
        Some(owner_service().public_key())
    })
    .unwrap();
    assert_eq!(
        store
            .mailbox()
            .request_discovery(local, peer)
            .unwrap()
            .unwrap()
            .as_bytes(),
        exact.as_bytes()
    );
    assert!(store.mailbox().load_ticket(local, peer).unwrap().is_none());
    assert!(
        !store
            .account_views()
            .accepted_contact_since_published(local, peer)
            .unwrap()
    );
}

#[tokio::test]
async fn a_retained_latest_record_cannot_restore_a_locally_known_revoked_signer() {
    let sender = Fixture::with_accounts(11, 22, false);
    let receiver = Fixture::with_accounts(22, 11, false);
    let local = receiver.local.account();
    let peer = sender.local.account();
    let store = Arc::new(receiver.store);
    let (mut source, locator) = publication(&sender);
    let mut head = source.head.decode().unwrap();
    head.revision = u64::MAX;
    source.head = CanonicalBytes::from_value(&head).unwrap();
    let empty_lanes = hub_core::relationship_smt::RelationshipLaneMap::from_heads(&[]).unwrap();
    let revoked = sender
        .local
        .root
        .revoke_device_with_lanes(
            sender.local.device.device_id(),
            sender.local.device.generation(),
            0,
            None,
            empty_lanes.root(),
            None,
            hub_core::governance::GovernanceRefs::new(
                sender.local.authority.governance_heads().to_vec(),
            )
            .unwrap(),
            2,
            1,
        )
        .unwrap();
    let mut operations = sender.local.authority.operations().to_vec();
    operations.push(revoked);
    let newer = hub_viewbase::ValidatedMailboxAuthority::validate(peer, operations).unwrap();
    let fingerprint = newer.fingerprint();
    let prepared = store
        .mailbox()
        .prepare_control_authority(local, newer)
        .unwrap();
    store.mailbox().install_control_authority(prepared).unwrap();
    let turn = AcquisitionCoordinator::new()
        .opportunity(
            Arc::clone(&store),
            latest(local, peer, locator, None),
            &[source],
            1000,
            &mut Entropy(20),
        )
        .await
        .unwrap();
    let AcquisitionState::Latest(latest) = turn.state else {
        panic!("complete signed record")
    };
    assert!(install(&store, local, *latest).is_err());
    assert_eq!(
        store
            .mailbox()
            .load_control_authority(local, peer)
            .unwrap()
            .unwrap()
            .fingerprint(),
        fingerprint
    );
    assert!(store.hub_cards().current(peer).unwrap().is_none());
}
