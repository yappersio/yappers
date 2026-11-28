use std::{
    sync::Arc,
    time::{Duration, Instant as StdInstant},
};

use hub_core::{
    friend::{FriendPacketBody, ReceiptBody},
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{DeliveryId, IrohEndpointId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, GovernanceProofOperations,
        ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes, derive_manifest_id,
    },
    receipt::{Receipt, ReceiptUnsigned},
    sender_authority::{
        ArtifactAuthorityEvidenceSource, ArtifactAuthorityPagePlan,
        FinalizedArtifactAuthorityEvidence, prepare_packet_authority, prepare_receipt_authority,
    },
    wire::{ContentType, PacketKind, PayloadClass, ReceiptStatus, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, encrypt_packet,
};
use hub_net::{
    AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND, AuthenticatedTransportPeer,
    AuthorityExchangePolicy, ConnectionPool, ConnectionPurpose, EndpointConfig, EndpointMode,
    FrameIoError, FriendPacketClient, FriendPacketClientError, FriendPacketHandler,
    FriendPacketService, FriendPacketServiceError, HubConnection, HubConnectionEvent,
    HubConnectionEvents, HubDialer, HubProtocol, HubProtocolHandler, HubRouterBuilder,
    PreparedFriendReceipt, endpoint_connection_snapshot, read_wire_body, write_wire_body,
};
use iroh::{SecretKey, protocol::AcceptError};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const PAGED_OPERATIONS: usize = 513;

struct PatternEntropy(u8);
impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct AccountFixture {
    device: DeviceKeyBundle,
    manifest: DeviceManifest,
    operations: Arc<[GovernanceEnvelope]>,
}
impl AccountFixture {
    fn new(marker: u8) -> Self {
        Self::with_operation_count(marker, 1)
    }
    fn with_operation_count(marker: u8, operation_count: usize) -> Self {
        assert!(operation_count > 0);
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let endpoint_id = IrohEndpointId::from_bytes([marker; 32]);
        let mut previous = None;
        let mut operations = Vec::with_capacity(operation_count);
        for logical_height in 0..operation_count {
            let authorization = root
                .authorize_device(
                    &device,
                    endpoint_id,
                    GovernanceRefs::new(previous.into_iter().collect()).unwrap(),
                    logical_height as u64,
                )
                .unwrap();
            previous = Some(authorization.unsigned.governance_op_id);
            operations.push(authorization);
        }
        let id_body = ManifestIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: root.account_id(),
            generation: u32::try_from(operation_count).unwrap(),
            governance_heads: GovernanceRefs::new(vec![previous.unwrap()]).unwrap(),
            active_devices: ActiveDevices::new(vec![device_entry(&device, endpoint_id)]).unwrap(),
        };
        let manifest = DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        };
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        Self {
            device,
            manifest,
            operations: Arc::from(operations),
        }
    }
    fn proof_bytes(&self) -> ManifestProofBytes {
        let proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(self.manifest.clone()))
                .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(self.operations.to_vec())
                .unwrap(),
            checkpoint: None,
        };
        ManifestProofBytes::new(hub_core::codec::encode_canonical_body(&proof).unwrap()).unwrap()
    }
    fn authority_source(&self, inline: bool) -> ArtifactAuthorityEvidenceSource {
        ArtifactAuthorityEvidenceSource::new(
            self.manifest.clone(),
            Arc::clone(&self.operations),
            inline.then(|| self.proof_bytes()),
        )
        .unwrap()
    }
}
fn device_entry(device: &DeviceKeyBundle, iroh_endpoint_id: IrohEndpointId) -> ActiveDeviceEntry {
    ActiveDeviceEntry {
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        iroh_endpoint_id,
    }
}

