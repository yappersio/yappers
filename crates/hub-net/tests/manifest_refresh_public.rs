use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    governance::{
        DeviceRevokedPayload, GovernanceOpIdBody, GovernanceRefs, RootGovernanceEnvelope,
        RootGovernanceUnsigned, derive_governance_op_id,
    },
    hub_card::{HubCard, HubCardUnsigned},
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapAnchor, HubCardGovernanceBootstrapAnchorUnsigned,
        HubCardGovernanceBootstrapPage, HubCardGovernanceBootstrapPageEnvelopes,
        HubCardGovernanceBootstrapPageUnsigned, HubCardGovernanceBootstrapRequest,
        HubCardGovernanceBootstrapRequestUnsigned,
        derive_hub_card_governance_bootstrap_aggregate_closure_byte_count,
        derive_hub_card_governance_bootstrap_anchor_id,
        derive_hub_card_governance_bootstrap_evidence_set_hash,
        derive_hub_card_governance_bootstrap_page_id,
        derive_hub_card_governance_bootstrap_request_id, derive_hub_card_hash,
    },
    ids::{AccountId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId},
    manifest::{DirectAddresses, RelayUrls, TransportBinding, TransportBindingUnsigned},
    manifest_refresh::ManifestRefreshBody,
    message::MessageType,
    wire::{
        Ed25519PublicKey, Ed25519Signature, FriendSubmissionSecret, GovernanceActionKind,
        HubCardGovernanceBootstrapPurpose, HubCardGovernanceBootstrapRequestNonce, WireVersion,
    },
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode,
    HubCardGovernanceBootstrapResponseBuildError, HubCardGovernanceBootstrapResponseBuilder,
    HubConnection, HubDialer, HubProtocol, HubProtocolHandler, HubRouterBuilder,
    ManifestRefreshClient, ManifestRefreshClientError, ManifestRefreshHandler,
    ManifestRefreshService, ManifestRefreshServiceError,
    PreparedHubCardGovernanceBootstrapResponse, PreparedManifestRefreshResponse,
    ProtocolAcceptError, ProtocolLimits, read_frame, write_wire_body,
};
use iroh::{EndpointAddr, SecretKey};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);

fn endpoint_id(key: &SecretKey) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*key.public().as_bytes())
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
        parents: GovernanceRefs::new(Vec::new()).unwrap(),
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
        root_signature: Ed25519Signature::from_bytes([marker + 40; 64]),
    }
}

fn candidate_card(
    account_id: AccountId,
    responder_device_id: DeviceId,
    responder_endpoint_id: IrohEndpointId,
    target_manifest_id: ManifestId,
) -> HubCard {
    HubCard {
        version: WireVersion::new(),
        unsigned: HubCardUnsigned {
            version: WireVersion::new(),
            account_id,
            rotation_epoch: 3,
            signer_device_id: responder_device_id,
            signer_device_generation: 4,
            signer_public_key: Ed25519PublicKey::from_bytes([32; 32]),
            transport_binding: TransportBinding {
                version: WireVersion::new(),
                unsigned: TransportBindingUnsigned {
                    version: WireVersion::new(),
                    account_id,
                    device_id: responder_device_id,
                    device_generation: 4,
                    iroh_endpoint_id: responder_endpoint_id,
                    addressing_generation: 1,
                    direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                },
                device_signature: Ed25519Signature::from_bytes([31; 64]),
            },
            manifest_id: target_manifest_id,
            manifest_generation: 5,
            inline_manifest_proof: None,
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes([33; 32]),
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([34; 32]),
            friend_submission_secret: FriendSubmissionSecret::from_bytes([35; 16]),
        },
        device_signature: Ed25519Signature::from_bytes([36; 64]),
    }
}

fn fixture(
    initiator_endpoint_id: IrohEndpointId,
    responder_endpoint_id: IrohEndpointId,
) -> (
    HubCard,
    HubCardGovernanceBootstrapRequest,
    HubCardGovernanceBootstrapAnchor,
    Vec<HubCardGovernanceBootstrapPage>,
) {
    fixture_with_limit(initiator_endpoint_id, responder_endpoint_id, 1)
}

