use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant as StdInstant},
};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    device_catalog::{
        CatalogEntry, CatalogIdBody, CatalogPage, CatalogPageUnsigned, CatalogRequest,
        CatalogRequestUnsigned, DeviceCatalogBody, derive_catalog_id, derive_catalog_page_id,
        derive_catalog_request_id,
    },
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    frame::{FRAME_HEADER_LEN, FrameHeader},
    governance::{
        DeviceRevokedWithLanesPayload, DocumentIdBody, GovernanceEnvelope, GovernanceOpIdBody,
        GovernanceRefs, GovernanceUnsigned, ScopeIdBody, derive_governance_op_id, derive_scope_id,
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
        CatalogRequestNonce, DocumentKind, Ed25519Signature, GovernanceActionKind,
        PeerGovernanceRequestNonce, WireVersion,
    },
};
use hub_net::{
    AuthenticatedTransportPeer, AuthorityExchangePolicy, AuthorityTransferResources,
    DeviceCatalogClient, DeviceCatalogClientError, DeviceCatalogHandler, DeviceCatalogService,
    DeviceCatalogServiceError, EndpointConfig, EndpointMode, FrameIoError, HubConnection,
    HubDialer, HubProtocol, HubProtocolHandler, HubRouterBuilder, PeerGovernanceClient,
    PeerGovernanceClientError, PeerGovernanceHandler, PeerGovernanceService,
    PeerGovernanceServiceError, ProtocolAcceptError, ProtocolLimits, ProtocolResourceError,
    read_frame, write_wire_body,
};
use iroh::SecretKey;
use tokio::sync::Notify;

#[derive(Clone, Copy, Debug)]
enum RawPagedMode {
    HeaderOnly,
    StallHeader(Duration),
    StallBody(Duration),
}

#[derive(Debug)]
struct RawPagedHandler {
    message_type: hub_core::message::MessageType,
    request_frames: usize,
    response_bodies: Vec<Vec<u8>>,
    mode: RawPagedMode,
}

