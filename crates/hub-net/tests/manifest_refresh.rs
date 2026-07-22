use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant as StdInstant},
};

use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    frame::FrameHeader,
    governance::{
        DeviceRevokedPayload, GovernanceOpIdBody, GovernanceRefs, RootGovernanceEnvelope,
        RootGovernanceUnsigned, derive_governance_op_id,
    },
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId},
    manifest::{DirectAddresses, RelayUrls, TransportBinding, TransportBindingUnsigned},
    manifest_refresh::{
        ManifestRefreshBody, ManifestRefreshClosureIdBody, ManifestRefreshEvidenceEntry,
        ManifestRefreshEvidenceSetHashBody, ManifestRefreshPage, ManifestRefreshPageEnvelopes,
        ManifestRefreshPageUnsigned, ManifestRefreshRequest, ManifestRefreshRequestUnsigned,
        derive_manifest_refresh_closure_id, derive_manifest_refresh_envelope_digest,
        derive_manifest_refresh_evidence_set_hash, derive_manifest_refresh_page_id,
        derive_manifest_refresh_request_id, derive_manifest_refresh_route_hash,
    },
    message::MessageType,
    wire::{
        Ed25519PublicKey, Ed25519Signature, FriendSubmissionSecret, GovernanceActionKind,
        ManifestRefreshRequestNonce, WireVersion,
    },
};
use hub_net::{
    AuthenticatedTransportPeer, AuthorityExchangePolicy, EndpointConfig, EndpointMode,
    FrameIoError, HubConnection, HubDialer, HubProtocol, HubProtocolHandler, HubRouterBuilder,
    ManifestRefreshClient, ManifestRefreshClientError, ManifestRefreshHandler,
    ManifestRefreshResponseBuilder, ManifestRefreshService, ManifestRefreshServiceError,
    PreparedManifestRefreshResponse, ProtocolAcceptError, ProtocolLimits, ProtocolResourceError,
    read_frame, write_wire_body,
};
use iroh::{EndpointAddr, SecretKey};

const FINISH_TIMEOUT: Duration = Duration::from_secs(2);

