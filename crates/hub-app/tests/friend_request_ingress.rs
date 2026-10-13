use std::{
    io::Cursor,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_app::{
    DeliveryRetryRoute, DeliveryRetryRuntime, DeliveryRetryRuntimeConfig, FriendIngressError,
    FriendPacketAuthoringError, FriendPacketIngress, FriendPacketIngressError,
    FriendPrivateDecisionWrite, FriendRequestIngress, FriendRequestSources, HubApp,
    LocalDiagnosticDirection, LocalDiagnosticFriendPacketFailure, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol, LocalDiagnosticRuntime, ManifestRefreshIngress, ManifestRefreshRoute,
    NetworkActivityState, RetryPolicy, StateInvalidationScope,
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    content::{CONTENT_OFFER_CONTENT_TYPE, ContentFileName, ContentOffer},
    frame::FrameHeader,
    friend::{
        FRIEND_REQUEST_CONTENT_TYPE, FriendDisplayName, FriendPacketBody, FriendPayloadError,
        FriendRequestBody, FriendRequestPayload, FriendSmallAvatar, ReceiptBody,
    },
    governance::{
        DocumentIdBody, GovernanceRefs, OperationIdBody, ScopeIdBody, SignedOpUnsigned,
        derive_document_id, derive_operation_id, derive_scope_id,
    },
    hub_card::HubCardUnsigned,
    ids::{
        AccountId, CiphertextBlobHash, DeliveryId, DeviceId, FriendRequestId, IrohEndpointId,
        MailboxInboxId,
    },
    mailbox::derive_friend_submission_capability_id,
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls,
    },
    message::MessageType,
    receipt::ReceiptUnsignedExt,
    relationship::{
        RelationshipCausalParents, RelationshipContactRequested, RelationshipEventIdBody,
        RelationshipEventUnsigned, RelationshipLaneEvents, RelationshipLaneProof,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    request_work::RequestWork,
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityEvidenceSource, ArtifactAuthorityPagePlan,
        ArtifactAuthorityPageSequence, ArtifactSubject, CurrentCarriageProofUnsigned,
        FinalizedArtifactAuthorityEvidence, prepare_packet_authority,
    },
    wire::{
        ActivityDirection, ContentType, DeviceOperationKind, DocumentKind, FriendSubmissionSecret,
        PacketKind, PayloadClass, ReceiptStatus, RelationshipEventKind, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, ContentOfferParameters, DeviceKeyBundle, EntropyError, EntropySource,
    IrohEndpointSecret, LocalMessageDirection, PacketMetadata, RootSigningKey, VaultPassword,
    VaultRecord, WorkEvaluator, WorkParams, decrypt_packet, encrypt_content_container,
    encrypt_packet, encrypt_packet_with_nonce, friend_request_work_challenge, open_local_message,
    seal_content_offer, solve_work, verify_hub_card, verify_receipt_for_manifest,
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, FriendControlBody,
    FriendPacketClient, FriendPacketHandler, FriendPacketService, FriendPacketServiceError,
    FriendReceipt, FriendRequestClient, FriendRequestHandler, HubDialer, HubProtocol,
    HubRouterBuilder, HubTransportDiagnosticEvents, ManifestRefreshHandler, PreparedFriendReceipt,
    ProtocolLimits, read_frame, write_wire_body,
};
use hub_store::{
    AcceptedContactManifestAdoptionError, InitialIdentity, MESSAGE_ARCHIVE_CONTENT_TYPE,
    OutboxMailboxCopyState, SenderSelector, SourceSelector,
};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use iroh::SecretKey;

const SENDER_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const RECEIVER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct StrangerEntropy(u64);
impl EntropySource for StrangerEntropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        let seed = self.0.to_le_bytes();
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = seed[index % seed.len()];
        }
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct TestAuthoredFriendPacket {
    packet: FriendPacketBody,
    authority_plan: ArtifactAuthorityPagePlan,
    delivery: hub_store::OutboxDelivery,
}

trait PrepareTestFriendPacket {
    fn prepare_for_test(self, app: &HubApp, device: &DeviceKeyBundle) -> TestAuthoredFriendPacket;
}

impl PrepareTestFriendPacket for hub_store::OutboxDelivery {
    fn prepare_for_test(self, app: &HubApp, device: &DeviceKeyBundle) -> TestAuthoredFriendPacket {
        let authority = app
            .prepare_packet_authority(&self.envelope, device)
            .expect("prepare test packet authority");
        TestAuthoredFriendPacket {
            packet: FriendPacketBody {
                version: WireVersion::new(),
                authority: authority.carrier,
                packet: self.envelope.clone(),
            },
            authority_plan: authority.page_plan,
            delivery: self,
        }
    }
}

fn endpoint_only_route(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    route_generation: u64,
) -> DeviceRouteEnvelope {
    device
        .sign_device_route(DeviceRouteUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            route_generation,
            issued_at_ms: 1,
            expires_at_ms: 600_001,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

struct AccountFixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    proof: ManifestGovernanceProof,
    endpoint_secret: SecretKey,
}

impl AccountFixture {
    fn new(mnemonic: &str, marker: u8) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let endpoint_secret = SecretKey::from_bytes(&[marker.wrapping_add(20); 32]);
        let endpoint = endpoint_secret.public();
        let authorize = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes(*endpoint.as_bytes()),
                MailboxInboxId::from_bytes([marker.wrapping_add(1).max(1); 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize))
                .unwrap();
        let manifest = governance.authority_snapshot().unwrap().manifest().clone();
        Self {
            root,
            device,
            proof: ManifestGovernanceProof {
                version: WireVersion::new(),
                manifest,
                governance_operations: GovernanceProofOperations::new(vec![authorize]).unwrap(),
                checkpoint: None,
            },
            endpoint_secret,
        }
    }

    fn proof_bytes(&self) -> ManifestProofBytes {
        ManifestProofBytes::new(encode_canonical_body(&self.proof).unwrap()).unwrap()
    }

    fn authority(&self, packet: &hub_core::packet::PacketEnvelope) -> ArtifactAuthorityCarrier {
        let source = ArtifactAuthorityEvidenceSource::new(
            self.proof.manifest.clone(),
            Arc::from(self.proof.governance_operations.as_slice().to_vec()),
            Some(self.proof_bytes()),
        )
        .unwrap();
        let proof = self
            .device
            .sign_current_carriage_proof(CurrentCarriageProofUnsigned {
                version: WireVersion::new(),
                subject: ArtifactSubject::packet(packet.packet_id),
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                current_authority: source.commitment().clone(),
            })
            .unwrap();
        prepare_packet_authority(packet, source.clone(), Some((proof, source)))
            .unwrap()
            .into_parts()
            .0
    }

    fn card(&self) -> hub_core::hub_card::HubCard {
        card_for(&self.root, &self.device, &self.proof, 1)
    }

    fn refresh_card(&self) -> hub_core::hub_card::HubCard {
        card_for_with_inline_proof(&self.root, &self.device, &self.proof, 1, false)
    }
}

fn card_for(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    proof: &ManifestGovernanceProof,
    rotation_epoch: u32,
) -> hub_core::hub_card::HubCard {
    card_for_with_inline_proof(root, device, proof, rotation_epoch, true)
}

fn card_for_with_inline_proof(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    proof: &ManifestGovernanceProof,
    rotation_epoch: u32,
    include_inline_proof: bool,
) -> hub_core::hub_card::HubCard {
    let entry = proof
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == device.device_id() && entry.device_generation == device.generation()
        })
        .unwrap();
    device
        .sign_hub_card(HubCardUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            rotation_epoch,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            signer_public_key: device.signing_key().public_key(),
            iroh_endpoint_id: entry.iroh_endpoint_id,
            route: None,
            manifest_id: proof.manifest.manifest_id,
            manifest_generation: proof.manifest.id_body.generation,
            inline_manifest_proof: include_inline_proof
                .then(|| ManifestProofBytes::new(encode_canonical_body(proof).unwrap()).unwrap()),
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes([90; 32]),
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: proof.manifest.id_body.mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecret::from_bytes([91; 16]),
        })
        .unwrap()
}

fn request_body(sender: &AccountFixture, receiver: &AccountFixture) -> FriendRequestBody {
    request_body_with_delivery(sender, receiver, 42)
}

fn request_body_with_delivery(
    sender: &AccountFixture,
    receiver: &AccountFixture,
    delivery_marker: u8,
) -> FriendRequestBody {
    request_body_with_delivery_at(sender, receiver, delivery_marker, 1_000)
}

fn request_body_with_delivery_at(
    sender: &AccountFixture,
    receiver: &AccountFixture,
    delivery_marker: u8,
    created_at_ms: u64,
) -> FriendRequestBody {
    request_body_with_delivery_id_at(
        sender,
        receiver,
        DeliveryId::from_bytes([delivery_marker; 16]),
        created_at_ms,
    )
}

fn request_body_with_delivery_id_at(
    sender: &AccountFixture,
    receiver: &AccountFixture,
    delivery_id: DeliveryId,
    created_at_ms: u64,
) -> FriendRequestBody {
    let payload =
        request_payload_with_preview_at(sender, receiver, "Sender", "Sender", created_at_ms);
    request_body_of_payload(sender, receiver, delivery_id, created_at_ms, &payload)
}

/// The request body carrying `payload` as `delivery_id`.
fn request_body_of_payload(
    sender: &AccountFixture,
    receiver: &AccountFixture,
    delivery_id: DeliveryId,
    created_at_ms: u64,
    payload: &FriendRequestPayload,
) -> FriendRequestBody {
    let plaintext = encode_canonical_body(payload).unwrap();
    let packet = encrypt_packet(
        &sender.device,
        &sender.proof.manifest,
        &receiver.proof.manifest,
        PacketMetadata {
            delivery_id,
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms,
            expires_at_ms: None,
            kind: PacketKind::FRIEND_REQUEST,
            content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &plaintext,
        &mut PatternEntropy(50),
    )
    .unwrap();
    FriendRequestBody {
        version: WireVersion::new(),
        authority: sender.authority(&packet),
        packet,
    }
}

fn request_payload_with_preview(
    sender: &AccountFixture,
    receiver: &AccountFixture,
    signed_display_name: &str,
    packet_display_name: &str,
) -> FriendRequestPayload {
    request_payload_with_preview_at(
        sender,
        receiver,
        signed_display_name,
        packet_display_name,
        1_000,
    )
}

fn request_payload_with_preview_at(
    sender: &AccountFixture,
    receiver: &AccountFixture,
    signed_display_name: &str,
    packet_display_name: &str,
    created_at_ms: u64,
) -> FriendRequestPayload {
    request_payload_carrying_at(
        sender,
        receiver,
        signed_display_name,
        packet_display_name,
        created_at_ms,
        None,
    )
}

/// A request whose signed event says it carries `small_avatar`, and does.
fn request_payload_carrying(
    sender: &AccountFixture,
    receiver: &AccountFixture,
    small_avatar: Option<FriendSmallAvatar>,
) -> FriendRequestPayload {
    request_payload_carrying_at(sender, receiver, "Sender", "Sender", 1_000, small_avatar)
}

fn request_payload_carrying_at(
    sender: &AccountFixture,
    receiver: &AccountFixture,
    signed_display_name: &str,
    packet_display_name: &str,
    created_at_ms: u64,
    small_avatar: Option<FriendSmallAvatar>,
) -> FriendRequestPayload {
    let request_id = FriendRequestId::from_bytes([41; 16]);
    let event_body = RelationshipContactRequested {
        version: WireVersion::new(),
        request_id,
        peer_account: receiver.root.account_id(),
        display_name: FriendDisplayName::new(signed_display_name.to_owned()).unwrap(),
        avatar_included: small_avatar.is_some(),
    };
    let id_body = RelationshipEventIdBody {
        version: WireVersion::new(),
        account_id: sender.root.account_id(),
        peer_account: receiver.root.account_id(),
        author_device_id: sender.device.device_id(),
        author_device_generation: sender.device.generation(),
        author_manifest_id: sender.proof.manifest.manifest_id,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(Vec::new()).unwrap(),
        created_at_ms,
        event_kind: RelationshipEventKind::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&event_body).unwrap()).unwrap(),
    };
    let event = sender
        .device
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let proof = RelationshipLaneProofCarrier::active(RelationshipLaneProof {
        version: WireVersion::new(),
        target_event_id: event.unsigned.event_id,
        events: RelationshipLaneEvents::new(vec![event]).unwrap(),
    });
    FriendRequestPayload {
        version: WireVersion::new(),
        request_id,
        proof,
        return_hub_card: sender.card(),
        display_name: FriendDisplayName::new(packet_display_name.to_owned()).unwrap(),
        small_avatar,
        ext: Default::default(),
    }
}

async fn pending_request_fixture(
    sender_marker: u8,
    receiver_marker: u8,
) -> (
    tempfile::TempDir,
    Arc<HubApp>,
    Arc<DeviceKeyBundle>,
    AccountId,
    AccountId,
    FriendRequestId,
) {
    let sender = AccountFixture::new(SENDER_MNEMONIC, sender_marker);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, receiver_marker);
    let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let body = request_body(&sender, &receiver);
    let receiver_proof_bytes = receiver.proof_bytes();
    let receiver_account = receiver.root.account_id();
    let sender_account = sender.root.account_id();
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, receiver_marker);
    let receiver_device = Arc::new(receiver.device);
    FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&receiver_device),
        receiver_proof_bytes,
        fixed_time,
    )
    .unwrap()
    .receive_test(live.peer(), FriendControlBody::Request(body))
    .unwrap();
    (
        directory,
        app,
        receiver_device,
        receiver_account,
        sender_account,
        FriendRequestId::from_bytes([41; 16]),
    )
}

fn install_initial_account(
    app: &HubApp,
    account: &AccountFixture,
    mnemonic_words: &str,
    marker: u8,
) {
    let mnemonic = AccountMnemonic::import(mnemonic_words).unwrap();
    let password = VaultPassword::new("friend-private-decision-test");
    let mut vault_entropy = PatternEntropy(marker.wrapping_add(80));
    let root_vault =
        VaultRecord::seal_root_password(&mnemonic, &password, &mut vault_entropy).unwrap();
    let endpoint_secret = IrohEndpointSecret::from_bytes([marker.wrapping_add(20); 32]);
    let device_vault = VaultRecord::seal_device_password(
        account.root.account_id(),
        &account.device,
        &endpoint_secret,
        &password,
        &mut vault_entropy,
    )
    .unwrap();
    app.store()
        .install_initial_identity(
            &InitialIdentity::new(
                root_vault,
                device_vault,
                account.proof.governance_operations.as_slice()[0].clone(),
            )
            .unwrap(),
        )
        .unwrap();
    app.rebuild_account_view(account.root.account_id()).unwrap();
}

fn generic_body(sender: &AccountFixture, receiver: &AccountFixture) -> FriendPacketBody {
    generic_body_with_metadata(
        sender,
        receiver,
        "application/octet-stream",
        1,
        PayloadClass::INLINE,
    )
}

