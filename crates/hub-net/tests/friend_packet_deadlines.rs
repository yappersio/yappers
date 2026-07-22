use std::time::{Duration, Instant as StdInstant};

use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    frame::FrameHeader,
    friend::{FriendPacketBody, ReceiptBody},
    governance::{
        DeviceRevokedPayload, GovernanceOpIdBody, GovernanceRefs, RootGovernanceEnvelope,
        RootGovernanceUnsigned, derive_governance_op_id,
    },
    ids::{DeliveryId, IrohEndpointId, MailboxInboxId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, GovernanceProofOperations,
        ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes, TransportBinding,
        TransportBindingUnsigned, derive_manifest_id,
    },
    manifest_authority::{
        ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
        ManifestAuthorityCommitment, ManifestAuthoritySubject,
        derive_manifest_authority_aggregate_closure_byte_count,
        derive_manifest_authority_binding_id, derive_manifest_authority_evidence_set_hash,
        paginate_manifest_authority_pages,
    },
    message::MessageType,
    receipt::{Receipt, ReceiptUnsigned},
    wire::{
        ContentType, Ed25519Signature, GovernanceActionKind, PacketKind, PayloadClass,
        ReceiptStatus, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, RootSigningKey,
    encrypt_packet,
};
use hub_net::{
    AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND, AuthenticatedTransportPeer,
    AuthorityExchangePolicy, EndpointConfig, EndpointMode, FrameIoError, FriendPacketClient,
    FriendPacketClientError, FriendPacketHandler, FriendPacketService, FriendPacketServiceError,
    FriendReceipt, HubConnection, HubDialer, HubProtocol, HubProtocolHandler, HubRouterBuilder,
    read_wire_body, write_wire_body,
};
use iroh::{SecretKey, protocol::AcceptError};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const IO_TIMEOUT: Duration = Duration::from_secs(2);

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
    proof: ManifestGovernanceProof,
}

impl AccountFixture {
    fn new(marker: u8) -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let binding = transport_binding(&root, &device, marker);
        let authorization = root
            .authorize_device(
                &device,
                binding.clone(),
                MailboxInboxId::from_bytes([marker.wrapping_add(1); 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let id_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id: root.account_id(),
            generation: 1,
            governance_heads: GovernanceRefs::new(vec![authorization.unsigned.governance_op_id])
                .unwrap(),
            active_devices: ActiveDevices::new(vec![device_entry(&device, binding)]).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([marker.wrapping_add(1); 32]),
        };
        let manifest = DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        };
        Self {
            device,
            proof: ManifestGovernanceProof {
                version: WireVersion::new(),
                manifest,
                governance_operations: GovernanceProofOperations::new(vec![authorization]).unwrap(),
                checkpoint: None,
            },
        }
    }

    fn proof_bytes(&self) -> ManifestProofBytes {
        ManifestProofBytes::new(encode_canonical_body(&self.proof).unwrap()).unwrap()
    }
}

fn transport_binding(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    marker: u8,
) -> TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([marker; 32]),
            addressing_generation: 1,
            direct_addresses: hub_core::manifest::DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: hub_core::manifest::RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

fn device_entry(
    device: &DeviceKeyBundle,
    transport_binding: TransportBinding,
) -> ActiveDeviceEntry {
    ActiveDeviceEntry {
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        transport_binding,
    }
}

