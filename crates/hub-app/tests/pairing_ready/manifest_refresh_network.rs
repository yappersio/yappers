use std::{sync::Arc, time::Duration};

use super::*;
use hub_app::{
    ManifestRefreshIngress, ManifestRefreshRetryRoute, ManifestRefreshRetryRuntime,
    ManifestRefreshRetryRuntimeConfig, ManifestRefreshRetryTrigger, ManifestRefreshRoute,
};
use hub_core::{
    bounded::BoundedString,
    hub_card::HubCardUnsigned,
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapRequest, HubCardGovernanceBootstrapRequestUnsigned,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
        derive_hub_card_governance_bootstrap_aggregate_closure_byte_count,
        derive_hub_card_governance_bootstrap_request_id, derive_hub_card_hash,
    },
    limits::MANIFEST_PROOF_OPERATIONS,
    manifest::{DirectAddresses, RelayUrls},
    manifest_refresh::ManifestRefreshRequestUnsigned,
    wire::{
        Ed25519Signature, FriendSubmissionSecret, HubCardGovernanceBootstrapPurpose,
        HubCardGovernanceBootstrapRequestNonce, ManifestRefreshRequestNonce, WireVersion,
    },
};
use hub_crypto::verify_hub_card_governance_bootstrap_evidence;
use hub_net::{
    EndpointConfig, EndpointMode, HubDialer, HubProtocol, HubRouterBuilder, IrohSecretKey,
    ManifestRefreshClient, ManifestRefreshHandler,
};
use hub_viewbase::{ManifestCatalog, validate_hub_card_governance_bootstrap};

fn endpoint_id(secret: &IrohSecretKey) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*secret.public().as_bytes())
}