fn generic_body_with_metadata(
    sender: &AccountFixture,
    receiver: &AccountFixture,
    content_type: &str,
    schema_version: u16,
    payload_class: PayloadClass,
) -> FriendPacketBody {
    let packet = encrypt_packet(
        &sender.device,
        &sender.proof.manifest,
        &receiver.proof.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([61; 16]),
            delivery_revision: 0,
            packet_seq: 2,
            created_at_ms: 1_100,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(content_type.to_owned()).unwrap(),
            schema_version,
            payload_class,
        },
        b"opaque generic bytes",
        &mut PatternEntropy(62),
    )
    .unwrap();
    FriendPacketBody {
        version: WireVersion::new(),
        authority: sender.authority(&packet),
        packet,
    }
}

fn content_offer_body(
    sender: &AccountFixture,
    receiver: &AccountFixture,
) -> (FriendPacketBody, ContentOffer) {
    let plaintext = b"content offer ingress";
    let mut ciphertext = Cursor::new(Vec::new());
    let encrypted = encrypt_content_container(
        &mut Cursor::new(plaintext),
        plaintext.len() as u64,
        &mut ciphertext,
        &mut PatternEntropy(70),
    )
    .unwrap();
    let provider = endpoint_only_route(&sender.device, sender.root.account_id(), 1);
    let offer = seal_content_offer(
        &encrypted,
        ContentOfferParameters {
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([71; 32]),
            revision: 1,
            expires_at_ms: Some(10_000),
            provider_hints: BoundedVec::new(vec![provider]).unwrap(),
            file_name: ContentFileName::new("offer.bin".to_owned()).unwrap(),
            media_type: None,
        },
        &receiver.proof.manifest,
        &mut PatternEntropy(80),
    )
    .unwrap();
    let payload = encode_canonical_body(&offer).unwrap();
    let packet = encrypt_packet(
        &sender.device,
        &sender.proof.manifest,
        &receiver.proof.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([65; 16]),
            delivery_revision: 0,
            packet_seq: 3,
            created_at_ms: 1_500,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(CONTENT_OFFER_CONTENT_TYPE.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::CONTENT_REF,
        },
        &payload,
        &mut PatternEntropy(90),
    )
    .unwrap();
    (
        FriendPacketBody {
            version: WireVersion::new(),
            authority: sender.authority(&packet),
            packet,
        },
        offer,
    )
}

fn fixed_time() -> u64 {
    2_000
}

fn later_time() -> u64 {
    3_000
}

fn wall_clock_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

const ACTIVITY_BASE_MS: u64 = 1_735_689_600_000;

fn activity_receive_time() -> u64 {
    ACTIVITY_BASE_MS + 2_000
}

fn activity_later_time() -> u64 {
    ACTIVITY_BASE_MS + 3_000
}

struct DropFirstPacketReceipt {
    inner: FriendPacketIngress,
    drop_next: AtomicBool,
    post_commit: Arc<AtomicBool>,
    inner_error: Arc<Mutex<Option<String>>>,
}

impl std::fmt::Debug for DropFirstPacketReceipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DropFirstPacketReceipt")
            .field("drop_next", &self.drop_next.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl FriendPacketService for DropFirstPacketReceipt {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
        authority: FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendPacketServiceError> {
        let receipt = self
            .inner
            .receive_with_finalized_authority(peer, body, &authority)
            .map_err(|error| {
                *self.inner_error.lock().unwrap() = Some(format!("{error:?}"));
                FriendPacketServiceError::Rejected("invalid friend packet")
            })?;
        if self.drop_next.swap(false, Ordering::SeqCst) {
            self.post_commit.store(true, Ordering::Release);
            Err(FriendPacketServiceError::Rejected("simulated lost receipt"))
        } else {
            Ok(receipt)
        }
    }
}

#[derive(Debug)]
struct TestFriendReceipt {
    receipt: hub_core::receipt::Receipt,
    exchange: FriendReceipt,
}

impl PartialEq for TestFriendReceipt {
    fn eq(&self, other: &Self) -> bool {
        if self.receipt != other.receipt || self.exchange.body != other.exchange.body {
            return false;
        }

        self.exchange
            .body
            .authority
            .evidence
            .as_slice()
            .iter()
            .enumerate()
            .all(|(index, _)| {
                let Ok(evidence_ref) = u8::try_from(index) else {
                    return false;
                };
                let Ok(left) = self
                    .exchange
                    .authority
                    .closure_for(&self.exchange.body.authority, evidence_ref)
                else {
                    return false;
                };
                let Ok(right) = other
                    .exchange
                    .authority
                    .closure_for(&other.exchange.body.authority, evidence_ref)
                else {
                    return false;
                };
                left.iter().eq(right.iter())
            })
    }
}

impl Eq for TestFriendReceipt {}

fn finalized_inline_authority(
    carrier: &ArtifactAuthorityCarrier,
) -> Result<
    FinalizedArtifactAuthorityEvidence,
    hub_core::sender_authority::ArtifactAuthorityShapeError,
> {
    let mut sequence = ArtifactAuthorityPageSequence::new(carrier)?;
    sequence.accept_eof()?;
    sequence.finalize()
}

fn finalized_authority(
    carrier: &ArtifactAuthorityCarrier,
    page_plan: &ArtifactAuthorityPagePlan,
) -> Result<
    FinalizedArtifactAuthorityEvidence,
    hub_core::sender_authority::ArtifactAuthorityShapeError,
> {
    let mut sequence = ArtifactAuthorityPageSequence::new(carrier)?;
    let mut cursor = page_plan.cursor();
    while let Some(page) = cursor.next_page()? {
        sequence.accept_page(&page)?;
    }
    sequence.accept_eof()?;
    sequence.finalize()
}

fn artifact_page_count(page_plan: &ArtifactAuthorityPagePlan) -> usize {
    let mut cursor = page_plan.cursor();
    let mut count = 0;
    while cursor.next_page().unwrap().is_some() {
        count += 1;
    }
    count
}

fn completed_test_receipt(
    prepared: PreparedFriendReceipt,
) -> Result<TestFriendReceipt, hub_core::sender_authority::ArtifactAuthorityShapeError> {
    let authority = finalized_authority(&prepared.body.authority, &prepared.authority_plan)?;
    Ok(TestFriendReceipt {
        receipt: prepared.body.receipt.clone(),
        exchange: FriendReceipt {
            body: prepared.body,
            authority,
        },
    })
}

trait FriendRequestIngressTestExt {
    fn receive_test(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBody,
    ) -> Result<TestFriendReceipt, FriendIngressError>;
    fn receive_from_mailbox_test(
        &self,
        body: FriendControlBody,
    ) -> Result<TestFriendReceipt, FriendIngressError>;
}

impl FriendRequestIngressTestExt for FriendRequestIngress {
    fn receive_test(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBody,
    ) -> Result<TestFriendReceipt, FriendIngressError> {
        let authority = finalized_inline_authority(body.authority())
            .map_err(|_| FriendIngressError::InvalidReceiptCarrier)?;
        self.receive_with_finalized_authority(peer, body, &authority)
            .and_then(|prepared| {
                completed_test_receipt(prepared)
                    .map_err(|_| FriendIngressError::InvalidReceiptCarrier)
            })
    }

    fn receive_from_mailbox_test(
        &self,
        body: FriendControlBody,
    ) -> Result<TestFriendReceipt, FriendIngressError> {
        let authority = finalized_inline_authority(body.authority())
            .map_err(|_| FriendIngressError::InvalidReceiptCarrier)?;
        self.receive_from_mailbox_with_finalized_authority(body, &authority)
            .and_then(|prepared| {
                completed_test_receipt(prepared)
                    .map_err(|_| FriendIngressError::InvalidReceiptCarrier)
            })
    }
}

trait FriendPacketIngressTestExt {
    // Test adapters keep the production authority ingress error contract intact.
    #[allow(clippy::result_large_err)]
    fn receive_test(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
    ) -> Result<TestFriendReceipt, FriendPacketIngressError>;
    // The mailbox adapter preserves the same concrete production error and refusal reasons.
    #[allow(clippy::result_large_err)]
    fn receive_from_mailbox_test(
        &self,
        body: FriendPacketBody,
    ) -> Result<TestFriendReceipt, FriendPacketIngressError>;
}

impl FriendPacketIngressTestExt for FriendPacketIngress {
    fn receive_test(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
    ) -> Result<TestFriendReceipt, FriendPacketIngressError> {
        let authority = finalized_inline_authority(&body.authority)
            .map_err(|_| FriendPacketIngressError::InvalidReceiptCarrier)?;
        self.receive_with_finalized_authority(peer, body, &authority)
            .and_then(|prepared| {
                completed_test_receipt(prepared)
                    .map_err(|_| FriendPacketIngressError::InvalidReceiptCarrier)
            })
    }

    fn receive_from_mailbox_test(
        &self,
        body: FriendPacketBody,
    ) -> Result<TestFriendReceipt, FriendPacketIngressError> {
        let authority = finalized_inline_authority(&body.authority)
            .map_err(|_| FriendPacketIngressError::InvalidReceiptCarrier)?;
        self.receive_from_mailbox_with_finalized_authority(body, &authority)
            .and_then(|prepared| {
                completed_test_receipt(prepared)
                    .map_err(|_| FriendPacketIngressError::InvalidReceiptCarrier)
            })
    }
}

trait DeliveryTestExt {
    fn apply_test_receipt_exchange(
        &self,
        receipt: &TestFriendReceipt,
        observed_at_ms: u64,
    ) -> Result<hub_store::OutboxStatus, hub_app::ApplyReceiptError>;
}

impl DeliveryTestExt for hub_app::DeliveryUseCases<'_> {
    fn apply_test_receipt_exchange(
        &self,
        receipt: &TestFriendReceipt,
        observed_at_ms: u64,
    ) -> Result<hub_store::OutboxStatus, hub_app::ApplyReceiptError> {
        self.apply_receipt_exchange(&receipt.exchange, observed_at_ms)
    }
}

fn install_local_account(app: &HubApp, account: &AccountFixture) {
    let authorize = account.proof.governance_operations.as_slice()[0].clone();
    app.store().governance().append(&authorize, &[]).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(
            &account.proof.manifest,
            account.proof.governance_operations.as_slice(),
        )
        .unwrap();
    app.persist_validated_manifest(&catalog, account.proof.manifest.manifest_id)
        .unwrap();
    app.rebuild_account_view(account.root.account_id()).unwrap();
}

fn append_stale_local_source(
    app: &HubApp,
    account_id: AccountId,
    proof: &ManifestGovernanceProof,
    device: &DeviceKeyBundle,
) {
    let selector = SourceSelector {
        account_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
    };
    let previous = app.store().local_sources().head(selector).unwrap();
    let source_seq = previous.map_or(1, |head| head.source_seq + 1);
    let scope_id = derive_scope_id(&ScopeIdBody::account(account_id)).unwrap();
    let document_id = derive_document_id(&DocumentIdBody {
        version: WireVersion::new(),
        scope_id,
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    })
    .unwrap();
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id,
        scope_id,
        document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: proof.manifest.manifest_id,
        source_seq,
        previous_operation_id: previous.map(|head| head.operation_id),
        created_at_ms: 4_000,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![99]).unwrap(),
    };
    let operation = device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let local = device.prove_locally_authored(&operation).unwrap();
    app.store()
        .local_sources()
        .append(&local, previous)
        .unwrap();
}

#[tokio::test]
async fn receipt_names_the_envelopes_author_device() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 10);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 30);
    let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let body = request_body(&sender, &receiver);
    assert_eq!(
        (body.packet.from_device, body.packet.from_device_generation),
        (sender.device.device_id(), sender.device.generation())
    );
    let receiver_proof_bytes = receiver.proof_bytes();
    let receiver_manifest = receiver.proof.manifest.clone();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    install_local_account(&app, &receiver);

    let received = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof_bytes,
        fixed_time,
    )
    .unwrap()
    .receive_test(live.peer(), FriendControlBody::Request(body))
    .unwrap();

    assert_eq!(
        received.receipt.unsigned.ext,
        ReceiptUnsignedExt::owed_to(sender.device.device_id(), sender.device.generation())
    );
    verify_receipt_for_manifest(&received.receipt, &receiver_manifest).unwrap();
}

#[tokio::test]
async fn friend_request_ingress_persists_receipt_and_replays_it() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 10);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 30);
    let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let body = request_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let ciphertext_bytes = u64::try_from(body.packet.ciphertext.len()).unwrap();
    let receiver_proof_bytes = receiver.proof_bytes();
    let receiver_manifest = receiver.proof.manifest.clone();
    let receiver_account = receiver.root.account_id();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    install_local_account(&app, &receiver);
    let mut account_changes = app.subscribe_state_invalidations();
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof_bytes,
        fixed_time,
    )
    .unwrap();
    let peer = live.peer();

    let first = ingress
        .receive_test(peer, FriendControlBody::Request(body.clone()))
        .unwrap();
    let change = account_changes.recv().await.unwrap();
    assert_eq!(change.account_id, receiver_account);
    assert!(
        change
            .scopes
            .as_ref()
            .contains(&hub_app::StateInvalidationScope::AccountProjection)
    );
    let second = ingress
        .receive_test(peer, FriendControlBody::Request(body))
        .unwrap();

    assert_eq!(first.receipt, second.receipt);
    assert_eq!(first.receipt.unsigned.received_at_ms, fixed_time());
    verify_receipt_for_manifest(&first.receipt, &receiver_manifest).unwrap();
    assert_eq!(
        app.store().inbox().lookup_receipt(packet_id).unwrap(),
        Some(first.receipt)
    );
    let diagnostics = app
        .activity()
        .recent_local_diagnostics(receiver_account, 2)
        .unwrap();
    assert_eq!(diagnostics.len(), 2);
    assert!(diagnostics.iter().all(|record| {
        record.occurred_at_ms == fixed_time()
            && record.observation.protocol == LocalDiagnosticProtocol::FriendRequest
            && record.observation.outcome == LocalDiagnosticOutcome::Accepted
            && record.observation.byte_count == ciphertext_bytes
    }));
}

#[test]
fn friend_request_rejects_preview_not_bound_to_signed_event() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 11);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 31);
    let payload =
        request_payload_with_preview(&sender, &receiver, "Signed sender", "Forged sender");

    assert_eq!(
        payload.validate_shape(),
        Err(FriendPayloadError::ProfilePreviewMismatch)
    );
}

#[test]
fn friend_request_rejects_avatar_presence_not_bound_to_signed_event() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 11);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 31);
    let mut payload =
        request_payload_with_preview(&sender, &receiver, "Signed sender", "Signed sender");
    payload.small_avatar = Some(BoundedBytes::new(vec![7]).unwrap());

    assert_eq!(
        payload.validate_shape(),
        Err(FriendPayloadError::ProfilePreviewMismatch)
    );
}

