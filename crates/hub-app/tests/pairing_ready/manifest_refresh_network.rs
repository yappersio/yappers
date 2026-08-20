use std::sync::Arc;

use super::*;
use hub_app::{ManifestRefreshIngress, ManifestRefreshRoute};
use hub_core::{
    hub_card::HubCardUnsigned,
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapRequest, HubCardGovernanceBootstrapRequestUnsigned,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
        derive_hub_card_governance_bootstrap_aggregate_closure_byte_count,
        derive_hub_card_governance_bootstrap_request_id, derive_hub_card_hash,
    },
    limits::MANIFEST_PROOF_OPERATIONS,
    manifest::{DirectAddresses, RelayUrls},
    wire::{
        FriendSubmissionSecret, HubCardGovernanceBootstrapPurpose,
        HubCardGovernanceBootstrapRequestNonce, WireVersion,
    },
};
use hub_crypto::verify_hub_card_governance_bootstrap_evidence;
use hub_net::{
    EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder, IrohSecretKey,
    ManifestRefreshClient, ManifestRefreshHandler,
};
use hub_viewbase::validate_hub_card_governance_bootstrap;

fn endpoint_id(secret: &IrohSecretKey) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*secret.public().as_bytes())
}

fn bulky_governance_fixture(
    first_endpoint: IrohEndpointId,
    second_endpoint: IrohEndpointId,
) -> Fixture {
    let mut fixture = Fixture::new_at(
        first_endpoint,
        second_endpoint,
        IrohEndpointSecret::from_bytes([121; 32]),
    );
    let mailbox = fixture.bundle.manifest.id_body.mailbox_inbox_id;
    let mut governance = fixture.governance.clone();
    let mut parent = governance
        .last()
        .expect("base governance is non-empty")
        .unsigned
        .governance_op_id;
    let mut logical_height = governance.len() as u64;

    for marker in 40_u8..112 {
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let authorization = fixture
            .root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([marker; 32]),
                mailbox,
                GovernanceRefs::new(vec![parent]).unwrap(),
                logical_height,
            )
            .unwrap();
        parent = authorization.unsigned.governance_op_id;
        governance.push(authorization);
        logical_height += 1;

        let revocation = fixture
            .root
            .revoke_device(
                device.device_id(),
                device.generation(),
                0,
                None,
                GovernanceRefs::new(vec![parent]).unwrap(),
                logical_height,
            )
            .unwrap();
        parent = revocation.unsigned.governance_op_id;
        governance.push(revocation);
        logical_height += 1;
    }

    let manifest = validate_complete_governance(fixture.account_id(), &governance)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    fixture.bundle.catch_up.governance_heads = manifest.id_body.governance_heads.clone();
    fixture.bundle.manifest = manifest;
    fixture.governance = governance;
    fixture
}

#[tokio::test]
async fn proofless_hub_card_fetches_and_validates_governance_over_production_ingress() {
    let first_secret = IrohSecretKey::from_bytes(&[120; 32]);
    let second_secret = IrohSecretKey::from_bytes(&[121; 32]);
    let first_endpoint = endpoint_id(&first_secret);
    let second_endpoint = endpoint_id(&second_secret);
    let fixture = bulky_governance_fixture(first_endpoint, second_endpoint);
    assert!(fixture.governance.len() <= MANIFEST_PROOF_OPERATIONS);
    assert!(
        derive_hub_card_governance_bootstrap_aggregate_closure_byte_count(&fixture.governance)
            .unwrap() as usize
            > MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES
    );

    let responder_directory = tempfile::tempdir().unwrap();
    let responder_app = Arc::new(HubApp::open(Some(responder_directory.path())).unwrap());
    responder_app
        .store()
        .governance()
        .merge_closure(
            &fixture.governance,
            fixture.bundle.manifest.id_body.governance_heads.as_slice(),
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
        Arc::clone(&responder_device),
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
    let client = EndpointConfig::new(second_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let responder = fixture
        .bundle
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == fixture.first.device_id()
                && entry.device_generation == fixture.first.generation()
        })
        .unwrap();
    let card = responder_device
        .sign_hub_card(HubCardUnsigned {
            version: WireVersion::new(),
            account_id: fixture.account_id(),
            rotation_epoch: 1,
            signer_device_id: responder_device.device_id(),
            signer_device_generation: responder_device.generation(),
            signer_public_key: responder_device.signing_key().public_key(),
            iroh_endpoint_id: responder.iroh_endpoint_id,
            route: None,
            manifest_id: fixture.bundle.manifest.manifest_id,
            manifest_generation: fixture.bundle.manifest.id_body.generation,
            inline_manifest_proof: None,
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes([90; 32]),
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: fixture.bundle.manifest.id_body.mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecret::from_bytes([91; 16]),
        })
        .unwrap();
    let request_unsigned = HubCardGovernanceBootstrapRequestUnsigned {
        version: WireVersion::new(),
        candidate_card_hash: derive_hub_card_hash(&card).unwrap(),
        account_id: fixture.account_id(),
        card_rotation_epoch: card.unsigned.rotation_epoch,
        target_manifest_id: card.unsigned.manifest_id,
        target_manifest_generation: card.unsigned.manifest_generation,
        responder_device_id: responder_device.device_id(),
        responder_device_generation: responder_device.generation(),
        initiator_endpoint_id: second_endpoint,
        responder_endpoint_id: first_endpoint,
        purpose: HubCardGovernanceBootstrapPurpose::HUB_CARD_IMPORT,
        request_nonce: HubCardGovernanceBootstrapRequestNonce::from_bytes([92; 32]),
        limit: 512,
    };
    let request = HubCardGovernanceBootstrapRequest {
        version: WireVersion::new(),
        request_id: derive_hub_card_governance_bootstrap_request_id(&request_unsigned).unwrap(),
        unsigned: request_unsigned,
    };

    let response = ManifestRefreshClient::new()
        .fetch_hub_card_governance_bootstrap(&client, router.endpoint().addr(), &card, &request)
        .await
        .unwrap();
    assert!(response.pages().len() >= 2);
    assert!(
        response
            .pages()
            .iter()
            .all(|page| page.unsigned.envelopes.len() < usize::from(request.unsigned.limit))
    );
    assert_eq!(
        response
            .pages()
            .iter()
            .map(|page| page.unsigned.envelopes.len())
            .sum::<usize>(),
        fixture.governance.len()
    );
    let verified = verify_hub_card_governance_bootstrap_evidence(
        &card,
        &request,
        response.anchor(),
        response.pages(),
    )
    .unwrap();
    let validated = validate_hub_card_governance_bootstrap(verified).unwrap();
    assert_eq!(validated.card(), &card);
    assert_eq!(validated.manifest(), &fixture.bundle.manifest);
    let mut expected_governance = fixture.governance.clone();
    expected_governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
    assert_eq!(validated.governance_envelopes(), expected_governance);

    client.close().await;
    router.shutdown().await.unwrap();
}