impl HubProtocolHandler for RawPagedHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(ProtocolAcceptError::from_err)?;
        for _ in 0..self.request_frames {
            read_frame(
                stream.recv_mut(),
                &[self.message_type],
                Duration::from_secs(2),
            )
            .await
            .map_err(ProtocolAcceptError::from_err)?;
        }
        stream
            .require_request_end(Duration::from_secs(2))
            .await
            .map_err(ProtocolAcceptError::from_err)?;
        match self.mode {
            RawPagedMode::HeaderOnly => {
                let header = FrameHeader::new(self.message_type, self.response_bodies[0].len())
                    .map_err(ProtocolAcceptError::from_err)?;
                stream
                    .send_mut()
                    .write_all(&header.encode())
                    .await
                    .map_err(ProtocolAcceptError::from_err)?;
                stream
                    .finish_response(Duration::from_secs(2))
                    .await
                    .map_err(ProtocolAcceptError::from_err)
            }
            RawPagedMode::StallHeader(delay) => {
                tokio::time::sleep(delay).await;
                Ok(())
            }
            RawPagedMode::StallBody(delay) => {
                let header = FrameHeader::new(self.message_type, self.response_bodies[0].len())
                    .map_err(ProtocolAcceptError::from_err)?;
                stream
                    .send_mut()
                    .write_all(&header.encode())
                    .await
                    .map_err(ProtocolAcceptError::from_err)?;
                tokio::time::sleep(delay).await;
                Ok(())
            }
        }
    }
}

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
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: request.unsigned.account_id,
            entries: BoundedVec::new(Vec::new()).unwrap(),
            manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
            hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
            peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
        };
        let unsigned = CatalogPageUnsigned {
            ext: Default::default(),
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
struct DelayedCatalogService(Duration);

impl DeviceCatalogService for DelayedCatalogService {
    async fn handle(
        &self,
        _peer: AuthenticatedTransportPeer,
        request: CatalogRequest,
        _manifest_authority: ManifestAuthorityCarrier,
        _authority_pages: Vec<ManifestAuthorityPage>,
    ) -> Result<Vec<CatalogPage>, DeviceCatalogServiceError> {
        tokio::time::sleep(self.0).await;
        Ok(catalog_pages(&request))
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
            ext: Default::default(),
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

#[derive(Debug)]
struct DelayedPeerGovernanceService(Duration);

impl PeerGovernanceService for DelayedPeerGovernanceService {
    async fn handle(
        &self,
        _peer: AuthenticatedTransportPeer,
        request: PeerGovernanceRequest,
        _manifest_authority: ManifestAuthorityCarrier,
        _authority_pages: Vec<ManifestAuthorityPage>,
    ) -> Result<Vec<PeerGovernancePage>, PeerGovernanceServiceError> {
        tokio::time::sleep(self.0).await;
        Ok(peer_governance_pages(&request))
    }
}

fn governance_envelope(account_id: AccountId, marker: u8) -> GovernanceEnvelope {
    let payload = DeviceRevokedWithLanesPayload {
        ext: hub_core::governance::DeviceRevokedExt {
            revoked_at_ms: Some(1),
            ..Default::default()
        },
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([marker; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
        relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
    };
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::REVOKE_WITH_LANES,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        signature: Ed25519Signature::from_bytes([marker.wrapping_add(1); 64]),
    }
}

fn authority(request: &CatalogRequest) -> (ManifestAuthorityCarrier, ManifestAuthorityPage) {
    let payload = DeviceRevokedWithLanesPayload {
        ext: hub_core::governance::DeviceRevokedExt {
            revoked_at_ms: Some(1),
            ..Default::default()
        },
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([21; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
        relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
    };
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: request.unsigned.account_id,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::REVOKE_WITH_LANES,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    let envelope = GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        signature: Ed25519Signature::from_bytes([22; 64]),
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
        ext: Default::default(),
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
            ext: Default::default(),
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
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([marker; 32]),
        requester_device_id: DeviceId::from_bytes([marker.wrapping_add(1); 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([marker.wrapping_add(2); 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes(*client_key.public().as_bytes()),
        responder_endpoint_id: IrohEndpointId::from_bytes(*server_key.public().as_bytes()),
        request_nonce: CatalogRequestNonce::from_bytes([marker.wrapping_add(3); 32]),
        known_catalog_id: None,
        limit: 16,
    };
    CatalogRequest {
        version: WireVersion::new(),
        request_id: derive_catalog_request_id(&unsigned).unwrap(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([marker.wrapping_add(4); 64]),
    }
}

fn catalog_pages(request: &CatalogRequest) -> Vec<CatalogPage> {
    let scope_id = derive_scope_id(&ScopeIdBody::account(request.unsigned.account_id)).unwrap();
    let mut entries = (0..2)
        .map(|partition| {
            let descriptor = SyncDocumentDescriptor::account(DocumentIdBody {
                version: WireVersion::new(),
                scope_id,
                document_kind: DocumentKind::NOTE,
                partition,
                generation: 1,
            });
            CatalogEntry {
                version: WireVersion::new(),
                document_id: descriptor.derive_document_id().unwrap(),
                descriptor,
                heads: SyncHeads::new(Vec::new()).unwrap(),
            }
        })
        .collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.document_id);
    let catalog = CatalogIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: request.unsigned.account_id,
        entries: BoundedVec::new(entries.clone()).unwrap(),
        manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
        hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
    };
    let catalog_id = derive_catalog_id(&catalog).unwrap();
    entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let complete = index == 1;
            let unsigned = CatalogPageUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                account_id: request.unsigned.account_id,
                responder_device_id: DeviceId::from_bytes([101; 32]),
                responder_device_generation: 1,
                responder_manifest_id: ManifestId::from_bytes([102; 32]),
                initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
                responder_endpoint_id: request.unsigned.responder_endpoint_id,
                catalog_id,
                page_index: index as u32,
                next_cursor: (!complete).then_some(entry.document_id),
                entries: BoundedVec::new(vec![entry]).unwrap(),
                manifests: BoundedVec::new(Vec::new()).unwrap(),
                hub_cards: BoundedVec::new(Vec::new()).unwrap(),
                peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                next_manifest_cursor: None,
                next_hub_card_cursor: None,
                complete,
            };
            CatalogPage {
                version: WireVersion::new(),
                page_id: derive_catalog_page_id(&unsigned).unwrap(),
                unsigned,
                responder_signature: Ed25519Signature::from_bytes([103 + index as u8; 64]),
            }
        })
        .collect()
}

fn peer_governance_request(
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
        device_signature: Ed25519Signature::from_bytes([82; 64]),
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
            envelopes: ManifestAuthorityPageEnvelopes::new(vec![envelope]).unwrap(),
            next_cursor: None,
            complete: true,
        },
    )
}

fn peer_governance_pages(request: &PeerGovernanceRequest) -> Vec<PeerGovernancePage> {
    let mut envelopes = vec![
        governance_envelope(request.unsigned.peer_account, 105),
        governance_envelope(request.unsigned.peer_account, 106),
    ];
    envelopes.sort_by_key(|envelope| envelope.unsigned.governance_op_id);
    envelopes
        .into_iter()
        .enumerate()
        .map(|(index, envelope)| {
            let complete = index == 1;
            let unsigned = PeerGovernancePageUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                local_account: request.unsigned.local_account,
                peer_account: request.unsigned.peer_account,
                target_manifest_id: request.unsigned.target_manifest_id,
                responder_device_id: DeviceId::from_bytes([107; 32]),
                responder_device_generation: 1,
                responder_manifest_id: ManifestId::from_bytes([108; 32]),
                initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
                responder_endpoint_id: request.unsigned.responder_endpoint_id,
                closure_id: PeerGovernanceClosureId::from_bytes([109; 32]),
                page_index: index as u32,
                next_cursor: (!complete).then_some(envelope.unsigned.governance_op_id),
                envelopes: BoundedVec::new(vec![envelope]).unwrap(),
                complete,
            };
            PeerGovernancePage {
                version: WireVersion::new(),
                page_id: derive_peer_governance_page_id(&unsigned).unwrap(),
                unsigned,
                responder_signature: Ed25519Signature::from_bytes([110 + index as u8; 64]),
            }
        })
        .collect()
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
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        requester_device_id: DeviceId::from_bytes([2; 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([3; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes(*client_key.public().as_bytes()),
        responder_endpoint_id: IrohEndpointId::from_bytes(*server_key.public().as_bytes()),
        request_nonce: CatalogRequestNonce::from_bytes([4; 32]),
        known_catalog_id: None,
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
async fn catalog_delayed_pages_outlive_the_fixed_frame_deadline() {
    let server_key = SecretKey::from_bytes(&[111; 32]);
    let client_key = SecretKey::from_bytes(&[112; 32]);
    let request = request(&client_key, &server_key, 113);
    let (authority, authority_page) = authority(&request);
    let pages = catalog_pages(&request);
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(DelayedCatalogService(Duration::from_millis(80)))
                .with_deadline_policy(
                    AuthorityExchangePolicy::new(
                        128 * 1024 * 1024,
                        Duration::from_millis(100),
                        Duration::from_millis(250),
                        Duration::from_secs(3),
                    )
                    .unwrap(),
                ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let fixed_frame_ceiling = Duration::from_millis(60);
    let policy = AuthorityExchangePolicy::new(
        128 * 1024 * 1024,
        Duration::from_millis(100),
        Duration::from_millis(250),
        Duration::from_secs(2),
    )
    .unwrap();
    let started = StdInstant::now();
    let received = DeviceCatalogClient::with_deadline_policy(policy)
        .fetch(
            &client,
            router.endpoint().addr(),
            &request,
            &authority,
            &[authority_page],
        )
        .await
        .unwrap();
    assert!(started.elapsed() > fixed_frame_ceiling);
    assert_eq!(received, pages);

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn catalog_client_rejects_aggregate_crossing_from_header() {
    let server_key = SecretKey::from_bytes(&[131; 32]);
    let client_key = SecretKey::from_bytes(&[132; 32]);
    let request = request(&client_key, &server_key, 133);
    let (authority, authority_page) = authority(&request);
    let response_bodies = catalog_pages(&request)
        .into_iter()
        .map(|page| encode_canonical_body(&DeviceCatalogBody::from_page(&page).unwrap()).unwrap())
        .collect();
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            RawPagedHandler {
                message_type: hub_core::message::MessageType::DeviceCatalog,
                request_frames: 2,
                response_bodies,
                mode: RawPagedMode::HeaderOnly,
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let error = DeviceCatalogClient::new()
        .with_response_frame_limit(FRAME_HEADER_LEN + 1)
        .unwrap()
        .fetch(
            &client,
            router.endpoint().addr(),
            &request,
            &authority,
            &[authority_page],
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        DeviceCatalogClientError::Frame(FrameIoError::Resource(
            ProtocolResourceError::AuthorityExchangeByteLimit
        ))
    ));

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn catalog_handler_oversize_writes_no_partial_response() {
    let server_key = SecretKey::from_bytes(&[137; 32]);
    let client_key = SecretKey::from_bytes(&[138; 32]);
    let request = request(&client_key, &server_key, 139);
    let (authority, authority_page) = authority(&request);
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(OnePageService)
                .with_response_frame_limit(1)
                .unwrap(),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::DeviceCatalog)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    write_wire_body(
        stream.send_mut(),
        &DeviceCatalogBody::from_request(&request, authority).unwrap(),
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    write_wire_body(
        stream.send_mut(),
        &DeviceCatalogBody::from_manifest_authority_page(&authority_page).unwrap(),
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    stream.finish_request().unwrap();

    let first = tokio::time::timeout(
        Duration::from_secs(2),
        stream.recv_mut().read_chunk(usize::MAX),
    )
    .await
    .expect("oversize handler must close response");
    assert!(!matches!(first, Ok(Some(_))));

    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn catalog_stalled_header_and_body_fail_promptly() {
    for (index, mode) in [
        RawPagedMode::StallHeader(Duration::from_millis(180)),
        RawPagedMode::StallBody(Duration::from_millis(180)),
    ]
    .into_iter()
    .enumerate()
    {
        let server_key = SecretKey::from_bytes(&[114 + index as u8 * 2; 32]);
        let client_key = SecretKey::from_bytes(&[115 + index as u8 * 2; 32]);
        let request = request(&client_key, &server_key, 118 + index as u8);
        let (authority, authority_page) = authority(&request);
        let response_bodies = catalog_pages(&request)
            .iter()
            .map(|page| {
                encode_canonical_body(&DeviceCatalogBody::from_page(page).unwrap()).unwrap()
            })
            .collect();
        let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
        let router = HubRouterBuilder::new(server)
            .accept_handler(
                HubProtocol::DeviceCatalog,
                RawPagedHandler {
                    message_type: hub_core::message::MessageType::DeviceCatalog,
                    request_frames: 2,
                    response_bodies,
                    mode,
                },
            )
            .unwrap()
            .spawn()
            .unwrap();
        let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
        let policy = AuthorityExchangePolicy::new(
            512 * 1024 * 1024,
            Duration::from_millis(20),
            Duration::from_millis(80),
            Duration::from_millis(300),
        )
        .unwrap();
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            // This timing fixture admits only its small response. The production population
            // cap can exceed this deliberately tiny 300 ms exchange policy.
            DeviceCatalogClient::with_deadline_policy(policy)
                .with_response_frame_limit(1024 * 1024)
                .unwrap()
                .fetch(
                    &client,
                    router.endpoint().addr(),
                    &request,
                    &authority,
                    &[authority_page],
                ),
        )
        .await
        .expect("stalled catalog must fail within bounded deadline")
        .unwrap_err();
        assert!(
            matches!(
                error,
                DeviceCatalogClientError::Frame(FrameIoError::ReadTimeout)
            ),
            "unexpected stalled-frame error: {error:?}"
        );

        client.close().await;
        router.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn peer_governance_delayed_pages_outlive_the_fixed_frame_deadline() {
    let server_key = SecretKey::from_bytes(&[121; 32]);
    let client_key = SecretKey::from_bytes(&[122; 32]);
    let request = peer_governance_request(&client_key, &server_key, 123);
    let (authority, authority_page) = peer_governance_authority(&request);
    let pages = peer_governance_pages(&request);
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::PeerGovernance,
            PeerGovernanceHandler::new(DelayedPeerGovernanceService(Duration::from_millis(80)))
                .with_deadline_policy(
                    AuthorityExchangePolicy::new(
                        128 * 1024 * 1024,
                        Duration::from_millis(100),
                        Duration::from_millis(250),
                        Duration::from_secs(3),
                    )
                    .unwrap(),
                ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let fixed_frame_ceiling = Duration::from_millis(60);
    let policy = AuthorityExchangePolicy::new(
        128 * 1024 * 1024,
        Duration::from_millis(100),
        Duration::from_millis(250),
        Duration::from_secs(2),
    )
    .unwrap();
    let started = StdInstant::now();
    let received = PeerGovernanceClient::with_deadline_policy(policy)
        .fetch(
            &client,
            router.endpoint().addr(),
            &request,
            &authority,
            &[authority_page],
        )
        .await
        .unwrap();
    assert!(started.elapsed() > fixed_frame_ceiling);
    assert_eq!(received, pages);

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn peer_governance_client_rejects_aggregate_crossing_from_header() {
    let server_key = SecretKey::from_bytes(&[134; 32]);
    let client_key = SecretKey::from_bytes(&[135; 32]);
    let request = peer_governance_request(&client_key, &server_key, 136);
    let (authority, authority_page) = peer_governance_authority(&request);
    let response_bodies = peer_governance_pages(&request)
        .into_iter()
        .map(|page| encode_canonical_body(&PeerGovernanceBody::from_page(&page).unwrap()).unwrap())
        .collect();
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::PeerGovernance,
            RawPagedHandler {
                message_type: hub_core::message::MessageType::PeerGovernance,
                request_frames: 2,
                response_bodies,
                mode: RawPagedMode::HeaderOnly,
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let error = PeerGovernanceClient::new()
        .with_response_frame_limit(FRAME_HEADER_LEN + 1)
        .unwrap()
        .fetch(
            &client,
            router.endpoint().addr(),
            &request,
            &authority,
            &[authority_page],
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        PeerGovernanceClientError::Frame(FrameIoError::Resource(
            ProtocolResourceError::AuthorityExchangeByteLimit
        ))
    ));

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn peer_governance_handler_oversize_writes_no_partial_response() {
    let server_key = SecretKey::from_bytes(&[140; 32]);
    let client_key = SecretKey::from_bytes(&[141; 32]);
    let request = peer_governance_request(&client_key, &server_key, 142);
    let (authority, authority_page) = peer_governance_authority(&request);
    let calls = Arc::new(AtomicUsize::new(0));
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::PeerGovernance,
            PeerGovernanceHandler::new(CountingPeerGovernanceService(Arc::clone(&calls)))
                .with_response_frame_limit(1)
                .unwrap(),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::PeerGovernance)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    write_wire_body(
        stream.send_mut(),
        &PeerGovernanceBody::from_request(&request, authority).unwrap(),
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    write_wire_body(
        stream.send_mut(),
        &PeerGovernanceBody::from_manifest_authority_page(&authority_page).unwrap(),
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    stream.finish_request().unwrap();

    let first = tokio::time::timeout(
        Duration::from_secs(2),
        stream.recv_mut().read_chunk(usize::MAX),
    )
    .await
    .expect("oversize handler must close response");
    assert!(!matches!(first, Ok(Some(_))));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn peer_governance_stalled_header_and_body_fail_promptly() {
    for (index, mode) in [
        RawPagedMode::StallHeader(Duration::from_millis(180)),
        RawPagedMode::StallBody(Duration::from_millis(180)),
    ]
    .into_iter()
    .enumerate()
    {
        let server_key = SecretKey::from_bytes(&[124 + index as u8 * 2; 32]);
        let client_key = SecretKey::from_bytes(&[125 + index as u8 * 2; 32]);
        let request = peer_governance_request(&client_key, &server_key, 128 + index as u8);
        let (authority, authority_page) = peer_governance_authority(&request);
        let response_bodies = peer_governance_pages(&request)
            .iter()
            .map(|page| {
                encode_canonical_body(&PeerGovernanceBody::from_page(page).unwrap()).unwrap()
            })
            .collect();
        let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
        let router = HubRouterBuilder::new(server)
            .accept_handler(
                HubProtocol::PeerGovernance,
                RawPagedHandler {
                    message_type: hub_core::message::MessageType::PeerGovernance,
                    request_frames: 2,
                    response_bodies,
                    mode,
                },
            )
            .unwrap()
            .spawn()
            .unwrap();
        let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
        let policy = AuthorityExchangePolicy::new(
            512 * 1024 * 1024,
            Duration::from_millis(20),
            Duration::from_millis(80),
            Duration::from_millis(300),
        )
        .unwrap();
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            PeerGovernanceClient::with_deadline_policy(policy).fetch(
                &client,
                router.endpoint().addr(),
                &request,
                &authority,
                &[authority_page],
            ),
        )
        .await
        .expect("stalled governance must fail within bounded deadline")
        .unwrap_err();
        assert!(matches!(
            error,
            PeerGovernanceClientError::Frame(FrameIoError::ReadTimeout)
        ));

        client.close().await;
        router.shutdown().await.unwrap();
    }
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
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([11; 32]),
        requester_device_id: DeviceId::from_bytes([12; 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([13; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes([99; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes(*server_key.public().as_bytes()),
        request_nonce: CatalogRequestNonce::from_bytes([14; 32]),
        known_catalog_id: None,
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

#[derive(Debug)]
struct ObservedDeviceCatalogHandler<S> {
    inner: DeviceCatalogHandler<S>,
    finished: Arc<Notify>,
}

impl<S: DeviceCatalogService> HubProtocolHandler for ObservedDeviceCatalogHandler<S> {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        let result = self.inner.accept(connection).await;
        self.finished.notify_one();
        result
    }
}

async fn exchange_catalog_on(
    connection: &HubConnection,
    request: &CatalogRequest,
) -> Vec<CatalogPage> {
    let (authority, authority_page) = authority(request);
    let limits = ProtocolLimits::for_protocol(HubProtocol::DeviceCatalog);
    let mut stream = connection.open_bi().await.unwrap();
    write_wire_body(
        stream.send_mut(),
        &DeviceCatalogBody::from_request(request, authority).unwrap(),
        limits.frame_write_timeout,
    )
    .await
    .unwrap();
    write_wire_body(
        stream.send_mut(),
        &DeviceCatalogBody::from_manifest_authority_page(&authority_page).unwrap(),
        limits.frame_write_timeout,
    )
    .await
    .unwrap();
    stream.finish_request().unwrap();
    let profile_frame = read_frame(
        stream.recv_mut(),
        &[hub_core::message::MessageType::DeviceCatalog],
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    let profile_page = profile_frame
        .decode::<DeviceCatalogBody>()
        .unwrap()
        .decode_profile_card_page()
        .unwrap();
    assert!(profile_page.complete);
    let mut pages = Vec::new();
    loop {
        let frame = read_frame(
            stream.recv_mut(),
            &[hub_core::message::MessageType::DeviceCatalog],
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        let page = frame
            .decode::<DeviceCatalogBody>()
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

#[tokio::test]
async fn two_exchanges_on_one_connection_both_complete() {
    let server_key = SecretKey::from_bytes(&[81; 32]);
    let client_key = SecretKey::from_bytes(&[82; 32]);
    let server = EndpointConfig::new(server_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            ObservedDeviceCatalogHandler {
                inner: DeviceCatalogHandler::new(OnePageService),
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
    let connection = HubDialer::new(HubProtocol::DeviceCatalog)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let request = request(&client_key, &server_key, 83);
    let first = exchange_catalog_on(&connection, &request).await;
    assert!(first.last().unwrap().unsigned.complete);
    let second = exchange_catalog_on(&connection, &request).await;
    assert_eq!(first, second);

    connection.close(0u8.into(), b"two exchanges complete");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn the_handler_ends_when_the_client_closes() {
    let server_key = SecretKey::from_bytes(&[91; 32]);
    let client_key = SecretKey::from_bytes(&[92; 32]);
    let server = EndpointConfig::new(server_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let finished = Arc::new(Notify::new());
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            ObservedDeviceCatalogHandler {
                inner: DeviceCatalogHandler::new(OnePageService),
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
    let connection = HubDialer::new(HubProtocol::DeviceCatalog)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let request = request(&client_key, &server_key, 93);
    exchange_catalog_on(&connection, &request).await;
    connection.close(0u8.into(), b"client closed");
    tokio::time::timeout(Duration::from_secs(5), finished.notified())
        .await
        .unwrap();

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn client_accepts_a_one_page_data_empty_reply() {
    let server_key = SecretKey::from_bytes(&[201; 32]);
    let client_key = SecretKey::from_bytes(&[202; 32]);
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
    let request = request(&client_key, &server_key, 203);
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
    assert!(pages[0].unsigned.entries.is_empty());
    assert!(pages[0].unsigned.manifests.is_empty());
    assert!(pages[0].unsigned.hub_cards.is_empty());
    assert!(pages[0].unsigned.peer_governance_summaries.is_empty());

    client.close().await;
    router.shutdown().await.unwrap();
}
