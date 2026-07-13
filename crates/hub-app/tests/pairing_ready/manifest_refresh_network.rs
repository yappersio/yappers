use std::sync::Arc;

use super::*;
use hub_app::{ManifestRefreshIngress, ManifestRefreshRoute};
use hub_core::{
    manifest::{DirectAddresses, RelayUrls},
    manifest_refresh::ManifestRefreshRequestUnsigned,
    wire::{Ed25519Signature, FriendSubmissionSecret, ManifestRefreshRequestNonce, WireVersion},
};
use hub_net::{
    EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder, IrohSecretKey,
    ManifestRefreshClient, ManifestRefreshHandler,
};
use hub_viewbase::ManifestCatalog;

fn endpoint_id(secret: &IrohSecretKey) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*secret.public().as_bytes())
}

#[tokio::test]
async fn stale_device_fetches_and_adopts_current_manifest_over_iroh() {
    let first_secret = IrohSecretKey::from_bytes(&[120; 32]);
    let second_secret = IrohSecretKey::from_bytes(&[121; 32]);
    let first_endpoint = endpoint_id(&first_secret);
    let second_endpoint = endpoint_id(&second_secret);
    let fixture = Fixture::new_at(first_endpoint, second_endpoint);

    let third = DeviceKeyBundle::generate(1, &mut PatternEntropy(62)).unwrap();
    let third_authorization = fixture
        .root
        .authorize_device(
            &third,
            binding(&fixture.root, &third, THIRD_ENDPOINT),
            fixture.bundle.manifest.id_body.mailbox_inbox_id,
            fixture.bundle.manifest.id_body.governance_heads.clone(),
            2,
        )
        .unwrap();
    let mut current_governance = fixture.governance.clone();
    current_governance.push(third_authorization);
    let current_manifest = validate_complete_governance(fixture.account_id(), &current_governance)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();

    let responder_directory = tempfile::tempdir().unwrap();
    let responder_app = Arc::new(HubApp::open(Some(responder_directory.path())).unwrap());
    let mut frontier = Vec::new();
    for operation in &current_governance {
        frontier = responder_app
            .store()
            .governance()
            .append(operation, &frontier)
            .unwrap();
    }
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&fixture.bundle.manifest, &fixture.governance)
        .unwrap();
    responder_app
        .store()
        .manifests()
        .put_trusted(
            &catalog
                .validated_manifest(fixture.bundle.manifest.manifest_id)
                .unwrap(),
        )
        .unwrap();
    catalog
        .validate_and_insert(&current_manifest, &current_governance)
        .unwrap();
    responder_app
        .store()
        .manifests()
        .put_trusted(
            &catalog
                .validated_manifest(current_manifest.manifest_id)
                .unwrap(),
        )
        .unwrap();
    responder_app
        .rebuild_current_account_authority(fixture.account_id())
        .unwrap();

    let responder_device = Arc::new(
        DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).expect("deterministic first device"),
    );
    assert_eq!(responder_device.device_id(), fixture.first.device_id());
    let ingress = ManifestRefreshIngress::new(
        Arc::clone(&responder_app),
        responder_device,
        ManifestRefreshRoute::new(
            1,
            IrohEndpointId::from_bytes([90; 32]),
            DirectAddresses::new(Vec::new()).unwrap(),
            RelayUrls::new(Vec::new()).unwrap(),
            FriendSubmissionSecret::from_bytes([91; 16]),
        ),
    );
    let server = EndpointConfig::new(first_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::ManifestRefresh,
            ManifestRefreshHandler::new(ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();

    let requester_directory = tempfile::tempdir().unwrap();
    let requester_app = Arc::new(HubApp::open(Some(requester_directory.path())).unwrap());
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&requester_app, &evidence);
    requester_app
        .complete_pairing_catch_up(fixture.account_id())
        .unwrap();
    requester_app
        .rebuild_current_account_authority(fixture.account_id())
        .unwrap();
    let client = EndpointConfig::new(second_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let mut bad_request = fixture
        .second
        .sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
            version: WireVersion::new(),
            requester_account: fixture.account_id(),
            requester_device_id: fixture.second.device_id(),
            requester_device_generation: fixture.second.generation(),
            requester_manifest_id: fixture.bundle.manifest.manifest_id,
            initiator_endpoint_id: second_endpoint,
            responder_account: fixture.account_id(),
            responder_device_id: fixture.first.device_id(),
            responder_device_generation: fixture.first.generation(),
            responder_endpoint_id: first_endpoint,
            request_nonce: ManifestRefreshRequestNonce::from_bytes([93; 32]),
            limit: 512,
        })
        .unwrap();
    bad_request.requester_signature = Ed25519Signature::from_bytes([92; 64]);
    assert!(
        ManifestRefreshClient::new()
            .fetch(&client, router.endpoint().addr(), &bad_request)
            .await
            .is_err()
    );

    let report = requester_app
        .manifest_refresh()
        .refresh_same_account(
            &client,
            router.endpoint().addr(),
            fixture.account_id(),
            &fixture.second,
            fixture.first.device_id(),
            fixture.first.generation(),
            &mut PatternEntropy(94),
        )
        .await
        .unwrap();
    assert_eq!(report.durable.manifest_id, current_manifest.manifest_id);
    assert_eq!(report.live.manifest_id, current_manifest.manifest_id);
    let routes = requester_app
        .store()
        .hub_cards()
        .mailbox_poll_routes(fixture.account_id(), 2)
        .unwrap()
        .unwrap();
    assert_eq!(
        routes.current().unsigned.mailbox_service_endpoint_id,
        IrohEndpointId::from_bytes([90; 32])
    );
    assert_eq!(
        routes.current().unsigned.friend_submission_secret,
        FriendSubmissionSecret::from_bytes([91; 16])
    );
    assert_eq!(
        routes.current().unsigned.manifest_id,
        current_manifest.manifest_id
    );
    assert!(routes.current().unsigned.inline_manifest_proof.is_none());
    requester_app
        .authorize_sync_peer(
            fixture.account_id(),
            third.device_id(),
            third.generation(),
            THIRD_ENDPOINT,
        )
        .unwrap();
    let ready = requester_app
        .store()
        .pairing_bootstraps()
        .get(fixture.account_id())
        .unwrap()
        .unwrap()
        .ready
        .unwrap();
    assert_eq!(
        ready.writer_authority,
        PairingWriterAuthority::Enabled(current_manifest.manifest_id)
    );

    client.close().await;
    router.shutdown().await.unwrap();
    drop(requester_app);
    let reopened = HubApp::open(Some(requester_directory.path())).unwrap();
    let routes = reopened
        .store()
        .hub_cards()
        .mailbox_poll_routes(fixture.account_id(), 3)
        .unwrap()
        .unwrap();
    assert_eq!(
        routes.current().unsigned.manifest_id,
        current_manifest.manifest_id
    );
    assert_eq!(
        routes.current().unsigned.friend_submission_secret,
        FriendSubmissionSecret::from_bytes([91; 16])
    );
}
