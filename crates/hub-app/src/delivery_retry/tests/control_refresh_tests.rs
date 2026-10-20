//! Test round 1, N3: a friend request or decision queued before its recipient
//! changed manifest is re-encrypted for the new manifest, keeping its original
//! relationship event and request id, without an accepted contact.

mod missing_source_tests;
mod sibling_convergence_tests;

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use super::super::{DeliveryManifestRefreshContext, DeliveryRetryBatch, DeliveryRetryTarget};
use super::relationship_fence_tests::{
    LOCAL_MNEMONIC, PEER_MNEMONIC, RelationshipAccountFixture, finalized_authority,
    install_local_account, retry_test_time,
};
use super::{PatternEntropy, counting_send_hook};
use crate::{FriendRequestIngress, HubApp};
use hub_core::{
    codec::decode_canonical_body,
    friend::{FriendDecisionPayload, FriendDisplayName, FriendRequestBody},
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof},
    wire::{ContactState, FriendDecisionKind, PacketKind, WireVersion},
};
use hub_crypto::{CryptoError, DeviceKeyBundle, decrypt_packet};
use hub_net::{EndpointConfig, EndpointMode, FriendControlBody, IrohEndpointAddr, IrohSecretKey};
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
            account.proof.manifest.id_body.mailbox_inbox_id,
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
        manifest: governance.authority_snapshot().unwrap().manifest().clone(),
        governance_operations: GovernanceProofOperations::new(operations.clone()).unwrap(),
        checkpoint: None,
    };
    assert_eq!(account.proof.manifest.id_body.active_devices.len(), 2);
    if let Some(app) = app {
        app.store()
            .governance()
            .append(&second, &[first.unsigned.governance_op_id])
            .unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&account.proof.manifest, &operations)
            .unwrap();
        app.persist_validated_manifest(&catalog, account.proof.manifest.manifest_id)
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
        peer.proof.manifest.manifest_id
    );
}

#[tokio::test]
async fn queued_friend_request_reaches_a_recipient_that_added_a_device() {
    let sender = RelationshipAccountFixture::new(LOCAL_MNEMONIC, 101);
    let mut recipient = RelationshipAccountFixture::new(PEER_MNEMONIC, 81);
    let sender_account = sender.root.account_id();
    let recipient_account = recipient.root.account_id();
    let sender_directory = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_directory.path())).unwrap());
    install_local_account(&sender_app, &sender);
    let recipient_directory = tempfile::tempdir().unwrap();
    let recipient_app = Arc::new(HubApp::open(Some(recipient_directory.path())).unwrap());
    install_local_account(&recipient_app, &recipient);
    let requested = sender_app
        .friend_authoring()
        .request(
            Arc::clone(&sender.device),
            sender_app
                .current_manifest_authority(sender_account)
                .unwrap(),
            &sender.card(),
            &recipient.card(),
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            None,
            1_000,
            &mut PatternEntropy(151),
        )
        .unwrap();
    let queued = requested.delivery;
    let delivery_id = queued.envelope.delivery_id;

    let second_device = add_device(&mut recipient, Some(&recipient_app), 161);
    // The queued request names the old manifest, which the recipient no
    // longer opens: without a refresh it is rejected on every retry.
    assert!(matches!(
        decrypt_packet(
            &recipient.device,
            &recipient.proof.manifest,
            &sender.proof.manifest,
            &queued.envelope,
        ),
        Err(CryptoError::SelectorMismatch)
    ));
    learn_current_card(&sender_app, sender_account, &recipient);

    let endpoint = EndpointConfig::new(sender.endpoint_secret.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let destination = IrohEndpointAddr::new(recipient.endpoint_secret.public());
    let target = DeliveryRetryTarget {
        destination: &destination,
        mailbox: None,
        local_device: sender.device.as_ref(),
        local_account: sender_account,
        peer_account: recipient_account,
    };
    let refresh = DeliveryManifestRefreshContext::new(
        Arc::clone(&sender_app),
        target,
        Arc::clone(&sender.device),
        recipient.device.device_id(),
        recipient.device.generation(),
    )
    .unwrap();
    let direct_sends = Arc::new(AtomicUsize::new(0));
    let report = sender_app
        .delivery_retry()
        .with_direct_send_hook(counting_send_hook(Arc::clone(&direct_sends)))
        .flush_route_configured(
            &endpoint,
            target,
            Some(&refresh),
            DeliveryRetryBatch::route(10, 100, true),
        )
        .await
        .unwrap();

    assert_eq!(report.attempted, 1);
    assert_eq!(report.deferred, 1);
    assert!(direct_sends.load(Ordering::Acquire) > 0);
    let refreshed = sender_app
        .store()
        .outbox()
        .get(delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(refreshed.state, OutboxState::Pending);
    assert_eq!(refreshed.envelope.kind, PacketKind::FRIEND_REQUEST);
    assert_eq!(refreshed.envelope.delivery_revision, 1);
    assert_eq!(
        refreshed.envelope.recipient_manifest_id,
        recipient.proof.manifest.manifest_id
    );
    assert_eq!(refreshed.envelope.recipient_key_slots.len(), 2);
    assert_eq!(
        refreshed.envelope.created_at_ms,
        queued.envelope.created_at_ms
    );
    decrypt_packet(
        &second_device,
        &recipient.proof.manifest,
        &sender.proof.manifest,
        &refreshed.envelope,
    )
    .unwrap();

    let authority = sender_app
        .prepare_packet_authority(&refreshed.envelope, sender.device.as_ref())
        .unwrap();
    let finalized = finalized_authority(&authority.carrier, &authority.page_plan);
    FriendRequestIngress::with_clock(
        Arc::clone(&recipient_app),
        Arc::clone(&recipient.device),
        recipient.proof_bytes(),
        retry_test_time,
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(
        FriendControlBody::Request(FriendRequestBody {
            ext: Default::default(),
            version: WireVersion::new(),
            authority: authority.carrier,
            packet: refreshed.envelope,
        }),
        &finalized,
    )
    .unwrap();
    let checkpoint = recipient_app
        .store()
        .account_views()
        .load_current_checkpoint(recipient_account)
        .unwrap()
        .unwrap();
    let contact = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == sender_account)
        .unwrap();
    assert_eq!(contact.state, ContactState::PENDING);
    assert_eq!(contact.request_id, Some(requested.request_id));
    assert_eq!(
        contact.requested.as_ref().unwrap().event_id,
        requested.event.unsigned.event_id
    );
    endpoint.close().await;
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
            None,
            1_000,
            &mut PatternEntropy(151),
        )
        .unwrap();
    let request_authority =
        finalized_authority(&requested.request.authority, &requested.authority_plan);
    FriendRequestIngress::with_clock(
        Arc::clone(&remover_app),
        Arc::clone(&remover.device),
        remover.proof_bytes(),
        retry_test_time,
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(
        FriendControlBody::Request(requested.request),
        &request_authority,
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
        .load_current_checkpoint(remover_account)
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
            &requester.proof.manifest,
            &remover.proof.manifest,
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
        requester.proof.manifest.manifest_id
    );
    let plaintext = decrypt_packet(
        &second_device,
        &requester.proof.manifest,
        &remover.proof.manifest,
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

mod pending_request_tests;

mod owned_removal_tests;
