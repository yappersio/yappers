use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    device_catalog::{
        CatalogIdBody, CatalogPage, CatalogPageUnsigned, CatalogRequest, CatalogRequestUnsigned,
        DeviceCatalogBody, derive_catalog_id, derive_catalog_page_id, derive_catalog_request_id,
    },
    frame::FRAME_HEADER_LEN,
    governance::{
        DeviceRevokedPayload, GovernanceOpIdBody, GovernanceRefs, RootGovernanceEnvelope,
        RootGovernanceUnsigned, derive_governance_op_id,
    },
    ids::{
        AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestAuthorityBindingId,
        ManifestId, PeerGovernanceClosureId,
    },
    manifest_authority::{
        ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
        ManifestAuthorityCommitment, ManifestAuthorityPage, ManifestAuthorityPageEnvelopes,
        ManifestAuthoritySubject, derive_manifest_authority_binding_id,
        derive_manifest_authority_evidence_set_hash,
    },
    peer_governance_exchange::{
        PeerGovernanceBody, PeerGovernancePage, PeerGovernancePageUnsigned, PeerGovernanceRequest,
        PeerGovernanceRequestUnsigned, derive_peer_governance_page_id,
        derive_peer_governance_request_id,
    },
    wire::{
        CatalogRequestNonce, Ed25519Signature, GovernanceActionKind, PeerGovernanceRequestNonce,
        WireVersion,
    },
};
use hub_net::{
    AuthenticatedTransportPeer, AuthorityTransferResources, DeviceCatalogClient,
    DeviceCatalogHandler, DeviceCatalogService, DeviceCatalogServiceError, EndpointConfig,
    EndpointMode, HubDialer, HubProtocol, HubRouterBuilder, PeerGovernanceClient,
    PeerGovernanceHandler, PeerGovernanceService, PeerGovernanceServiceError, ProtocolLimits,
    read_frame, write_wire_body,
};
use iroh::SecretKey;
use tokio::sync::Notify;

#[derive(Debug)]
struct OnePageService;

impl DeviceCatalogService for OnePageService {
    async fn handle(
        &self,
        _peer: AuthenticatedTransportPeer,
        request: CatalogRequest,
        _manifest_authority: ManifestAuthorityCarrier,
        _authority_pages: Vec<ManifestAuthorityPage>,
    ) -> Result<Vec<CatalogPage>, DeviceCatalogServiceError> {
        let catalog = CatalogIdBody {
            version: WireVersion::new(),
            account_id: request.unsigned.account_id,
            entries: BoundedVec::new(Vec::new()).unwrap(),
            manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
            hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
            peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
        };
        let unsigned = CatalogPageUnsigned {
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            account_id: request.unsigned.account_id,
            responder_device_id: DeviceId::from_bytes([8; 32]),
            responder_device_generation: 1,
            responder_manifest_id: ManifestId::from_bytes([9; 32]),
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            catalog_id: derive_catalog_id(&catalog).unwrap(),
            page_index: 0,
            entries: BoundedVec::new(Vec::new()).unwrap(),
            manifests: BoundedVec::new(Vec::new()).unwrap(),
            hub_cards: BoundedVec::new(Vec::new()).unwrap(),
            peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
            next_cursor: None,
            next_manifest_cursor: None,
            next_hub_card_cursor: None,
            complete: true,
        };
        Ok(vec![CatalogPage {
            version: WireVersion::new(),
            page_id: derive_catalog_page_id(&unsigned).unwrap(),
            unsigned,
            responder_signature: Ed25519Signature::from_bytes([10; 64]),
        }])
    }
}

#[derive(Debug)]
struct CountingService(Arc<AtomicUsize>);

impl DeviceCatalogService for CountingService {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: CatalogRequest,
        manifest_authority: ManifestAuthorityCarrier,
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> Result<Vec<CatalogPage>, DeviceCatalogServiceError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        OnePageService
            .handle(peer, request, manifest_authority, authority_pages)
            .await
    }
}

