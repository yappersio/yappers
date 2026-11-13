use std::{sync::Arc, time::Duration};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    governance::{
        DeviceRevokedWithLanesPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceUnsigned,
        derive_governance_op_id,
    },
    ids::{
        AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId, PeerGovernanceClosureId,
    },
    manifest_authority::{
        ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
        ManifestAuthorityCommitment, ManifestAuthorityPage, ManifestAuthorityPageEnvelopes,
        ManifestAuthoritySubject, derive_manifest_authority_binding_id,
        derive_manifest_authority_evidence_set_hash,
    },
    message::MessageType,
    peer_governance_exchange::{
        PeerGovernanceBody, PeerGovernancePage, PeerGovernancePageUnsigned, PeerGovernanceRequest,
        PeerGovernanceRequestUnsigned, derive_peer_governance_page_id,
        derive_peer_governance_request_id,
    },
    wire::{Ed25519Signature, GovernanceActionKind, PeerGovernanceRequestNonce, WireVersion},
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubRouterBuilder, PeerGovernanceClient, PeerGovernanceHandler,
    PeerGovernanceService, PeerGovernanceServiceError, ProtocolAcceptError, ProtocolLimits,
    read_frame, write_wire_body,
};
use iroh::SecretKey;
use tokio::sync::Notify;

fn envelope(peer_account: AccountId) -> GovernanceEnvelope {
    let revoked = DeviceRevokedWithLanesPayload {
        ext: hub_core::governance::DeviceRevokedExt {
            revoked_at_ms: Some(1),
            ..Default::default()
        },
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([8; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
        relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
    };
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: peer_account,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::REVOKE_WITH_LANES,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&revoked).unwrap()).unwrap(),
    };
    GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

#[derive(Debug)]
struct OnePageService;

impl PeerGovernanceService for OnePageService {
    async fn handle(
        &self,
        _peer: AuthenticatedTransportPeer,
        request: PeerGovernanceRequest,
        _manifest_authority: ManifestAuthorityCarrier,
        _authority_pages: Vec<ManifestAuthorityPage>,
    ) -> Result<Vec<PeerGovernancePage>, PeerGovernanceServiceError> {
        let unsigned = PeerGovernancePageUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            local_account: request.unsigned.local_account,
            peer_account: request.unsigned.peer_account,
            target_manifest_id: request.unsigned.target_manifest_id,
            responder_device_id: DeviceId::from_bytes([10; 32]),
            responder_device_generation: 1,
            responder_manifest_id: ManifestId::from_bytes([11; 32]),
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            closure_id: PeerGovernanceClosureId::from_bytes([12; 32]),
            page_index: 0,
            envelopes: BoundedVec::new(vec![envelope(request.unsigned.peer_account)]).unwrap(),
            next_cursor: None,
            complete: true,
        };
        Ok(vec![PeerGovernancePage {
            version: WireVersion::new(),
            page_id: derive_peer_governance_page_id(&unsigned).unwrap(),
            unsigned,
            responder_signature: Ed25519Signature::from_bytes([13; 64]),
        }])
    }
}

fn authority(request: &PeerGovernanceRequest) -> (ManifestAuthorityCarrier, ManifestAuthorityPage) {
    let authority_envelope = envelope(request.unsigned.local_account);
    let commitment = ManifestAuthorityCommitment {
        version: WireVersion::new(),
        account_id: request.unsigned.local_account,
        target_manifest_id: request.unsigned.requester_manifest_id,
        target_manifest_generation: 1,
        target_governance_heads: BoundedVec::new(vec![
            authority_envelope.unsigned.governance_op_id,
        ])
        .unwrap(),
        evidence_set_hash: derive_manifest_authority_evidence_set_hash(
            request.unsigned.local_account,
            std::slice::from_ref(&authority_envelope),
        )
        .unwrap(),
        operation_count: 1,
        aggregate_closure_byte_count: encode_canonical_body(&authority_envelope).unwrap().len()
            as u32,
    };
    let unsigned = ManifestAuthorityBindingUnsigned {
        ext: Default::default(),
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
        device_signature: Ed25519Signature::from_bytes([23; 64]),
    };
    (
        ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: binding.clone(),
            inline_manifest_proof: None,
        },
        ManifestAuthorityPage {
            ext: Default::default(),
            version: WireVersion::new(),
            binding_id: binding.binding_id,
            commitment,
            page_index: 0,
            envelopes: ManifestAuthorityPageEnvelopes::new(vec![authority_envelope]).unwrap(),
            next_cursor: None,
            complete: true,
        },
    )
}