fn packet_body(sender: &AccountFixture, receiver: &AccountFixture) -> FriendPacketBody {
    let packet = encrypt_packet(
        &sender.device,
        &sender.proof.manifest,
        &receiver.proof.manifest,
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
    FriendPacketBody {
        version: WireVersion::new(),
        sender_manifest_governance_proof: ManifestAuthorityCarrier::inline_for_packet(
            sender.proof_bytes(),
            &packet,
            Ed25519Signature::from_bytes([43; 64]),
        )
        .unwrap(),
        packet,
    }
}

fn receipt(packet: &FriendPacketBody, receiver: &AccountFixture) -> Receipt {
    Receipt {
        version: WireVersion::new(),
        unsigned: ReceiptUnsigned {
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
        },
        device_signature: Ed25519Signature::from_bytes([44; 64]),
    }
}

fn inline_receipt(packet: &FriendPacketBody, receiver: &AccountFixture) -> FriendReceipt {
    let receipt = receipt(packet, receiver);
    FriendReceipt {
        body: ReceiptBody {
            version: WireVersion::new(),
            receiver_manifest_governance_proof: ManifestAuthorityCarrier::inline_for_receipt(
                receiver.proof_bytes(),
                &receipt,
                Ed25519Signature::from_bytes([45; 64]),
            )
            .unwrap(),
            receipt,
        },
        authority_pages: Vec::new(),
    }
}

fn governance_chain(
    account_id: hub_core::ids::AccountId,
) -> (Vec<RootGovernanceEnvelope>, hub_core::ids::GovernanceOpId) {
    let mut envelopes = Vec::with_capacity(513);
    let mut parent = None;
    for index in 0..513 {
        let marker = u8::try_from(index % 251 + 1).unwrap();
        let payload = DeviceRevokedPayload {
            version: WireVersion::new(),
            device_id: hub_core::ids::DeviceId::from_bytes([marker; 32]),
            device_generation: u32::try_from(index + 1).unwrap(),
            frozen_seq: 0,
            frozen_head: None,
        };
        let id_body = GovernanceOpIdBody {
            version: WireVersion::new(),
            account_id,
            parents: GovernanceRefs::new(parent.into_iter().collect()).unwrap(),
            logical_height: u64::try_from(index).unwrap(),
            action_kind: GovernanceActionKind::REVOKE,
            action_schema_version: 1,
            action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        let governance_op_id = derive_governance_op_id(&id_body).unwrap();
        envelopes.push(RootGovernanceEnvelope {
            version: WireVersion::new(),
            unsigned: RootGovernanceUnsigned {
                version: WireVersion::new(),
                governance_op_id,
                id_body,
            },
            root_signature: Ed25519Signature::from_bytes([marker; 64]),
        });
        parent = Some(governance_op_id);
    }
    let head = parent.expect("non-empty governance chain");
    envelopes.sort_by_key(|envelope| envelope.unsigned.governance_op_id);
    (envelopes, head)
}

fn proofless_authority(
    account_id: hub_core::ids::AccountId,
    manifest_id: hub_core::ids::ManifestId,
    subject: ManifestAuthoritySubject,
    signer_device_id: hub_core::ids::DeviceId,
    signer_generation: u32,
    marker: u8,
) -> (
    ManifestAuthorityCarrier,
    Vec<hub_core::manifest_authority::ManifestAuthorityPage>,
) {
    let (envelopes, target_head) = governance_chain(account_id);
    let commitment = ManifestAuthorityCommitment {
        version: WireVersion::new(),
        account_id,
        target_manifest_id: manifest_id,
        target_manifest_generation: 1,
        target_governance_heads: GovernanceRefs::new(vec![target_head]).unwrap(),
        evidence_set_hash: derive_manifest_authority_evidence_set_hash(account_id, &envelopes)
            .unwrap(),
        operation_count: u32::try_from(envelopes.len()).unwrap(),
        aggregate_closure_byte_count: derive_manifest_authority_aggregate_closure_byte_count(
            &envelopes,
        )
        .unwrap(),
    };
    let unsigned = ManifestAuthorityBindingUnsigned {
        version: WireVersion::new(),
        subject,
        signer_device_id,
        signer_device_generation: signer_generation,
        commitment,
    };
    let carrier = ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding: ManifestAuthorityBinding {
            version: WireVersion::new(),
            binding_id: derive_manifest_authority_binding_id(&unsigned).unwrap(),
            unsigned,
            device_signature: Ed25519Signature::from_bytes([marker; 64]),
        },
        inline_manifest_proof: None,
    };
    let pages = paginate_manifest_authority_pages(&carrier, &envelopes).unwrap();
    assert!(pages.len() >= 2);
    (carrier, pages)
}

fn proofless_exchange(
    sender: &AccountFixture,
    receiver: &AccountFixture,
) -> (
    FriendPacketBody,
    Vec<hub_core::manifest_authority::ManifestAuthorityPage>,
    FriendReceipt,
) {
    let mut packet = packet_body(sender, receiver);
    let (packet_authority, packet_pages) = proofless_authority(
        packet.packet.from_account,
        packet.packet.sender_manifest_id,
        ManifestAuthoritySubject::Packet(packet.packet.packet_id),
        packet.packet.from_device,
        packet.packet.from_device_generation,
        51,
    );
    packet.sender_manifest_governance_proof = packet_authority;
    packet.validate_shape().unwrap();

    let receipt = receipt(&packet, receiver);
    let (receipt_authority, receipt_pages) = proofless_authority(
        receipt.unsigned.receiver_account,
        receipt.unsigned.recipient_manifest_id,
        ManifestAuthoritySubject::Receipt(
            hub_core::manifest_authority::derive_receipt_authority_subject_id(&receipt).unwrap(),
        ),
        receipt.unsigned.receiving_device,
        receipt.unsigned.receiving_device_generation,
        52,
    );
    let response = FriendReceipt {
        body: ReceiptBody {
            version: WireVersion::new(),
            receiver_manifest_governance_proof: receipt_authority,
            receipt,
        },
        authority_pages: receipt_pages,
    };
    response.body.validate_shape().unwrap();
    (packet, packet_pages, response)
}

#[derive(Clone, Debug)]
enum RawResponseMode {
    DelayedPages(Duration),
    StallHeader(Duration),
    StallBody(Duration),
}

#[derive(Clone, Debug)]
struct RawPacketHandler {
    request_page_count: usize,
    response: FriendReceipt,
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
            let _: hub_core::manifest_authority::ManifestAuthorityPage =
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
                write_wire_body(stream.send_mut(), &self.response.body, IO_TIMEOUT)
                    .await
                    .map_err(AcceptError::from_err)?;
                for page in &self.response.authority_pages {
                    tokio::time::sleep(delay).await;
                    write_wire_body(stream.send_mut(), page, IO_TIMEOUT)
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
                let body =
                    encode_canonical_body(&self.response.body).map_err(AcceptError::from_err)?;
                let header = FrameHeader::new(MessageType::Receipt, body.len())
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

#[derive(Clone, Debug)]
struct FixedPacketService(FriendReceipt);

impl FriendPacketService for FixedPacketService {
    async fn handle(
        &self,
        _peer: AuthenticatedTransportPeer,
        _body: FriendPacketBody,
        _authority_pages: Vec<hub_core::manifest_authority::ManifestAuthorityPage>,
    ) -> Result<FriendReceipt, FriendPacketServiceError> {
        Ok(self.0.clone())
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
async fn paged_request_and_receipt_outlive_scaled_legacy_deadline() {
    let sender = AccountFixture::new(61);
    let receiver = AccountFixture::new(62);
    let (packet, packet_pages, response) = proofless_exchange(&sender, &receiver);
    let (server, client) = endpoints(63, 64).await;
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            RawPacketHandler {
                request_page_count: packet_pages.len(),
                response: response.clone(),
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
        .send_with_authority_pages(&client, router.endpoint().addr(), &packet, &packet_pages)
        .await
        .unwrap();
    assert!(started.elapsed() > Duration::from_millis(60));
    assert_eq!(received, response);

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn friend_packet_handler_accepts_delayed_paged_request_and_returns_paged_receipt() {
    let sender = AccountFixture::new(65);
    let receiver = AccountFixture::new(66);
    let (packet, packet_pages, response) = proofless_exchange(&sender, &receiver);
    let (server, client) = endpoints(67, 68).await;
    let legacy_ceiling = Duration::from_millis(60);
    let page_delay = Duration::from_millis(40);
    let policy = AuthorityExchangePolicy::new(
        AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND,
        Duration::from_millis(100),
        legacy_ceiling,
        Duration::from_secs(2),
    )
    .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(FixedPacketService(response.clone()))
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
    for page in &packet_pages {
        tokio::time::sleep(page_delay).await;
        write_wire_body(stream.send_mut(), page, IO_TIMEOUT)
            .await
            .unwrap();
    }
    stream.finish_request().unwrap();

    let receipt_body: ReceiptBody = read_wire_body(stream.recv_mut(), IO_TIMEOUT).await.unwrap();
    let mut receipt_pages = Vec::with_capacity(response.authority_pages.len());
    for _ in 0..response.authority_pages.len() {
        receipt_pages.push(read_wire_body(stream.recv_mut(), IO_TIMEOUT).await.unwrap());
    }
    stream.require_response_end(IO_TIMEOUT).await.unwrap();

    assert!(packet_pages.len() >= 2);
    assert!(started.elapsed() > legacy_ceiling);
    assert_eq!(
        FriendReceipt {
            body: receipt_body,
            authority_pages: receipt_pages,
        },
        response
    );

    connection.close(0u8.into(), b"deadline test complete");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn stalled_receipt_header_fails_before_hard_deadline() {
    let sender = AccountFixture::new(71);
    let receiver = AccountFixture::new(72);
    let packet = packet_body(&sender, &receiver);
    let response = inline_receipt(&packet, &receiver);
    let (server, client) = endpoints(73, 74).await;
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            RawPacketHandler {
                request_page_count: 0,
                response,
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
        .send(&client, router.endpoint().addr(), &packet)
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
    let packet = packet_body(&sender, &receiver);
    let response = inline_receipt(&packet, &receiver);
    let (server, client) = endpoints(83, 84).await;
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            RawPacketHandler {
                request_page_count: 0,
                response,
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
        .send(&client, router.endpoint().addr(), &packet)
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
async fn small_inline_friend_packet_behavior_is_unchanged() {
    let sender = AccountFixture::new(91);
    let receiver = AccountFixture::new(92);
    let packet = packet_body(&sender, &receiver);
    let response = inline_receipt(&packet, &receiver);
    let (server, client) = endpoints(93, 94).await;
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(FixedPacketService(response.clone())),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let received = FriendPacketClient::new()
        .send(&client, router.endpoint().addr(), &packet)
        .await
        .unwrap();
    assert_eq!(received, response);

    client.close().await;
    router.shutdown().await.unwrap();
}