fn fixture_with_limit(
    initiator_endpoint_id: IrohEndpointId,
    responder_endpoint_id: IrohEndpointId,
    limit: u16,
) -> (
    HubCard,
    HubCardGovernanceBootstrapRequest,
    HubCardGovernanceBootstrapAnchor,
    Vec<HubCardGovernanceBootstrapPage>,
) {
    let account_id = AccountId::from_bytes([1; 32]);
    let responder_device_id = DeviceId::from_bytes([2; 32]);
    let target_manifest_id = ManifestId::from_bytes([3; 32]);
    let card = candidate_card(
        account_id,
        responder_device_id,
        responder_endpoint_id,
        target_manifest_id,
    );
    let request_unsigned = HubCardGovernanceBootstrapRequestUnsigned {
        version: WireVersion::new(),
        candidate_card_hash: derive_hub_card_hash(&card).unwrap(),
        account_id,
        card_rotation_epoch: card.unsigned.rotation_epoch,
        target_manifest_id,
        target_manifest_generation: card.unsigned.manifest_generation,
        responder_device_id,
        responder_device_generation: card.unsigned.signer_device_generation,
        initiator_endpoint_id,
        responder_endpoint_id,
        purpose: HubCardGovernanceBootstrapPurpose::HUB_CARD_IMPORT,
        request_nonce: HubCardGovernanceBootstrapRequestNonce::from_bytes([4; 32]),
        limit,
    };
    let request = HubCardGovernanceBootstrapRequest {
        version: WireVersion::new(),
        request_id: derive_hub_card_governance_bootstrap_request_id(&request_unsigned).unwrap(),
        unsigned: request_unsigned,
    };
    let mut envelopes = vec![
        governance_envelope(account_id, 20),
        governance_envelope(account_id, 21),
    ];
    envelopes.sort_by_key(|envelope| envelope.unsigned.governance_op_id);
    let target_governance_heads = GovernanceRefs::new(
        envelopes
            .iter()
            .map(|envelope| envelope.unsigned.governance_op_id)
            .collect(),
    )
    .unwrap();
    let anchor_unsigned = HubCardGovernanceBootstrapAnchorUnsigned {
        version: WireVersion::new(),
        request_id: request.request_id,
        candidate_card_hash: request.unsigned.candidate_card_hash,
        account_id,
        card_rotation_epoch: request.unsigned.card_rotation_epoch,
        target_manifest_id,
        target_manifest_generation: request.unsigned.target_manifest_generation,
        target_governance_heads,
        responder_device_id,
        responder_device_generation: request.unsigned.responder_device_generation,
        initiator_endpoint_id,
        responder_endpoint_id,
        purpose: request.unsigned.purpose,
        request_nonce: request.unsigned.request_nonce,
        limit: request.unsigned.limit,
        evidence_set_hash: derive_hub_card_governance_bootstrap_evidence_set_hash(
            account_id, &envelopes,
        )
        .unwrap(),
        operation_count: envelopes.len() as u32,
        aggregate_closure_byte_count:
            derive_hub_card_governance_bootstrap_aggregate_closure_byte_count(&envelopes).unwrap(),
    };
    let anchor = HubCardGovernanceBootstrapAnchor {
        version: WireVersion::new(),
        anchor_id: derive_hub_card_governance_bootstrap_anchor_id(&anchor_unsigned).unwrap(),
        unsigned: anchor_unsigned,
        responder_signature: Ed25519Signature::from_bytes([37; 64]),
    };
    let pages = envelopes
        .into_iter()
        .enumerate()
        .map(|(index, envelope)| {
            let complete = index == 1;
            let unsigned = HubCardGovernanceBootstrapPageUnsigned {
                version: WireVersion::new(),
                request_id: request.request_id,
                anchor_id: anchor.anchor_id,
                candidate_card_hash: anchor.unsigned.candidate_card_hash,
                account_id,
                card_rotation_epoch: anchor.unsigned.card_rotation_epoch,
                target_manifest_id,
                target_manifest_generation: anchor.unsigned.target_manifest_generation,
                target_governance_heads: anchor.unsigned.target_governance_heads.clone(),
                responder_device_id,
                responder_device_generation: anchor.unsigned.responder_device_generation,
                initiator_endpoint_id,
                responder_endpoint_id,
                purpose: anchor.unsigned.purpose,
                request_nonce: anchor.unsigned.request_nonce,
                evidence_set_hash: anchor.unsigned.evidence_set_hash,
                operation_count: anchor.unsigned.operation_count,
                aggregate_closure_byte_count: anchor.unsigned.aggregate_closure_byte_count,
                page_index: index as u32,
                envelopes: HubCardGovernanceBootstrapPageEnvelopes::new(vec![envelope.clone()])
                    .unwrap(),
                next_cursor: (!complete).then_some(envelope.unsigned.governance_op_id),
                complete,
            };
            HubCardGovernanceBootstrapPage {
                version: WireVersion::new(),
                page_id: derive_hub_card_governance_bootstrap_page_id(&unsigned).unwrap(),
                unsigned,
                responder_signature: Ed25519Signature::from_bytes([40 + index as u8; 64]),
            }
        })
        .collect();
    (card, request, anchor, pages)
}

