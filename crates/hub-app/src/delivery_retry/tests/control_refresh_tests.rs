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