/// A still JPEG container of `width` x `height` and exactly `total` bytes, a
/// comment segment its padding: a preview's checks read the container only.
fn padded_jpeg(width: u16, height: u16, total: usize) -> Vec<u8> {
    let mut frame = vec![0xff, 0xc0, 0x00, 0x0b, 0x08];
    frame.extend_from_slice(&height.to_be_bytes());
    frame.extend_from_slice(&width.to_be_bytes());
    frame.extend_from_slice(&[0x01, 0x01, 0x11, 0x00]);
    let scan = [0xff, 0xda, 0x00, 0x02, 0xff, 0xd9];
    let comment = total - 2 - 4 - frame.len() - scan.len();
    let mut encoded = vec![0xff, 0xd8, 0xff, 0xfe];
    encoded.extend_from_slice(&u16::try_from(comment + 2).unwrap().to_be_bytes());
    encoded.extend(std::iter::repeat_n(0x5a, comment));
    encoded.extend_from_slice(&frame);
    encoded.extend_from_slice(&scan);
    assert_eq!(encoded.len(), total);
    encoded
}

/// Owner 2026-10-13: a request's preview is a thumbnail, a still image of at
/// most 4,096 bytes and 96 pixels a side. A byte past it is no preview at
/// all; a pixel past it, or bytes of no image, are refused.
#[test]
fn friend_request_preview_is_bounded_to_a_thumbnail() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 11);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 31);
    let carrying = |preview: Vec<u8>| {
        request_payload_carrying(
            &sender,
            &receiver,
            Some(FriendSmallAvatar::new(preview).unwrap()),
        )
    };

    assert_eq!(
        carrying(padded_jpeg(96, 96, 4_096)).validate_shape(),
        Ok(())
    );
    assert!(FriendSmallAvatar::new(padded_jpeg(96, 96, 4_097)).is_err());
    for preview in [
        padded_jpeg(97, 96, 600),
        padded_jpeg(96, 97, 600),
        b"no image".to_vec(),
    ] {
        assert_eq!(
            carrying(preview).validate_shape(),
            Err(FriendPayloadError::InvalidProfilePreview)
        );
    }
}

#[test]
fn mailbox_friend_request_ingress_verifies_and_persists_without_direct_peer() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 19);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 49);
    let body = request_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let receiver_manifest = receiver.proof.manifest.clone();
    let receiver_proof = receiver.proof_bytes();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    install_local_account(&app, &receiver);
    let mut account_changes = app.subscribe_state_invalidations();
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof,
        fixed_time,
    )
    .unwrap();

    let receipt = ingress
        .receive_from_mailbox_test(FriendControlBody::Request(body))
        .unwrap();
    let change = account_changes.try_recv().unwrap();
    assert_eq!(change.account_id, receiver.root.account_id());
    assert!(
        change
            .scopes
            .as_ref()
            .contains(&hub_app::StateInvalidationScope::AccountProjection)
    );

    verify_receipt_for_manifest(&receipt.receipt, &receiver_manifest).unwrap();
    assert_eq!(
        app.store().inbox().lookup_receipt(packet_id).unwrap(),
        Some(receipt.receipt)
    );
}

#[tokio::test]
async fn friend_request_ingress_runs_over_two_local_iroh_nodes() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 12);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 32);
    let body = request_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let receiver_proof_bytes = receiver.proof_bytes();
    let receiver_manifest = receiver.proof.manifest.clone();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    install_local_account(&app, &receiver);
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof_bytes,
        fixed_time,
    )
    .unwrap();
    let server = EndpointConfig::new(SecretKey::from_bytes(&[52; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[32; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    let limits = ProtocolLimits::for_protocol(HubProtocol::FriendRequest);

    write_wire_body(stream.send_mut(), &body, limits.frame_write_timeout)
        .await
        .unwrap();
    stream.send_mut().finish().unwrap();
    let frame = read_frame(
        stream.recv_mut(),
        &[MessageType::Receipt],
        limits.frame_read_timeout,
    )
    .await
    .unwrap();
    let receipt: ReceiptBody = frame.decode().unwrap();

    verify_receipt_for_manifest(&receipt.receipt, &receiver_manifest).unwrap();
    assert_eq!(
        app.store().inbox().lookup_receipt(packet_id).unwrap(),
        Some(receipt.receipt)
    );
    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn friend_request_ingress_rejects_wrong_transport_peer_before_store() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 11);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 31);
    let body = request_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let receiver_proof_bytes = receiver.proof_bytes();
    let receiver_account = receiver.root.account_id();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof_bytes,
        fixed_time,
    )
    .unwrap();
    let wrong = support::live_authenticated_peer(SecretKey::from_bytes(&[99; 32])).await;

    let error = ingress
        .receive_test(wrong.peer(), FriendControlBody::Request(body))
        .unwrap_err();

    assert!(
        matches!(
            &error,
            FriendIngressError::ArtifactAuthority(
                hub_store::ArtifactAuthorityIngressPrepareError::Evaluation(
                    hub_viewbase::ArtifactAuthorityEvaluationError::EndpointMismatch
                )
            )
        ),
        "unexpected wrong-peer error: {error:?}"
    );
    assert_eq!(app.store().inbox().lookup_receipt(packet_id).unwrap(), None);
    let diagnostic = app
        .activity()
        .recent_local_diagnostics(receiver_account, 1)
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(
        diagnostic.observation.protocol,
        LocalDiagnosticProtocol::FriendRequest
    );
    assert_eq!(
        diagnostic.observation.outcome,
        LocalDiagnosticOutcome::Rejected
    );
}

#[tokio::test]
async fn malformed_friend_request_frame_stays_in_local_diagnostics() {
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 41);
    let receiver_account = receiver.root.account_id();
    let receiver_proof_bytes = receiver.proof_bytes();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof_bytes,
        fixed_time,
    )
    .unwrap();
    let diagnostics = HubTransportDiagnosticEvents::channel();
    let diagnostic_runtime =
        LocalDiagnosticRuntime::spawn(Arc::clone(&app), receiver_account, &diagnostics);
    let server = EndpointConfig::new(SecretKey::from_bytes(&[61; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(ingress).with_diagnostics(diagnostics),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[62; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    stream
        .send_mut()
        .write_all(&FrameHeader::new(MessageType::Packet, 0).unwrap().encode())
        .await
        .unwrap();
    stream.send_mut().finish().unwrap();

    let record = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Some(record) = app
                .activity()
                .recent_local_diagnostics(receiver_account, 1)
                .unwrap()
                .pop()
            {
                break record;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        record.observation.direction,
        LocalDiagnosticDirection::Inbound
    );
    assert_eq!(
        record.observation.protocol,
        LocalDiagnosticProtocol::FriendRequest
    );
    assert_eq!(
        record.observation.outcome,
        LocalDiagnosticOutcome::Malformed
    );
    assert_eq!(record.observation.byte_count, 0);

    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
    diagnostic_runtime.shutdown().await;
}

#[tokio::test]
async fn generic_friend_packet_fails_closed_without_current_accepted_contact() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 13);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 33);
    let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let body = generic_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let receiver_proof_bytes = receiver.proof_bytes();
    let receiver_account = receiver.root.account_id();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 34);
    let ingress = FriendPacketIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof_bytes,
        fixed_time,
    )
    .unwrap();

    let error = ingress.receive_test(live.peer(), body).unwrap_err();

    // The accepted-contact gate rejects the packet before decryption or durable effects.
    assert!(
        matches!(error, FriendPacketIngressError::AcceptedArtifactIngress(_)),
        "unexpected non-contact error: {error:?}"
    );
    assert_eq!(app.store().inbox().lookup_receipt(packet_id).unwrap(), None);
    let diagnostic = app
        .activity()
        .recent_local_diagnostics(receiver_account, 1)
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(
        diagnostic.observation.protocol,
        LocalDiagnosticProtocol::FriendPacket
    );
    assert_eq!(
        diagnostic.observation.outcome,
        LocalDiagnosticOutcome::Rejected
    );
    assert_eq!(
        diagnostic.friend_packet_failure,
        Some(LocalDiagnosticFriendPacketFailure::SenderAuthority)
    );
}

/// Between new friends a packet often reaches a device before that device holds the sender
/// as an accepted contact: before the acceptance lands, or on a sibling before it learns the
/// contact from the device that accepted. The refusal tells the sender that, not that the
/// packet is invalid.
#[tokio::test]
async fn a_packet_from_a_peer_not_accepted_here_is_refused_as_such() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 62);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 63);
    let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let body = generic_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let receiver_proof_bytes = receiver.proof_bytes();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 64);
    let ingress = FriendPacketIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof_bytes,
        fixed_time,
    )
    .unwrap();
    let authority = finalized_inline_authority(&body.authority).unwrap();

    let error = ingress
        .handle(live.peer(), body, authority)
        .await
        .unwrap_err();

    assert!(
        matches!(
            error,
            FriendPacketServiceError::Rejected(
                "the sender is not an accepted contact on this device yet"
            )
        ),
        "unexpected refusal: {error}"
    );
    assert_eq!(app.store().inbox().lookup_receipt(packet_id).unwrap(), None);
}

#[tokio::test]
async fn friend_packet_ingress_rejects_unsupported_signed_content_before_effects() {
    // The retired legacy room control content types are reserved and stay
    // refused; a content type this build does not know is parked instead
    // (P-FORWARD-COMPAT).
    for content_type in hub_core::friend::RETIRED_FRIEND_CONTENT_TYPES
        .into_iter()
        .filter(|content_type| content_type.starts_with("application/vnd.hub.room-"))
    {
        let sender = AccountFixture::new(SENDER_MNEMONIC, 14);
        let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 34);
        let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
        let body =
            generic_body_with_metadata(&sender, &receiver, content_type, 1, PayloadClass::INLINE);
        let packet_id = body.packet.packet_id;
        let receiver_proof_bytes = receiver.proof_bytes();
        let receiver_account = receiver.root.account_id();
        let temp = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
        let ingress = FriendPacketIngress::with_clock(
            Arc::clone(&app),
            Arc::new(receiver.device),
            receiver_proof_bytes,
            fixed_time,
        )
        .unwrap();

        let error = ingress.receive_test(live.peer(), body).unwrap_err();

        assert!(
            matches!(
                error,
                FriendPacketIngressError::UnsupportedFriendPacketContent
            ),
            "{content_type} must be refused as unsupported"
        );
        assert_eq!(app.store().inbox().lookup_receipt(packet_id).unwrap(), None);
        let diagnostics = app
            .activity()
            .recent_local_diagnostics(receiver_account, 2)
            .unwrap();
        assert_eq!(diagnostics.len(), 1);
        let diagnostic = &diagnostics[0];
        assert_eq!(
            diagnostic.observation.protocol,
            LocalDiagnosticProtocol::FriendPacket
        );
        assert_eq!(
            diagnostic.observation.direction,
            LocalDiagnosticDirection::Inbound
        );
        assert_eq!(
            diagnostic.observation.outcome,
            LocalDiagnosticOutcome::Rejected
        );
        assert_eq!(
            diagnostic.friend_packet_failure,
            Some(LocalDiagnosticFriendPacketFailure::Payload)
        );
        assert_eq!(
            app.store()
                .packet_activity()
                .count(receiver_account)
                .unwrap(),
            0
        );
    }
}

#[tokio::test]
async fn friend_packet_ingress_rejects_known_metadata_mismatch_before_effects() {
    for (schema_version, payload_class) in
        [(2, PayloadClass::INLINE), (1, PayloadClass::CONTENT_REF)]
    {
        let sender = AccountFixture::new(SENDER_MNEMONIC, 15);
        let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 35);
        let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
        let body = generic_body_with_metadata(
            &sender,
            &receiver,
            MESSAGE_ARCHIVE_CONTENT_TYPE,
            schema_version,
            payload_class,
        );
        let packet_id = body.packet.packet_id;
        let receiver_proof_bytes = receiver.proof_bytes();
        let receiver_account = receiver.root.account_id();
        let temp = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
        install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 35);
        let ingress = FriendPacketIngress::with_clock(
            Arc::clone(&app),
            Arc::new(receiver.device),
            receiver_proof_bytes,
            fixed_time,
        )
        .unwrap();

        let error = ingress.receive_test(live.peer(), body).unwrap_err();

        assert!(matches!(
            error,
            FriendPacketIngressError::Outer(
                hub_core::friend::FriendCarrierError::PacketRoleMismatch
            )
        ));
        assert_eq!(app.store().inbox().lookup_receipt(packet_id).unwrap(), None);
        let diagnostics = app
            .activity()
            .recent_local_diagnostics(receiver_account, 2)
            .unwrap();
        assert_eq!(diagnostics.len(), 1);
        let diagnostic = &diagnostics[0];
        assert_eq!(
            diagnostic.observation.protocol,
            LocalDiagnosticProtocol::FriendPacket
        );
        assert_eq!(
            diagnostic.observation.direction,
            LocalDiagnosticDirection::Inbound
        );
        assert_eq!(
            diagnostic.observation.outcome,
            LocalDiagnosticOutcome::Rejected
        );
        assert_eq!(
            diagnostic.friend_packet_failure,
            Some(LocalDiagnosticFriendPacketFailure::Carrier)
        );
        assert_eq!(
            app.store()
                .packet_activity()
                .count(receiver_account)
                .unwrap(),
            0
        );
    }
}

