//! Queued decisions preserve their signed relationship event across recipient manifest changes.

use std::sync::Arc;

use super::PatternEntropy;
use super::relationship_fence_tests::{
    LOCAL_MNEMONIC, PEER_MNEMONIC, RelationshipAccountFixture, install_local_account,
};
use crate::HubApp;
use hub_core::{
    codec::decode_canonical_body,
    friend::{FriendDecisionPayload, FriendDisplayName},
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof},
    wire::{ContactState, FriendDecisionKind, PacketKind, WireVersion},
};
use hub_crypto::{CryptoError, DeviceKeyBundle, decrypt_packet};
use hub_net::IrohSecretKey;
use hub_store::OutboxState;
use hub_viewbase::{ManifestCatalog, validate_complete_governance};

/// Authorizes a second device for `account`, whose app is `app` when it runs
/// one, and returns the device; `account.proof` then proves the new manifest.
fn add_device(
    account: &mut RelationshipAccountFixture,
    app: Option<&HubApp>,
    marker: u8,
) -> DeviceKeyBundle {
    let account_id = account.root.account_id();
    let first = account.proof.governance_operations.as_slice()[0].clone();
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
    let endpoint = IrohSecretKey::from_bytes(&[marker.wrapping_add(1); 32]).public();
    let second = account
        .root
        .authorize_device(
            &device,
            IrohEndpointId::from_bytes(*endpoint.as_bytes()),
            GovernanceRefs::new(vec![first.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let mut operations = vec![first.clone(), second.clone()];
    operations.sort_unstable_by_key(|operation| operation.unsigned.governance_op_id);
    let governance = validate_complete_governance(account_id, &operations).unwrap();
    account.proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(
            &(governance.authority_snapshot().unwrap().manifest().clone()),
        )
        .expect("canonical manifest fixture"),
        governance_operations: GovernanceProofOperations::new(operations.clone()).unwrap(),
        checkpoint: None,
    };
    assert_eq!(
        account
            .proof
            .manifest
            .decode()
            .unwrap()
            .id_body
            .active_devices
            .len(),
        2
    );
    if let Some(app) = app {
        app.store()
            .governance()
            .append(&second, &[first.unsigned.governance_op_id])
            .unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&account.proof.manifest.decode().unwrap(), &operations)
            .unwrap();
        app.persist_validated_manifest(
            &catalog,
            account.proof.manifest.decode().unwrap().manifest_id,
        )
        .unwrap();
        app.rebuild_account_view(account_id).unwrap();
    }
    device
}

/// `local_account` learns `peer`'s current HubCard, as a device does from a
/// fetched card, and holds it as the peer's current route.
fn learn_current_card(app: &HubApp, local_account: AccountId, peer: &RelationshipAccountFixture) {
    app.import_contact_hub_card(local_account, &peer.card())
        .unwrap();
    assert_eq!(
        app.store()
            .hub_cards()
            .current(peer.root.account_id())
            .unwrap()
            .unwrap()
            .manifest_id(),
        peer.proof.manifest.decode().unwrap().manifest_id
    );
}

#[tokio::test]
async fn queued_friend_removal_refreshes_without_an_accepted_contact() {
    let mut requester = RelationshipAccountFixture::new(LOCAL_MNEMONIC, 101);
    let remover = RelationshipAccountFixture::new(PEER_MNEMONIC, 81);
    let requester_account = requester.root.account_id();
    let remover_account = remover.root.account_id();
    let requester_directory = tempfile::tempdir().unwrap();
    let requester_app = Arc::new(HubApp::open(Some(requester_directory.path())).unwrap());
    install_local_account(&requester_app, &requester);
    let remover_directory = tempfile::tempdir().unwrap();
    let remover_app = Arc::new(HubApp::open(Some(remover_directory.path())).unwrap());
    install_local_account(&remover_app, &remover);
    crate::friend_test_support::know_peer(&requester_app, &remover_app);
    let requested = requester_app
        .friend_authoring()
        .request(
            Arc::clone(&requester.device),
            requester_app
                .current_manifest_authority(requester_account)
                .unwrap(),
            &requester.card(),
            &remover.card(),
            FriendDisplayName::new("Requester".to_owned()).unwrap(),
            1_000,
            &mut PatternEntropy(151),
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &remover_app,
        &remover.device,
        &requested.request,
        requester_app
            .current_manifest_authority(requested.request.request.decode().unwrap().sender)
            .unwrap()
            .operations(),
        requested
            .request
            .request
            .decode()
            .unwrap()
            .created_at
            .saturating_add(1),
    )
    .unwrap();
    remover_app
        .friend_authoring()
        .accept(
            Arc::clone(&remover.device),
            remover_app
                .current_manifest_authority(remover_account)
                .unwrap(),
            &remover.card(),
            requester_account,
            requested.request_id,
            2_500,
            &mut PatternEntropy(131),
        )
        .unwrap();
    let mut ended = remover_app
        .friend_authoring()
        .end_friendship(
            Arc::clone(&remover.device),
            remover_app
                .current_manifest_authority(remover_account)
                .unwrap(),
            &remover.card(),
            requester_account,
            3_000,
            &mut PatternEntropy(141),
        )
        .unwrap();
    assert_eq!(ended.len(), 1);
    let removal = ended.remove(0);
    let checkpoint = remover_app
        .store()
        .account_views()
        .materialize_current_checkpoint(remover_account)
        .unwrap()
        .unwrap();
    let contact = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == requester_account);
    assert!(contact.is_none_or(|contact| contact.state != ContactState::ACCEPTED));

    let second_device = add_device(&mut requester, None, 171);
    assert!(matches!(
        decrypt_packet(
            &requester.device,
            &requester.proof.manifest.decode().unwrap(),
            &remover.proof.manifest.decode().unwrap(),
            &removal.delivery.envelope,
        ),
        Err(CryptoError::SelectorMismatch)
    ));
    learn_current_card(&remover_app, remover_account, &requester);
    let refreshed = remover_app
        .friend_packet_authoring()
        .refresh_stale_recipient_manifest(
            Arc::clone(&remover.device),
            remover_app
                .current_manifest_authority(remover_account)
                .unwrap(),
            removal.delivery.envelope.delivery_id,
            &mut PatternEntropy(211),
        )
        .await
        .unwrap()
        .unwrap();

    assert_eq!(refreshed.state, OutboxState::Pending);
    assert_eq!(refreshed.envelope.kind, PacketKind::FRIEND_DECISION);
    assert_eq!(refreshed.envelope.delivery_revision, 1);
    assert_eq!(
        refreshed.envelope.recipient_manifest_id,
        requester.proof.manifest.decode().unwrap().manifest_id
    );
    let plaintext = decrypt_packet(
        &second_device,
        &requester.proof.manifest.decode().unwrap(),
        &remover.proof.manifest.decode().unwrap(),
        &refreshed.envelope,
    )
    .unwrap();
    let payload = decode_canonical_body::<FriendDecisionPayload>(&plaintext).unwrap();
    assert_eq!(payload.decision_kind, FriendDecisionKind::REMOVED);
    assert_eq!(payload.request_id, requested.request_id);
    assert_eq!(
        payload.target_event().unwrap().unsigned.event_id,
        removal.event.unsigned.event_id
    );
    assert!(
        remover_app
            .friend_packet_authoring()
            .refresh_stale_recipient_manifest(
                Arc::clone(&remover.device),
                remover_app
                    .current_manifest_authority(remover_account)
                    .unwrap(),
                removal.delivery.envelope.delivery_id,
                &mut PatternEntropy(221),
            )
            .await
            .unwrap()
            .is_none()
    );
}