#[derive(Debug)]
struct BlockingCatalogService {
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

impl DeviceCatalogService for BlockingCatalogService {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: CatalogRequest,
        manifest_authority: ManifestAuthorityCarrier,
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> Result<Vec<CatalogPage>, DeviceCatalogServiceError> {
        self.entered.notify_one();
        self.release.notified().await;
        OnePageService
            .handle(peer, request, manifest_authority, authority_pages)
            .await
    }
}

#[derive(Debug)]
struct CountingPeerGovernanceService(Arc<AtomicUsize>);

impl PeerGovernanceService for CountingPeerGovernanceService {
    async fn handle(
        &self,
        _peer: AuthenticatedTransportPeer,
        request: PeerGovernanceRequest,
        _manifest_authority: ManifestAuthorityCarrier,
        _authority_pages: Vec<ManifestAuthorityPage>,
    ) -> Result<Vec<PeerGovernancePage>, PeerGovernanceServiceError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let unsigned = PeerGovernancePageUnsigned {
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            local_account: request.unsigned.local_account,
            peer_account: request.unsigned.peer_account,
            target_manifest_id: request.unsigned.target_manifest_id,
            responder_device_id: DeviceId::from_bytes([71; 32]),
            responder_device_generation: 1,
            responder_manifest_id: ManifestId::from_bytes([72; 32]),
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            closure_id: PeerGovernanceClosureId::from_bytes([73; 32]),
            page_index: 0,
            envelopes: BoundedVec::new(vec![governance_envelope(
                request.unsigned.peer_account,
                74,
            )])
            .unwrap(),
            next_cursor: None,
            complete: true,
        };
        Ok(vec![PeerGovernancePage {
            version: WireVersion::new(),
            page_id: derive_peer_governance_page_id(&unsigned).unwrap(),
            unsigned,
            responder_signature: Ed25519Signature::from_bytes([75; 64]),
        }])
    }
}