#[tokio::test]
async fn retired_content_offer_is_rejected_without_receipt() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 23);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 43);
    let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let sender_account = sender.root.account_id();
    let receiver_proof = receiver.proof_bytes();
    let receiver_card = receiver.card();
    let request = request_body(&sender, &receiver);
    let (body, _) = content_offer_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 43);
    let receiver_device = Arc::new(receiver.device);
    FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        fixed_time,
    )
    .unwrap()
    .receive_test(live.peer(), FriendControlBody::Request(request))
    .unwrap();
    app.friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_proof.clone(),
            &receiver_card,
            sender_account,
            FriendRequestId::from_bytes([41; 16]),
            2_500,
            &mut PatternEntropy(93),
        )
        .unwrap();

    let ingress = FriendPacketIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&receiver_device),
        receiver_proof,
        later_time,
    )
    .unwrap();
    assert!(matches!(
        ingress.receive_test(live.peer(), body.clone()),
        Err(FriendPacketIngressError::UnsupportedFriendPacketContent)
    ));
    assert!(matches!(
        ingress.receive_test(live.peer(), body),
        Err(FriendPacketIngressError::UnsupportedFriendPacketContent)
    ));
    assert!(
        app.store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap()
            .is_none()
    );
    drop(ingress);
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert!(
        reopened
            .store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn generic_friend_packet_authoring_requires_accepted_contact() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 18);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 39);
    let sender_proof = sender.proof_bytes();
    let sender_dir = tempfile::tempdir().unwrap();
    let sender_app = HubApp::open(Some(sender_dir.path())).unwrap();
    install_local_account(&sender_app, &sender);

    let error = sender_app
        .friend_packet_authoring()
        .enqueue(
            Arc::new(sender.device),
            sender_proof.clone(),
            receiver.root.account_id(),
            ContentType::new("application/octet-stream".to_owned()).unwrap(),
            b"must not enqueue",
            1_500,
            &mut PatternEntropy(130),
        )
        .unwrap_err();

    assert!(matches!(
        error,
        FriendPacketAuthoringError::ContactNotAccepted
    ));
    assert!(
        sender_app
            .deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn exact_text_packets_archive_on_sender_and_receiver_only() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 19);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 40);
    let sender_live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let receiver_live = support::live_authenticated_peer(receiver.endpoint_secret.clone()).await;
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let sender_proof = sender.proof_bytes();
    let receiver_proof = receiver.proof_bytes();
    let sender_card = sender.card();
    let receiver_card = receiver.card();
    let sender_dir = tempfile::tempdir().unwrap();
    let receiver_dir = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_dir.path())).unwrap());
    let receiver_app = Arc::new(HubApp::open(Some(receiver_dir.path())).unwrap());
    install_local_account(&sender_app, &sender);
    install_local_account(&receiver_app, &receiver);
    let sender_device = Arc::new(sender.device);
    let receiver_device = Arc::new(receiver.device);

    let request = sender_app
        .friend_authoring()
        .request(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            &sender_card,
            &receiver_card,
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            None,
            1_000,
            &mut PatternEntropy(140),
        )
        .unwrap();
    let receiver_request_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        fixed_time,
    )
    .unwrap();
    let mut receiver_relationship_invalidations = receiver_app.subscribe_state_invalidations();
    let request_body = request.request.clone();
    let request_receipt = receiver_request_ingress
        .receive_from_mailbox_test(FriendControlBody::Request(request.request))
        .unwrap();
    let relationship_invalidation = receiver_relationship_invalidations.try_recv().unwrap();
    assert_eq!(relationship_invalidation.account_id, receiver_account);
    assert_eq!(
        relationship_invalidation.scopes.as_slice(),
        [
            StateInvalidationScope::AccountProjection,
            StateInvalidationScope::NetworkRoutes,
        ]
    );
    // The request's receipt wrote its activity row (P-ACCOUNT-LOG AL2); a replay writes none.
    let activity_invalidation = receiver_relationship_invalidations.try_recv().unwrap();
    assert_eq!(activity_invalidation.account_id, receiver_account);
    assert_eq!(
        activity_invalidation.scopes.as_slice(),
        [StateInvalidationScope::Activity]
    );
    let replay_receipt = receiver_request_ingress
        .receive_from_mailbox_test(FriendControlBody::Request(request_body))
        .unwrap();
    assert_eq!(replay_receipt, request_receipt);
    assert!(matches!(
        receiver_relationship_invalidations.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    sender_app
        .deliveries()
        .apply_test_receipt_exchange(&request_receipt, 2_100)
        .unwrap();
    let accepted = receiver_app
        .friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_proof.clone(),
            &receiver_card,
            sender_account,
            request.request_id,
            2_500,
            &mut PatternEntropy(150),
        )
        .unwrap();
    let sender_request_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&sender_app),
        Arc::clone(&sender_device),
        sender_proof.clone(),
        later_time,
    )
    .unwrap();
    let mut sender_relationship_invalidations = sender_app.subscribe_state_invalidations();
    let decision_receipt = sender_request_ingress
        .receive_test(
            receiver_live.peer(),
            FriendControlBody::Decision(accepted.decision),
        )
        .unwrap();
    let decision_invalidation = sender_relationship_invalidations.try_recv().unwrap();
    assert_eq!(decision_invalidation.account_id, sender_account);
    assert_eq!(
        decision_invalidation.scopes.as_slice(),
        [
            StateInvalidationScope::AccountProjection,
            StateInvalidationScope::NetworkRoutes,
        ]
    );
    receiver_app
        .deliveries()
        .apply_test_receipt_exchange(&decision_receipt, 2_700)
        .unwrap();

    let plaintext = b"durable exact text";
    let text = sender_app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            receiver_account,
            ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
            plaintext,
            ACTIVITY_BASE_MS + 2_800,
            &mut PatternEntropy(160),
        )
        .unwrap()
        .prepare_for_test(&sender_app, &sender_device);
    let sender_page = sender_app
        .store()
        .message_archive()
        .page(sender_account, receiver_account, None, 10)
        .unwrap();
    assert_eq!(sender_page.messages.len(), 1);
    assert_eq!(
        sender_page.messages[0].direction(),
        LocalMessageDirection::Outgoing
    );
    assert_eq!(
        open_local_message(
            &sender_device,
            &sender_page.messages[0].binding(&sender_device).unwrap(),
            sender_page.messages[0].sealed(),
        )
        .unwrap()
        .as_bytes(),
        plaintext
    );

    let receiver_packet_ingress = FriendPacketIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof,
        later_time,
    )
    .unwrap();
    let mut receiver_invalidations = receiver_app.subscribe_state_invalidations();
    let text_receipt = receiver_packet_ingress
        .receive_test(sender_live.peer(), text.packet)
        .unwrap();
    let received_invalidation = receiver_invalidations.try_recv().unwrap();
    assert_eq!(received_invalidation.account_id, receiver_account);
    assert_eq!(
        received_invalidation.scopes.as_slice(),
        [
            StateInvalidationScope::Conversation {
                peer_account_id: sender_account,
            },
            StateInvalidationScope::Activity,
        ]
    );
    assert!(
        sender_app
            .activity()
            .recent(sender_account, 50)
            .unwrap()
            .iter()
            .any(|item| item.delivery_id == text_receipt.receipt.unsigned.delivery_id)
    );
    let mut sender_invalidations = sender_app.subscribe_state_invalidations();
    sender_app
        .deliveries()
        .apply_test_receipt_exchange(&text_receipt, 2_850)
        .unwrap();
    let receipt_invalidation = sender_invalidations.try_recv().unwrap();
    assert_eq!(receipt_invalidation.account_id, sender_account);
    // Receipt application publishes only the scope of the delivery it settled.
    assert_eq!(
        receipt_invalidation.scopes.as_slice(),
        [StateInvalidationScope::Delivery {
            peer_account_id: receiver_account,
            delivery_id: text_receipt.receipt.unsigned.delivery_id,
        }]
    );
    sender_app
        .deliveries()
        .apply_test_receipt_exchange(&text_receipt, 2_851)
        .unwrap();
    assert!(matches!(
        sender_invalidations.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    let mailbox_text = sender_app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            receiver_account,
            ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
            b"durable mailbox text",
            ACTIVITY_BASE_MS + 2_900,
            &mut PatternEntropy(165),
        )
        .unwrap()
        .prepare_for_test(&sender_app, &sender_device);
    let authored_activity_invalidation = sender_invalidations.try_recv().unwrap();
    assert_eq!(authored_activity_invalidation.account_id, sender_account);
    assert_eq!(
        authored_activity_invalidation.scopes.as_slice(),
        [StateInvalidationScope::Activity]
    );
    let mailbox_text_receipt = receiver_packet_ingress
        .receive_from_mailbox_test(mailbox_text.packet)
        .unwrap();
    let mailbox_message_invalidation = receiver_invalidations.try_recv().unwrap();
    assert_eq!(mailbox_message_invalidation.account_id, receiver_account);
    assert_eq!(
        mailbox_message_invalidation.scopes.as_slice(),
        [
            StateInvalidationScope::Conversation {
                peer_account_id: sender_account,
            },
            StateInvalidationScope::Activity,
        ]
    );
    sender_app
        .deliveries()
        .apply_test_receipt_exchange(&mailbox_text_receipt, ACTIVITY_BASE_MS + 2_950)
        .unwrap();
    let mailbox_receipt_invalidation = sender_invalidations.try_recv().unwrap();
    assert_eq!(mailbox_receipt_invalidation.account_id, sender_account);
    assert_eq!(
        mailbox_receipt_invalidation.scopes.as_slice(),
        [StateInvalidationScope::Delivery {
            peer_account_id: receiver_account,
            delivery_id: mailbox_text_receipt.receipt.unsigned.delivery_id,
        }]
    );
    sender_app
        .deliveries()
        .apply_test_receipt_exchange(&mailbox_text_receipt, ACTIVITY_BASE_MS + 2_951)
        .unwrap();
    assert!(matches!(
        sender_invalidations.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    let receiver_page = receiver_app
        .store()
        .message_archive()
        .page(receiver_account, sender_account, None, 10)
        .unwrap();
    assert_eq!(receiver_page.messages.len(), 2);
    assert!(
        receiver_page
            .messages
            .iter()
            .all(|message| message.direction() == LocalMessageDirection::Incoming)
    );
    let mut receiver_plaintexts = receiver_page
        .messages
        .iter()
        .map(|message| {
            open_local_message(
                &receiver_device,
                &message.binding(&receiver_device).unwrap(),
                message.sealed(),
            )
            .unwrap()
            .as_bytes()
            .to_vec()
        })
        .collect::<Vec<_>>();
    receiver_plaintexts.sort();
    let mut expected_plaintexts = vec![plaintext.to_vec(), b"durable mailbox text".to_vec()];
    expected_plaintexts.sort();
    assert_eq!(receiver_plaintexts, expected_plaintexts);

    let octets = sender_app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&sender_device),
            sender_proof,
            receiver_account,
            ContentType::new("application/octet-stream".to_owned()).unwrap(),
            b"opaque generic bytes",
            2_900,
            &mut PatternEntropy(170),
        )
        .unwrap()
        .prepare_for_test(&sender_app, &sender_device);
    receiver_packet_ingress
        .receive_test(sender_live.peer(), octets.packet)
        .unwrap();
    assert_eq!(
        sender_app
            .store()
            .message_archive()
            .usage(sender_account, receiver_account)
            .unwrap()
            .conversation_messages,
        2
    );
    assert_eq!(
        receiver_app
            .store()
            .message_archive()
            .usage(receiver_account, sender_account)
            .unwrap()
            .conversation_messages,
        2
    );
}

static STALE_MANIFEST_SCENARIO: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();

#[tokio::test]
async fn stale_manifest_refreshes_and_reencrypts() {
    run_stale_manifest_scenario().await;
}

#[tokio::test]
async fn retrieve_reconnect_friend() {
    run_stale_manifest_scenario().await;
}

async fn run_stale_manifest_scenario() {
    STALE_MANIFEST_SCENARIO
        .get_or_init(stale_manifest_refresh_and_retrieve_scenario)
        .await;
}