mod owned_removal_tests;

/// The route order of what a remover queues to the requester: its acceptance, a message sent
/// while they were friends, then the removal. A flush that takes one delivery at a time sends a
/// friend's acceptance ahead of what is queued before it (the peer takes a message only from an
/// accepted contact), but a removal keeps its place: messages written before it still arrive
/// first, or the peer would refuse them as from a contact it no longer holds.
#[tokio::test]
async fn messages_queued_before_a_removal_reach_the_peer_first() {
    use std::sync::Mutex;

    use super::super::{DeliveryRetry, DeliveryRetryBatch, DeliveryRetryTarget};
    use hub_core::wire::ContentType;
    use hub_net::{EndpointConfig, EndpointMode};

    let requester = RelationshipAccountFixture::new(LOCAL_MNEMONIC, 102);
    let remover = RelationshipAccountFixture::new(PEER_MNEMONIC, 82);
    let requester_account = requester.root.account_id();
    let remover_account = remover.root.account_id();
    let requester_directory = tempfile::tempdir().unwrap();
    let requester_app = Arc::new(HubApp::open(Some(requester_directory.path())).unwrap());
    install_local_account(&requester_app, &requester);
    let remover_directory = tempfile::tempdir().unwrap();
    let remover_app = Arc::new(HubApp::open(Some(remover_directory.path())).unwrap());
    install_local_account(&remover_app, &remover);
    crate::friend_test_support::know_peer(&requester_app, &remover_app);
    let requested = requester_app
        .friend_authoring()
        .request(
            Arc::clone(&requester.device),
            requester_app
                .current_manifest_authority(requester_account)
                .unwrap(),
            &requester.card(),
            &remover.card(),
            FriendDisplayName::new("Requester".to_owned()).unwrap(),
            1_000,
            &mut PatternEntropy(152),
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &remover_app,
        &remover.device,
        &requested.request,
        requester_app
            .current_manifest_authority(requester_account)
            .unwrap()
            .operations(),
        requested
            .request
            .request
            .decode()
            .unwrap()
            .created_at
            .saturating_add(1),
    )
    .unwrap();
    let accepted = remover_app
        .friend_authoring()
        .accept(
            Arc::clone(&remover.device),
            remover_app
                .current_manifest_authority(remover_account)
                .unwrap(),
            &remover.card(),
            requester_account,
            requested.request_id,
            2_500,
            &mut PatternEntropy(132),
        )
        .unwrap();
    let message = remover_app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&remover.device),
            remover_app
                .current_manifest_authority(remover_account)
                .unwrap(),
            requester_account,
            ContentType::new("application/octet-stream".to_owned()).unwrap(),
            b"written before the removal",
            2_800,
            &mut PatternEntropy(162),
        )
        .unwrap();
    let removal = remover_app
        .friend_authoring()
        .end_friendship(
            Arc::clone(&remover.device),
            remover_app
                .current_manifest_authority(remover_account)
                .unwrap(),
            &remover.card(),
            requester_account,
            3_000,
            &mut PatternEntropy(142),
        )
        .unwrap()
        .remove(0);
    let acceptance = accepted.delivery.envelope.delivery_id;
    let message = message.envelope.delivery_id;
    let removal = removal.delivery.envelope.delivery_id;

    let route = remover_app
        .store()
        .outbox()
        .pending_due_for_route(u64::MAX, remover_account, requester_account, 10)
        .unwrap();
    let readable = |id| {
        let delivery = route
            .iter()
            .find(|delivery| delivery.envelope.delivery_id == id)
            .unwrap();
        DeliveryRetry::is_own_acceptance(&remover_app, &remover.device, remover_account, delivery)
    };
    assert!(readable(acceptance), "the acceptance reads as one");
    assert!(!readable(removal), "a removal is no acceptance");
    assert!(!readable(message), "a message is no acceptance");

    let endpoint = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[83; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let destination = endpoint.addr();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&sent);
    remover_app
        .delivery_retry()
        .with_direct_send_hook(Arc::new(
            move |_: hub_net::IrohEndpointAddr, envelope: &hub_core::packet::PacketEnvelope| {
                recorded.lock().unwrap().push(envelope.delivery_id);
                Box::pin(std::future::ready(Ok(None)))
            },
        ))
        .with_contact_acceptance_hook(Arc::new(|_, _| true))
        .flush_route_configured(
            &endpoint,
            DeliveryRetryTarget {
                destination: &destination,
                mailbox: None,
                local_device: remover.device.as_ref(),
                local_account: remover_account,
                peer_account: requester_account,
            },
            None,
            DeliveryRetryBatch::route(10, 10, true),
        )
        .await
        .unwrap();
    let sent = sent.lock().unwrap().clone();
    let position = |id| sent.iter().position(|sent| *sent == id);
    assert_eq!(position(acceptance), Some(0), "sent: {sent:?}");
    assert!(
        position(message)
            .is_some_and(|message| position(removal).is_none_or(|removal| message < removal)),
        "the message went after the removal or not at all: {sent:?}"
    );
    endpoint.close().await;
}