fn packet_body(
    sender: &AccountFixture,
    receiver: &AccountFixture,
    inline: bool,
) -> (FriendPacketBody, ArtifactAuthorityPagePlan) {
    let packet = encrypt_packet(
        &sender.device,
        &sender.manifest,
        &receiver.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([41; 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: 1_000,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        b"deadline fixture",
        &mut PatternEntropy(42),
    )
    .unwrap();
    let (authority, authority_plan) =
        prepare_packet_authority(&packet, sender.authority_source(inline), None)
            .unwrap()
            .into_parts();
    (
        FriendPacketBody {
            ext: Default::default(),
            version: WireVersion::new(),
            authority,
            packet,
        },
        authority_plan,
    )
}
fn receipt(packet: &FriendPacketBody, receiver: &AccountFixture) -> Receipt {
    receiver
        .device
        .sign_receipt(ReceiptUnsigned {
            version: WireVersion::new(),
            delivery_id: packet.packet.delivery_id,
            delivery_revision: packet.packet.delivery_revision,
            packet_id: packet.packet.packet_id,
            sender_account: packet.packet.from_account,
            receiver_account: packet.packet.to_account,
            receiving_device: receiver.device.device_id(),
            receiving_device_generation: receiver.device.generation(),
            recipient_manifest_id: packet.packet.recipient_manifest_id,
            receipt_seq: 1,
            status: ReceiptStatus::RECEIVED,
            received_at_ms: 2_000,
            ext: Default::default(),
        })
        .unwrap()
}
fn receipt_body(
    packet: &FriendPacketBody,
    receiver: &AccountFixture,
    inline: bool,
) -> (ReceiptBody, ArtifactAuthorityPagePlan) {
    let receipt = receipt(packet, receiver);
    let (authority, authority_plan) =
        prepare_receipt_authority(&receipt, receiver.authority_source(inline), None)
            .unwrap()
            .into_parts();
    (
        ReceiptBody {
            version: WireVersion::new(),
            authority,
            receipt,
        },
        authority_plan,
    )
}
fn page_count(plan: &ArtifactAuthorityPagePlan) -> usize {
    let mut cursor = plan.cursor();
    let mut count = 0;
    while cursor.next_page().unwrap().is_some() {
        count += 1;
    }
    count
}
fn proofless_exchange(
    sender: &AccountFixture,
    receiver: &AccountFixture,
) -> (
    FriendPacketBody,
    ArtifactAuthorityPagePlan,
    ReceiptBody,
    ArtifactAuthorityPagePlan,
) {
    let (packet, packet_plan) = packet_body(sender, receiver, false);
    let (receipt, receipt_plan) = receipt_body(&packet, receiver, false);
    assert!(page_count(&packet_plan) >= 2);
    assert!(page_count(&receipt_plan) >= 2);
    (packet, packet_plan, receipt, receipt_plan)
}

#[derive(Clone, Debug)]
enum RawResponseMode {
    DelayedPages(Duration),
    StallHeader(Duration),
    StallBody(Duration),
}
#[derive(Debug)]
struct RawPacketHandler {
    request_page_count: usize,
    response_body: ReceiptBody,
    response_plan: ArtifactAuthorityPagePlan,
    mode: RawResponseMode,
}
impl HubProtocolHandler for RawPacketHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(AcceptError::from_err)?;
        let _: FriendPacketBody = read_wire_body(stream.recv_mut(), IO_TIMEOUT)
            .await
            .map_err(AcceptError::from_err)?;
        for _ in 0..self.request_page_count {
            let _: hub_core::sender_authority::ArtifactAuthorityPage =
                read_wire_body(stream.recv_mut(), IO_TIMEOUT)
                    .await
                    .map_err(AcceptError::from_err)?;
        }
        stream
            .require_request_end(IO_TIMEOUT)
            .await
            .map_err(AcceptError::from_err)?;
        match self.mode {
            RawResponseMode::DelayedPages(delay) => {
                write_wire_body(stream.send_mut(), &self.response_body, IO_TIMEOUT)
                    .await
                    .map_err(AcceptError::from_err)?;
                let mut cursor = self.response_plan.cursor();
                while let Some(page) = cursor.next_page().map_err(AcceptError::from_err)? {
                    tokio::time::sleep(delay).await;
                    write_wire_body(stream.send_mut(), &page, IO_TIMEOUT)
                        .await
                        .map_err(AcceptError::from_err)?;
                }
                stream
                    .finish_response(IO_TIMEOUT)
                    .await
                    .map_err(AcceptError::from_err)
            }
            RawResponseMode::StallHeader(delay) => {
                tokio::time::sleep(delay).await;
                Ok(())
            }
            RawResponseMode::StallBody(delay) => {
                let body = hub_core::codec::encode_canonical_body(&self.response_body)
                    .map_err(AcceptError::from_err)?;
                let header = hub_core::frame::FrameHeader::new(
                    hub_core::message::MessageType::Receipt,
                    body.len(),
                )
                .map_err(AcceptError::from_err)?;
                stream
                    .send_mut()
                    .write_all(&header.encode())
                    .await
                    .map_err(AcceptError::from_err)?;
                tokio::time::sleep(delay).await;
                Ok(())
            }
        }
    }
}
#[derive(Debug)]
struct FixedPacketService {
    receipt: Receipt,
    authority_source: ArtifactAuthorityEvidenceSource,
}
impl FixedPacketService {
    fn new(body: &ReceiptBody, receiver: &AccountFixture, inline: bool) -> Self {
        Self {
            receipt: body.receipt.clone(),
            authority_source: receiver.authority_source(inline),
        }
    }
}
impl FriendPacketService for FixedPacketService {
    async fn handle(
        &self,
        _peer: AuthenticatedTransportPeer,
        _body: FriendPacketBody,
        _authority: FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendPacketServiceError> {
        let (authority, authority_plan) =
            prepare_receipt_authority(&self.receipt, self.authority_source.clone(), None)
                .map_err(|_| FriendPacketServiceError::Rejected("invalid fixture authority"))?
                .into_parts();
        Ok(PreparedFriendReceipt {
            body: ReceiptBody {
                version: WireVersion::new(),
                authority,
                receipt: self.receipt.clone(),
            },
            authority_plan,
        })
    }
}
async fn endpoints(
    server_marker: u8,
    client_marker: u8,
) -> (hub_net::IrohEndpoint, hub_net::IrohEndpoint) {
    let server = EndpointConfig::new(
        SecretKey::from_bytes(&[server_marker; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let client = EndpointConfig::new(
        SecretKey::from_bytes(&[client_marker; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    (server, client)
}

#[tokio::test]
async fn paged_request_and_receipt_outlive_the_fixed_frame_deadline() {
    let sender = AccountFixture::with_operation_count(61, PAGED_OPERATIONS);
    let receiver = AccountFixture::with_operation_count(62, PAGED_OPERATIONS);
    let (packet, packet_plan, response_body, response_plan) =
        proofless_exchange(&sender, &receiver);
    let response_page_count = page_count(&response_plan);
    let (server, client) = endpoints(63, 64).await;
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            RawPacketHandler {
                request_page_count: page_count(&packet_plan),
                response_body: response_body.clone(),
                response_plan,
                mode: RawResponseMode::DelayedPages(Duration::from_millis(40)),
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let policy = AuthorityExchangePolicy::new(
        AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND,
        Duration::from_millis(100),
        Duration::from_millis(250),
        Duration::from_secs(5),
    )
    .unwrap();
    let started = StdInstant::now();
    let received = FriendPacketClient::with_deadline_policy(policy)
        .send(&client, router.endpoint().addr(), &packet, &packet_plan)
        .await
        .unwrap();
    assert!(started.elapsed() > Duration::from_millis(60));
    assert_eq!(received.body, response_body);
    assert_eq!(
        received
            .authority
            .closure_for(
                &received.body.authority,
                received.body.authority.historical_evidence_ref
            )
            .unwrap()
            .iter()
            .count(),
        PAGED_OPERATIONS
    );
    assert!(response_page_count >= 2);
    client.close().await;
    router.shutdown().await.unwrap();
}
#[tokio::test]
async fn friend_packet_handler_accepts_delayed_paged_request_and_returns_paged_receipt() {
    let sender = AccountFixture::with_operation_count(65, PAGED_OPERATIONS);
    let receiver = AccountFixture::with_operation_count(66, PAGED_OPERATIONS);
    let (packet, packet_plan, response_body, response_plan) =
        proofless_exchange(&sender, &receiver);
    let fixed_frame_ceiling = Duration::from_millis(60);
    let page_delay = Duration::from_millis(40);
    let policy = AuthorityExchangePolicy::new(
        AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND,
        Duration::from_millis(100),
        fixed_frame_ceiling,
        Duration::from_secs(5),
    )
    .unwrap();
    let (server, client) = endpoints(67, 68).await;
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(FixedPacketService::new(&response_body, &receiver, false))
                .with_deadline_policy(policy),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let started = StdInstant::now();
    let connection = HubDialer::new(HubProtocol::FriendPacket)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    write_wire_body(stream.send_mut(), &packet, IO_TIMEOUT)
        .await
        .unwrap();
    let mut cursor = packet_plan.cursor();
    while let Some(page) = cursor.next_page().unwrap() {
        tokio::time::sleep(page_delay).await;
        write_wire_body(stream.send_mut(), &page, IO_TIMEOUT)
            .await
            .unwrap();
    }
    stream.finish_request().unwrap();
    let receipt_body: ReceiptBody = read_wire_body(stream.recv_mut(), IO_TIMEOUT).await.unwrap();
    for _ in 0..page_count(&response_plan) {
        let _: hub_core::sender_authority::ArtifactAuthorityPage =
            read_wire_body(stream.recv_mut(), IO_TIMEOUT).await.unwrap();
    }
    stream.require_response_end(IO_TIMEOUT).await.unwrap();
    assert!(started.elapsed() > fixed_frame_ceiling);
    assert_eq!(receipt_body, response_body);
    connection.close(0u8.into(), b"deadline test complete");
    client.close().await;
    router.shutdown().await.unwrap();
}
#[tokio::test]
async fn stalled_receipt_header_fails_before_hard_deadline() {
    let sender = AccountFixture::new(71);
    let receiver = AccountFixture::new(72);
    let (packet, packet_plan) = packet_body(&sender, &receiver, true);
    let (response_body, response_plan) = receipt_body(&packet, &receiver, true);
    let (server, client) = endpoints(73, 74).await;
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            RawPacketHandler {
                request_page_count: 0,
                response_body,
                response_plan,
                mode: RawResponseMode::StallHeader(Duration::from_millis(180)),
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let policy = AuthorityExchangePolicy::new(
        64 * 1024 * 1024,
        Duration::from_millis(20),
        Duration::from_millis(80),
        Duration::from_millis(300),
    )
    .unwrap();
    let started = StdInstant::now();
    let error = FriendPacketClient::with_deadline_policy(policy)
        .send(&client, router.endpoint().addr(), &packet, &packet_plan)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        FriendPacketClientError::Frame(FrameIoError::ReadTimeout)
    ));
    assert!(started.elapsed() < Duration::from_millis(250));
    client.close().await;
    router.shutdown().await.unwrap();
}
#[tokio::test]
async fn stalled_receipt_body_fails_at_frame_deadline() {
    let sender = AccountFixture::new(81);
    let receiver = AccountFixture::new(82);
    let (packet, packet_plan) = packet_body(&sender, &receiver, true);
    let (response_body, response_plan) = receipt_body(&packet, &receiver, true);
    let (server, client) = endpoints(83, 84).await;
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            RawPacketHandler {
                request_page_count: 0,
                response_body,
                response_plan,
                mode: RawResponseMode::StallBody(Duration::from_millis(180)),
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let policy = AuthorityExchangePolicy::new(
        64 * 1024 * 1024,
        Duration::from_millis(20),
        Duration::from_millis(80),
        Duration::from_millis(300),
    )
    .unwrap();
    let started = StdInstant::now();
    let error = FriendPacketClient::with_deadline_policy(policy)
        .send(&client, router.endpoint().addr(), &packet, &packet_plan)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        FriendPacketClientError::Frame(FrameIoError::ReadTimeout)
    ));
    assert!(started.elapsed() < Duration::from_millis(250));
    client.close().await;
    router.shutdown().await.unwrap();
}
#[tokio::test]
async fn small_inline_friend_packet_round_trips_on_default_deadlines() {
    let sender = AccountFixture::new(91);
    let receiver = AccountFixture::new(92);
    let (packet, packet_plan) = packet_body(&sender, &receiver, true);
    let (response_body, _) = receipt_body(&packet, &receiver, true);
    let (server, client) = endpoints(93, 94).await;
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(FixedPacketService::new(&response_body, &receiver, true)),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let received = FriendPacketClient::new()
        .send(&client, router.endpoint().addr(), &packet, &packet_plan)
        .await
        .unwrap();
    assert_eq!(received.body, response_body);
    assert_eq!(
        received
            .authority
            .closure_for(
                &received.body.authority,
                received.body.authority.historical_evidence_ref
            )
            .unwrap()
            .iter()
            .count(),
        1
    );
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn unknown_sender_can_send_authority_larger_than_a_selected_page_and_metadata() {
    use hub_core::account_governance::{
        MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES, MAX_ACCOUNT_GOVERNANCE_PAGE_METADATA_BYTES,
        MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES,
    };
    let sender =
        AccountFixture::with_operation_count(151, 4 * MAX_ACCOUNT_GOVERNANCE_PAGE_ENVELOPES);
    let receiver = AccountFixture::new(152);
    let (packet, plan) = packet_body(&sender, &receiver, false);
    assert!(
        plan.exact_framed_bytes().unwrap()
            > MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES
                + MAX_ACCOUNT_GOVERNANCE_PAGE_METADATA_BYTES
    );
    let (response, _) = receipt_body(&packet, &receiver, true);
    let (server, client) = endpoints(153, 154).await;
    // No known-peer group is installed: the real inbound path classifies the sender as unknown.
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(FixedPacketService::new(&response, &receiver, true)),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let received = FriendPacketClient::new()
        .send(&client, router.endpoint().addr(), &packet, &plan)
        .await
        .unwrap();
    assert_eq!(received.body, response);
    client.close().await;
    router.shutdown().await.unwrap();
}

/// How many connections `receiver` saw dialed so far.
fn dialed_connections(
    receiver: &mut tokio::sync::broadcast::Receiver<HubConnectionEvent>,
) -> usize {
    let mut count = 0;
    while let Ok(event) = receiver.try_recv() {
        if matches!(event, HubConnectionEvent::ConnectionEstablished { .. }) {
            count += 1;
        }
    }
    count
}

#[tokio::test]
async fn consecutive_packets_to_one_device_share_one_connection() {
    let sender = AccountFixture::new(95);
    let receiver = AccountFixture::new(96);
    let (packet, packet_plan) = packet_body(&sender, &receiver, true);
    let (response_body, _) = receipt_body(&packet, &receiver, true);
    let (server, client) = endpoints(97, 98).await;
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(FixedPacketService::new(&response_body, &receiver, true)),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let events = HubConnectionEvents::new();
    let mut dialed = events.subscribe();
    let connections = ConnectionPool::default();
    let first = FriendPacketClient::with_connection_events(events.clone())
        .with_connection_pool(connections.clone());
    // A second client handed the same pool, as each delivery attempt is.
    let second = FriendPacketClient::with_connection_events(events)
        .with_connection_pool(connections.clone());

    for client_handle in [&first, &first, &second] {
        let received = client_handle
            .send(&client, router.endpoint().addr(), &packet, &packet_plan)
            .await
            .unwrap();
        assert_eq!(received.body, response_body);
    }
    assert_eq!(dialed_connections(&mut dialed), 1);
    assert_eq!(connections.len(), 1);
    let peer = endpoint_connection_snapshot(client.id())
        .unwrap()
        .peers
        .into_iter()
        .find(|peer| peer.endpoint_id == router.endpoint().id())
        .unwrap();
    assert_eq!(
        peer.purpose,
        Some(ConnectionPurpose::friend(packet.packet.to_account)),
        "an authenticated friend packet names its connection"
    );
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn pooled_friend_packet_connection_closes_after_its_quiet_period() {
    let sender = AccountFixture::new(99);
    let receiver = AccountFixture::new(100);
    let (packet, packet_plan) = packet_body(&sender, &receiver, true);
    let (response_body, _) = receipt_body(&packet, &receiver, true);
    let (server, client) = endpoints(101, 102).await;
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(FixedPacketService::new(&response_body, &receiver, true)),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let events = HubConnectionEvents::new();
    let mut dialed = events.subscribe();
    let quiet_period = Duration::from_millis(200);
    let connections = ConnectionPool::with_max_idle(quiet_period);
    let sender_client = FriendPacketClient::with_connection_events(events)
        .with_connection_pool(connections.clone());

    sender_client
        .send(&client, router.endpoint().addr(), &packet, &packet_plan)
        .await
        .unwrap();
    assert_eq!(connections.len(), 1);
    tokio::time::sleep(quiet_period * 4).await;
    assert!(connections.is_empty());

    // The next packet dials again.
    sender_client
        .send(&client, router.endpoint().addr(), &packet, &packet_plan)
        .await
        .unwrap();
    assert_eq!(dialed_connections(&mut dialed), 2);
    client.close().await;
    router.shutdown().await.unwrap();
}

/// A stopping network closes the connections its endpoint pooled at once
/// (`ConnectionPool::close_from`), and only those: another endpoint's stay.
#[tokio::test]
async fn closing_an_endpoints_pooled_connections_keeps_another_endpoints() {
    let sender = AccountFixture::new(103);
    let receiver = AccountFixture::new(104);
    let (packet, packet_plan) = packet_body(&sender, &receiver, true);
    let (response_body, _) = receipt_body(&packet, &receiver, true);
    let (server, stopping) = endpoints(105, 106).await;
    let staying = EndpointConfig::new(SecretKey::from_bytes(&[107; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let known = hub_net::KnownPeerEndpoints::default();
    known.replace(
        hub_net::KnownPeerGroup::Account,
        [stopping.id(), staying.id()],
    );
    let router = HubRouterBuilder::new(server)
        .with_known_peers(known)
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(FixedPacketService::new(&response_body, &receiver, true)),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let events = HubConnectionEvents::new();
    let mut dialed = events.subscribe();
    let connections = ConnectionPool::default();
    let client = FriendPacketClient::with_connection_events(events)
        .with_connection_pool(connections.clone());
    for local in [&stopping, &staying] {
        client
            .send(local, router.endpoint().addr(), &packet, &packet_plan)
            .await
            .unwrap();
    }
    assert_eq!(connections.len(), 2);

    connections.close_from(stopping.id());
    assert_eq!(connections.len(), 1);
    // The staying endpoint's connection carries its next packet; the stopped
    // one's is gone, so its next packet dials again.
    for local in [&staying, &stopping] {
        client
            .send(local, router.endpoint().addr(), &packet, &packet_plan)
            .await
            .unwrap();
    }
    assert_eq!(dialed_connections(&mut dialed), 3);
    stopping.close().await;
    staying.close().await;
    router.shutdown().await.unwrap();
}