async fn stale_manifest_refresh_and_retrieve_scenario() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 21);
    let mut receiver = AccountFixture::new(RECEIVER_MNEMONIC, 51);
    let sender_endpoint_secret = sender.endpoint_secret.clone();
    let receiver_endpoint_secret = receiver.endpoint_secret.clone();
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let sender_proof = sender.proof_bytes();
    let sender_manifest = sender.proof.manifest.clone();
    let sender_card = sender.card();

    let second_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(151)).unwrap();
    let second_endpoint = SecretKey::from_bytes(&[152; 32]).public();
    let authorize_first = receiver.proof.governance_operations.as_slice()[0].clone();
    let receiver_mailbox = receiver.proof.manifest.id_body.mailbox_inbox_id;
    let authorize_second = receiver
        .root
        .authorize_device(
            &second_device,
            IrohEndpointId::from_bytes(*second_endpoint.as_bytes()),
            receiver_mailbox,
            GovernanceRefs::new(vec![authorize_first.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let mut old_operations = vec![authorize_first.clone(), authorize_second.clone()];
    old_operations.sort_unstable_by_key(|operation| operation.unsigned.governance_op_id);
    let old_governance = validate_complete_governance(receiver_account, &old_operations).unwrap();
    receiver.proof = ManifestGovernanceProof {
        version: WireVersion::new(),
        manifest: old_governance
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone(),
        governance_operations: GovernanceProofOperations::new(old_operations.clone()).unwrap(),
        checkpoint: None,
    };
    assert_eq!(receiver.proof.manifest.id_body.active_devices.len(), 2);
    let receiver_old_proof = receiver.proof_bytes();
    let receiver_old_card = receiver.card();

    let sender_directory = tempfile::tempdir().unwrap();
    let receiver_directory = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_directory.path())).unwrap());
    let receiver_app = Arc::new(HubApp::open(Some(receiver_directory.path())).unwrap());
    install_initial_account(&sender_app, &sender, SENDER_MNEMONIC, 21);
    receiver_app
        .store()
        .governance()
        .append(&authorize_first, &[])
        .unwrap();
    receiver_app
        .store()
        .governance()
        .append(
            &authorize_second,
            &[authorize_first.unsigned.governance_op_id],
        )
        .unwrap();
    let mut receiver_catalog = ManifestCatalog::new();
    receiver_catalog
        .validate_and_insert(&receiver.proof.manifest, &old_operations)
        .unwrap();
    receiver_app
        .persist_validated_manifest(&receiver_catalog, receiver.proof.manifest.manifest_id)
        .unwrap();
    receiver_app.rebuild_account_view(receiver_account).unwrap();

    let sender_live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let receiver_live = support::live_authenticated_peer(receiver.endpoint_secret.clone()).await;
    let sender_device = Arc::new(sender.device);
    let receiver_device = Arc::new(receiver.device);
    let authored_request = sender_app
        .friend_authoring()
        .request(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            &sender_card,
            &receiver_old_card,
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            None,
            1_000,
            &mut PatternEntropy(160),
        )
        .unwrap();
    let receiver_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_old_proof.clone(),
        fixed_time,
    )
    .unwrap();
    let request_receipt = receiver_ingress
        .receive_test(
            sender_live.peer(),
            FriendControlBody::Request(authored_request.request),
        )
        .unwrap();
    sender_app
        .deliveries()
        .apply_test_receipt_exchange(&request_receipt, 2_100)
        .unwrap();
    let accepted = receiver_app
        .friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_old_proof,
            &receiver_old_card,
            sender_account,
            authored_request.request_id,
            2_500,
            &mut PatternEntropy(170),
        )
        .unwrap();
    let sender_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&sender_app),
        Arc::clone(&sender_device),
        sender_proof.clone(),
        later_time,
    )
    .unwrap();
    let decision_receipt = sender_ingress
        .receive_test(
            receiver_live.peer(),
            FriendControlBody::Decision(accepted.decision),
        )
        .unwrap();
    receiver_app
        .deliveries()
        .apply_test_receipt_exchange(&decision_receipt, 3_100)
        .unwrap();
    assert_eq!(
        sender_app
            .store()
            .hub_cards()
            .current(receiver_account)
            .unwrap()
            .unwrap()
            .manifest()
            .id_body
            .active_devices
            .len(),
        2
    );

    let payload = b"survives restart and excludes revoked slot";
    let authored_packet = sender_app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&sender_device),
            sender_proof,
            receiver_account,
            ContentType::new("application/octet-stream".to_owned()).unwrap(),
            payload,
            3_200,
            &mut PatternEntropy(180),
        )
        .unwrap()
        .prepare_for_test(&sender_app, &sender_device);
    let delivery_id = authored_packet.delivery.envelope.delivery_id;
    assert_eq!(
        authored_packet.delivery.envelope.recipient_key_slots.len(),
        2
    );
    assert!(
        sender_app
            .store()
            .outbox()
            .payload_source(delivery_id)
            .unwrap()
            .is_some()
    );
    drop(sender_ingress);
    drop(sender_app);

    let revoke_second = receiver
        .root
        .revoke_device(
            second_device.device_id(),
            second_device.generation(),
            0,
            None,
            GovernanceRefs::new(vec![authorize_second.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let mut new_operations = vec![
        authorize_first,
        authorize_second.clone(),
        revoke_second.clone(),
    ];
    new_operations.sort_unstable_by_key(|operation| operation.unsigned.governance_op_id);
    let new_governance = validate_complete_governance(receiver_account, &new_operations).unwrap();
    let receiver_new_proof = ManifestGovernanceProof {
        version: WireVersion::new(),
        manifest: new_governance
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone(),
        governance_operations: GovernanceProofOperations::new(new_operations.clone()).unwrap(),
        checkpoint: None,
    };
    let receiver_new_proof_bytes =
        ManifestProofBytes::new(encode_canonical_body(&receiver_new_proof).unwrap()).unwrap();
    receiver_app
        .store()
        .governance()
        .append(
            &revoke_second,
            &[authorize_second.unsigned.governance_op_id],
        )
        .unwrap();
    let mut current_catalog = ManifestCatalog::new();
    current_catalog
        .validate_and_insert(&receiver_new_proof.manifest, &new_operations)
        .unwrap();
    receiver_app
        .persist_validated_manifest(&current_catalog, receiver_new_proof.manifest.manifest_id)
        .unwrap();
    receiver_app.rebuild_account_view(receiver_account).unwrap();
    // The refresh responder signs its card around its own stored route, selected at the wall
    // clock, so the receiver holds a fresh signed route like a running device does.
    let route_now_ms = wall_clock_ms();
    let receiver_route = receiver_device
        .sign_device_route(DeviceRouteUnsigned {
            version: WireVersion::new(),
            account_id: receiver_account,
            device_id: receiver_device.device_id(),
            device_generation: receiver_device.generation(),
            route_generation: 1,
            issued_at_ms: route_now_ms,
            expires_at_ms: route_now_ms + 600_000,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    receiver_app
        .store()
        .device_routes()
        .admit(
            &new_governance.authority_snapshot().unwrap(),
            &receiver_route,
            route_now_ms,
        )
        .unwrap();

    drop(receiver_live);
    drop(sender_live);
    let server = EndpointConfig::new(receiver_endpoint_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let refresh_ingress = ManifestRefreshIngress::new(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        ManifestRefreshRoute::new(
            2,
            IrohEndpointId::from_bytes([90; 32]),
            DirectAddresses::new(Vec::new()).unwrap(),
            RelayUrls::new(Vec::new()).unwrap(),
            FriendSubmissionSecret::from_bytes([91; 16]),
        ),
    );
    let packet_ingress = FriendPacketIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_new_proof_bytes,
        later_time,
    )
    .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::ManifestRefresh,
            ManifestRefreshHandler::new(refresh_ingress),
        )
        .unwrap()
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(packet_ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(sender_endpoint_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let reopened = HubApp::open(Some(sender_directory.path())).unwrap();
    reopened
        .rebuild_current_account_authority(sender_account)
        .unwrap();
    let reopened = Arc::new(reopened);
    assert!(
        reopened
            .store()
            .hub_cards()
            .remove_account(receiver_account)
            .unwrap()
            > 0
    );
    assert!(
        reopened
            .store()
            .hub_cards()
            .current(receiver_account)
            .unwrap()
            .is_none()
    );
    let retrieved = reopened
        .contact_retrieve()
        .retrieve(
            &client,
            router.endpoint().addr(),
            sender_account,
            &sender_device,
            receiver_account,
            &mut PatternEntropy(190),
        )
        .await
        .unwrap();
    assert_eq!(
        retrieved.manifest.durable.manifest_id(),
        receiver_new_proof.manifest.manifest_id
    );
    reopened
        .deliveries()
        .record_mailbox_acknowledgement(
            delivery_id,
            OutboxMailboxCopyState {
                delivery_revision: 0,
                mailbox_endpoint_id: receiver_old_card.unsigned.mailbox_service_endpoint_id,
                mailbox_inbox_id: receiver_old_card.unsigned.mailbox_inbox_id,
                submission_capability_id: derive_friend_submission_capability_id(
                    receiver_old_card.unsigned.friend_submission_secret,
                ),
                acknowledged_at_ms: 3_300,
                requested_copy_expires_at_ms: 3_400,
            },
        )
        .unwrap();
    // The adopted card carries the receiver's wall-clock route, so the retry phase observes
    // the wall clock as well.
    let retry_now_ms = wall_clock_ms();
    let retry_route = DeliveryRetryRoute::new(
        &reopened,
        Arc::clone(&sender_device),
        sender_account,
        receiver_account,
        retry_now_ms,
    )
    .unwrap()
    .with_manifest_refresh(
        Arc::clone(&reopened),
        Arc::clone(&sender_device),
        receiver_device.device_id(),
        receiver_device.generation(),
    )
    .unwrap();
    let mut retry_runtime = DeliveryRetryRuntime::spawn(
        Arc::clone(&reopened),
        client.clone(),
        Vec::new(),
        DeliveryRetryRuntimeConfig::new(
            Duration::from_secs(3_600),
            1,
            RetryPolicy::new(60_000, 60_000).unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        retry_runtime.wait_startup().await.unwrap(),
        Default::default()
    );
    retry_runtime.upsert_route(retry_route).await.unwrap();
    let retry_report = retry_runtime.flush_now(retry_now_ms).await.unwrap();
    assert_eq!(retry_report.attempted, 1);
    assert_eq!(retry_report.delivered, 1);
    assert_eq!(retry_report.failed_routes, 0);
    let refreshed_status = reopened
        .store()
        .outbox()
        .status(delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(refreshed_status.state, hub_store::OutboxState::Delivered);
    assert_eq!(refreshed_status.attempt_count, 1);
    assert_eq!(refreshed_status.last_attempt_at_ms, Some(retry_now_ms));
    let attempts = reopened
        .store()
        .outbox()
        .attempt_history(delivery_id, 2)
        .unwrap();
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].attempt_number, 1);
    assert_eq!(attempts[0].attempted_at_ms, retry_now_ms);
    let received_identity = reopened
        .store()
        .outbox()
        .archived_received_receipt_identity(delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(received_identity.delivery_revision, 1);
    assert_ne!(
        received_identity.packet_id,
        authored_packet.delivery.envelope.packet_id
    );
    assert!(
        reopened
            .store()
            .outbox()
            .get(delivery_id)
            .unwrap()
            .is_none()
    );
    let refreshed = receiver_app
        .store()
        .inbox()
        .lookup_packet(received_identity.packet_id)
        .unwrap()
        .unwrap();
    assert_eq!(refreshed.delivery_id, delivery_id);
    assert_eq!(refreshed.delivery_revision, 1);
    assert_eq!(refreshed.packet_id, received_identity.packet_id);
    assert_eq!(
        refreshed.recipient_manifest_id,
        receiver_new_proof.manifest.manifest_id
    );
    assert_eq!(refreshed.recipient_key_slots.len(), 1);
    assert_eq!(
        refreshed.recipient_key_slots.as_slice()[0].target_device,
        receiver_device.device_id()
    );
    assert!(
        refreshed
            .recipient_key_slots
            .as_slice()
            .iter()
            .all(|slot| slot.target_device != second_device.device_id())
    );
    assert_eq!(
        decrypt_packet(
            &receiver_device,
            &receiver_new_proof.manifest,
            &sender_manifest,
            &refreshed,
        )
        .unwrap(),
        payload
    );
    retry_runtime.shutdown().await.unwrap();
    client.close().await;
    router.shutdown().await.unwrap();
}

#[test]
fn marker_free_account_view_rebuild_survives_restart() {
    let account = AccountFixture::new(RECEIVER_MNEMONIC, 34);
    let account_id = account.root.account_id();
    let authorize = account.proof.governance_operations.as_slice()[0].clone();
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    app.store().governance().append(&authorize, &[]).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(
            &account.proof.manifest,
            account.proof.governance_operations.as_slice(),
        )
        .unwrap();
    app.persist_validated_manifest(&catalog, account.proof.manifest.manifest_id)
        .unwrap();

    let checkpoint = app.rebuild_account_view(account_id).unwrap();
    assert_eq!(checkpoint.account_id, account_id);
    assert!(checkpoint.snapshot.id_body.contacts.is_empty());
    drop(app);

    let reopened = HubApp::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .account_views()
            .load_current_checkpoint(account_id)
            .unwrap(),
        Some(checkpoint)
    );
}

#[tokio::test]
async fn private_ignore_is_idempotent_and_survives_restart() {
    let (directory, app, device, receiver_account, sender_account, request_id) =
        pending_request_fixture(42, 43).await;

    let inserted = app
        .friend_private_decisions()
        .ignore(&device, sender_account, request_id, 2_500)
        .unwrap();
    assert_eq!(inserted.peer_account, sender_account);
    assert_eq!(inserted.write, FriendPrivateDecisionWrite::Inserted);

    let repeated = app
        .friend_private_decisions()
        .ignore(&device, sender_account, request_id, 2_600)
        .unwrap();
    assert_eq!(repeated.write, FriendPrivateDecisionWrite::AlreadyApplied);
    assert_eq!(repeated.operation_id, inserted.operation_id);
    assert!(
        app.deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .is_empty()
    );

    let checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(receiver_account)
        .unwrap()
        .unwrap();
    assert!(
        checkpoint.snapshot.id_body.contacts.is_empty(),
        "ignored retired tab disappears"
    );
    assert!(
        app.store()
            .relationships()
            .peer_is_retired(receiver_account, sender_account)
            .unwrap()
    );
    let sources = app
        .store()
        .local_sources()
        .load_page(
            hub_store::SourceSelector {
                account_id: receiver_account,
                device_id: device.device_id(),
                device_generation: device.generation(),
            },
            1,
            64,
        )
        .unwrap();
    assert!(
        sources
            .operations
            .iter()
            .any(|operation| operation.unsigned.operation_id == inserted.operation_id)
    );
    let retirement = sources
        .operations
        .iter()
        .find(|operation| {
            hub_core::codec::decode_canonical_body::<
                hub_core::relationship_policy::PrivateRelationshipPolicyPayload,
            >(operation.unsigned.id_body.payload.as_slice())
            .is_ok_and(|policy| {
                policy.policy_kind == hub_core::wire::PrivateRelationshipPolicyCode::RETIRE
            })
        })
        .unwrap()
        .unsigned
        .operation_id;
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let checkpoint = reopened
        .store()
        .account_views()
        .load_current_checkpoint(receiver_account)
        .unwrap()
        .unwrap();
    assert!(checkpoint.snapshot.id_body.contacts.is_empty());
    assert!(
        reopened
            .store()
            .relationships()
            .peer_is_retired(receiver_account, sender_account)
            .unwrap()
    );
    let repeated = reopened
        .friend_private_decisions()
        .ignore(&device, sender_account, request_id, 2_700)
        .unwrap();
    assert_eq!(repeated.write, FriendPrivateDecisionWrite::AlreadyApplied);
    assert_eq!(repeated.operation_id, inserted.operation_id);
    let retained = reopened
        .store()
        .local_sources()
        .load_page(
            hub_store::SourceSelector {
                account_id: receiver_account,
                device_id: device.device_id(),
                device_generation: device.generation(),
            },
            1,
            64,
        )
        .unwrap();
    assert_eq!(
        retained.operations, sources.operations,
        "retry must not sign another IGNORE or RETIRE"
    );
    assert!(
        retained
            .operations
            .iter()
            .any(|operation| operation.unsigned.operation_id == retirement)
    );
}

#[test]
fn full_pending_inbound_window_retires_oldest_local_admission_regardless_of_sender_time() {
    use hub_core::wire::ContactState;

    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 43);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 43);
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(43)).unwrap());
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&device),
        receiver.proof_bytes(),
        fixed_time,
    )
    .unwrap();
    let mut peers = Vec::new();
    for marker in 1..=128 {
        let mut mnemonic = AccountMnemonic::generate(&mut PatternEntropy(marker)).unwrap();
        // A fixed BIP39 receiver may equal a repeated-byte mnemonic (here 0x7f).
        // Seed 131 is outside both this set and the new/blocked peers' seeds 129/130.
        if mnemonic.derive_root_signing_key().unwrap().account_id() == receiver.root.account_id() {
            mnemonic = AccountMnemonic::generate(&mut PatternEntropy(131)).unwrap();
        }
        let sender = AccountFixture::new(&mnemonic.expose_words(), marker);
        assert_ne!(sender.root.account_id(), receiver.root.account_id());
        let body = request_body_with_delivery_at(
            &sender,
            &receiver,
            marker,
            if marker % 2 == 0 { 1 } else { 1_000_000 },
        );
        ingress
            .receive_from_mailbox_test(FriendControlBody::Request(body.clone()))
            .unwrap();
        peers.push((sender, body));
    }
    let account = receiver.root.account_id();
    let before = app.rebuild_account_view(account).unwrap();
    assert_eq!(before.snapshot.id_body.contacts.len(), 128);
    // Local admission order retains this set even when signed clocks disagree.
    ingress
        .receive_from_mailbox_test(FriendControlBody::Request(peers[0].1.clone()))
        .unwrap();
    assert_eq!(app.rebuild_account_view(account).unwrap(), before);

    let blocked_mnemonic = AccountMnemonic::generate(&mut PatternEntropy(130)).unwrap();
    let blocked = AccountFixture::new(&blocked_mnemonic.expose_words(), 130);
    app.friend_private_decisions()
        .block(&device, blocked.root.account_id(), 2_000)
        .unwrap();
    let before = app.rebuild_account_view(account).unwrap();
    ingress
        .receive_from_mailbox_test(FriendControlBody::Request(request_body_with_delivery(
            &blocked, &receiver, 130,
        )))
        .unwrap();
    assert_eq!(app.rebuild_account_view(account).unwrap(), before);

    let reservations_before_refused = app
        .store()
        .relationships()
        .usage(account)
        .unwrap()
        .peer_reservation_count;
    let mnemonic = AccountMnemonic::generate(&mut PatternEntropy(129)).unwrap();
    let sender = AccountFixture::new(&mnemonic.expose_words(), 129);
    let body = request_body_with_delivery_at(&sender, &receiver, 129, u64::MAX / 2);
    let mut malformed = body.clone();
    malformed.packet.ciphertext = BoundedBytes::new(vec![0; 32]).unwrap();
    assert!(
        ingress
            .receive_from_mailbox_test(FriendControlBody::Request(malformed))
            .is_err()
    );
    assert_eq!(app.rebuild_account_view(account).unwrap(), before);
    ingress
        .receive_from_mailbox_test(FriendControlBody::Request(body.clone()))
        .unwrap();
    let after = app.rebuild_account_view(account).unwrap();
    let contacts = after.snapshot.id_body.contacts.as_slice();
    assert_eq!(
        contacts
            .iter()
            .filter(|contact| contact.state == ContactState::PENDING)
            .count(),
        128
    );
    assert!(
        contacts
            .iter()
            .filter(|contact| contact.state == ContactState::PENDING)
            .all(|contact| contact.peer_account == sender.root.account_id()
                || peers[1..]
                    .iter()
                    .any(|(peer, _)| peer.root.account_id() == contact.peer_account))
    );
    assert!(
        contacts
            .iter()
            .any(|contact| contact.peer_account == sender.root.account_id())
    );
    assert!(
        !contacts
            .iter()
            .any(|contact| contact.peer_account == peers[0].0.root.account_id())
    );
    assert!(
        app.store()
            .relationships()
            .peer_is_retired(account, peers[0].0.root.account_id())
            .unwrap()
    );
    let usage = app.store().relationships().usage(account).unwrap();
    assert_eq!(usage.retired_peer_reservation_count, 1);
    assert_eq!(usage.retained_peer_reservation_count, 129);
    assert_eq!(
        app.store()
            .relationships()
            .usage(account)
            .unwrap()
            .peer_reservation_count,
        reservations_before_refused
    );
    assert!(
        app.deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .is_empty()
    );
    ingress
        .receive_from_mailbox_test(FriendControlBody::Request(body))
        .unwrap();
    assert_eq!(app.rebuild_account_view(account).unwrap(), after);
    drop(ingress);
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(reopened.rebuild_account_view(account).unwrap(), after);
}