const NETWORK_TRIGGER_TIMEOUT: Duration = Duration::from_secs(15);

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
        let direct_addresses = DirectAddresses::new(
            (0..8)
                .map(|index| {
                    BoundedString::try_from(format!("{marker:03}-{index:02}-{}", "d".repeat(240)))
                        .unwrap()
                })
                .collect(),
        )
        .unwrap();
        let relay_urls = RelayUrls::new(
            (0..4)
                .map(|index| {
                    BoundedString::try_from(format!("{marker:03}-{index:02}-{}", "r".repeat(490)))
                        .unwrap()
                })
                .collect(),
        )
        .unwrap();
        let transport = device
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: fixture.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([marker; 32]),
                addressing_generation: 1,
                direct_addresses,
                relay_urls,
            })
            .unwrap();
        let authorization = fixture
            .root
            .authorize_device(
                &device,
                transport,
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
            transport_binding: responder.transport_binding.clone(),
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

#[tokio::test]
async fn stale_device_fetches_and_adopts_current_manifest_over_iroh() {
    let first_secret = IrohSecretKey::from_bytes(&[120; 32]);
    let second_secret = IrohSecretKey::from_bytes(&[121; 32]);
    let first_endpoint = endpoint_id(&first_secret);
    let second_endpoint = endpoint_id(&second_secret);
    let baseline_requester_secret = IrohEndpointSecret::from_bytes([122; 32]);
    let fixture = Fixture::new_at(
        IrohEndpointId::from_bytes([123; 32]),
        baseline_requester_secret.endpoint_id(),
        baseline_requester_secret,
    );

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
    let current_authority = validate_complete_governance(fixture.account_id(), &current_governance)
        .unwrap()
        .authority_snapshot()
        .unwrap();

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
    let requester_binding = fixture
        .second
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: fixture.account_id(),
            device_id: fixture.second.device_id(),
            device_generation: fixture.second.generation(),
            iroh_endpoint_id: second_endpoint,
            addressing_generation: 2,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let responder_binding = fixture
        .first
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: fixture.account_id(),
            device_id: fixture.first.device_id(),
            device_generation: fixture.first.generation(),
            iroh_endpoint_id: first_endpoint,
            addressing_generation: 2,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    for binding in [&requester_binding, &responder_binding] {
        assert_eq!(
            responder_app
                .store()
                .transport_bindings()
                .install_update(&current_authority, binding)
                .unwrap(),
            TransportBindingInstallOutcome::Updated
        );
    }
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
    let baseline_authority =
        validate_complete_governance(fixture.account_id(), &fixture.governance)
            .unwrap()
            .authority_snapshot()
            .unwrap();
    for binding in [&requester_binding, &responder_binding] {
        assert_eq!(
            requester_app
                .store()
                .transport_bindings()
                .install_update(&baseline_authority, binding)
                .unwrap(),
            TransportBindingInstallOutcome::Updated
        );
    }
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
    let wrong_endpoint_request = fixture
        .second
        .sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
            version: WireVersion::new(),
            requester_account: fixture.account_id(),
            requester_device_id: fixture.second.device_id(),
            requester_device_generation: fixture.second.generation(),
            requester_manifest_id: fixture.bundle.manifest.manifest_id,
            initiator_endpoint_id: IrohEndpointId::from_bytes([124; 32]),
            responder_account: fixture.account_id(),
            responder_device_id: fixture.first.device_id(),
            responder_device_generation: fixture.first.generation(),
            responder_endpoint_id: first_endpoint,
            request_nonce: ManifestRefreshRequestNonce::from_bytes([125; 32]),
            limit: 512,
        })
        .unwrap();
    assert!(
        ManifestRefreshClient::new()
            .fetch(&client, router.endpoint().addr(), &wrong_endpoint_request)
            .await
            .is_err()
    );

    let requester_device = Arc::new(
        DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).expect("deterministic second device"),
    );
    assert_eq!(requester_device.device_id(), fixture.second.device_id());
    let retry_route = ManifestRefreshRetryRoute::new(
        fixture.account_id(),
        fixture.first.device_id(),
        fixture.first.generation(),
        router.endpoint().addr(),
    );
    let unavailable_route = ManifestRefreshRetryRoute::new(
        fixture.account_id(),
        fixture.first.device_id(),
        fixture.first.generation(),
        iroh::EndpointAddr::new(IrohSecretKey::from_bytes(&[122; 32]).public()),
    );
    let mut retry_runtime = ManifestRefreshRetryRuntime::spawn(
        Arc::clone(&requester_app),
        client.clone(),
        Arc::clone(&requester_device),
        vec![unavailable_route],
        ManifestRefreshRetryRuntimeConfig::new(Duration::from_secs(1)).unwrap(),
    )
    .unwrap();
    let startup = retry_runtime.wait_startup().await.unwrap();
    assert_eq!(startup.failed, 1);
    assert_eq!(startup.manifest_id, None);
    let mut retry_status = retry_runtime.subscribe();
    retry_runtime
        .upsert_route(retry_route.clone())
        .await
        .unwrap();
    let interval_refresh = tokio::time::timeout(NETWORK_TRIGGER_TIMEOUT, async {
        loop {
            retry_status.changed().await.unwrap();
            let Some(snapshot) = *retry_status.borrow() else {
                continue;
            };
            if snapshot.trigger == ManifestRefreshRetryTrigger::Interval
                && snapshot.report.succeeded == 1
            {
                break snapshot.report;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(
        interval_refresh.manifest_id,
        Some(current_manifest.manifest_id)
    );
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
    assert_eq!(
        routes
            .current()
            .unsigned
            .transport_binding
            .unsigned
            .iroh_endpoint_id,
        first_endpoint
    );
    assert_eq!(
        routes
            .current()
            .unsigned
            .transport_binding
            .unsigned
            .addressing_generation,
        2
    );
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

    retry_runtime.shutdown().await.unwrap();
    drop(retry_status);

    let mut retry_runtime = ManifestRefreshRetryRuntime::spawn(
        Arc::clone(&requester_app),
        client.clone(),
        Arc::clone(&requester_device),
        Vec::new(),
        ManifestRefreshRetryRuntimeConfig::new(Duration::from_secs(60)).unwrap(),
    )
    .unwrap();
    let startup = retry_runtime.wait_startup().await.unwrap();
    assert_eq!(startup.routes_considered, 0);
    let mut retry_status = retry_runtime.subscribe();
    retry_runtime.upsert_route(retry_route).await.unwrap();
    let probe = HubDialer::new(HubProtocol::ManifestRefresh)
        .with_connection_events(retry_runtime.connection_events())
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    probe.close(0u8.into(), b"connection-trigger probe");
    let connection_refresh = tokio::time::timeout(NETWORK_TRIGGER_TIMEOUT, async {
        loop {
            retry_status.changed().await.unwrap();
            let Some(snapshot) = *retry_status.borrow() else {
                continue;
            };
            if snapshot.trigger == ManifestRefreshRetryTrigger::ConnectionEstablished {
                break snapshot.report;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(connection_refresh.succeeded, 1);
    retry_runtime.shutdown().await.unwrap();
    assert_eq!(Arc::strong_count(&requester_app), 1, "connection runtime");
    drop(retry_status);

    client.close().await;
    router.shutdown().await.unwrap();
    assert_eq!(Arc::strong_count(&requester_app), 1);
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
