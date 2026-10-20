use std::sync::Arc;

use super::*;
use hub_app::{ManifestRefreshIngress, ManifestRefreshRoute};
use hub_core::{
    hub_card::HubCardUnsigned,
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapRequest, HubCardGovernanceBootstrapRequestUnsigned,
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

/// Stable EndpointIds shrank authorizations so far that no governance within the inline
/// proof operation limit fills a page body, so the request limit splits the closure instead.
const BOOTSTRAP_PAGE_RECORDS: u16 = 64;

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
    assert!(fixture.governance.len() > usize::from(BOOTSTRAP_PAGE_RECORDS));

    let responder_directory = tempfile::tempdir().unwrap();
    let responder_app = Arc::new(HubApp::open(Some(responder_directory.path())).unwrap());
    // Public bootstrap serves the owned account's verified published card.
    // Install the real first-device identity rather than only its public closure.
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let password = hub_crypto::VaultPassword::new("public-bootstrap-integration");
    let mut vault_entropy = PatternEntropy(93);
    let root_vault =
        VaultRecord::seal_root_password(&mnemonic, &password, &mut vault_entropy).unwrap();
    let device_vault = VaultRecord::seal_device_password(
        fixture.account_id(),
        &fixture.first,
        &IrohEndpointSecret::from_bytes([120; 32]),
        &password,
        &mut vault_entropy,
    )
    .unwrap();
    responder_app
        .store()
        .install_initial_identity(
            &hub_store::InitialIdentity::new(
                root_vault,
                device_vault,
                fixture.governance[0].clone(),
            )
            .unwrap(),
        )
        .unwrap();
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
            ext: Default::default(),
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
    let current = responder_app
        .current_manifest_authority(fixture.account_id())
        .unwrap();
    let validated = current
        .catalog()
        .validated_manifest(fixture.bundle.manifest.manifest_id)
        .unwrap();
    responder_app
        .store()
        .manifests()
        .put_trusted(&validated)
        .unwrap();
    responder_app
        .rebuild_account_view(fixture.account_id())
        .unwrap();
    let verified_card = hub_crypto::verify_hub_card(&card, &fixture.bundle.manifest).unwrap();
    let published_at_ms = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    responder_app
        .store()
        .hub_cards()
        .put_current_local_route(&validated, &verified_card, published_at_ms)
        .unwrap();
    let request_unsigned = HubCardGovernanceBootstrapRequestUnsigned {
        ext: Default::default(),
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
        limit: BOOTSTRAP_PAGE_RECORDS,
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
            .all(|page| page.unsigned.envelopes.len() <= usize::from(request.unsigned.limit))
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

#[test]
fn concurrent_route_and_public_bootstrap_fixtures_have_distinct_real_accounts_and_valid_pairing_proofs()
 {
    let route_first = endpoint_id(&IrohSecretKey::from_bytes(&[114; 32]));
    let route_second = endpoint_id(&IrohSecretKey::from_bytes(&[115; 32]));
    let isolated = Fixture::new_at_with_mnemonic(
        route_first,
        route_second,
        IrohEndpointSecret::from_bytes([115; 32]),
        CURRENT_ROUTE_MNEMONIC,
    );
    let repeat = Fixture::new_at_with_mnemonic(
        route_first,
        route_second,
        IrohEndpointSecret::from_bytes([115; 32]),
        CURRENT_ROUTE_MNEMONIC,
    );
    let bootstrap = bulky_governance_fixture(
        endpoint_id(&IrohSecretKey::from_bytes(&[120; 32])),
        endpoint_id(&IrohSecretKey::from_bytes(&[121; 32])),
    );
    let default_root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    assert_eq!(bootstrap.account_id(), default_root.account_id());
    assert_ne!(
        isolated.account_id(),
        bootstrap.account_id(),
        "independent concurrent ingress cases must not share the production AccountId guard key"
    );
    assert_eq!(isolated.account_id(), repeat.account_id());
    assert_eq!(isolated.governance, repeat.governance);
    assert!(bootstrap.governance.len() > usize::from(BOOTSTRAP_PAGE_RECORDS));
    assert_eq!(
        isolated.first.device_id(),
        bootstrap.first.device_id(),
        "existing responder key fixture remains unchanged"
    );
    assert_eq!(isolated.second.device_id(), bootstrap.second.device_id());
    assert_eq!(isolated.first_endpoint, route_first);
    assert_eq!(isolated.second_endpoint, route_second);
    for fixture in [&isolated, &bootstrap] {
        let governance =
            validate_complete_governance(fixture.account_id(), &fixture.governance).unwrap();
        assert_eq!(
            governance.authority_snapshot().unwrap().manifest(),
            &fixture.bundle.manifest
        );
        assert_eq!(
            fixture.bundle.manifest.id_body.account_id,
            fixture.root.account_id()
        );
        fixture.bundle.validate_shape().unwrap();
        hub_crypto::verify_pairing_authorization_proposal(&fixture.proposal, &fixture.transcript)
            .unwrap();
        let request = fixture.same_account_manifest_refresh_request();
        request.validate_shape().unwrap();
        assert_eq!(request.unsigned.requester_account, fixture.account_id());
        assert_eq!(request.unsigned.responder_account, fixture.account_id());
        hub_crypto::verify_manifest_refresh_request_signature(
            fixture.second.signing_key().public_key(),
            &request,
        )
        .unwrap();
    }
}