#[test]
fn eleven_hundred_strangers_use_only_the_bounded_eviction_burst_and_live_pending_window() {
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 43);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 43);
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(43)).unwrap());
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&device),
        receiver.proof_bytes(),
        fixed_time,
    )
    .unwrap();
    let account = receiver.root.account_id();
    let mut first_peer = None;
    let mut unique = std::collections::BTreeSet::new();
    for marker in 1..=1_100_u64 {
        let mnemonic = AccountMnemonic::generate(&mut StrangerEntropy(marker)).unwrap();
        // Device and mailbox fixture markers stay nonzero; delivery ids use the full index.
        let fixture_marker = ((marker - 1) % 200 + 1) as u8;
        let sender = AccountFixture::new(&mnemonic.expose_words(), fixture_marker);
        assert!(unique.insert(sender.root.account_id()));
        assert_ne!(sender.root.account_id(), account);
        first_peer.get_or_insert(sender.root.account_id());
        let body = request_body_with_delivery_id_at(
            &sender,
            &receiver,
            DeliveryId::from_bytes(u128::from(marker).to_le_bytes()),
            if marker % 2 == 0 { 1 } else { 1_000_000 },
        );
        ingress
            .receive_from_mailbox_test(FriendControlBody::Request(body))
            .unwrap();
    }
    let view = app.rebuild_account_view(account).unwrap();
    assert_eq!(
        view.snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| contact.state == hub_core::wire::ContactState::PENDING)
            .count(),
        128
    );
    assert_eq!(
        app.store()
            .relationships()
            .usage(account)
            .unwrap()
            .peer_reservation_count,
        128
    );
    let usage = app.store().relationships().usage(account).unwrap();
    assert_eq!(usage.retired_peer_reservation_count, 32);
    assert_eq!(usage.retained_peer_reservation_count, 160);
    assert!(
        app.store()
            .relationships()
            .peer_is_retired(account, first_peer.unwrap())
            .unwrap()
    );
    // The burst is exhausted: further strangers were refused. Explicitly
    // ignoring one currently pending request frees one real slot anyway.
    let current = app
        .store()
        .relationships()
        .oldest_pending_inbound(account, None, 1)
        .unwrap()
        .entries[0]
        .peer_account;
    app.friend_private_decisions()
        .ignore(
            &device,
            current,
            FriendRequestId::from_bytes([41; 16]),
            2_000,
        )
        .unwrap();
    let mnemonic = AccountMnemonic::generate(&mut StrangerEntropy(1_101)).unwrap();
    let sender = AccountFixture::new(&mnemonic.expose_words(), 77);
    assert!(unique.insert(sender.root.account_id()));
    ingress
        .receive_from_mailbox_test(FriendControlBody::Request(
            request_body_with_delivery_id_at(
                &sender,
                &receiver,
                DeliveryId::from_bytes(1_101_u128.to_le_bytes()),
                1_000,
            ),
        ))
        .unwrap();
    let view = app.rebuild_account_view(account).unwrap();
    assert!(
        view.snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| contact.peer_account == sender.root.account_id()
                && contact.state == hub_core::wire::ContactState::PENDING)
    );
    assert_eq!(
        app.store()
            .relationships()
            .usage(account)
            .unwrap()
            .peer_reservation_count,
        128
    );
}

/// R-FRIEND-6: once the pending window is full and the eviction burst spent, a stranger's
/// request is answered `RETRY_LATER` under the receiver's signature and leaves nothing behind.
/// A blocked sender meets the full window the same way, and is answered `RECEIVED` once a slot
/// is free, as before. The refused request is admitted when it comes again after a slot frees.
#[test]
fn request_refused_at_the_full_pending_window_is_told_to_retry_later() {
    use hub_core::wire::ContactState;

    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 43);
    let receiver_manifest = receiver.proof.manifest.clone();
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 43);
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(43)).unwrap());
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&device),
        receiver.proof_bytes(),
        fixed_time,
    )
    .unwrap();
    let account = receiver.root.account_id();
    let stranger = |marker: u64| {
        let mnemonic = AccountMnemonic::generate(&mut StrangerEntropy(marker)).unwrap();
        let sender = AccountFixture::new(&mnemonic.expose_words(), ((marker - 1) % 200 + 1) as u8);
        assert_ne!(sender.root.account_id(), account);
        let body = request_body_with_delivery_id_at(
            &sender,
            &receiver,
            DeliveryId::from_bytes(u128::from(marker).to_le_bytes()),
            1_000,
        );
        (sender, body)
    };
    // 128 fill the window and 32 more spend the eviction burst.
    for marker in 1..=160_u64 {
        let (_, body) = stranger(marker);
        let receipt = ingress
            .receive_from_mailbox_test(FriendControlBody::Request(body))
            .unwrap();
        assert_eq!(receipt.receipt.unsigned.status, ReceiptStatus::RECEIVED);
    }
    let full = app.rebuild_account_view(account).unwrap();

    let (refused_sender, refused) = stranger(161);
    let answer = ingress
        .receive_from_mailbox_test(FriendControlBody::Request(refused.clone()))
        .unwrap();
    assert_eq!(answer.receipt.unsigned.status, ReceiptStatus::RETRY_LATER);
    assert_eq!(answer.receipt.unsigned.packet_id, refused.packet.packet_id);
    verify_receipt_for_manifest(&answer.receipt, &receiver_manifest).unwrap();
    assert_eq!(
        app.store()
            .inbox()
            .lookup_receipt(refused.packet.packet_id)
            .unwrap(),
        None
    );
    assert_eq!(app.rebuild_account_view(account).unwrap(), full);

    // The sender settles nothing on that answer: its request stays pending for a later retry.
    let sender = AccountFixture::new(SENDER_MNEMONIC, 19);
    let sender_dir = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_dir.path())).unwrap());
    install_local_account(&sender_app, &sender);
    let sender_proof = sender.proof_bytes();
    let sender_card = sender.card();
    let authored = sender_app
        .friend_authoring()
        .request(
            Arc::new(sender.device),
            sender_proof,
            &sender_card,
            &receiver.card(),
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            None,
            1_000,
            &mut PatternEntropy(140),
        )
        .unwrap();
    let delivery_id = authored.delivery.envelope.delivery_id;
    let answer = ingress
        .receive_from_mailbox_test(FriendControlBody::Request(authored.request))
        .unwrap();
    assert_eq!(answer.receipt.unsigned.status, ReceiptStatus::RETRY_LATER);
    assert!(matches!(
        sender_app
            .deliveries()
            .apply_test_receipt_exchange(&answer, 2_100),
        Err(hub_app::ApplyReceiptError::RetryLater)
    ));
    assert_eq!(
        sender_app
            .store()
            .outbox()
            .status(delivery_id)
            .unwrap()
            .unwrap()
            .state,
        hub_store::OutboxState::Pending
    );
    assert_eq!(app.rebuild_account_view(account).unwrap(), full);

    let (blocked, first_blocked) = stranger(5_000);
    app.friend_private_decisions()
        .block(&device, blocked.root.account_id(), 2_000)
        .unwrap();
    let full = app.rebuild_account_view(account).unwrap();
    let answer = ingress
        .receive_from_mailbox_test(FriendControlBody::Request(first_blocked))
        .unwrap();
    assert_eq!(answer.receipt.unsigned.status, ReceiptStatus::RETRY_LATER);
    assert_eq!(app.rebuild_account_view(account).unwrap(), full);

    let oldest = app
        .store()
        .relationships()
        .oldest_pending_inbound(account, None, 1)
        .unwrap()
        .entries[0]
        .peer_account;
    app.friend_private_decisions()
        .ignore(
            &device,
            oldest,
            FriendRequestId::from_bytes([41; 16]),
            2_001,
        )
        .unwrap();
    let freed = app.rebuild_account_view(account).unwrap();
    let again_blocked = request_body_with_delivery_id_at(
        &blocked,
        &receiver,
        DeliveryId::from_bytes(5_001_u128.to_le_bytes()),
        1_000,
    );
    let answer = ingress
        .receive_from_mailbox_test(FriendControlBody::Request(again_blocked))
        .unwrap();
    assert_eq!(answer.receipt.unsigned.status, ReceiptStatus::RECEIVED);
    assert_eq!(app.rebuild_account_view(account).unwrap(), freed);

    let answer = ingress
        .receive_from_mailbox_test(FriendControlBody::Request(refused))
        .unwrap();
    assert_eq!(answer.receipt.unsigned.status, ReceiptStatus::RECEIVED);
    let view = app.rebuild_account_view(account).unwrap();
    assert!(
        view.snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(
                |contact| contact.peer_account == refused_sender.root.account_id()
                    && contact.state == ContactState::PENDING
            )
    );
}

#[test]
fn concurrent_ingress_instances_fill_the_last_slot_and_retire_one_oldest_request_atomically() {
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 43);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 43);
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(43)).unwrap());
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&device),
        receiver.proof_bytes(),
        fixed_time,
    )
    .unwrap();
    for marker in 1..=127_u64 {
        let mnemonic = AccountMnemonic::generate(&mut StrangerEntropy(marker)).unwrap();
        let sender = AccountFixture::new(&mnemonic.expose_words(), marker as u8);
        ingress
            .receive_from_mailbox_test(FriendControlBody::Request(
                request_body_with_delivery_id_at(
                    &sender,
                    &receiver,
                    DeliveryId::from_bytes(u128::from(marker).to_le_bytes()),
                    1_000,
                ),
            ))
            .unwrap();
    }
    let account = receiver.root.account_id();
    assert_eq!(
        app.store()
            .relationships()
            .usage(account)
            .unwrap()
            .peer_reservation_count,
        127
    );
    let ready = Arc::new(std::sync::Barrier::new(3));
    let mut contenders = Vec::new();
    let mut workers = Vec::new();
    for marker in [128_u64, 129] {
        let mnemonic = AccountMnemonic::generate(&mut StrangerEntropy(marker)).unwrap();
        let sender = AccountFixture::new(&mnemonic.expose_words(), marker as u8);
        contenders.push(sender.root.account_id());
        let body = request_body_with_delivery_id_at(
            &sender,
            &receiver,
            DeliveryId::from_bytes(u128::from(marker).to_le_bytes()),
            1_000,
        );
        let ingress = FriendRequestIngress::with_clock(
            Arc::clone(&app),
            Arc::clone(&device),
            receiver.proof_bytes(),
            fixed_time,
        )
        .unwrap();
        let ready = Arc::clone(&ready);
        workers.push(std::thread::spawn(move || {
            ready.wait();
            // RefusedAtLimit still returns a durable receipt, rather than a protocol failure.
            ingress
                .receive_from_mailbox_test(FriendControlBody::Request(body))
                .unwrap();
        }));
    }
    ready.wait();
    for worker in workers {
        worker.join().unwrap();
    }
    let view = app.rebuild_account_view(account).unwrap();
    let pending = view
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| contact.state == hub_core::wire::ContactState::PENDING)
        .collect::<Vec<_>>();
    assert_eq!(pending.len(), 128);
    assert_eq!(
        pending
            .iter()
            .filter(|contact| contenders.contains(&contact.peer_account))
            .count(),
        2
    );
    assert_eq!(
        app.store()
            .relationships()
            .usage(account)
            .unwrap()
            .peer_reservation_count,
        128
    );
    let outcomes = app
        .store()
        .local_diagnostics()
        .recent_for_protocol(account, LocalDiagnosticProtocol::FriendRequest, 2)
        .unwrap();
    assert_eq!(
        outcomes
            .iter()
            .filter(|record| record.observation.outcome == LocalDiagnosticOutcome::Accepted)
            .count(),
        2
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|record| record.observation.outcome == LocalDiagnosticOutcome::RateLimited)
            .count(),
        0
    );
    let usage = app.store().relationships().usage(account).unwrap();
    assert_eq!(usage.retired_peer_reservation_count, 1);
    assert_eq!(usage.retained_peer_reservation_count, 129);
}

#[tokio::test]
async fn private_block_is_idempotent_and_survives_restart() {
    let (directory, app, device, receiver_account, sender_account, _request_id) =
        pending_request_fixture(44, 45).await;

    let inserted = app
        .friend_private_decisions()
        .block(&device, sender_account, 2_500)
        .unwrap();
    assert_eq!(inserted.peer_account, sender_account);
    assert_eq!(inserted.write, FriendPrivateDecisionWrite::Inserted);

    let repeated = app
        .friend_private_decisions()
        .block(&device, sender_account, 2_600)
        .unwrap();
    assert_eq!(repeated.write, FriendPrivateDecisionWrite::AlreadyApplied);
    assert_eq!(repeated.operation_id, inserted.operation_id);
    assert!(
        app.deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .is_empty()
    );

    let checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(receiver_account)
        .unwrap()
        .unwrap();
    let contact = &checkpoint.snapshot.id_body.contacts.as_slice()[0];
    assert_eq!(contact.state, hub_core::wire::ContactState::BLOCKED);
    assert_eq!(
        contact.private_policy_operation_id,
        Some(inserted.operation_id)
    );
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let checkpoint = reopened
        .store()
        .account_views()
        .load_current_checkpoint(receiver_account)
        .unwrap()
        .unwrap();
    let contact = &checkpoint.snapshot.id_body.contacts.as_slice()[0];
    assert_eq!(contact.state, hub_core::wire::ContactState::BLOCKED);
    assert_eq!(
        contact.private_policy_operation_id,
        Some(inserted.operation_id)
    );
}

