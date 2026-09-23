use std::{
    io::Cursor,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_app::{
    ContentDownloadError, ContentPinReconciliationError, ContentPreparationRequest,
    ContentStoragePolicy, DeliveryRetryRoute, DeliveryRetryRuntime, DeliveryRetryRuntimeConfig,
    FriendIngressError, FriendPacketAuthoringError, FriendPacketIngress, FriendPacketIngressError,
    FriendPrivateDecisionWrite, FriendRequestIngress, HubApp, LocalDiagnosticDirection,
    LocalDiagnosticFriendPacketFailure, LocalDiagnosticOutcome, LocalDiagnosticProtocol,
    LocalDiagnosticRuntime, ManifestRefreshIngress, ManifestRefreshRoute, NetworkActivityState,
    RetryPolicy, RoomCreate, RoomJoinApprovalError, RoomJoinApprovalWrite, RoomJoinRequestAction,
    RoomJoinRequestQueryCursor, RoomJoinRequestQueryState, StateInvalidationScope,
    prepare_content_download, prepare_outgoing_content, reconcile_content_pins,
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{decode_canonical_body, encode_canonical_body},
    content::{
        CONTENT_OFFER_CONTENT_TYPE, CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE, ContentFileName,
        ContentOffer, ContentVerifiedReceipt,
    },
    frame::FrameHeader,
    friend::{
        FRIEND_REQUEST_CONTENT_TYPE, FriendDisplayName, FriendPacketBody, FriendPayloadError,
        FriendRequestBody, FriendRequestPayload, ReceiptBody,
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
    relationship::{
        RelationshipCausalParents, RelationshipContactRequested, RelationshipEventIdBody,
        RelationshipEventUnsigned, RelationshipLaneEvents, RelationshipLaneProof,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    room::{RoomLimitProfile, RoomVisibility},
    room_join::{
        ROOM_JOIN_GRANTED_CONTENT_TYPE, ROOM_JOIN_REQUEST_CONTENT_TYPE, RoomJoinGranted,
        RoomJoinRequest,
    },
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityEvidenceSource, ArtifactAuthorityPagePlan,
        ArtifactAuthorityPageSequence, ArtifactSubject, CurrentCarriageProofUnsigned,
        FinalizedArtifactAuthorityEvidence, prepare_packet_authority,
    },
    wire::{
        ActivityDirection, ContentType, DeviceOperationKind, DocumentKind, FriendSubmissionSecret,
        PacketKind, PayloadClass, RelationshipEventKind, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, ContentOfferParameters, DeviceKeyBundle, EntropyError, EntropySource,
    IrohEndpointSecret, LocalMessageDirection, PacketMetadata, RootSigningKey, VaultPassword,
    VaultRecord, decrypt_content_container_to_staging, decrypt_packet, encrypt_content_container,
    encrypt_packet, encrypt_packet_with_nonce, open_content_offer, open_local_message,
    open_outbox_payload, seal_content_offer, seal_content_source, seal_outbox_payload,
    verify_hub_card, verify_receipt_for_manifest,
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, FilesystemBlobStore,
    FriendControlBody, FriendPacketClient, FriendPacketHandler, FriendPacketService,
    FriendPacketServiceError, FriendReceipt, FriendRequestClient, FriendRequestHandler, HubDialer,
    HubProtocol, HubRouterBuilder, HubTransportDiagnosticEvents, ManifestRefreshHandler,
    PreparedFriendReceipt, ProtocolLimits, read_frame, write_wire_body,
};
use hub_store::{
    AcceptedContactManifestAdoptionError, ContentPinOwnerId, ContentPinReason, ContentPinReference,
    ContentTransferDirection, ContentTransferState, InitialIdentity, MESSAGE_ARCHIVE_CONTENT_TYPE,
    OutboxMailboxCopyState, SenderSelector, SourceSelector,
};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use iroh::SecretKey;
use tokio::io::AsyncReadExt;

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
                MailboxInboxId::from_bytes([marker.wrapping_add(1); 32]),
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
    let payload = request_payload_with_preview(sender, receiver, "Sender", "Sender");
    let plaintext = encode_canonical_body(&payload).unwrap();
    let packet = encrypt_packet(
        &sender.device,
        &sender.proof.manifest,
        &receiver.proof.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([42; 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: 1_000,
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
    let request_id = FriendRequestId::from_bytes([41; 16]);
    let event_body = RelationshipContactRequested {
        version: WireVersion::new(),
        request_id,
        peer_account: receiver.root.account_id(),
        display_name: FriendDisplayName::new(signed_display_name.to_owned()).unwrap(),
        avatar_included: false,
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
        created_at_ms: 1_000,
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
        small_avatar: None,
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

fn room_join_body(
    sender: &AccountFixture,
    receiver_manifest: &hub_core::manifest::DeviceManifest,
    request: &RoomJoinRequest,
    marker: u8,
) -> FriendPacketBody {
    let plaintext = encode_canonical_body(request).unwrap();
    let packet = encrypt_packet(
        &sender.device,
        &sender.proof.manifest,
        receiver_manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([marker; 16]),
            delivery_revision: 0,
            packet_seq: u64::from(marker),
            created_at_ms: 1_200,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(ROOM_JOIN_REQUEST_CONTENT_TYPE.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &plaintext,
        &mut PatternEntropy(marker.wrapping_add(1)),
    )
    .unwrap();
    FriendPacketBody {
        version: WireVersion::new(),
        authority: sender.authority(&packet),
        packet,
    }
}

fn room_join_grant_body(
    sender: &AccountFixture,
    receiver_manifest: &hub_core::manifest::DeviceManifest,
    grant: &RoomJoinGranted,
) -> FriendPacketBody {
    let plaintext = encode_canonical_body(grant).unwrap();
    let packet = encrypt_packet(
        &sender.device,
        &sender.proof.manifest,
        receiver_manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([64; 16]),
            delivery_revision: 0,
            packet_seq: 3,
            created_at_ms: 1_300,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(ROOM_JOIN_GRANTED_CONTENT_TYPE.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &plaintext,
        &mut PatternEntropy(65),
    )
    .unwrap();
    FriendPacketBody {
        version: WireVersion::new(),
        authority: sender.authority(&packet),
        packet,
    }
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
    fn receive_test(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
    ) -> Result<TestFriendReceipt, FriendPacketIngressError>;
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
    let mut account_changes = app.subscribe_account_state_changes();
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
    assert_eq!(
        account_changes.recv().await.unwrap().account_id(),
        receiver_account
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
    let mut account_changes = app.subscribe_account_state_changes();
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
    assert_eq!(
        account_changes.try_recv().unwrap().account_id(),
        receiver.root.account_id()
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

#[tokio::test]
async fn friend_packet_ingress_rejects_unsupported_signed_content_before_effects() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 14);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 34);
    let receiver_device_id = receiver.device.device_id();
    let receiver_device_generation = receiver.device.generation();
    let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let body = generic_body_with_metadata(
        &sender,
        &receiver,
        "application/x-hub-unknown",
        1,
        PayloadClass::INLINE,
    );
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

    assert!(matches!(
        error,
        FriendPacketIngressError::UnsupportedFriendPacketContent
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
        Some(LocalDiagnosticFriendPacketFailure::Payload)
    );
    assert!(
        app.store()
            .activity_publications()
            .page(
                hub_store::ActivityPublicationSelector {
                    account_id: receiver_account,
                    device_id: receiver_device_id,
                    device_generation: receiver_device_generation,
                },
                None,
                1,
            )
            .unwrap()
            .records
            .is_empty()
    );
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
        let receiver_device_id = receiver.device.device_id();
        let receiver_device_generation = receiver.device.generation();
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
        assert!(
            app.store()
                .activity_publications()
                .page(
                    hub_store::ActivityPublicationSelector {
                        account_id: receiver_account,
                        device_id: receiver_device_id,
                        device_generation: receiver_device_generation,
                    },
                    None,
                    1,
                )
                .unwrap()
                .records
                .is_empty()
        );
    }
}

#[tokio::test]
async fn content_offer_ingress_commits_with_receipt_and_survives_restart() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 23);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 43);
    let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let sender_account = sender.root.account_id();
    let receiver_manifest = receiver.proof.manifest.clone();
    let receiver_proof = receiver.proof_bytes();
    let receiver_card = receiver.card();
    let request = request_body(&sender, &receiver);
    let (body, offer) = content_offer_body(&sender, &receiver);
    let content_id = offer.descriptor.binding.content_id;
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
    let first = ingress.receive_test(live.peer(), body.clone()).unwrap();
    let duplicate = ingress.receive_test(live.peer(), body).unwrap();
    assert_eq!(first, duplicate);
    assert!(
        app.store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap()
            .is_some()
    );
    let transfer = app
        .store()
        .content_transfers()
        .get(content_id)
        .unwrap()
        .unwrap();
    assert_eq!(transfer.offer, offer);
    assert_eq!(transfer.peer_account, sender_account);
    assert_eq!(transfer.direction, ContentTransferDirection::Incoming);
    assert_eq!(transfer.state, ContentTransferState::Offered);
    let plan = prepare_content_download(
        &app,
        &receiver_device,
        &receiver_manifest,
        content_id,
        4_000,
    )
    .unwrap();
    assert_eq!(plan.peer_account(), sender_account);
    assert_eq!(
        plan.ciphertext_hash(),
        offer.descriptor.binding.ciphertext_blob_hash
    );
    assert_eq!(plan.providers().len(), 1);
    assert_eq!(plan.metadata().file_name.as_str(), "offer.bin");

    let mut foreign_ciphertext = Cursor::new(Vec::new());
    let foreign_content = encrypt_content_container(
        &mut Cursor::new(b"foreign provider"),
        16,
        &mut foreign_ciphertext,
        &mut PatternEntropy(94),
    )
    .unwrap();
    let foreign_offer = seal_content_offer(
        &foreign_content,
        ContentOfferParameters {
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([95; 32]),
            revision: 1,
            expires_at_ms: Some(10_000),
            provider_hints: BoundedVec::new(vec![endpoint_only_route(
                receiver_device.as_ref(),
                receiver.root.account_id(),
                1,
            )])
            .unwrap(),
            file_name: ContentFileName::new("foreign.bin".to_owned()).unwrap(),
            media_type: None,
        },
        &receiver_manifest,
        &mut PatternEntropy(96),
    )
    .unwrap();
    app.store()
        .content_transfers()
        .install_incoming_offer(foreign_offer, sender_account, 4_001)
        .unwrap();
    assert!(matches!(
        prepare_content_download(
            &app,
            &receiver_device,
            &receiver_manifest,
            foreign_content.content_id(),
            4_002,
        ),
        Err(ContentDownloadError::ProviderAccountMismatch)
    ));
    drop(ingress);
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert!(
        reopened
            .store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        reopened
            .store()
            .content_transfers()
            .get(content_id)
            .unwrap()
            .unwrap()
            .offer,
        offer
    );
}

#[tokio::test]
#[ignore = "direct-message attachments are post-MVP: outgoing offers carry no provider hints yet"]
async fn outgoing_file_preparation_encrypts_imports_and_persists_pin() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 24);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 44);
    let live = support::live_authenticated_peer(receiver.endpoint_secret.clone()).await;
    let request = request_body(&receiver, &sender);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let sender_manifest = sender.proof.manifest.clone();
    let sender_proof = sender.proof_bytes();
    let sender_card = sender.card();
    let receiver_manifest = receiver.proof.manifest.clone();
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(&directory.path().join("app"))).unwrap());
    install_initial_account(&app, &sender, SENDER_MNEMONIC, 24);
    let sender_device = Arc::new(sender.device);
    FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&sender_device),
        sender_proof.clone(),
        fixed_time,
    )
    .unwrap()
    .receive_test(live.peer(), FriendControlBody::Request(request))
    .unwrap();
    app.friend_authoring()
        .accept(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            &sender_card,
            receiver_account,
            FriendRequestId::from_bytes([41; 16]),
            2_500,
            &mut PatternEntropy(97),
        )
        .unwrap();

    let plaintext = b"sender preparation keeps plaintext out of control packets";
    let source_path = directory.path().join("source.bin");
    std::fs::write(&source_path, plaintext).unwrap();
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let prepared = prepare_outgoing_content(
        &app,
        &blobs,
        Arc::clone(&sender_device),
        &sender_manifest,
        &receiver_manifest,
        ContentPreparationRequest {
            source_path: &source_path,
            temporary_directory: directory.path(),
            file_name: ContentFileName::new("prepared.bin".to_owned()).unwrap(),
            media_type: None,
            expires_at_ms: Some(10_000),
            storage_policy: ContentStoragePolicy::default(),
        },
        3_000,
    )
    .await
    .unwrap();

    assert_eq!(prepared.plaintext_bytes, plaintext.len() as u64);
    assert_eq!(prepared.offer.recipient_account, receiver_account);
    let record = app
        .store()
        .content_transfers()
        .get(prepared.offer.descriptor.binding.content_id)
        .unwrap()
        .unwrap();
    assert_eq!(record.direction, ContentTransferDirection::Outgoing);
    let pin = app
        .store()
        .content_pins()
        .get(prepared.offer.descriptor.binding.content_id)
        .unwrap()
        .unwrap();
    assert_eq!(pin.references, vec![record.pin_reference()]);
    assert!(record.source().is_some());
    assert_eq!(record.peer_account, receiver_account);
    assert_eq!(sender_account, sender_manifest.id_body.account_id);

    let opened = open_content_offer(&receiver.device, &receiver_manifest, &prepared.offer).unwrap();
    let orphan_id = hub_core::ids::ContentId::from_bytes([98; 32]);
    blobs
        .import_pinned_ciphertext(&source_path, orphan_id)
        .await
        .unwrap();
    let reconciliation = reconcile_content_pins(&app, &blobs, 3_000).await.unwrap();
    assert_eq!(reconciliation.scanned_pins, 2);
    assert_eq!(reconciliation.retained_pins, 1);
    assert_eq!(reconciliation.removed_orphans, 1);
    assert_eq!(blobs.list_content_pins().await.unwrap().len(), 1);
    let (_, mut reader) = blobs
        .open_verified_ciphertext(prepared.offer.descriptor.binding.ciphertext_blob_hash)
        .await
        .unwrap();
    let mut ciphertext = Vec::new();
    reader.read_to_end(&mut ciphertext).await.unwrap();
    let mut decrypted = Vec::new();
    decrypt_content_container_to_staging(
        &mut Cursor::new(ciphertext),
        &mut decrypted,
        opened.content_key(),
    )
    .unwrap();
    assert_eq!(decrypted, plaintext);

    let binding = &prepared.offer.descriptor.binding;
    let verified_payload = encode_canonical_body(&ContentVerifiedReceipt {
        version: WireVersion::new(),
        content_id: binding.content_id,
        ciphertext_blob_hash: binding.ciphertext_blob_hash,
        ciphertext_bytes: binding.ciphertext_bytes,
        verified_at_ms: 3_000,
    })
    .unwrap();
    let verified_packet = encrypt_packet(
        &receiver.device,
        &receiver_manifest,
        &sender_manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([99; 16]),
            delivery_revision: 0,
            packet_seq: 2,
            created_at_ms: 3_000,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE.to_owned())
                .unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &verified_payload,
        &mut PatternEntropy(99),
    )
    .unwrap();
    let verified_body = FriendPacketBody {
        version: WireVersion::new(),
        authority: receiver.authority(&verified_packet),
        packet: verified_packet,
    };
    let ingress = FriendPacketIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&sender_device),
        sender_proof,
        || 3_100,
    )
    .unwrap();
    let first = ingress
        .receive_test(live.peer(), verified_body.clone())
        .unwrap();
    let after_first = app
        .store()
        .content_transfers()
        .get(binding.content_id)
        .unwrap()
        .unwrap();
    let second = ingress.receive_test(live.peer(), verified_body).unwrap();
    let after_duplicate = app
        .store()
        .content_transfers()
        .get(binding.content_id)
        .unwrap()
        .unwrap();
    assert_eq!(first.receipt, second.receipt);
    assert_eq!(after_first.peer_verified_at_ms, Some(3_000));
    assert_eq!(after_duplicate.revision, after_first.revision);

    let replay_payload = encode_canonical_body(&ContentVerifiedReceipt {
        version: WireVersion::new(),
        content_id: binding.content_id,
        ciphertext_blob_hash: binding.ciphertext_blob_hash,
        ciphertext_bytes: binding.ciphertext_bytes,
        verified_at_ms: 2_900,
    })
    .unwrap();
    let replay_packet = encrypt_packet(
        &receiver.device,
        &receiver_manifest,
        &sender_manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([100; 16]),
            delivery_revision: 0,
            packet_seq: 3,
            created_at_ms: 3_200,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE.to_owned())
                .unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &replay_payload,
        &mut PatternEntropy(100),
    )
    .unwrap();
    ingress
        .receive_test(
            live.peer(),
            FriendPacketBody {
                version: WireVersion::new(),
                authority: receiver.authority(&replay_packet),
                packet: replay_packet,
            },
        )
        .unwrap();
    let after_semantic_replay = app
        .store()
        .content_transfers()
        .get(binding.content_id)
        .unwrap()
        .unwrap();
    assert_eq!(after_semantic_replay.revision, after_first.revision);
    assert_eq!(after_semantic_replay.peer_verified_at_ms, Some(3_000));

    let retained_reference = ContentPinReference {
        owner_id: ContentPinOwnerId::from_bytes([0x77; 16]),
        reason: ContentPinReason::User,
        created_at_ms: 3_299,
        expires_at_ms: None,
        retain_until_ms: 3_299,
    };
    app.store()
        .content_pins()
        .add_reference(
            binding.content_id,
            binding.ciphertext_blob_hash,
            binding.ciphertext_bytes,
            retained_reference.clone(),
            3_299,
        )
        .unwrap();
    let (cancelled, _, removed_transfer_pin) = app
        .store()
        .content_transfers()
        .cancel(binding.content_id, after_semantic_replay.revision, 3_300)
        .unwrap();
    assert!(removed_transfer_pin);
    assert_eq!(
        app.store()
            .content_pins()
            .get(binding.content_id)
            .unwrap()
            .unwrap()
            .references,
        vec![retained_reference]
    );
    let cancelled_replay_payload = encode_canonical_body(&ContentVerifiedReceipt {
        version: WireVersion::new(),
        content_id: binding.content_id,
        ciphertext_blob_hash: binding.ciphertext_blob_hash,
        ciphertext_bytes: binding.ciphertext_bytes,
        verified_at_ms: 3_400,
    })
    .unwrap();
    let cancelled_replay_packet = encrypt_packet(
        &receiver.device,
        &receiver_manifest,
        &sender_manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([101; 16]),
            delivery_revision: 0,
            packet_seq: 4,
            created_at_ms: 3_400,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE.to_owned())
                .unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &cancelled_replay_payload,
        &mut PatternEntropy(101),
    )
    .unwrap();
    ingress
        .receive_test(
            live.peer(),
            FriendPacketBody {
                version: WireVersion::new(),
                authority: receiver.authority(&cancelled_replay_packet),
                packet: cancelled_replay_packet,
            },
        )
        .unwrap();
    let after_cancelled_replay = app
        .store()
        .content_transfers()
        .get(binding.content_id)
        .unwrap()
        .unwrap();
    assert_eq!(after_cancelled_replay.revision, cancelled.revision);
    assert_eq!(
        after_cancelled_replay.state,
        ContentTransferState::Cancelled
    );
    assert_eq!(after_cancelled_replay.peer_verified_at_ms, Some(3_000));

    assert!(
        blobs
            .unpin(prepared.offer.descriptor.binding.content_id)
            .await
            .unwrap()
    );
    blobs
        .import_pinned_ciphertext(&source_path, prepared.offer.descriptor.binding.content_id)
        .await
        .unwrap();
    assert!(matches!(
        reconcile_content_pins(&app, &blobs, 3_500).await,
        Err(ContentPinReconciliationError::PinHashMismatch(id))
            if id == prepared.offer.descriptor.binding.content_id
    ));
    assert!(
        blobs
            .unpin(prepared.offer.descriptor.binding.content_id)
            .await
            .unwrap()
    );
    assert!(matches!(
        reconcile_content_pins(&app, &blobs, 3_501).await,
        Err(ContentPinReconciliationError::MissingPin(id))
            if id == prepared.offer.descriptor.binding.content_id
    ));
    blobs.shutdown().await.unwrap();
}