#[test]
fn public_builder_accepts_underfilled_pages_bounded_by_claimed_operations() {
    let client_key = SecretKey::from_bytes(&[123; 32]);
    let server_key = SecretKey::from_bytes(&[124; 32]);
    let (card, request, anchor, pages) =
        fixture_with_limit(endpoint_id(&client_key), endpoint_id(&server_key), 512);
    assert_eq!(pages.len(), 2);
    assert!(
        pages
            .iter()
            .all(|page| page.unsigned.envelopes.len() < usize::from(request.unsigned.limit))
    );

    let mut builder =
        HubCardGovernanceBootstrapResponseBuilder::new(card, &request, anchor).unwrap();
    for page in pages {
        builder.push(page).unwrap();
    }
    builder.finish(&request).unwrap();
}

#[derive(Debug)]
struct PublicService {
    expected_peer: IrohEndpointId,
    card: HubCard,
    request: HubCardGovernanceBootstrapRequest,
    anchor: HubCardGovernanceBootstrapAnchor,
    pages: Vec<HubCardGovernanceBootstrapPage>,
    called: Arc<AtomicBool>,
}

impl ManifestRefreshService for PublicService {
    async fn handle(
        &self,
        _peer: AuthenticatedTransportPeer,
        _request: hub_core::manifest_refresh::ManifestRefreshRequest,
    ) -> Result<PreparedManifestRefreshResponse, ManifestRefreshServiceError> {
        Err(ManifestRefreshServiceError::Rejected)
    }

    async fn handle_public_hub_card_governance_bootstrap(
        &self,
        peer: AuthenticatedTransportPeer,
        request: HubCardGovernanceBootstrapRequest,
    ) -> Result<PreparedHubCardGovernanceBootstrapResponse, ManifestRefreshServiceError> {
        self.called.store(true, Ordering::SeqCst);
        assert_eq!(peer.endpoint_id(), self.expected_peer);
        assert_eq!(request, self.request);
        let mut response = HubCardGovernanceBootstrapResponseBuilder::new(
            self.card.clone(),
            &request,
            self.anchor.clone(),
        )?;
        for page in self.pages.clone() {
            response.push(page)?;
        }
        Ok(response.finish(&request)?)
    }
}

#[derive(Debug)]
struct AuthenticatedOnlyService;

impl ManifestRefreshService for AuthenticatedOnlyService {
    async fn handle(
        &self,
        _peer: AuthenticatedTransportPeer,
        _request: hub_core::manifest_refresh::ManifestRefreshRequest,
    ) -> Result<PreparedManifestRefreshResponse, ManifestRefreshServiceError> {
        Err(ManifestRefreshServiceError::Rejected)
    }
}

#[derive(Debug)]
struct ResponseSequenceHandler {
    bodies: Vec<ManifestRefreshBody>,
}

impl HubProtocolHandler for ResponseSequenceHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        let limits = ProtocolLimits::for_protocol(HubProtocol::ManifestRefresh);
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(ProtocolAcceptError::from_err)?;
        read_frame(
            stream.recv_mut(),
            &[MessageType::ManifestRefresh],
            limits.frame_read_timeout,
        )
        .await
        .map_err(ProtocolAcceptError::from_err)?;
        stream
            .require_request_end(FINISH_TIMEOUT)
            .await
            .map_err(ProtocolAcceptError::from_err)?;
        for body in &self.bodies {
            write_wire_body(stream.send_mut(), body, limits.frame_write_timeout)
                .await
                .map_err(ProtocolAcceptError::from_err)?;
        }
        stream
            .finish_response(FINISH_TIMEOUT)
            .await
            .map_err(ProtocolAcceptError::from_err)
    }
}

