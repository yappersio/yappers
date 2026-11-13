use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use hub_core::{
    codec::encode_canonical_body,
    friend::{FriendPacketBody, FriendRequestBody},
    governance::GovernanceRefs,
    ids::{DeliveryId, IrohEndpointId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, GovernanceProofOperations,
        ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes, derive_manifest_id,
    },
    sender_authority::{
        ArtifactAuthorityEvidenceSource, FinalizedArtifactAuthorityEvidence,
        prepare_packet_authority,
    },
    wire::{ContentType, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, encrypt_packet,
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, FriendControlBody,
    FriendPacketHandler, FriendPacketService, FriendPacketServiceError, FriendRequestHandler,
    FriendRequestService, FriendRequestServiceError, HubDialer, HubProtocol, HubRouterBuilder,
    PreparedFriendReceipt, write_wire_body,
};
use iroh::SecretKey;

#[path = "friend_protocol/request.rs"]
mod current_request;

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct AccountFixture {
    root: hub_crypto::RootSigningKey,
    device: DeviceKeyBundle,
    proof: ManifestGovernanceProof,
}

impl AccountFixture {
    fn new(marker: u8) -> Self {
        let root = AccountMnemonic::generate(&mut PatternEntropy(marker))
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let endpoint_id = IrohEndpointId::from_bytes([marker; 32]);
        let authorization = root
            .authorize_device(
                &device,
                endpoint_id,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let id_body = ManifestIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: root.account_id(),
            generation: 1,
            governance_heads: GovernanceRefs::new(vec![authorization.unsigned.governance_op_id])
                .unwrap(),
            active_devices: ActiveDevices::new(vec![device_entry(&device, endpoint_id)]).unwrap(),
        };
        let manifest = DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        };
        Self {
            root,
            device,
            proof: ManifestGovernanceProof {
                ext: Default::default(),
                version: WireVersion::new(),
                manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest))
                    .expect("canonical manifest fixture"),
                governance_operations: GovernanceProofOperations::new(vec![authorization]).unwrap(),
                checkpoint: None,
            },
        }
    }

    fn proof_bytes(&self) -> ManifestProofBytes {
        ManifestProofBytes::new(encode_canonical_body(&self.proof).unwrap()).unwrap()
    }

    fn authority_source(&self) -> ArtifactAuthorityEvidenceSource {
        ArtifactAuthorityEvidenceSource::new(
            self.proof.manifest.decode().unwrap(),
            Arc::from(self.proof.governance_operations.as_slice().to_vec()),
            Some(self.proof_bytes()),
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

fn request_body(sender: &AccountFixture, receiver: &AccountFixture) -> FriendRequestBody {
    current_request::body(sender, receiver)
}

fn friend_packet_body(sender: &AccountFixture, receiver: &AccountFixture) -> FriendPacketBody {
    let packet = packet(sender, receiver, 41);
    let (authority, _) = prepare_packet_authority(&packet, sender.authority_source(), None)
        .unwrap()
        .into_parts();
    FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority,
        packet,
    }
}

fn packet(
    sender: &AccountFixture,
    receiver: &AccountFixture,
    marker: u8,
) -> hub_core::packet::PacketEnvelope {
    encrypt_packet(
        &sender.device,
        &sender.proof.manifest.decode().unwrap(),
        &receiver.proof.manifest.decode().unwrap(),
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([marker; 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: 1_000,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        b"valid carrier",
        &mut PatternEntropy(marker.wrapping_add(1)),
    )
    .unwrap()
}

#[derive(Debug)]
struct RequestMustNotRun(Arc<AtomicBool>);

impl FriendRequestService for RequestMustNotRun {
    async fn stage_request(
        &self,
        _peer: AuthenticatedTransportPeer,
        _body: FriendRequestBody,
    ) -> Result<(), FriendRequestServiceError> {
        self.0.store(true, Ordering::SeqCst);
        Err(FriendRequestServiceError::Rejected("unexpected live stage"))
    }
    async fn handle(
        &self,
        _peer: AuthenticatedTransportPeer,
        _body: FriendControlBody,
        _authority: FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendRequestServiceError> {
        self.0.store(true, Ordering::SeqCst);
        Err(FriendRequestServiceError::Rejected("unexpected call"))
    }
}

#[derive(Debug)]
struct PacketMustNotRun(Arc<AtomicBool>);

impl FriendPacketService for PacketMustNotRun {
    async fn handle(
        &self,
        _peer: AuthenticatedTransportPeer,
        _body: FriendPacketBody,
        _authority: FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendPacketServiceError> {
        self.0.store(true, Ordering::SeqCst);
        Err(FriendPacketServiceError::Rejected("unexpected call"))
    }
}

#[tokio::test]
async fn friend_request_handler_rejects_trailing_bytes_before_service_effects() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[11; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let called = Arc::new(AtomicBool::new(false));
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(RequestMustNotRun(Arc::clone(&called))),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[12; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let sender = AccountFixture::new(13);
    let receiver = AccountFixture::new(14);
    let connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    write_wire_body(
        stream.send_mut(),
        &request_body(&sender, &receiver),
        HubDialer::new(HubProtocol::FriendRequest)
            .limits()
            .frame_write_timeout,
    )
    .await
    .unwrap();
    stream.send_mut().write_all(&[0xff]).await.unwrap();
    stream.finish_request().unwrap();
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        stream.recv_mut().read_to_end(1),
    )
    .await
    .expect("handler should terminate invalid stream");
    assert!(!called.load(Ordering::SeqCst));

    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn friend_packet_handler_rejects_trailing_bytes_before_service_effects() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[21; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let called = Arc::new(AtomicBool::new(false));
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(PacketMustNotRun(Arc::clone(&called))),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[22; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let sender = AccountFixture::new(23);
    let receiver = AccountFixture::new(24);
    let connection = HubDialer::new(HubProtocol::FriendPacket)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    write_wire_body(
        stream.send_mut(),
        &friend_packet_body(&sender, &receiver),
        HubDialer::new(HubProtocol::FriendPacket)
            .limits()
            .frame_write_timeout,
    )
    .await
    .unwrap();
    stream.send_mut().write_all(&[0xff]).await.unwrap();
    stream.finish_request().unwrap();
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        stream.recv_mut().read_to_end(1),
    )
    .await
    .expect("handler should terminate invalid stream");
    assert!(!called.load(Ordering::SeqCst));

    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_newer_packet_resets_only_its_stream_and_the_connection_goes_on() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[25; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let called = Arc::new(AtomicBool::new(false));
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(PacketMustNotRun(Arc::clone(&called))),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[26; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::FriendPacket)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();

    // A frame of a message code this build does not know: a newer sender's packet.
    let unknown_code: u16 = 0x7ff0;
    assert!(hub_core::message::MessageType::from_code(unknown_code).is_none());
    assert!(!hub_core::message::MessageType::is_reserved(unknown_code));
    let mut header = Vec::from(hub_core::frame::FRAME_MAGIC);
    header.extend_from_slice(&hub_core::frame::WIRE_VERSION.to_be_bytes());
    header.extend_from_slice(&unknown_code.to_be_bytes());
    header.extend_from_slice(&hub_core::frame::FRAME_FLAGS.to_be_bytes());
    header.extend_from_slice(&0_u32.to_be_bytes());
    // Twice on one connection: the second answer proves the first left the connection up.
    for _ in 0..2 {
        let mut newer = connection.open_bi().await.unwrap();
        newer.send_mut().write_all(&header).await.unwrap();
        newer.finish_request().unwrap();
        let read = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            newer.recv_mut().read_to_end(1),
        )
        .await
        .expect("the handler answers a newer packet at once");
        match read {
            Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) => {
                assert_eq!(code.into_inner(), u64::from(hub_net::PEER_UNSUPPORTED_CODE));
            }
            other => panic!("expected the stream reset as unsupported, got {other:?}"),
        }
    }
    assert!(!called.load(Ordering::SeqCst));

    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_one_shot_exchange_closes_a_newer_peer_as_unsupported() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[29; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let called = Arc::new(AtomicBool::new(false));
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(RequestMustNotRun(Arc::clone(&called))),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[30; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut header = Vec::from(hub_core::frame::FRAME_MAGIC);
    header.extend_from_slice(&hub_core::frame::WIRE_VERSION.to_be_bytes());
    header.extend_from_slice(&0x7ff0_u16.to_be_bytes());
    header.extend_from_slice(&hub_core::frame::FRAME_FLAGS.to_be_bytes());
    header.extend_from_slice(&0_u32.to_be_bytes());
    let mut stream = connection.open_bi().await.unwrap();
    stream.send_mut().write_all(&header).await.unwrap();
    stream.finish_request().unwrap();
    let closed = tokio::time::timeout(std::time::Duration::from_secs(2), connection.closed())
        .await
        .expect("the responder ends the exchange at once");
    match closed {
        iroh::endpoint::ConnectionError::ApplicationClosed(close) => {
            assert_eq!(
                close.error_code.into_inner(),
                u64::from(hub_net::PEER_UNSUPPORTED_CODE)
            );
        }
        other => panic!("expected an unsupported close, got {other:?}"),
    }
    assert!(!called.load(Ordering::SeqCst));

    client.close().await;
    router.shutdown().await.unwrap();
}