fn governance_envelope(account_id: AccountId, marker: u8) -> RootGovernanceEnvelope {
    let payload = DeviceRevokedPayload {
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([marker; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
    };
    let id_body = GovernanceOpIdBody {
        version: WireVersion::new(),
        account_id,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::REVOKE,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    RootGovernanceEnvelope {
        version: WireVersion::new(),
        unsigned: RootGovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        root_signature: Ed25519Signature::from_bytes([marker.wrapping_add(1); 64]),
    }
}

fn authority(request: &CatalogRequest) -> (ManifestAuthorityCarrier, ManifestAuthorityPage) {
    let payload = DeviceRevokedPayload {
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([21; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
    };
    let id_body = GovernanceOpIdBody {
        version: WireVersion::new(),
        account_id: request.unsigned.account_id,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::REVOKE,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    let envelope = RootGovernanceEnvelope {
        version: WireVersion::new(),
        unsigned: RootGovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        root_signature: Ed25519Signature::from_bytes([22; 64]),
    };
    let commitment = ManifestAuthorityCommitment {
        version: WireVersion::new(),
        account_id: request.unsigned.account_id,
        target_manifest_id: request.unsigned.requester_manifest_id,
        target_manifest_generation: 1,
        target_governance_heads: GovernanceRefs::new(vec![envelope.unsigned.governance_op_id])
            .unwrap(),
        evidence_set_hash: derive_manifest_authority_evidence_set_hash(
            request.unsigned.account_id,
            std::slice::from_ref(&envelope),
        )
        .unwrap(),
        operation_count: 1,
        aggregate_closure_byte_count: encode_canonical_body(&envelope).unwrap().len() as u32,
    };
    let unsigned = ManifestAuthorityBindingUnsigned {
        version: WireVersion::new(),
        subject: ManifestAuthoritySubject::Catalog(request.request_id),
        signer_device_id: request.unsigned.requester_device_id,
        signer_device_generation: request.unsigned.requester_device_generation,
        commitment: commitment.clone(),
    };
    let binding = ManifestAuthorityBinding {
        version: WireVersion::new(),
        binding_id: derive_manifest_authority_binding_id(&unsigned).unwrap(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([23; 64]),
    };
    (
        ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: binding.clone(),
            inline_manifest_proof: None,
        },
        ManifestAuthorityPage {
            version: WireVersion::new(),
            binding_id: binding.binding_id,
            commitment,
            page_index: 0,
            envelopes: ManifestAuthorityPageEnvelopes::new(vec![envelope]).unwrap(),
            next_cursor: None,
            complete: true,
        },
    )
}

fn request(client_key: &SecretKey, server_key: &SecretKey, marker: u8) -> CatalogRequest {
    let unsigned = CatalogRequestUnsigned {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([marker; 32]),
        requester_device_id: DeviceId::from_bytes([marker.wrapping_add(1); 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([marker.wrapping_add(2); 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes(*client_key.public().as_bytes()),
        responder_endpoint_id: IrohEndpointId::from_bytes(*server_key.public().as_bytes()),
        request_nonce: CatalogRequestNonce::from_bytes([marker.wrapping_add(3); 32]),
        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
        limit: 16,
    };
    CatalogRequest {
        version: WireVersion::new(),
        request_id: derive_catalog_request_id(&unsigned).unwrap(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([marker.wrapping_add(4); 64]),
    }
}

fn peer_governance_request(
    client_key: &SecretKey,
    server_key: &SecretKey,
    marker: u8,
) -> PeerGovernanceRequest {
    let unsigned = PeerGovernanceRequestUnsigned {
        version: WireVersion::new(),
        local_account: AccountId::from_bytes([marker; 32]),
        peer_account: AccountId::from_bytes([marker.wrapping_add(1); 32]),
        target_manifest_id: ManifestId::from_bytes([marker.wrapping_add(2); 32]),
        target_governance_op_ids: BoundedVec::new(vec![GovernanceOpId::from_bytes(
            [marker.wrapping_add(3); 32],
        )])
        .unwrap(),
        requester_device_id: DeviceId::from_bytes([marker.wrapping_add(4); 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([marker.wrapping_add(5); 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes(*client_key.public().as_bytes()),
        responder_endpoint_id: IrohEndpointId::from_bytes(*server_key.public().as_bytes()),
        request_nonce: PeerGovernanceRequestNonce::from_bytes([marker.wrapping_add(6); 32]),
        limit: 16,
    };
    PeerGovernanceRequest {
        version: WireVersion::new(),
        request_id: derive_peer_governance_request_id(&unsigned).unwrap(),
        unsigned,
        requester_signature: Ed25519Signature::from_bytes([marker.wrapping_add(7); 64]),
    }
}

fn peer_governance_authority(
    request: &PeerGovernanceRequest,
) -> (ManifestAuthorityCarrier, ManifestAuthorityPage) {
    let envelope = governance_envelope(request.unsigned.local_account, 81);
    let commitment = ManifestAuthorityCommitment {
        version: WireVersion::new(),
        account_id: request.unsigned.local_account,
        target_manifest_id: request.unsigned.requester_manifest_id,
        target_manifest_generation: 1,
        target_governance_heads: GovernanceRefs::new(vec![envelope.unsigned.governance_op_id])
            .unwrap(),
        evidence_set_hash: derive_manifest_authority_evidence_set_hash(
            request.unsigned.local_account,
            std::slice::from_ref(&envelope),
        )
        .unwrap(),
        operation_count: 1,
        aggregate_closure_byte_count: encode_canonical_body(&envelope).unwrap().len() as u32,
    };
    let unsigned = ManifestAuthorityBindingUnsigned {
        version: WireVersion::new(),
        subject: ManifestAuthoritySubject::PeerGovernance(request.request_id),
        signer_device_id: request.unsigned.requester_device_id,
        signer_device_generation: request.unsigned.requester_device_generation,
        commitment: commitment.clone(),
    };
    let binding = ManifestAuthorityBinding {
        version: WireVersion::new(),
        binding_id: derive_manifest_authority_binding_id(&unsigned).unwrap(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([82; 64]),
    };
    (
        ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: binding.clone(),
            inline_manifest_proof: None,
        },
        ManifestAuthorityPage {
            version: WireVersion::new(),
            binding_id: binding.binding_id,
            commitment,
            page_index: 0,
            envelopes: ManifestAuthorityPageEnvelopes::new(vec![envelope]).unwrap(),
            next_cursor: None,
            complete: true,
        },
    )
}

#[tokio::test]
async fn router_shares_authority_budget_across_distinct_alpns_and_restores_it() {
    let server_key = SecretKey::from_bytes(&[83; 32]);
    let catalog_client_key = SecretKey::from_bytes(&[84; 32]);
    let governance_client_key = SecretKey::from_bytes(&[85; 32]);
    let catalog_request = request(&catalog_client_key, &server_key, 86);
    let (catalog_authority, catalog_page) = authority(&catalog_request);
    let governance_request = peer_governance_request(&governance_client_key, &server_key, 87);
    let (governance_authority, governance_page) = peer_governance_authority(&governance_request);
    let catalog_page_bytes = FRAME_HEADER_LEN
        + encode_canonical_body(
            &DeviceCatalogBody::from_manifest_authority_page(&catalog_page).unwrap(),
        )
        .unwrap()
        .len();
    let governance_page_bytes = FRAME_HEADER_LEN
        + encode_canonical_body(
            &PeerGovernanceBody::from_manifest_authority_page(&governance_page).unwrap(),
        )
        .unwrap()
        .len();
    let shared_budget = catalog_page_bytes.max(governance_page_bytes);

    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let governance_calls = Arc::new(AtomicUsize::new(0));
    let server = EndpointConfig::new(server_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .with_authority_transfer_resources(AuthorityTransferResources::new(shared_budget))
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(BlockingCatalogService {
                entered: Arc::clone(&entered),
                release: Arc::clone(&release),
            }),
        )
        .unwrap()
        .accept_handler(
            HubProtocol::PeerGovernance,
            PeerGovernanceHandler::new(CountingPeerGovernanceService(Arc::clone(
                &governance_calls,
            ))),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let catalog_client = EndpointConfig::new(catalog_client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let governance_client = EndpointConfig::new(governance_client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let destination = router.endpoint().addr();
    let first_client = catalog_client.clone();
    let first_destination = destination.clone();
    let first = tokio::spawn(async move {
        DeviceCatalogClient::new()
            .fetch(
                &first_client,
                first_destination,
                &catalog_request,
                &catalog_authority,
                &[catalog_page],
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .expect("catalog service must hold shared authority budget");

    let rejected = tokio::time::timeout(
        Duration::from_secs(2),
        PeerGovernanceClient::new().fetch(
            &governance_client,
            destination.clone(),
            &governance_request,
            &governance_authority,
            std::slice::from_ref(&governance_page),
        ),
    )
    .await
    .expect("second ALPN must fail without waiting for budget");
    assert!(rejected.is_err());
    assert_eq!(governance_calls.load(Ordering::SeqCst), 0);

    release.notify_one();
    first.await.unwrap().unwrap();
    let pages = PeerGovernanceClient::new()
        .fetch(
            &governance_client,
            destination,
            &governance_request,
            &governance_authority,
            &[governance_page],
        )
        .await
        .unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(governance_calls.load(Ordering::SeqCst), 1);

    catalog_client.close().await;
    governance_client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn catalog_authority_budget_rejects_before_service_invocation() {
    let server_key = SecretKey::from_bytes(&[31; 32]);
    let client_key = SecretKey::from_bytes(&[32; 32]);
    let server = EndpointConfig::new(server_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let router = HubRouterBuilder::new(server)
        .with_authority_transfer_resources(AuthorityTransferResources::new(1))
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(CountingService(Arc::clone(&calls))),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let request = request(&client_key, &server_key, 33);
    let (authority, page) = authority(&request);
    let connection = HubDialer::new(HubProtocol::DeviceCatalog)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    let request_body = DeviceCatalogBody::from_request(&request, authority).unwrap();
    let page_body = DeviceCatalogBody::from_manifest_authority_page(&page).unwrap();
    write_wire_body(
        stream.send_mut(),
        &request_body,
        ProtocolLimits::for_protocol(HubProtocol::DeviceCatalog).frame_write_timeout,
    )
    .await
    .unwrap();
    write_wire_body(
        stream.send_mut(),
        &page_body,
        ProtocolLimits::for_protocol(HubProtocol::DeviceCatalog).frame_write_timeout,
    )
    .await
    .unwrap();
    stream.finish_request().unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(2), stream.recv_mut().read_to_end(1))
        .await
        .expect("handler should reject authority before service");
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn catalog_client_reads_terminal_page_over_alpn() {
    let server_key = SecretKey::from_bytes(&[41; 32]);
    let client_key = SecretKey::from_bytes(&[42; 32]);
    let server = EndpointConfig::new(server_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(OnePageService),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let unsigned = CatalogRequestUnsigned {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        requester_device_id: DeviceId::from_bytes([2; 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([3; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes(*client_key.public().as_bytes()),
        responder_endpoint_id: IrohEndpointId::from_bytes(*server_key.public().as_bytes()),
        request_nonce: CatalogRequestNonce::from_bytes([4; 32]),
        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
        limit: 16,
    };
    let request = CatalogRequest {
        version: WireVersion::new(),
        request_id: derive_catalog_request_id(&unsigned).unwrap(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([5; 64]),
    };
    let (authority, authority_page) = authority(&request);
    let pages = DeviceCatalogClient::new()
        .fetch(
            &client,
            router.endpoint().addr(),
            &request,
            &authority,
            &[authority_page],
        )
        .await
        .unwrap();
    assert_eq!(pages.len(), 1);
    assert!(pages[0].unsigned.complete);

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn catalog_handler_rejects_initiator_endpoint_mismatch() {
    let server_key = SecretKey::from_bytes(&[51; 32]);
    let client_key = SecretKey::from_bytes(&[52; 32]);
    let server = EndpointConfig::new(server_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(OnePageService),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let unsigned = CatalogRequestUnsigned {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([11; 32]),
        requester_device_id: DeviceId::from_bytes([12; 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([13; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes([99; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes(*server_key.public().as_bytes()),
        request_nonce: CatalogRequestNonce::from_bytes([14; 32]),
        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
        limit: 16,
    };
    let request = CatalogRequest {
        version: WireVersion::new(),
        request_id: derive_catalog_request_id(&unsigned).unwrap(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([15; 64]),
    };

    let (authority, authority_page) = authority(&request);
    assert!(
        DeviceCatalogClient::new()
            .fetch(
                &client,
                router.endpoint().addr(),
                &request,
                &authority,
                &[authority_page],
            )
            .await
            .is_err()
    );

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn catalog_malformed_authority_page_rejects_before_service() {
    let server_key = SecretKey::from_bytes(&[61; 32]);
    let client_key = SecretKey::from_bytes(&[62; 32]);
    let server = EndpointConfig::new(server_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(CountingService(Arc::clone(&calls))),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let request = request(&client_key, &server_key, 63);

    let (authority, mut malformed_page) = authority(&request);
    malformed_page.binding_id = ManifestAuthorityBindingId::from_bytes([66; 32]);
    assert!(
        tokio::time::timeout(
            Duration::from_secs(5),
            DeviceCatalogClient::new().fetch(
                &client,
                router.endpoint().addr(),
                &request,
                &authority,
                &[malformed_page],
            ),
        )
        .await
        .unwrap()
        .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn catalog_trailing_request_rejects_before_service() {
    let server_key = SecretKey::from_bytes(&[71; 32]);
    let client_key = SecretKey::from_bytes(&[72; 32]);
    let server = EndpointConfig::new(server_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(CountingService(Arc::clone(&calls))),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let request = request(&client_key, &server_key, 73);
    let (authority, authority_page) = authority(&request);
    let limits = ProtocolLimits::for_protocol(HubProtocol::DeviceCatalog);
    let connection = HubDialer::new(HubProtocol::DeviceCatalog)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    write_wire_body(
        stream.send_mut(),
        &DeviceCatalogBody::from_request(&request, authority).unwrap(),
        limits.frame_write_timeout,
    )
    .await
    .unwrap();
    let authority_body = DeviceCatalogBody::from_manifest_authority_page(&authority_page).unwrap();
    write_wire_body(
        stream.send_mut(),
        &authority_body,
        limits.frame_write_timeout,
    )
    .await
    .unwrap();
    write_wire_body(
        stream.send_mut(),
        &authority_body,
        limits.frame_write_timeout,
    )
    .await
    .unwrap();
    stream.finish_request().unwrap();
    assert!(
        read_frame(
            stream.recv_mut(),
            &[hub_core::message::MessageType::DeviceCatalog],
            Duration::from_secs(5),
        )
        .await
        .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    connection.close(0u8.into(), b"trailing request rejected");
    client.close().await;
    router.shutdown().await.unwrap();
}