/// Never-brick R6 (review 2026-11-30): only a friend removal ends unsent after its lifetime, so
/// a pair whose friend is gone can retire; an acceptance never does, so a friend offline past
/// the lifetime still completes the friendship when it returns.
#[tokio::test]
async fn only_a_removal_expires_unsent_after_its_lifetime() {
    let requester = RelationshipAccountFixture::new(LOCAL_MNEMONIC, 101);
    let remover = RelationshipAccountFixture::new(PEER_MNEMONIC, 81);
    let requester_account = requester.root.account_id();
    let remover_account = remover.root.account_id();
    let requester_directory = tempfile::tempdir().unwrap();
    let requester_app = Arc::new(HubApp::open(Some(requester_directory.path())).unwrap());
    install_local_account(&requester_app, &requester);
    let remover_directory = tempfile::tempdir().unwrap();
    let remover_app = Arc::new(HubApp::open(Some(remover_directory.path())).unwrap());
    install_local_account(&remover_app, &remover);
    crate::friend_test_support::know_peer(&requester_app, &remover_app);
    let requested = requester_app
        .friend_authoring()
        .request(
            Arc::clone(&requester.device),
            requester_app
                .current_manifest_authority(requester_account)
                .unwrap(),
            &requester.card(),
            &remover.card(),
            FriendDisplayName::new("Requester".to_owned()).unwrap(),
            1_000,
            &mut PatternEntropy(151),
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &remover_app,
        &remover.device,
        &requested.request,
        requester_app
            .current_manifest_authority(requested.request.request.decode().unwrap().sender)
            .unwrap()
            .operations(),
        requested
            .request
            .request
            .decode()
            .unwrap()
            .created_at
            .saturating_add(1),
    )
    .unwrap();
    let accepted = remover_app
        .friend_authoring()
        .accept(
            Arc::clone(&remover.device),
            remover_app
                .current_manifest_authority(remover_account)
                .unwrap(),
            &remover.card(),
            requester_account,
            requested.request_id,
            2_500,
            &mut PatternEntropy(131),
        )
        .unwrap();
    let mut ended = remover_app
        .friend_authoring()
        .end_friendship(
            Arc::clone(&remover.device),
            remover_app
                .current_manifest_authority(remover_account)
                .unwrap(),
            &remover.card(),
            requester_account,
            3_000,
            &mut PatternEntropy(141),
        )
        .unwrap();
    let removal = ended.remove(0).delivery;
    let acceptance = accepted.delivery;
    assert_eq!(acceptance.envelope.kind, PacketKind::FRIEND_DECISION);
    assert!(crate::queued_friend_control::is_removal_payload(
        &remover_app,
        &remover.device,
        remover_account,
        &removal,
    ));
    assert!(!crate::queued_friend_control::is_removal_payload(
        &remover_app,
        &remover.device,
        remover_account,
        &acceptance,
    ));
    let outbox = remover_app.store().outbox();
    let lifetime = hub_store::OWNED_FRIEND_DECISION_LIFETIME_MS;
    assert!(
        outbox
            .expire_owned_friend_decision(
                removal.envelope.delivery_id,
                removal.envelope.created_at_ms + lifetime - 1,
            )
            .is_err()
    );
    outbox
        .expire_owned_friend_decision(
            removal.envelope.delivery_id,
            removal.envelope.created_at_ms + lifetime,
        )
        .unwrap();
    assert_eq!(
        outbox
            .status(removal.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Expired
    );
    // The acceptance stays pending however long the peer is away.
    if let Some(status) = outbox.status(acceptance.envelope.delivery_id).unwrap() {
        assert_ne!(status.state, OutboxState::Expired);
    }
}