async fn send_raw_request(
    endpoint: &hub_net::IrohEndpoint,
    destination: EndpointAddr,
    request: &HubCardGovernanceBootstrapRequest,
    trailing: bool,
) {
    let dialer = HubDialer::new(HubProtocol::ManifestRefresh);
    let connection = dialer.connect(endpoint, destination).await.unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    let body = ManifestRefreshBody::from_hub_card_governance_bootstrap_request(request).unwrap();
    write_wire_body(
        stream.send_mut(),
        &body,
        dialer.limits().frame_write_timeout,
    )
    .await
    .unwrap();
    if trailing {
        stream.send_mut().write_all(b"trailing").await.unwrap();
    }
    stream.finish_request().unwrap();
    assert!(
        read_frame(
            stream.recv_mut(),
            &[MessageType::ManifestRefresh],
            dialer.limits().frame_read_timeout,
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn public_fetch_returns_anchor_pages_and_authenticated_peer() {
    let server_key = SecretKey::from_bytes(&[61; 32]);
    let client_key = SecretKey::from_bytes(&[62; 32]);
    let server_id = endpoint_id(&server_key);
    let client_id = endpoint_id(&client_key);
    let (card, request, anchor, pages) = fixture(client_id, server_id);
    let called = Arc::new(AtomicBool::new(false));
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::ManifestRefresh,
            ManifestRefreshHandler::new(PublicService {
                expected_peer: client_id,
                card: card.clone(),
                request: request.clone(),
                anchor: anchor.clone(),
                pages: pages.clone(),
                called: Arc::clone(&called),
            }),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let response = ManifestRefreshClient::new()
        .fetch_hub_card_governance_bootstrap(&client, router.endpoint().addr(), &card, &request)
        .await
        .unwrap();
    assert_eq!(response.authenticated_peer().endpoint_id(), server_id);
    assert_eq!(response.anchor(), &anchor);
    assert_eq!(response.pages(), pages);
    assert!(called.load(Ordering::SeqCst));

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn authenticated_only_service_rejects_public_branch_by_default() {
    let server_key = SecretKey::from_bytes(&[63; 32]);
    let client_key = SecretKey::from_bytes(&[64; 32]);
    let (card, request, _, _) = fixture(endpoint_id(&client_key), endpoint_id(&server_key));
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::ManifestRefresh,
            ManifestRefreshHandler::new(AuthenticatedOnlyService),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    assert!(
        ManifestRefreshClient::new()
            .fetch_hub_card_governance_bootstrap(
                &client,
                router.endpoint().addr(),
                &card,
                &request,
            )
            .await
            .is_err()
    );

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn public_handler_rejects_wrong_peer_responder_and_trailing_bytes_before_service() {
    for scenario in 0..3 {
        let server_key = SecretKey::from_bytes(&[70 + scenario; 32]);
        let client_key = SecretKey::from_bytes(&[80 + scenario; 32]);
        let captured_key = SecretKey::from_bytes(&[90 + scenario; 32]);
        let server_id = endpoint_id(&server_key);
        let client_id = endpoint_id(&client_key);
        let request_initiator = if scenario == 0 {
            endpoint_id(&captured_key)
        } else {
            client_id
        };
        let request_responder = if scenario == 1 {
            endpoint_id(&captured_key)
        } else {
            server_id
        };
        let (card, request, anchor, pages) = fixture(request_initiator, request_responder);
        let called = Arc::new(AtomicBool::new(false));
        let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
        let router = HubRouterBuilder::new(server)
            .accept_handler(
                HubProtocol::ManifestRefresh,
                ManifestRefreshHandler::new(PublicService {
                    expected_peer: client_id,
                    card,
                    request: request.clone(),
                    anchor,
                    pages,
                    called: Arc::clone(&called),
                }),
            )
            .unwrap()
            .spawn()
            .unwrap();
        let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();

        send_raw_request(&client, router.endpoint().addr(), &request, scenario == 2).await;
        assert!(!called.load(Ordering::SeqCst));

        client.close().await;
        router.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn public_client_rejects_wrong_local_and_destination_before_dial() {
    let client_key = SecretKey::from_bytes(&[101; 32]);
    let expected_client = SecretKey::from_bytes(&[102; 32]);
    let server_key = SecretKey::from_bytes(&[103; 32]);
    let wrong_server = SecretKey::from_bytes(&[104; 32]);
    let (card, request, _, _) = fixture(endpoint_id(&expected_client), endpoint_id(&server_key));
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let error = ManifestRefreshClient::new()
        .fetch_hub_card_governance_bootstrap(
            &client,
            EndpointAddr::new(server_key.public()),
            &card,
            &request,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ManifestRefreshClientError::EndpointMismatch
    ));

    let expected_client = EndpointConfig::new(expected_client, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let error = ManifestRefreshClient::new()
        .fetch_hub_card_governance_bootstrap(
            &expected_client,
            EndpointAddr::new(wrong_server.public()),
            &card,
            &request,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ManifestRefreshClientError::EndpointMismatch
    ));

    client.close().await;
    expected_client.close().await;
}

#[tokio::test]
async fn public_client_requires_anchor_first_and_exact_responder_selector() {
    for wrong_anchor_first in [true, false] {
        let server_key = SecretKey::from_bytes(&[110 + u8::from(wrong_anchor_first); 32]);
        let client_key = SecretKey::from_bytes(&[112 + u8::from(wrong_anchor_first); 32]);
        let server_id = endpoint_id(&server_key);
        let (card, request, mut anchor, pages) = fixture(endpoint_id(&client_key), server_id);
        let bodies = if wrong_anchor_first {
            vec![
                ManifestRefreshBody::from_hub_card_governance_bootstrap_page(&pages[0]).unwrap(),
                ManifestRefreshBody::from_hub_card_governance_bootstrap_anchor(&anchor).unwrap(),
            ]
        } else {
            anchor.unsigned.responder_endpoint_id = IrohEndpointId::from_bytes([120; 32]);
            anchor.anchor_id =
                derive_hub_card_governance_bootstrap_anchor_id(&anchor.unsigned).unwrap();
            vec![ManifestRefreshBody::from_hub_card_governance_bootstrap_anchor(&anchor).unwrap()]
        };
        let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
        let router = HubRouterBuilder::new(server)
            .accept_handler(
                HubProtocol::ManifestRefresh,
                ResponseSequenceHandler { bodies },
            )
            .unwrap()
            .spawn()
            .unwrap();
        let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();

        assert!(
            ManifestRefreshClient::new()
                .fetch_hub_card_governance_bootstrap(
                    &client,
                    router.endpoint().addr(),
                    &card,
                    &request,
                )
                .await
                .is_err()
        );

        client.close().await;
        router.shutdown().await.unwrap();
    }
}

#[test]
fn public_builder_rejects_order_cursor_count_and_byte_overflow_before_growth() {
    let client_key = SecretKey::from_bytes(&[121; 32]);
    let server_key = SecretKey::from_bytes(&[122; 32]);
    let (card, request, anchor, pages) =
        fixture(endpoint_id(&client_key), endpoint_id(&server_key));

    let mut builder =
        HubCardGovernanceBootstrapResponseBuilder::new(card.clone(), &request, anchor.clone())
            .unwrap();
    assert!(matches!(
        builder.push(pages[1].clone()),
        Err(HubCardGovernanceBootstrapResponseBuildError::InvalidPagination)
    ));

    let mut bad_cursor = pages[0].clone();
    bad_cursor.unsigned.next_cursor = Some(
        pages[1].unsigned.envelopes.as_slice()[0]
            .unsigned
            .governance_op_id,
    );
    assert!(derive_hub_card_governance_bootstrap_page_id(&bad_cursor.unsigned).is_err());
    let mut builder =
        HubCardGovernanceBootstrapResponseBuilder::new(card.clone(), &request, anchor.clone())
            .unwrap();
    assert!(builder.push(bad_cursor).is_err());

    let mut short_anchor = anchor.clone();
    short_anchor.unsigned.operation_count = 1;
    short_anchor.unsigned.aggregate_closure_byte_count =
        derive_hub_card_governance_bootstrap_aggregate_closure_byte_count(
            pages[0].unsigned.envelopes.as_slice(),
        )
        .unwrap();
    short_anchor.anchor_id =
        derive_hub_card_governance_bootstrap_anchor_id(&short_anchor.unsigned).unwrap();
    let mut short_page = pages[0].clone();
    short_page.unsigned.anchor_id = short_anchor.anchor_id;
    short_page.unsigned.operation_count = 1;
    short_page.unsigned.aggregate_closure_byte_count =
        short_anchor.unsigned.aggregate_closure_byte_count;
    short_page.page_id =
        derive_hub_card_governance_bootstrap_page_id(&short_page.unsigned).unwrap();
    let mut builder =
        HubCardGovernanceBootstrapResponseBuilder::new(card.clone(), &request, short_anchor)
            .unwrap();
    assert!(matches!(
        builder.push(short_page),
        Err(HubCardGovernanceBootstrapResponseBuildError::InvalidPagination)
    ));

    let mut byte_anchor = anchor;
    byte_anchor.unsigned.aggregate_closure_byte_count = 1;
    byte_anchor.anchor_id =
        derive_hub_card_governance_bootstrap_anchor_id(&byte_anchor.unsigned).unwrap();
    let mut byte_page = pages[0].clone();
    byte_page.unsigned.anchor_id = byte_anchor.anchor_id;
    byte_page.unsigned.aggregate_closure_byte_count = 1;
    byte_page.page_id = derive_hub_card_governance_bootstrap_page_id(&byte_page.unsigned).unwrap();
    let mut builder =
        HubCardGovernanceBootstrapResponseBuilder::new(card, &request, byte_anchor).unwrap();
    assert!(matches!(
        builder.push(byte_page),
        Err(HubCardGovernanceBootstrapResponseBuildError::InvalidPagination)
    ));
}