#[tokio::test]
async fn room_join_packet_persists_with_receipt_and_survives_restart() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 17);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 38);
    let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let receiver_account = receiver.root.account_id();
    let sender_account = sender.root.account_id();
    let receiver_proof = receiver.proof_bytes();
    let receiver_card = receiver.card();
    let friend_request = request_body(&sender, &receiver);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 38);
    let receiver_device = Arc::new(receiver.device);
    let request_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        fixed_time,
    )
    .unwrap();
    request_ingress
        .receive_test(live.peer(), FriendControlBody::Request(friend_request))
        .unwrap();
    app.friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_proof.clone(),
            &receiver_card,
            sender_account,
            FriendRequestId::from_bytes([41; 16]),
            2_500,
            &mut PatternEntropy(91),
        )
        .unwrap();

    let room = app
        .rooms()
        .create_room(
            &receiver_device,
            RoomCreate {
                idempotency_key: [71; 32],
                name: "Join test".to_owned(),
                visibility: RoomVisibility::UNLISTED,
                join_policy: hub_core::room::RoomJoinPolicy::APPROVAL_REQUIRED,
                limits: RoomLimitProfile {
                    max_channels: 8,
                    max_categories: 8,
                    segment_max_operations: 128,
                    segment_max_bytes: RoomLimitProfile::MIN_SEGMENT_BYTES,
                },
            },
            2_600,
        )
        .await
        .unwrap();
    let invite = app
        .rooms()
        .create_invite(
            &receiver_device,
            room.room_id,
            sender_account,
            room.room_revision,
            2_700,
        )
        .await
        .unwrap();
    app.rebuild_account_view(receiver_account).unwrap();
    let request = RoomJoinRequest {
        version: WireVersion::new(),
        room_id: room.room_id,
        invite_operation_id: invite.operation_id.unwrap(),
        requester_account_id: sender_account,
        request_nonce: [73; 32],
    };
    let body = room_join_body(&sender, &receiver.proof.manifest, &request, 63);
    let packet_id = body.packet.packet_id;
    let packet_ingress = FriendPacketIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&receiver_device),
        receiver_proof,
        later_time,
    )
    .unwrap();
    let first_receipt = packet_ingress
        .receive_test(live.peer(), body.clone())
        .unwrap();
    let replayed_receipt = packet_ingress.receive_test(live.peer(), body).unwrap();
    assert_eq!(first_receipt, replayed_receipt);
    let replacement = RoomJoinRequest {
        request_nonce: [74; 32],
        ..request.clone()
    };
    packet_ingress
        .receive_test(
            live.peer(),
            room_join_body(&sender, &receiver.proof.manifest, &replacement, 74),
        )
        .unwrap();
    assert!(
        app.store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap()
            .is_some()
    );
    let stored = app
        .store()
        .room_join_requests()
        .get(
            receiver_account,
            request.room_id,
            sender_account,
            request.request_nonce,
        )
        .unwrap()
        .unwrap();
    assert_eq!(stored.request, request);
    let pending = app
        .rooms()
        .pending_join_requests_page(receiver_account, room.room_id, None, 10)
        .unwrap();
    assert_eq!(pending.records.len(), 2);
    assert_eq!(pending.records[0].room_id, room.room_id);
    assert_eq!(pending.records[0].requester_account_id, sender_account);
    assert_eq!(
        pending.records[0].invite_operation_id,
        request.invite_operation_id
    );
    assert_eq!(pending.records[0].request_nonce, request.request_nonce);
    assert_eq!(pending.records[0].state, RoomJoinRequestQueryState::Pending);
    assert_eq!(
        pending.records[0].allowed_actions,
        vec![RoomJoinRequestAction::Approve]
    );
    assert!(matches!(
        app.rooms()
            .pending_join_requests(sender_account, room.room_id, 10),
        Err(RoomJoinApprovalError::AccountMismatch)
    ));
    assert!(matches!(
        app.rooms().pending_join_requests_page(
            receiver_account,
            room.room_id,
            Some(RoomJoinRequestQueryCursor::new(
                AccountId::from_bytes([99; 32]),
                room.room_id,
                pending.room_revision,
                [1; 32],
                sender_account,
                request.request_nonce,
            )),
            10,
        ),
        Err(RoomJoinApprovalError::CursorScopeMismatch)
    ));
    assert!(matches!(
        app.rooms().pending_join_requests_page(
            receiver_account,
            room.room_id,
            Some(RoomJoinRequestQueryCursor::new(
                receiver_account,
                room.room_id,
                pending.room_revision + 1,
                [1; 32],
                sender_account,
                request.request_nonce,
            )),
            10,
        ),
        Err(RoomJoinApprovalError::StaleCursor)
    ));
    assert!(matches!(
        app.rooms().approve_join_request(
            &receiver_device,
            room.room_id,
            sender_account,
            request.request_nonce,
            pending.room_revision + 1,
            3_000,
        )
        .await,
        Err(RoomJoinApprovalError::StaleRevision {
            expected,
            actual,
        }) if expected == pending.room_revision + 1 && actual == pending.room_revision
    ));
    let approved = app
        .rooms()
        .approve_join_request(
            &receiver_device,
            room.room_id,
            sender_account,
            request.request_nonce,
            pending.room_revision,
            3_100,
        )
        .await
        .unwrap();
    assert_eq!(approved.write, RoomJoinApprovalWrite::Inserted);
    assert_eq!(approved.request_nonce, request.request_nonce);
    assert_eq!(approved.grant.bootstrap_membership.room_id, room.room_id);
    assert_eq!(
        approved.grant.bootstrap_membership.member_account_id,
        sender_account
    );
    assert_eq!(
        approved.grant.bootstrap_membership.membership_witness,
        hub_core::room_join::RoomMembershipWitness::admin_grant(approved.grant_operation_id)
    );
    assert_eq!(
        approved.grant.bootstrap_membership.provider_account_id,
        receiver_account
    );
    assert_ne!(approved.grant.bootstrap_membership.bootstrap_nonce, [0; 32]);
    assert_eq!(
        app.store()
            .room_join_grants()
            .outgoing_intent(receiver_account, room.room_id, approved.grant_operation_id)
            .unwrap()
            .unwrap()
            .grant,
        approved.grant
    );
    let remaining = app
        .rooms()
        .pending_join_requests(receiver_account, room.room_id, 10)
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].request_nonce, replacement.request_nonce);
    assert!(remaining[0].allowed_actions.is_empty());
    assert!(
        app.current_room_authority(room.room_id)
            .unwrap()
            .core()
            .governance()
            .state()
            .is_member(sender_account)
    );
    let repeated = app
        .rooms()
        .approve_join_request(
            &receiver_device,
            room.room_id,
            sender_account,
            request.request_nonce,
            pending.room_revision,
            3_200,
        )
        .await
        .unwrap();
    assert_eq!(repeated.write, RoomJoinApprovalWrite::AlreadyApproved);
    assert_eq!(repeated.request_nonce, request.request_nonce);
    assert_ne!(repeated.request_nonce, replacement.request_nonce);
    assert_eq!(repeated.grant_operation_id, approved.grant_operation_id);
    assert_eq!(repeated.grant, approved.grant);
    drop(packet_ingress);
    drop(request_ingress);
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .room_join_requests()
            .get(
                receiver_account,
                request.room_id,
                sender_account,
                request.request_nonce,
            )
            .unwrap()
            .unwrap()
            .status,
        hub_store::RoomJoinRequestStatus::Approved {
            grant_operation_id: approved.grant_operation_id,
            room_revision: approved.room_revision,
            approved_at_ms: 3_100,
        }
    );
    assert_eq!(
        reopened
            .store()
            .room_join_grants()
            .outgoing_intent(receiver_account, room.room_id, approved.grant_operation_id)
            .unwrap()
            .unwrap()
            .grant,
        approved.grant
    );
}

