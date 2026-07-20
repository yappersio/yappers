use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use hub_core::{
    codec::encode_canonical_body,
    friend::{FRIEND_REQUEST_CONTENT_TYPE, FriendPacketBody, FriendRequestBody},
    governance::GovernanceRefs,
    ids::{DeliveryId, IrohEndpointId, MailboxInboxId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, GovernanceProofOperations,
        ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes, TransportBinding,
        TransportBindingUnsigned, derive_manifest_id,
    },
    wire::{ContentType, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, RootSigningKey,
    encrypt_packet,
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, FriendControlBody,
    FriendPacketHandler, FriendPacketService, FriendPacketServiceError, FriendReceipt,
    FriendRequestHandler, FriendRequestService, FriendRequestServiceError, HubDialer, HubProtocol,
    HubRouterBuilder, write_wire_body,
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

fn request_body(sender: &AccountFixture, receiver: &AccountFixture) -> FriendRequestBody {
    let packet = packet(sender, receiver, PacketKind::FRIEND_REQUEST, 31);
    FriendRequestBody {
        version: WireVersion::new(),
        sender_manifest_governance_proof:
            hub_core::manifest_authority::ManifestAuthorityCarrier::inline_for_packet(
                sender.proof_bytes(),
                &packet,
                hub_core::wire::Ed25519Signature::from_bytes([32; 64]),
            )
            .unwrap(),
        packet,
    }
}

fn friend_packet_body(sender: &AccountFixture, receiver: &AccountFixture) -> FriendPacketBody {
    let packet = packet(sender, receiver, PacketKind::GENERIC, 41);
    FriendPacketBody {
        version: WireVersion::new(),
        sender_manifest_governance_proof:
            hub_core::manifest_authority::ManifestAuthorityCarrier::inline_for_packet(
                sender.proof_bytes(),
                &packet,
                hub_core::wire::Ed25519Signature::from_bytes([42; 64]),
            )
            .unwrap(),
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
        &sender.proof.manifest,
        &receiver.proof.manifest,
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
        _authority_pages: Vec<hub_core::manifest_authority::ManifestAuthorityPage>,
    ) -> Result<FriendReceipt, FriendRequestServiceError> {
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
        _authority_pages: Vec<hub_core::manifest_authority::ManifestAuthorityPage>,
    ) -> Result<FriendReceipt, FriendPacketServiceError> {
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
