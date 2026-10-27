use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use hub_core::{
    codec::encode_canonical_body,
    friend::{FRIEND_REQUEST_CONTENT_TYPE, FriendPacketBody, FriendRequestBody},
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

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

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
    let packet = packet(sender, receiver, PacketKind::FRIEND_REQUEST, 31);
    let (authority, _) = prepare_packet_authority(&packet, sender.authority_source(), None)
        .unwrap()
        .into_parts();
    FriendRequestBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority,
        packet,
    }
}

fn friend_packet_body(sender: &AccountFixture, receiver: &AccountFixture) -> FriendPacketBody {
    let packet = packet(sender, receiver, PacketKind::GENERIC, 41);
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
    kind: PacketKind,
    marker: u8,
) -> hub_core::packet::PacketEnvelope {
    let content_type = match kind {
        PacketKind::FRIEND_REQUEST => FRIEND_REQUEST_CONTENT_TYPE,
        PacketKind::GENERIC => "application/octet-stream",
        _ => unreachable!(),
    };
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
            kind,
            content_type: ContentType::new(content_type.to_owned()).unwrap(),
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