fn governance_envelope(account: AccountId, marker: u8) -> RootGovernanceEnvelope {
    let payload = DeviceRevokedPayload {
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([marker; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
    };
    let id_body = GovernanceOpIdBody {
        version: WireVersion::new(),
        account_id: account,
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

fn route_card(
    account: AccountId,
    device_id: DeviceId,
    endpoint_id: IrohEndpointId,
    manifest_id: ManifestId,
) -> HubCard {
    HubCard {
        version: WireVersion::new(),
        unsigned: HubCardUnsigned {
            version: WireVersion::new(),
            account_id: account,
            rotation_epoch: 0,
            signer_device_id: device_id,
            signer_device_generation: 1,
            signer_public_key: Ed25519PublicKey::from_bytes([32; 32]),
            transport_binding: TransportBinding {
                version: WireVersion::new(),
                unsigned: TransportBindingUnsigned {
                    version: WireVersion::new(),
                    account_id: account,
                    device_id,
                    device_generation: 1,
                    iroh_endpoint_id: endpoint_id,
                    addressing_generation: 1,
                    direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                },
                device_signature: Ed25519Signature::from_bytes([31; 64]),
            },
            manifest_id,
            manifest_generation: 2,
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
) -> (ManifestRefreshRequest, Vec<ManifestRefreshPage>) {
    let requester_account = AccountId::from_bytes([1; 32]);
    let responder_account = AccountId::from_bytes([2; 32]);
    let requester_device_id = DeviceId::from_bytes([3; 32]);
    let responder_device_id = DeviceId::from_bytes([4; 32]);
    let target_manifest_id = ManifestId::from_bytes([12; 32]);
    let request_unsigned = ManifestRefreshRequestUnsigned {
        version: WireVersion::new(),
        requester_account,
        requester_device_id,
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([13; 32]),
        initiator_endpoint_id,
        responder_account,
        responder_device_id,
        responder_device_generation: 1,
        responder_endpoint_id,
        request_nonce: ManifestRefreshRequestNonce::from_bytes([14; 32]),
        limit: 1,
    };
    let request = ManifestRefreshRequest {
        version: WireVersion::new(),
        request_id: derive_manifest_refresh_request_id(&request_unsigned).unwrap(),
        unsigned: request_unsigned,
        requester_signature: Ed25519Signature::from_bytes([15; 64]),
    };
    let mut envelopes = vec![
        governance_envelope(responder_account, 20),
        governance_envelope(responder_account, 21),
    ];
    envelopes.sort_by_key(|envelope| envelope.unsigned.governance_op_id);
    let target_governance_heads = GovernanceRefs::new(
        envelopes
            .iter()
            .map(|envelope| envelope.unsigned.governance_op_id)
            .collect(),
    )
    .unwrap();
    let card = route_card(
        responder_account,
        responder_device_id,
        responder_endpoint_id,
        target_manifest_id,
    );
    let evidence = ManifestRefreshEvidenceSetHashBody::new(
        responder_account,
        envelopes
            .iter()
            .map(|envelope| ManifestRefreshEvidenceEntry {
                governance_op_id: envelope.unsigned.governance_op_id,
                envelope_digest: derive_manifest_refresh_envelope_digest(envelope).unwrap(),
            })
            .collect(),
    )
    .unwrap();
    let closure = ManifestRefreshClosureIdBody {
        version: WireVersion::new(),
        responder_account,
        target_manifest_id,
        target_governance_heads: target_governance_heads.clone(),
        evidence_set_hash: derive_manifest_refresh_evidence_set_hash(&evidence).unwrap(),
        route_hash: derive_manifest_refresh_route_hash(&card).unwrap(),
        record_count: 2,
    };
    let closure_id = derive_manifest_refresh_closure_id(&closure).unwrap();
    let pages = envelopes
        .into_iter()
        .enumerate()
        .map(|(index, envelope)| {
            let complete = index == 1;
            let unsigned = ManifestRefreshPageUnsigned {
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                requester_account,
                responder_account,
                target_manifest_id,
                target_governance_heads: target_governance_heads.clone(),
                responder_device_id,
                responder_device_generation: 1,
                initiator_endpoint_id,
                responder_endpoint_id,
                closure_id,
                page_index: u32::try_from(index).unwrap(),
                envelopes: ManifestRefreshPageEnvelopes::new(vec![envelope.clone()]).unwrap(),
                next_cursor: (!complete).then_some(envelope.unsigned.governance_op_id),
                complete,
                route_card: complete.then_some(card.clone()),
            };
            ManifestRefreshPage {
                version: WireVersion::new(),
                page_id: derive_manifest_refresh_page_id(&unsigned).unwrap(),
                unsigned,
                responder_signature: Ed25519Signature::from_bytes([40 + index as u8; 64]),
            }
        })
        .collect();
    (request, pages)
}

#[derive(Debug)]
struct FixedService {
    expected_peer: IrohEndpointId,
    request: ManifestRefreshRequest,
    pages: Vec<ManifestRefreshPage>,
}

#[derive(Debug)]
struct DelayedFixedService {
    expected_peer: IrohEndpointId,
    request: ManifestRefreshRequest,
    pages: Vec<ManifestRefreshPage>,
    delay: Duration,
}

impl ManifestRefreshService for DelayedFixedService {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: ManifestRefreshRequest,
    ) -> Result<PreparedManifestRefreshResponse, ManifestRefreshServiceError> {
        tokio::time::sleep(self.delay).await;
        FixedService {
            expected_peer: self.expected_peer,
            request: self.request.clone(),
            pages: self.pages.clone(),
        }
        .handle(peer, request)
        .await
    }
}

impl ManifestRefreshService for FixedService {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: ManifestRefreshRequest,
    ) -> Result<PreparedManifestRefreshResponse, ManifestRefreshServiceError> {
        assert_eq!(peer.endpoint_id(), self.expected_peer);
        assert_eq!(request, self.request);
        let mut response = ManifestRefreshResponseBuilder::new();
        for page in self.pages.clone() {
            response.push(page)?;
        }
        response.finish(&request)
    }
}

#[derive(Debug)]
struct NeverCalledService {
    called: Arc<AtomicBool>,
}

impl ManifestRefreshService for NeverCalledService {
    async fn handle(
        &self,
        _peer: AuthenticatedTransportPeer,
        _request: ManifestRefreshRequest,
    ) -> Result<PreparedManifestRefreshResponse, ManifestRefreshServiceError> {
        self.called.store(true, Ordering::SeqCst);
        Err(ManifestRefreshServiceError::Rejected)
    }
}

#[derive(Debug)]
struct ReindexedPageHandler {
    pages: Vec<ManifestRefreshPage>,
}

#[derive(Clone, Copy, Debug)]
enum RawRefreshMode {
    HeaderOnly,
    StallHeader(Duration),
    StallBody(Duration),
}

#[derive(Debug)]
struct RawRefreshHandler {
    pages: Vec<ManifestRefreshPage>,
    mode: RawRefreshMode,
}

impl HubProtocolHandler for RawRefreshHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(ProtocolAcceptError::from_err)?;
        read_frame(
            stream.recv_mut(),
            &[MessageType::ManifestRefresh],
            FINISH_TIMEOUT,
        )
        .await
        .map_err(ProtocolAcceptError::from_err)?
        .decode::<ManifestRefreshBody>()
        .map_err(ProtocolAcceptError::from_err)?
        .decode_request()
        .map_err(ProtocolAcceptError::from_err)?;
        stream
            .require_request_end(FINISH_TIMEOUT)
            .await
            .map_err(ProtocolAcceptError::from_err)?;

        match self.mode {
            RawRefreshMode::HeaderOnly => {
                let body = encode_canonical_body(
                    &ManifestRefreshBody::from_page(&self.pages[0])
                        .map_err(ProtocolAcceptError::from_err)?,
                )
                .map_err(ProtocolAcceptError::from_err)?;
                let header = FrameHeader::new(MessageType::ManifestRefresh, body.len())
                    .map_err(ProtocolAcceptError::from_err)?;
                stream
                    .send_mut()
                    .write_all(&header.encode())
                    .await
                    .map_err(ProtocolAcceptError::from_err)?;
                stream
                    .finish_response(FINISH_TIMEOUT)
                    .await
                    .map_err(ProtocolAcceptError::from_err)
            }
            RawRefreshMode::StallHeader(delay) => {
                tokio::time::sleep(delay).await;
                Ok(())
            }
            RawRefreshMode::StallBody(delay) => {
                let body = encode_canonical_body(
                    &ManifestRefreshBody::from_page(&self.pages[0])
                        .map_err(ProtocolAcceptError::from_err)?,
                )
                .map_err(ProtocolAcceptError::from_err)?;
                let header = FrameHeader::new(MessageType::ManifestRefresh, body.len())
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

impl HubProtocolHandler for ReindexedPageHandler {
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
        .map_err(ProtocolAcceptError::from_err)?
        .decode::<ManifestRefreshBody>()
        .map_err(ProtocolAcceptError::from_err)?
        .decode_request()
        .map_err(ProtocolAcceptError::from_err)?;
        let mut pages = self.pages.clone();
        pages[1].unsigned.page_index = 0;
        pages[1].page_id = derive_manifest_refresh_page_id(&pages[1].unsigned).unwrap();
        for page in pages {
            let body = ManifestRefreshBody::from_page(&page).unwrap();
            write_wire_body(stream.send_mut(), &body, limits.frame_write_timeout)
                .await
                .map_err(ProtocolAcceptError::from_err)?;
        }
        stream
            .finish_session(FINISH_TIMEOUT)
            .await
            .map_err(ProtocolAcceptError::from_err)
    }
}

fn endpoint_id(key: &SecretKey) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*key.public().as_bytes())
}

#[tokio::test]
async fn client_reads_complete_refresh_and_binds_authenticated_peer() {
    let server_key = SecretKey::from_bytes(&[61; 32]);
    let client_key = SecretKey::from_bytes(&[62; 32]);
    let server_id = endpoint_id(&server_key);
    let (request, pages) = fixture(endpoint_id(&client_key), server_id);
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::ManifestRefresh,
            ManifestRefreshHandler::new(FixedService {
                expected_peer: endpoint_id(&client_key),
                request: request.clone(),
                pages: pages.clone(),
            }),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let received = ManifestRefreshClient::new()
        .fetch(&client, router.endpoint().addr(), &request)
        .await
        .unwrap();
    assert_eq!(received.authenticated_peer().endpoint_id(), server_id);
    assert_eq!(received.pages(), pages);

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn manifest_refresh_delayed_pages_outlive_scaled_legacy_deadline() {
    let server_key = SecretKey::from_bytes(&[71; 32]);
    let client_key = SecretKey::from_bytes(&[72; 32]);
    let (request, pages) = fixture(endpoint_id(&client_key), endpoint_id(&server_key));
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::ManifestRefresh,
            ManifestRefreshHandler::new(DelayedFixedService {
                expected_peer: endpoint_id(&client_key),
                request: request.clone(),
                pages: pages.clone(),
                delay: Duration::from_millis(80),
            })
            .with_deadline_policy(
                AuthorityExchangePolicy::new(
                    128 * 1024 * 1024,
                    Duration::from_millis(100),
                    Duration::from_millis(250),
                    Duration::from_secs(2),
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
    let legacy_ceiling = Duration::from_millis(60);
    let policy = AuthorityExchangePolicy::new(
        128 * 1024 * 1024,
        Duration::from_millis(100),
        Duration::from_millis(250),
        Duration::from_secs(2),
    )
    .unwrap();
    let started = StdInstant::now();
    let received = ManifestRefreshClient::with_deadline_policy(policy)
        .fetch(&client, router.endpoint().addr(), &request)
        .await
        .unwrap();
    assert!(started.elapsed() > legacy_ceiling);
    assert_eq!(received.pages(), pages);

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn manifest_refresh_client_rejects_aggregate_crossing_from_header() {
    let server_key = SecretKey::from_bytes(&[81; 32]);
    let client_key = SecretKey::from_bytes(&[82; 32]);
    let (request, pages) = fixture(endpoint_id(&client_key), endpoint_id(&server_key));
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::ManifestRefresh,
            RawRefreshHandler {
                pages,
                mode: RawRefreshMode::HeaderOnly,
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let error = ManifestRefreshClient::new()
        .with_response_frame_limit(hub_core::frame::FRAME_HEADER_LEN + 1)
        .unwrap()
        .fetch(&client, router.endpoint().addr(), &request)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ManifestRefreshClientError::Frame(FrameIoError::Resource(
            ProtocolResourceError::AuthorityExchangeByteLimit
        ))
    ));

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn manifest_refresh_handler_oversize_writes_no_partial_response() {
    let server_key = SecretKey::from_bytes(&[83; 32]);
    let client_key = SecretKey::from_bytes(&[84; 32]);
    let (request, pages) = fixture(endpoint_id(&client_key), endpoint_id(&server_key));
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::ManifestRefresh,
            ManifestRefreshHandler::new(FixedService {
                expected_peer: endpoint_id(&client_key),
                request: request.clone(),
                pages,
            })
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
    let connection = HubDialer::new(HubProtocol::ManifestRefresh)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    write_wire_body(
        stream.send_mut(),
        &ManifestRefreshBody::from_request(&request).unwrap(),
        FINISH_TIMEOUT,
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
async fn manifest_refresh_stalled_header_and_body_fail_promptly() {
    for (index, mode) in [
        RawRefreshMode::StallHeader(Duration::from_millis(180)),
        RawRefreshMode::StallBody(Duration::from_millis(180)),
    ]
    .into_iter()
    .enumerate()
    {
        let server_key = SecretKey::from_bytes(&[73 + index as u8 * 2; 32]);
        let client_key = SecretKey::from_bytes(&[74 + index as u8 * 2; 32]);
        let (request, pages) = fixture(endpoint_id(&client_key), endpoint_id(&server_key));
        let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
        let router = HubRouterBuilder::new(server)
            .accept_handler(
                HubProtocol::ManifestRefresh,
                RawRefreshHandler { pages, mode },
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
            ManifestRefreshClient::with_deadline_policy(policy).fetch(
                &client,
                router.endpoint().addr(),
                &request,
            ),
        )
        .await
        .expect("stalled refresh must fail within bounded deadline")
        .unwrap_err();
        assert!(matches!(
            error,
            ManifestRefreshClientError::Frame(FrameIoError::ReadTimeout)
        ));

        client.close().await;
        router.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn handler_rejects_captured_request_from_wrong_authenticated_peer() {
    let server_key = SecretKey::from_bytes(&[65; 32]);
    let client_key = SecretKey::from_bytes(&[66; 32]);
    let captured_sender = SecretKey::from_bytes(&[67; 32]);
    let (request, _) = fixture(endpoint_id(&captured_sender), endpoint_id(&server_key));
    let called = Arc::new(AtomicBool::new(false));
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::ManifestRefresh,
            ManifestRefreshHandler::new(NeverCalledService {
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
    let dialer = HubDialer::new(HubProtocol::ManifestRefresh);
    let connection = dialer
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    let body = ManifestRefreshBody::from_request(&request).unwrap();
    write_wire_body(
        stream.send_mut(),
        &body,
        dialer.limits().frame_write_timeout,
    )
    .await
    .unwrap();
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
    assert!(!called.load(Ordering::SeqCst));

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn client_rejects_reindexed_page_before_adoption() {
    let server_key = SecretKey::from_bytes(&[63; 32]);
    let client_key = SecretKey::from_bytes(&[64; 32]);
    let (request, pages) = fixture(endpoint_id(&client_key), endpoint_id(&server_key));
    let server = EndpointConfig::new(server_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::ManifestRefresh, ReindexedPageHandler { pages })
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let error = ManifestRefreshClient::new()
        .fetch(&client, router.endpoint().addr(), &request)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ManifestRefreshClientError::InvalidPagination
    ));

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn client_rejects_wrong_destination_before_dial() {
    let client_key = SecretKey::from_bytes(&[68; 32]);
    let expected_server = SecretKey::from_bytes(&[69; 32]);
    let wrong_server = SecretKey::from_bytes(&[70; 32]);
    let (request, _) = fixture(endpoint_id(&client_key), endpoint_id(&expected_server));
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let error = ManifestRefreshClient::new()
        .fetch(&client, EndpointAddr::new(wrong_server.public()), &request)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ManifestRefreshClientError::EndpointMismatch
    ));

    client.close().await;
}