#[tokio::test]
async fn peer_governance_client_reads_terminal_page_over_alpn() {
    let server_key = SecretKey::from_bytes(&[51; 32]);
    let client_key = SecretKey::from_bytes(&[52; 32]);
    let server = EndpointConfig::new(server_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::PeerGovernance,
            PeerGovernanceHandler::new(OnePageService),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let unsigned = PeerGovernanceRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        local_account: AccountId::from_bytes([1; 32]),
        peer_account: AccountId::from_bytes([2; 32]),
        target_manifest_id: ManifestId::from_bytes([3; 32]),
        target_governance_op_ids: BoundedVec::new(vec![GovernanceOpId::from_bytes([4; 32])])
            .unwrap(),
        requester_device_id: DeviceId::from_bytes([5; 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([6; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes(*client_key.public().as_bytes()),
        responder_endpoint_id: IrohEndpointId::from_bytes(*server_key.public().as_bytes()),
        request_nonce: PeerGovernanceRequestNonce::from_bytes([7; 32]),
        limit: 16,
    };
    let request = PeerGovernanceRequest {
        version: WireVersion::new(),
        request_id: derive_peer_governance_request_id(&unsigned).unwrap(),
        unsigned,
        requester_signature: Ed25519Signature::from_bytes([14; 64]),
    };
    let (authority, authority_page) = authority(&request);
    let pages = PeerGovernanceClient::new()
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

fn governance_request(
    client_key: &SecretKey,
    server_key: &SecretKey,
    marker: u8,
) -> PeerGovernanceRequest {
    let unsigned = PeerGovernanceRequestUnsigned {
        ext: Default::default(),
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

async fn exchange_governance_on(
    connection: &HubConnection,
    request: &PeerGovernanceRequest,
) -> Vec<PeerGovernancePage> {
    let (authority, authority_page) = authority(request);
    let limits = ProtocolLimits::for_protocol(HubProtocol::PeerGovernance);
    let mut stream = connection.open_bi().await.unwrap();
    write_wire_body(
        stream.send_mut(),
        &PeerGovernanceBody::from_request(request, authority).unwrap(),
        limits.frame_write_timeout,
    )
    .await
    .unwrap();
    write_wire_body(
        stream.send_mut(),
        &PeerGovernanceBody::from_manifest_authority_page(&authority_page).unwrap(),
        limits.frame_write_timeout,
    )
    .await
    .unwrap();
    stream.finish_request().unwrap();
    let mut pages = Vec::new();
    loop {
        let frame = read_frame(
            stream.recv_mut(),
            &[MessageType::PeerGovernance],
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        let page = frame
            .decode::<PeerGovernanceBody>()
            .unwrap()
            .decode_page()
            .unwrap();
        let complete = page.unsigned.complete;
        pages.push(page);
        if complete {
            break;
        }
    }
    stream
        .require_response_end(Duration::from_secs(5))
        .await
        .unwrap();
    pages
}

#[derive(Debug)]
struct ObservedPeerGovernanceHandler {
    inner: PeerGovernanceHandler<OnePageService>,
    finished: Arc<Notify>,
}

impl HubProtocolHandler for ObservedPeerGovernanceHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        let result = self.inner.accept(connection).await;
        self.finished.notify_one();
        result
    }
}

#[tokio::test]
async fn two_exchanges_on_one_connection_both_complete() {
    let server_key = SecretKey::from_bytes(&[53; 32]);
    let client_key = SecretKey::from_bytes(&[54; 32]);
    let server = EndpointConfig::new(server_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::PeerGovernance,
            ObservedPeerGovernanceHandler {
                inner: PeerGovernanceHandler::new(OnePageService),
                finished: Arc::new(Notify::new()),
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::PeerGovernance)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let request = governance_request(&client_key, &server_key, 55);
    let first = exchange_governance_on(&connection, &request).await;
    assert!(first.last().unwrap().unsigned.complete);
    let second = exchange_governance_on(&connection, &request).await;
    assert_eq!(first.len(), second.len());
    assert_eq!(first[0].page_id, second[0].page_id);

    connection.close(0u8.into(), b"two exchanges complete");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn the_handler_ends_when_the_client_closes() {
    let server_key = SecretKey::from_bytes(&[56; 32]);
    let client_key = SecretKey::from_bytes(&[57; 32]);
    let server = EndpointConfig::new(server_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let finished = Arc::new(Notify::new());
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::PeerGovernance,
            ObservedPeerGovernanceHandler {
                inner: PeerGovernanceHandler::new(OnePageService),
                finished: Arc::clone(&finished),
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::PeerGovernance)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let request = governance_request(&client_key, &server_key, 58);
    exchange_governance_on(&connection, &request).await;
    connection.close(0u8.into(), b"client closed");
    tokio::time::timeout(Duration::from_secs(5), finished.notified())
        .await
        .unwrap();

    client.close().await;
    router.shutdown().await.unwrap();
}