#[tokio::test]
async fn accept_publishes_relationship_and_decision_outbox_atomically() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 14);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 35);
    let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let body = request_body(&sender, &receiver);
    let receiver_proof_bytes = receiver.proof_bytes();
    let receiver_account = receiver.root.account_id();
    let receiver_card = receiver.card();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    install_local_account(&app, &receiver);
    let receiver_device = Arc::new(receiver.device);
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&receiver_device),
        receiver_proof_bytes.clone(),
        fixed_time,
    )
    .unwrap();
    ingress
        .receive_test(live.peer(), FriendControlBody::Request(body))
        .unwrap();
    let pending = app
        .store()
        .account_views()
        .load_current_checkpoint(receiver_account)
        .unwrap()
        .unwrap();
    assert_eq!(
        pending.snapshot.id_body.contacts.as_slice()[0].state,
        hub_core::wire::ContactState::PENDING
    );
    let accepted = app
        .friend_authoring()
        .accept(
            receiver_device,
            receiver_proof_bytes,
            &receiver_card,
            sender.root.account_id(),
            FriendRequestId::from_bytes([41; 16]),
            2_500,
            &mut PatternEntropy(90),
        )
        .unwrap();

    assert_eq!(
        accepted.checkpoint.snapshot.id_body.contacts.as_slice()[0].state,
        hub_core::wire::ContactState::ACCEPTED
    );
    assert_eq!(accepted.delivery.envelope.kind, PacketKind::FRIEND_DECISION);
    assert_eq!(app.deliveries().pending_due(2_500, 10).unwrap().len(), 1);
    drop(ingress);
    drop(app);

    let reopened = HubApp::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .account_views()
            .load_current_checkpoint(receiver_account)
            .unwrap()
            .unwrap()
            .snapshot
            .id_body
            .contacts
            .as_slice()[0]
            .state,
        hub_core::wire::ContactState::ACCEPTED
    );
    assert_eq!(
        reopened
            .deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn authored_request_accept_then_outbound_origin_block_converges() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 15);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 36);
    let sender_live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let receiver_live = support::live_authenticated_peer(receiver.endpoint_secret.clone()).await;
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let sender_proof = sender.proof_bytes();
    let receiver_proof = receiver.proof_bytes();
    let sender_card = sender.card();
    let receiver_card = receiver.card();
    let sender_dir = tempfile::tempdir().unwrap();
    let receiver_dir = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_dir.path())).unwrap());
    let receiver_app = Arc::new(HubApp::open(Some(receiver_dir.path())).unwrap());
    install_initial_account(&sender_app, &sender, SENDER_MNEMONIC, 15);
    install_local_account(&receiver_app, &receiver);
    let sender_device = Arc::new(sender.device);
    let receiver_device = Arc::new(receiver.device);

    let authored = sender_app
        .friend_authoring()
        .request(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            &sender_card,
            &receiver_card,
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            None,
            1_000,
            &mut PatternEntropy(70),
        )
        .unwrap();
    assert_eq!(
        authored.checkpoint.snapshot.id_body.contacts.as_slice()[0].state,
        hub_core::wire::ContactState::PENDING
    );
    assert!(
        sender_app
            .store()
            .peer_governance()
            .snapshot(sender_account, receiver_account)
            .unwrap()
            .is_some()
    );
    assert!(
        sender_app
            .store()
            .hub_cards()
            .current(receiver_account)
            .unwrap()
            .is_some()
    );
    let pending = sender_app
        .store()
        .account_views()
        .load_current_checkpoint(sender_account)
        .unwrap()
        .unwrap();
    assert!(
        pending
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| {
                contact.peer_account == receiver_account
                    && contact.state == hub_core::wire::ContactState::PENDING
                    && contact.request_id == Some(authored.request_id)
            })
    );
    let receiver_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        fixed_time,
    )
    .unwrap();
    let request_receipt = receiver_ingress
        .receive_test(
            sender_live.peer(),
            FriendControlBody::Request(authored.request),
        )
        .unwrap();
    sender_app
        .deliveries()
        .apply_test_receipt_exchange(&request_receipt, 2_100)
        .unwrap();
    assert!(
        sender_app
            .deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .is_empty()
    );

    let accepted = receiver_app
        .friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_proof.clone(),
            &receiver_card,
            sender_account,
            authored.request_id,
            2_500,
            &mut PatternEntropy(80),
        )
        .unwrap();
    let sender_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&sender_app),
        Arc::clone(&sender_device),
        sender_proof,
        later_time,
    )
    .unwrap();
    let decision_receipt = sender_ingress
        .receive_test(
            receiver_live.peer(),
            FriendControlBody::Decision(accepted.decision),
        )
        .unwrap();
    receiver_app
        .deliveries()
        .apply_test_receipt_exchange(&decision_receipt, 3_100)
        .unwrap();

    for (app, account, peer) in [
        (&sender_app, sender_account, receiver_account),
        (&receiver_app, receiver_account, sender_account),
    ] {
        let checkpoint = app
            .store()
            .account_views()
            .load_current_checkpoint(account)
            .unwrap()
            .unwrap();
        let contact = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer)
            .unwrap();
        assert_eq!(contact.state, hub_core::wire::ContactState::ACCEPTED);
        assert_eq!(contact.request_id, Some(authored.request_id));
        assert!(
            app.deliveries()
                .pending_due(u64::MAX, 10)
                .unwrap()
                .is_empty()
        );
    }

    let blocked = sender_app
        .friend_private_decisions()
        .block(&sender_device, receiver_account, 3_500)
        .unwrap();
    assert_eq!(blocked.peer_account, receiver_account);
    assert_eq!(blocked.write, FriendPrivateDecisionWrite::Inserted);
    let checkpoint = sender_app
        .store()
        .account_views()
        .load_current_checkpoint(sender_account)
        .unwrap()
        .unwrap();
    assert_eq!(
        checkpoint.snapshot.id_body.contacts.as_slice()[0].state,
        hub_core::wire::ContactState::BLOCKED
    );
}

#[tokio::test]
async fn accepted_contact_manifest_adoption_denies_stale_published_source() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 17);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 38);
    let sender_live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let receiver_live = support::live_authenticated_peer(receiver.endpoint_secret.clone()).await;
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let sender_proof = sender.proof_bytes();
    let receiver_proof = receiver.proof_bytes();
    let sender_card = sender.card();
    let receiver_card = receiver.card();
    let receiver_refresh_card = receiver.refresh_card();
    let sender_dir = tempfile::tempdir().unwrap();
    let receiver_dir = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_dir.path())).unwrap());
    let receiver_app = Arc::new(HubApp::open(Some(receiver_dir.path())).unwrap());
    install_initial_account(&sender_app, &sender, SENDER_MNEMONIC, 17);
    install_local_account(&receiver_app, &receiver);
    sender_app
        .store()
        .peer_governance()
        .merge_verified_closure(
            sender_account,
            receiver_account,
            receiver.proof.governance_operations.as_slice(),
        )
        .unwrap();
    let sender_device = Arc::new(sender.device);
    let receiver_device = Arc::new(receiver.device);

    let authored = sender_app
        .friend_authoring()
        .request(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            &sender_card,
            &receiver_card,
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            None,
            1_000,
            &mut PatternEntropy(70),
        )
        .unwrap();
    let receiver_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        fixed_time,
    )
    .unwrap();
    let request_receipt = receiver_ingress
        .receive_test(
            sender_live.peer(),
            FriendControlBody::Request(authored.request),
        )
        .unwrap();
    sender_app
        .deliveries()
        .apply_test_receipt_exchange(&request_receipt, 2_100)
        .unwrap();
    let accepted = receiver_app
        .friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_proof,
            &receiver_card,
            sender_account,
            authored.request_id,
            2_500,
            &mut PatternEntropy(80),
        )
        .unwrap();
    let sender_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&sender_app),
        Arc::clone(&sender_device),
        sender_proof,
        later_time,
    )
    .unwrap();
    let decision_receipt = sender_ingress
        .receive_test(
            receiver_live.peer(),
            FriendControlBody::Decision(accepted.decision),
        )
        .unwrap();
    receiver_app
        .deliveries()
        .apply_test_receipt_exchange(&decision_receipt, 3_100)
        .unwrap();

    let checkpoint = sender_app
        .store()
        .account_views()
        .load_current_checkpoint(sender_account)
        .unwrap()
        .unwrap();
    assert_eq!(
        checkpoint.snapshot.id_body.contacts.as_slice()[0].state,
        hub_core::wire::ContactState::ACCEPTED
    );

    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(
            &receiver.proof.manifest,
            receiver.proof.governance_operations.as_slice(),
        )
        .unwrap();
    let receiver_manifest = catalog
        .validated_manifest(receiver.proof.manifest.manifest_id)
        .unwrap();
    let verified_refresh_card =
        verify_hub_card(&receiver_refresh_card, &receiver.proof.manifest).unwrap();
    let baseline = sender_app
        .store()
        .adopt_accepted_contact_manifest(
            sender_account,
            receiver_account,
            receiver.proof.governance_operations.as_slice(),
            &receiver_manifest,
            &verified_refresh_card,
            1,
        )
        .unwrap();
    assert_eq!(baseline.peer_account(), receiver_account);
    assert_eq!(baseline.manifest_id(), receiver.proof.manifest.manifest_id);
    let checkpoint = sender_app.rebuild_account_view(sender_account).unwrap();
    assert_eq!(
        checkpoint.snapshot.id_body.contacts.as_slice()[0].state,
        hub_core::wire::ContactState::ACCEPTED
    );
    let peer_before = sender_app
        .store()
        .peer_governance()
        .snapshot(sender_account, receiver_account)
        .unwrap();
    let card_before = sender_app
        .store()
        .hub_cards()
        .current(receiver_account)
        .unwrap()
        .map(|snapshot| {
            (
                snapshot.account_id(),
                snapshot.manifest_id(),
                snapshot.manifest_generation(),
                snapshot.manifest().clone(),
                snapshot.rotation_epoch(),
                snapshot.cards().to_vec(),
                snapshot.device_routes().to_vec(),
            )
        });

    append_stale_local_source(
        &sender_app,
        sender_account,
        &sender.proof,
        sender_device.as_ref(),
    );
    assert!(
        sender_app
            .store()
            .account_views()
            .load_current_checkpoint(sender_account)
            .unwrap()
            .is_none()
    );

    assert!(matches!(
        sender_app.store().adopt_accepted_contact_manifest(
            sender_account,
            receiver_account,
            receiver.proof.governance_operations.as_slice(),
            &receiver_manifest,
            &verified_refresh_card,
            1,
        ),
        Err(AcceptedContactManifestAdoptionError::AccountViewUnavailable)
    ));
    assert_eq!(
        sender_app
            .store()
            .peer_governance()
            .snapshot(sender_account, receiver_account)
            .unwrap(),
        peer_before
    );
    assert_eq!(
        sender_app
            .store()
            .hub_cards()
            .current(receiver_account)
            .unwrap()
            .map(|snapshot| {
                (
                    snapshot.account_id(),
                    snapshot.manifest_id(),
                    snapshot.manifest_generation(),
                    snapshot.manifest().clone(),
                    snapshot.rotation_epoch(),
                    snapshot.cards().to_vec(),
                    snapshot.device_routes().to_vec(),
                )
            }),
        card_before
    );
}