#[tokio::test]
async fn room_join_grant_uses_typed_ingress_without_installing_membership() {
    let provider = AccountFixture::new(SENDER_MNEMONIC, 20);
    let member = AccountFixture::new(RECEIVER_MNEMONIC, 41);
    let live = support::live_authenticated_peer(provider.endpoint_secret.clone()).await;
    let provider_account = provider.root.account_id();
    let member_account = member.root.account_id();
    let member_proof = member.proof_bytes();
    let member_card = member.card();
    let member_manifest = member.proof.manifest.clone();
    let friend_request = request_body(&provider, &member);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &member, RECEIVER_MNEMONIC, 41);
    let member_device = Arc::new(member.device);
    let request_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&member_device),
        member_proof.clone(),
        fixed_time,
    )
    .unwrap();
    request_ingress
        .receive_test(live.peer(), FriendControlBody::Request(friend_request))
        .unwrap();
    app.friend_authoring()
        .accept(
            Arc::clone(&member_device),
            member_proof.clone(),
            &member_card,
            provider_account,
            FriendRequestId::from_bytes([41; 16]),
            2_500,
            &mut PatternEntropy(92),
        )
        .unwrap();

    let grant = RoomJoinGranted {
        version: WireVersion::new(),
        bootstrap_membership: hub_core::room_join::RoomBootstrapMembership {
            version: WireVersion::new(),
            room_id: hub_core::ids::RoomId::from_bytes([82; 32]),
            member_account_id: member_account,
            membership_witness: hub_core::room_join::RoomMembershipWitness::admin_grant(
                hub_core::ids::RoomOperationId::from_bytes([83; 32]),
            ),
            provider_account_id: provider_account,
            bootstrap_nonce: [84; 32],
        },
        origin: hub_core::room_join::RoomAdminGrantOrigin::targeted_invite(
            hub_core::ids::RoomOperationId::from_bytes([85; 32]),
        ),
    };
    let body = room_join_grant_body(&provider, &member_manifest, &grant);
    let packet_id = body.packet.packet_id;
    let packet_ingress = FriendPacketIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&member_device),
        member_proof,
        later_time,
    )
    .unwrap();
    let mut invalidations = app.subscribe_state_invalidations();
    let first_receipt = packet_ingress
        .receive_test(live.peer(), body.clone())
        .unwrap();
    let replayed_receipt = packet_ingress.receive_test(live.peer(), body).unwrap();
    assert_eq!(first_receipt, replayed_receipt);
    let invalidation = invalidations.try_recv().unwrap();
    assert_eq!(invalidation.account_id, member_account);
    assert_eq!(
        invalidation.scopes.as_slice(),
        [
            StateInvalidationScope::Space {
                room_id: grant.bootstrap_membership.room_id,
            },
            StateInvalidationScope::SpaceLifecycle {
                room_id: grant.bootstrap_membership.room_id,
            },
        ]
    );
    assert!(matches!(
        invalidations.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert!(
        app.store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap()
            .is_some()
    );
    let stored = app
        .store()
        .room_join_grants()
        .get(
            member_account,
            hub_store::RoomJoinGrantDirection::Incoming,
            grant.bootstrap_membership.room_id,
            grant.bootstrap_membership.membership_witness.operation_id,
        )
        .unwrap()
        .unwrap();
    assert_eq!(stored.grant, grant);
    assert_eq!(stored.packet_id, packet_id);
    assert_eq!(stored.recorded_at_ms, 1_300);
    assert!(
        app.store()
            .room_core()
            .get(grant.bootstrap_membership.room_id)
            .unwrap()
            .is_none()
    );
    assert!(
        app.current_room_authority(grant.bootstrap_membership.room_id)
            .is_err()
    );

    drop(packet_ingress);
    drop(request_ingress);
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .room_join_grants()
            .get(
                member_account,
                hub_store::RoomJoinGrantDirection::Incoming,
                grant.bootstrap_membership.room_id,
                grant.bootstrap_membership.membership_witness.operation_id,
            )
            .unwrap()
            .unwrap()
            .grant,
        grant
    );
    assert!(
        reopened
            .store()
            .room_core()
            .get(grant.bootstrap_membership.room_id)
            .unwrap()
            .is_none()
    );
    assert!(
        reopened
            .current_room_authority(grant.bootstrap_membership.room_id)
            .is_err()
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
        [StateInvalidationScope::Conversation {
            peer_account_id: sender_account,
        }]
    );
    assert!(
        sender_app
            .activity()
            .current(sender_account)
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
        [StateInvalidationScope::Conversation {
            peer_account_id: sender_account,
        }]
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
            sender_proof.clone(),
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

    let content_plaintext = b"content survives manifest refresh";
    let mut content_ciphertext = Cursor::new(Vec::new());
    let encrypted_content = encrypt_content_container(
        &mut Cursor::new(content_plaintext),
        content_plaintext.len() as u64,
        &mut content_ciphertext,
        &mut PatternEntropy(181),
    )
    .unwrap();
    let sender_route = endpoint_only_route(sender_device.as_ref(), sender_account, 1);
    let content_offer = seal_content_offer(
        &encrypted_content,
        ContentOfferParameters {
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([182; 32]),
            revision: 1,
            expires_at_ms: Some(10_000),
            provider_hints: BoundedVec::new(vec![sender_route.clone()]).unwrap(),
            file_name: ContentFileName::new("refresh.bin".to_owned()).unwrap(),
            media_type: None,
        },
        &receiver.proof.manifest,
        &mut PatternEntropy(183),
    )
    .unwrap();
    let sealed_content_source = seal_content_source(
        &sender_device,
        sender_account,
        encrypted_content.content_id(),
        encrypted_content.content_key(),
        &mut PatternEntropy(184),
    )
    .unwrap();
    sender_app
        .store()
        .content_transfers()
        .install_outgoing_offer(
            content_offer.clone(),
            &sealed_content_source.encode().unwrap(),
            3_300,
        )
        .unwrap();
    let content_payload = encode_canonical_body(&content_offer).unwrap();
    let content_delivery = sender_app
        .store()
        .outbox()
        .enqueue_new_with_payload_source_at_governance_frontier(
            SenderSelector {
                account_id: sender_account,
                device_id: sender_device.device_id(),
                device_generation: sender_device.generation(),
            },
            receiver_account,
            sender_manifest.id_body.governance_heads.as_slice(),
            &mut PatternEntropy(185),
            |allocation, entropy| {
                let envelope = encrypt_packet_with_nonce(
                    &sender_device,
                    &sender_manifest,
                    &receiver.proof.manifest,
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: 3_300,
                        expires_at_ms: None,
                        kind: PacketKind::GENERIC,
                        content_type: ContentType::new(CONTENT_OFFER_CONTENT_TYPE.to_owned())
                            .unwrap(),
                        schema_version: 1,
                        payload_class: PayloadClass::CONTENT_REF,
                    },
                    allocation.nonce,
                    &content_payload,
                    entropy,
                )?;
                let source = seal_outbox_payload(
                    &sender_device,
                    sender_account,
                    allocation.delivery_id,
                    &content_payload,
                    entropy,
                )?
                .encode()?;
                Ok((envelope, source))
            },
        )
        .unwrap();
    let content_delivery_id = content_delivery.envelope.delivery_id;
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
    let mut retry_runtime = DeliveryRetryRuntime::spawn_generic_only(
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

    let refreshed_content = reopened
        .friend_packet_authoring()
        .refresh_stale_recipient_manifest(
            Arc::clone(&sender_device),
            sender_proof,
            content_delivery_id,
            &mut PatternEntropy(192),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(refreshed_content.envelope.delivery_revision, 1);
    assert_eq!(
        refreshed_content.envelope.recipient_manifest_id,
        receiver_new_proof.manifest.manifest_id
    );
    let refreshed_payload = decrypt_packet(
        &receiver_device,
        &receiver_new_proof.manifest,
        &sender_manifest,
        &refreshed_content.envelope,
    )
    .unwrap();
    let refreshed_offer = decode_canonical_body::<ContentOffer>(&refreshed_payload).unwrap();
    assert_eq!(refreshed_offer.descriptor.binding.revision, 2);
    assert_eq!(
        refreshed_offer.descriptor.provider_hints.as_slice(),
        &[sender_route]
    );
    assert_ne!(
        refreshed_offer.descriptor.encrypted_metadata.nonce,
        content_offer.descriptor.encrypted_metadata.nonce
    );
    assert_eq!(refreshed_offer.content_key_slots.len(), 1);
    assert_eq!(
        refreshed_offer.content_key_slots.as_slice()[0].target_device,
        receiver_device.device_id()
    );
    let durable_transfer = reopened
        .store()
        .content_transfers()
        .get(encrypted_content.content_id())
        .unwrap()
        .unwrap();
    assert_eq!(durable_transfer.offer, refreshed_offer);
    assert!(durable_transfer.source().is_some());
    let durable_payload_source = reopened
        .store()
        .outbox()
        .payload_source(content_delivery_id)
        .unwrap()
        .unwrap();
    let durable_payload_source =
        hub_crypto::SealedOutboxPayload::decode(&durable_payload_source).unwrap();
    let durable_payload = open_outbox_payload(
        &sender_device,
        sender_account,
        content_delivery_id,
        &durable_payload_source,
    )
    .unwrap();
    assert_eq!(
        decode_canonical_body::<ContentOffer>(&durable_payload).unwrap(),
        refreshed_offer
    );
    retry_runtime.shutdown().await.unwrap();
    client.close().await;
    router.shutdown().await.unwrap();
    drop(reopened);

    let final_reopen = HubApp::open(Some(sender_directory.path())).unwrap();
    assert_eq!(
        final_reopen
            .store()
            .content_transfers()
            .get(encrypted_content.content_id())
            .unwrap()
            .unwrap()
            .offer,
        refreshed_offer
    );
    assert!(
        final_reopen
            .store()
            .outbox()
            .payload_source(content_delivery_id)
            .unwrap()
            .is_some()
    );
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
    let contact = &checkpoint.snapshot.id_body.contacts.as_slice()[0];
    assert_eq!(contact.state, hub_core::wire::ContactState::IGNORED);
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
    assert_eq!(contact.state, hub_core::wire::ContactState::IGNORED);
    assert_eq!(
        contact.private_policy_operation_id,
        Some(inserted.operation_id)
    );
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
    let runtime = DeliveryRetryRuntime::spawn_generic_only(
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
            .current(account)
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

    let mut restarted_runtime = DeliveryRetryRuntime::spawn_generic_only(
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
