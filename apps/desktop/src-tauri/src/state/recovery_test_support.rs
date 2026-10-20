use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    document::RelationshipDocumentIdBody,
    friend::{FRIEND_REQUEST_CONTENT_TYPE, FriendDisplayName, FriendRequestPayload},
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::HubCardUnsigned,
    ids::{AccountId, DeliveryId, FriendRequestId, IrohEndpointId, MailboxInboxId},
    manifest::{
        DeviceManifest, DeviceRouteDirectAddresses, DeviceRouteHintMode, DeviceRouteUnsigned,
        DirectAddresses, RelayUrls,
    },
    receipt::ReceiptUnsigned,
    relationship::{
        RelationshipCausalParents, RelationshipContactRequested, RelationshipEventIdBody,
        RelationshipEventUnsigned, RelationshipLaneEvents, RelationshipLaneProof,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_publication::{
        RelationshipDocumentRecord, RelationshipDocumentRecords, RelationshipGovernanceEvidence,
        RelationshipStaging, RelationshipStagingHashBody, derive_relationship_staging_hash,
    },
    wire::{
        ContentType, FriendSubmissionSecret, PacketKind, PayloadClass, ReceiptStatus,
        RelationshipEventKind, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, RootSigningKey,
    decrypt_verified_packet, encrypt_packet, verify_receipt_for_manifest,
};
use hub_viewbase::{
    ManifestCatalog, RelationshipLaneInput, RelationshipLaneQuarantine, RelationshipLaneSelector,
    reduce_relationship_lane, validate_complete_governance,
};

use super::DesktopState;

const SENDER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

pub struct MissingGovernanceCase {
    pub local_account: AccountId,
    pub sender_account: AccountId,
    pub sender_governance: Vec<GovernanceEnvelope>,
}

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct SenderAccount {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    authorization: GovernanceEnvelope,
    manifest: DeviceManifest,
    route: hub_core::manifest::DeviceRouteEnvelope,
}

impl SenderAccount {
    fn new(marker: u8) -> Self {
        let root = AccountMnemonic::import(SENDER_MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let endpoint_id = IrohEndpointId::from_bytes([marker.wrapping_add(1); 32]);
        let route = device
            .sign_device_route(DeviceRouteUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                route_generation: 1,
                issued_at_ms: 1_000,
                expires_at_ms: 601_000,
                hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
                direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let authorization = root
            .authorize_device(
                &device,
                endpoint_id,
                MailboxInboxId::from_bytes([marker.wrapping_add(2); 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
                .unwrap();
        let manifest = governance.authority_snapshot().unwrap().manifest().clone();
        Self {
            root,
            device,
            authorization,
            manifest,
            route,
        }
    }

    fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    fn governance(&self) -> Vec<GovernanceEnvelope> {
        vec![self.authorization.clone()]
    }

    fn card(&self, marker: u8) -> hub_core::hub_card::HubCard {
        let entry = self
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == self.device.device_id())
            .unwrap();
        self.device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.account_id(),
                rotation_epoch: 1,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                iroh_endpoint_id: entry.iroh_endpoint_id,
                route: Some(self.route.clone()),
                manifest_id: self.manifest.manifest_id,
                manifest_generation: self.manifest.id_body.generation,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([marker; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: self.manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([marker; 16]),
            })
            .unwrap()
    }
}

pub async fn stage_missing_peer_governance(
    state: &DesktopState,
    marker: u8,
) -> MissingGovernanceCase {
    let identity = state.app.store().local_identity().unwrap().unwrap();
    let local_authority = state
        .app
        .current_manifest_authority(identity.account_id())
        .unwrap();
    let local_manifest = local_authority.manifest().clone();
    let local_device = state.app.unlock_local_device_platform_user().await.unwrap();
    let sender = SenderAccount::new(marker.wrapping_add(20));
    let requested = RelationshipContactRequested {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([marker; 16]),
        peer_account: identity.account_id(),
        display_name: FriendDisplayName::new("Sender".to_owned()).unwrap(),
        avatar_included: false,
    };
    let id_body = RelationshipEventIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: sender.account_id(),
        peer_account: identity.account_id(),
        author_device_id: sender.device.device_id(),
        author_device_generation: sender.device.generation(),
        author_manifest_id: sender.manifest.manifest_id,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(Vec::new()).unwrap(),
        created_at_ms: 1_000 + u64::from(marker),
        event_kind: RelationshipEventKind::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&requested).unwrap()).unwrap(),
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
        events: RelationshipLaneEvents::new(vec![event.clone()]).unwrap(),
    });
    let sender_governance = sender.governance();
    let complete_governance =
        validate_complete_governance(sender.account_id(), &sender_governance).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .seed_from_complete_governance(&sender.manifest, &sender_governance, &complete_governance)
        .unwrap();
    let lane = reduce_relationship_lane(RelationshipLaneInput {
        selector: RelationshipLaneSelector {
            event_account: sender.account_id(),
            peer_account: identity.account_id(),
            device_id: sender.device.device_id(),
            device_generation: sender.device.generation(),
        },
        governance: &complete_governance,
        events: std::slice::from_ref(&event),
        freeze_openings: &[],
        manifests: &catalog,
        quarantine: RelationshipLaneQuarantine::default(),
    })
    .unwrap();
    let payload = FriendRequestPayload {
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([marker; 16]),
        proof: proof.clone(),
        return_hub_card: sender.card(marker),
        display_name: FriendDisplayName::new("Sender".to_owned()).unwrap(),
        small_avatar: None,
        ext: Default::default(),
    };
    let envelope = encrypt_packet(
        &sender.device,
        &sender.manifest,
        &local_manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([marker; 16]),
            delivery_revision: 0,
            packet_seq: u64::from(marker),
            created_at_ms: 1_000 + u64::from(marker),
            expires_at_ms: None,
            kind: PacketKind::FRIEND_REQUEST,
            content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &encode_canonical_body(&payload).unwrap(),
        &mut PatternEntropy(marker.wrapping_add(80)),
    )
    .unwrap();
    let verified = decrypt_verified_packet(
        local_device.signing_device(),
        &local_manifest,
        &sender.manifest,
        &envelope,
        10_000,
    )
    .unwrap();
    let descriptor = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: identity.account_id(),
        peer_account: sender.account_id(),
        generation: 1,
    };
    let records = RelationshipDocumentRecords::new(vec![
        RelationshipDocumentRecord::relationship_event(&event).unwrap(),
    ])
    .unwrap();
    let body = RelationshipStagingHashBody {
        version: WireVersion::new(),
        local_account: identity.account_id(),
        packet_id: envelope.packet_id,
        delivery_id: envelope.delivery_id,
        delivery_revision: envelope.delivery_revision,
        target_event_id: event.unsigned.event_id,
        relationship_descriptor: descriptor,
        proof,
        governance: RelationshipGovernanceEvidence::new(sender_governance.clone()).unwrap(),
        records,
    };
    let staging_hash = derive_relationship_staging_hash(&body).unwrap();
    let staging = RelationshipStaging {
        version: body.version,
        local_account: body.local_account,
        packet_id: body.packet_id,
        delivery_id: body.delivery_id,
        delivery_revision: body.delivery_revision,
        target_event_id: body.target_event_id,
        relationship_descriptor: body.relationship_descriptor,
        proof: body.proof,
        governance: body.governance,
        records: body.records,
        staging_hash,
    };
    state
        .app
        .store()
        .relationships()
        .receive_staged_relationship(&verified, &staging, &lane, |context| {
            let receipt = local_device
                .signing_device()
                .sign_receipt(ReceiptUnsigned {
                    version: WireVersion::new(),
                    delivery_id: context.envelope.delivery_id,
                    delivery_revision: context.envelope.delivery_revision,
                    packet_id: context.envelope.packet_id,
                    sender_account: context.envelope.from_account,
                    receiver_account: context.envelope.to_account,
                    receiving_device: local_device.signing_device().device_id(),
                    receiving_device_generation: local_device.signing_device().generation(),
                    recipient_manifest_id: context.envelope.recipient_manifest_id,
                    receipt_seq: context.receipt_seq,
                    status: ReceiptStatus::RECEIVED,
                    received_at_ms: 2_000 + context.receipt_seq,
                    ext: Default::default(),
                })
                .unwrap();
            Ok(verify_receipt_for_manifest(&receipt, &local_manifest).unwrap())
        })
        .unwrap();
    assert!(
        state
            .app
            .store()
            .relationships()
            .load_staged_publication(identity.account_id(), envelope.packet_id)
            .unwrap()
            .is_some()
    );
    local_device.lock();
    MissingGovernanceCase {
        local_account: identity.account_id(),
        sender_account: sender.account_id(),
        sender_governance,
    }
}