#[tokio::test]
async fn authored_request_accept_runs_over_two_local_iroh_nodes() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 16);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 37);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let sender_proof = sender.proof_bytes();
    let receiver_proof = receiver.proof_bytes();
    let sender_card = sender.card();
    let receiver_card = receiver.card();
    let sender_dir = tempfile::tempdir().unwrap();
    let receiver_dir = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_dir.path())).unwrap());
    let receiver_app = Arc::new(HubApp::open(Some(receiver_dir.path())).unwrap());
    install_local_account(&sender_app, &sender);
    install_local_account(&receiver_app, &receiver);
    let sender_device = Arc::new(sender.device);
    let receiver_device = Arc::new(receiver.device);
    let sender_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&sender_app),
        Arc::clone(&sender_device),
        sender_proof.clone(),
        activity_later_time,
    )
    .unwrap();
    let receiver_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        activity_receive_time,
    )
    .unwrap();
    let receiver_packet_ingress = FriendPacketIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        activity_later_time,
    )
    .unwrap();
    let sender_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[36; 32]), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let receiver_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[57; 32]), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let sender_router = HubRouterBuilder::new(sender_endpoint)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(sender_ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let receiver_router = HubRouterBuilder::new(receiver_endpoint)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(receiver_ingress),
        )
        .unwrap()
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(DropFirstPacketReceipt {
                inner: receiver_packet_ingress,
                drop_next: AtomicBool::new(true),
                post_commit: Arc::new(AtomicBool::new(false)),
                inner_error: Arc::new(Mutex::new(None)),
            }),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let authored = sender_app
        .friend_authoring()
        .request(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            &sender_card,
            &receiver_card,
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            None,
            ACTIVITY_BASE_MS + 1_000,
            &mut PatternEntropy(100),
        )
        .unwrap();
    let request_body = FriendControlBody::Request(authored.request.clone());
    let client = FriendRequestClient::new();
    let request_receipt = client
        .send(
            sender_router.endpoint(),
            receiver_router.endpoint().addr(),
            &request_body,
            &authored.authority_plan,
        )
        .await
        .unwrap();
    sender_app
        .deliveries()
        .apply_receipt_exchange(&request_receipt, ACTIVITY_BASE_MS + 2_100)
        .unwrap();
    let accepted = receiver_app
        .friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_proof,
            &receiver_card,
            sender_account,
            authored.request_id,
            ACTIVITY_BASE_MS + 2_500,
            &mut PatternEntropy(110),
        )
        .unwrap();
    let decision_receipt = client
        .send(
            receiver_router.endpoint(),
            sender_router.endpoint().addr(),
            &FriendControlBody::Decision(accepted.decision),
            &accepted.authority_plan,
        )
        .await
        .unwrap();
    receiver_app
        .deliveries()
        .apply_receipt_exchange(&decision_receipt, ACTIVITY_BASE_MS + 3_100)
        .unwrap();
    let authored_packet = sender_app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            receiver_account,
            ContentType::new("application/octet-stream".to_owned()).unwrap(),
            b"opaque generic bytes",
            ACTIVITY_BASE_MS + 3_200,
            &mut PatternEntropy(120),
        )
        .unwrap()
        .prepare_for_test(&sender_app, &sender_device);
    let packet_id = authored_packet.packet.packet.packet_id;
    let packet_ciphertext_bytes =
        u64::try_from(authored_packet.packet.packet.ciphertext.len()).unwrap();
    let runtime = DeliveryRetryRuntime::spawn(
        Arc::clone(&sender_app),
        sender_router.endpoint().clone(),
        Vec::new(),
        DeliveryRetryRuntimeConfig::new(
            Duration::from_secs(3_600),
            10,
            RetryPolicy::new(60_000, 60_000).unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    runtime
        .upsert_route(
            DeliveryRetryRoute::new(
                &sender_app,
                Arc::clone(&sender_device),
                sender_account,
                receiver_account,
                3_600,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let manual_flush = runtime.flush_now(ACTIVITY_BASE_MS + 3_200).await.unwrap();
    assert_eq!(manual_flush.attempted, 1);
    assert_eq!(manual_flush.deferred, 1);
    let deferred = sender_app
        .store()
        .outbox()
        .get(authored_packet.packet.packet.delivery_id)
        .unwrap()
        .unwrap();
    let attempted_at_ms = sender_app
        .store()
        .outbox()
        .attempt_history(authored_packet.packet.packet.delivery_id, 1)
        .unwrap()
        .pop()
        .unwrap()
        .attempted_at_ms;
    assert!(deferred.next_retry_at_ms >= attempted_at_ms + 48_000);
    assert_eq!(
        sender_app
            .deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .len(),
        1
    );
    let recovery_flush = runtime
        .flush_delivery_now(
            sender_account,
            receiver_account,
            authored_packet.packet.packet.delivery_id,
            ACTIVITY_BASE_MS + 3_201,
        )
        .await
        .unwrap();
    assert_eq!(recovery_flush.attempted, 1);
    let stored_receipt = receiver_app
        .store()
        .inbox()
        .lookup_receipt(packet_id)
        .unwrap()
        .unwrap();
    let duplicate_packet_receipt = FriendPacketClient::new()
        .send(
            sender_router.endpoint(),
            receiver_router.endpoint().addr(),
            &authored_packet.packet,
            &authored_packet.authority_plan,
        )
        .await
        .unwrap();
    assert_eq!(stored_receipt, duplicate_packet_receipt.body.receipt);

    for (app, account, peer) in [
        (&sender_app, sender_account, receiver_account),
        (&receiver_app, receiver_account, sender_account),
    ] {
        let checkpoint = app
            .store()
            .account_views()
            .load_current_checkpoint(account)
            .unwrap()
            .unwrap();
        assert!(
            checkpoint
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .any(|contact| {
                    contact.peer_account == peer
                        && contact.state == hub_core::wire::ContactState::ACCEPTED
                })
        );
        assert!(
            app.deliveries()
                .pending_due(u64::MAX, 10)
                .unwrap()
                .is_empty()
        );
    }
    for (app, account, direction) in [
        (&sender_app, sender_account, ActivityDirection::SENT),
        (&receiver_app, receiver_account, ActivityDirection::RECEIVED),
    ] {
        let generic = app
            .activity()
            .recent(account, 50)
            .unwrap()
            .into_iter()
            .find(|item| item.packet_id == packet_id)
            .unwrap();
        assert_eq!(generic.direction, direction);
        assert_eq!(generic.packet_kind, PacketKind::GENERIC);
        assert_eq!(generic.state, NetworkActivityState::Received);
    }
    let packet_diagnostics = receiver_app
        .activity()
        .recent_local_diagnostics(receiver_account, 2)
        .unwrap();
    assert_eq!(packet_diagnostics.len(), 2);
    assert!(packet_diagnostics.iter().all(|record| {
        record.occurred_at_ms == activity_later_time()
            && record.observation.protocol == LocalDiagnosticProtocol::FriendPacket
            && record.observation.outcome == LocalDiagnosticOutcome::Accepted
            && record.observation.byte_count == packet_ciphertext_bytes
            && record.friend_packet_failure.is_none()
    }));
    let outbound_diagnostics = sender_app
        .activity()
        .recent_local_diagnostics(sender_account, 50)
        .unwrap()
        .into_iter()
        .filter(|record| {
            record.observation.direction == LocalDiagnosticDirection::Outbound
                && record.observation.protocol == LocalDiagnosticProtocol::FriendPacket
        })
        .collect::<Vec<_>>();
    assert_eq!(outbound_diagnostics.len(), 2);
    assert_eq!(
        outbound_diagnostics
            .iter()
            .map(|record| record.observation.outcome)
            .collect::<Vec<_>>(),
        vec![
            LocalDiagnosticOutcome::Accepted,
            LocalDiagnosticOutcome::TransportError,
        ]
    );
    assert_eq!(
        outbound_diagnostics.last().unwrap().occurred_at_ms,
        attempted_at_ms
    );
    assert!(
        outbound_diagnostics.first().unwrap().occurred_at_ms
            >= outbound_diagnostics.last().unwrap().occurred_at_ms
    );
    assert!(outbound_diagnostics.iter().all(|record| {
        record.observation.direction == LocalDiagnosticDirection::Outbound
            && record.observation.protocol == LocalDiagnosticProtocol::FriendPacket
            && record.observation.byte_count == packet_ciphertext_bytes
            && record.friend_packet_failure.is_none()
    }));

    let restart_packet = sender_app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            receiver_account,
            ContentType::new("application/octet-stream".to_owned()).unwrap(),
            b"restart recovery bytes",
            ACTIVITY_BASE_MS + 3_300,
            &mut PatternEntropy(121),
        )
        .unwrap()
        .prepare_for_test(&sender_app, &sender_device);
    let restart_packet_id = restart_packet.packet.packet.packet_id;
    sender_app
        .store()
        .outbox()
        .record_attempt(
            restart_packet.packet.packet.delivery_id,
            ACTIVITY_BASE_MS + 3_300,
            ACTIVITY_BASE_MS + 3_300,
        )
        .unwrap();
    runtime.shutdown().await.unwrap();

    let mut restarted_runtime = DeliveryRetryRuntime::spawn(
        Arc::clone(&sender_app),
        sender_router.endpoint().clone(),
        vec![
            DeliveryRetryRoute::new(
                &sender_app,
                Arc::clone(&sender_device),
                sender_account,
                receiver_account,
                ACTIVITY_BASE_MS + 3_301,
            )
            .unwrap(),
        ],
        DeliveryRetryRuntimeConfig::new(
            Duration::from_secs(3_600),
            10,
            RetryPolicy::new(60_000, 60_000).unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    let restart_scan = restarted_runtime.wait_startup().await.unwrap();
    assert_eq!(restart_scan.attempted, 1);
    assert_eq!(restart_scan.delivered, 1);
    assert!(
        receiver_app
            .store()
            .inbox()
            .lookup_receipt(restart_packet_id)
            .unwrap()
            .is_some()
    );
    assert!(
        sender_app
            .deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .is_empty()
    );
    restarted_runtime.shutdown().await.unwrap();
    sender_router.shutdown().await.unwrap();
    receiver_router.shutdown().await.unwrap();
}
#[path = "friend_request_ingress/audio_control_tests.rs"]
mod audio_control_tests;
#[path = "friend_request_ingress/friend_packet_authority_tests.rs"]
mod friend_packet_authority_tests;
#[path = "friend_request_ingress/proofless_runtime_tests.rs"]
mod proofless_runtime_tests;
#[path = "friend_request_ingress/stream_control_tests.rs"]
mod stream_control_tests;
mod support;

/// Backlog item 7h: the clock of the work tests, past the grace a raised
/// level waits after it was published at 0.
fn work_time() -> u64 {
    hub_app::FRIEND_REQUEST_WORK_RAISE_GRACE_MS + 2_000
}

/// The work of the tests: low, as the recipient verifies one evaluation at
/// the standard parameters.
const TEST_WORK_BITS: u8 = 3;

/// `sender`'s request to `receiver` as `delivery_marker`, carrying `work`.
fn request_body_with_work(
    sender: &AccountFixture,
    receiver: &AccountFixture,
    delivery_marker: u8,
    work: Option<RequestWork>,
) -> FriendRequestBody {
    let mut payload = request_payload_with_preview_at(sender, receiver, "Sender", "Sender", 1_000);
    payload.ext.work = work;
    request_body_of_payload(
        sender,
        receiver,
        DeliveryId::from_bytes([delivery_marker; 16]),
        1_000,
        &payload,
    )
}

/// Work of `bits` bound to `sender` and `recipient`.
fn solved_work(sender: AccountId, recipient: AccountId, bits: u8) -> RequestWork {
    solve_work(
        WorkParams::STANDARD,
        &friend_request_work_challenge(sender, recipient),
        bits,
        &mut PatternEntropy(9),
        &AtomicBool::new(false),
    )
    .unwrap()
    .unwrap()
}

/// A receiver whose friend codes published `TEST_WORK_BITS` of work at 0,
/// its ingress on [`work_time`].
fn receiver_asking_work() -> (
    tempfile::TempDir,
    Arc<HubApp>,
    FriendRequestIngress,
    AccountFixture,
) {
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 43);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 43);
    app.note_friend_request_work_published(TEST_WORK_BITS, 0);
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(43)).unwrap());
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        device,
        receiver.proof_bytes(),
        work_time,
    )
    .unwrap();
    (directory, app, ingress, receiver)
}

fn pending_from(app: &HubApp, receiver: &AccountFixture, sender: AccountId) -> bool {
    app.rebuild_account_view(receiver.root.account_id())
        .unwrap()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .any(|contact| {
            contact.peer_account == sender && contact.state == hub_core::wire::ContactState::PENDING
        })
}

/// Backlog item 7h, the required tests: while the receiver's friend codes ask
/// work of strangers, a request with none or too little is dropped -- answered
/// like any refusal, nothing kept -- and so is work bound to another
/// recipient; enough work bound to this recipient gets in.
#[test]
fn a_stranger_request_without_enough_work_for_this_recipient_is_dropped() {
    let (_directory, app, ingress, receiver) = receiver_asking_work();
    let sender = AccountFixture::new(SENDER_MNEMONIC, 42);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let before = app.rebuild_account_view(receiver_account).unwrap();

    ingress
        .receive_from_mailbox_test(FriendControlBody::Request(request_body_with_work(
            &sender, &receiver, 61, None,
        )))
        .unwrap();
    assert_eq!(app.rebuild_account_view(receiver_account).unwrap(), before);

    let challenge = friend_request_work_challenge(sender_account, receiver_account);
    let mut evaluator = WorkEvaluator::new(WorkParams::STANDARD).unwrap();
    let too_little = (0_u8..)
        .map(|byte| RequestWork { nonce: [byte; 16] })
        .find(|work| evaluator.work_bits(&challenge, work).unwrap() < u32::from(TEST_WORK_BITS))
        .unwrap();
    ingress
        .receive_from_mailbox_test(FriendControlBody::Request(request_body_with_work(
            &sender,
            &receiver,
            62,
            Some(too_little),
        )))
        .unwrap();
    assert_eq!(app.rebuild_account_view(receiver_account).unwrap(), before);

    let other_recipient = AccountId::from_bytes([0x5a; 32]);
    let elsewhere = solved_work(sender_account, other_recipient, TEST_WORK_BITS);
    assert!(
        evaluator.work_bits(&challenge, &elsewhere).unwrap() < u32::from(TEST_WORK_BITS),
        "the fixed work happens not to fit this recipient too"
    );
    ingress
        .receive_from_mailbox_test(FriendControlBody::Request(request_body_with_work(
            &sender,
            &receiver,
            63,
            Some(elsewhere),
        )))
        .unwrap();
    assert_eq!(app.rebuild_account_view(receiver_account).unwrap(), before);

    let work = solved_work(sender_account, receiver_account, TEST_WORK_BITS);
    ingress
        .receive_from_mailbox_test(FriendControlBody::Request(request_body_with_work(
            &sender,
            &receiver,
            64,
            Some(work),
        )))
        .unwrap();
    assert!(pending_from(&app, &receiver, sender_account));
}

/// Backlog item 7h: a request is held to the level the friend codes
/// published, and a raised one only after its grace, so a sender that read
/// the earlier level still gets in.
#[test]
fn a_raised_level_applies_only_after_its_grace() {
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 43);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 43);
    app.note_friend_request_work_published(TEST_WORK_BITS, fixed_time());
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(43)).unwrap());
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        device,
        receiver.proof_bytes(),
        fixed_time,
    )
    .unwrap();
    let sender = AccountFixture::new(SENDER_MNEMONIC, 42);
    ingress
        .receive_from_mailbox_test(FriendControlBody::Request(request_body_with_work(
            &sender, &receiver, 65, None,
        )))
        .unwrap();
    assert!(pending_from(&app, &receiver, sender.root.account_id()));
}

/// Backlog item 7h: with only "members of Spaces we share" on, a request
/// from an account that shares no Space is dropped like any refusal; with
/// "people who have my code" on again it gets in.
#[test]
fn the_request_setting_drops_strangers_when_only_spaces_may_send() {
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 43);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 43);
    app.set_friend_request_sources(FriendRequestSources {
        with_code: false,
        from_spaces: true,
    })
    .unwrap();
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(43)).unwrap());
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        device,
        receiver.proof_bytes(),
        fixed_time,
    )
    .unwrap();
    let sender = AccountFixture::new(SENDER_MNEMONIC, 42);
    let account = receiver.root.account_id();
    let before = app.rebuild_account_view(account).unwrap();
    ingress
        .receive_from_mailbox_test(FriendControlBody::Request(request_body_with_work(
            &sender, &receiver, 66, None,
        )))
        .unwrap();
    assert_eq!(app.rebuild_account_view(account).unwrap(), before);

    app.set_friend_request_sources(FriendRequestSources::default())
        .unwrap();
    drop(ingress);
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(43)).unwrap());
    FriendRequestIngress::with_clock(Arc::clone(&app), device, receiver.proof_bytes(), fixed_time)
        .unwrap()
        .receive_from_mailbox_test(FriendControlBody::Request(request_body_with_work(
            &sender, &receiver, 67, None,
        )))
        .unwrap();
    assert!(pending_from(&app, &receiver, sender.root.account_id()));
}

/// R-FRIEND-1: with only "people who have my code" on, a stranger's request
/// through the code still gets in; a co-member's would not, since a request
/// from a Space we share is judged by the Spaces switch alone.
#[test]
fn code_only_admits_a_stranger_through_the_code() {
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 43);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 43);
    app.set_friend_request_sources(FriendRequestSources {
        with_code: true,
        from_spaces: false,
    })
    .unwrap();
    let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(43)).unwrap());
    let sender = AccountFixture::new(SENDER_MNEMONIC, 42);
    FriendRequestIngress::with_clock(Arc::clone(&app), device, receiver.proof_bytes(), fixed_time)
        .unwrap()
        .receive_from_mailbox_test(FriendControlBody::Request(request_body_with_work(
            &sender, &receiver, 68, None,
        )))
        .unwrap();
    assert!(pending_from(&app, &receiver, sender.root.account_id()));
}
