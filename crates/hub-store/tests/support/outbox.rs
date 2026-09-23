#![allow(dead_code)]

use std::path::Path;

use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
        AccountGovernanceHeads, AccountPeerGovernanceFrontiers, AccountViewCheckpoint,
        AccountViewIdBody, AccountViewSnapshot, ContactViews, TrustedRelationshipLaneHeads,
        derive_account_view_id,
    },
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    device_sync::SyncHeads,
    document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::GovernanceRefs,
    ids::{
        AccountId, DeviceId, EncryptionKeyId, FriendRequestId, MailboxInboxId, ManifestId,
        RelationshipEventId,
    },
    manifest::{ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id},
    packet::{PacketAad, PacketEnvelope, PacketIdBody, RecipientKeySlot, derive_packet_id},
    peer_governance::{
        PeerGovernanceEvidenceSetHashBody, PeerGovernanceFrontier,
        derive_peer_governance_evidence_set_hash,
    },
    relationship_store::RelationshipQuarantineFrontier,
    view::{
        ActivityViews, ContactView, RelationshipEventProvenance, RelationshipFreezeGovernanceIds,
        RelationshipGovernanceHeads, RoomMembershipViews, TrustedSourceHeads,
    },
    wire::{
        ContactState, ContentType, Ed25519Signature, HpkeEncapsulation, KeyWrapSuite, PacketKind,
        PayloadClass, WireVersion, WrappedKeyCiphertext,
    },
};
use hub_crypto::{CryptoError, EntropyError, EntropySource};
use hub_store::{OutboxAllocation, SenderSelector, Store};
use redb::TableDefinition;

const ACCOUNT_VIEW_CHECKPOINTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_view_checkpoints");
const ACCOUNT_VIEW_VALIDATED_EVIDENCE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_view_validated_evidence");

#[derive(Clone)]
pub(crate) struct TwoFillEntropy {
    delivery: u8,
    nonce: u8,
    calls: usize,
}

impl TwoFillEntropy {
    pub(crate) fn new(delivery: u8, nonce: u8) -> Self {
        Self {
            delivery,
            nonce,
            calls: 0,
        }
    }
}

impl EntropySource for TwoFillEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        let byte = if self.calls == 0 {
            self.delivery
        } else {
            self.nonce
        };
        destination.fill(byte);
        self.calls += 1;
        Ok(())
    }
}

#[allow(dead_code)]
pub(crate) struct ConstantEntropy(pub(crate) u8);

impl EntropySource for ConstantEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        Ok(())
    }
}

pub(crate) fn sender() -> SenderSelector {
    SenderSelector {
        account_id: AccountId::from_bytes([1; 32]),
        device_id: DeviceId::from_bytes([2; 32]),
        device_generation: 1,
    }
}

pub(crate) fn recipient() -> AccountId {
    AccountId::from_bytes([3; 32])
}

pub(crate) fn build_envelope(
    allocation: OutboxAllocation,
    _entropy: &mut impl EntropySource,
) -> Result<PacketEnvelope, CryptoError> {
    let packet_aad = PacketAad {
        version: WireVersion::new(),
        delivery_id: allocation.delivery_id,
        delivery_revision: allocation.delivery_revision,
        from_account: sender().account_id,
        from_device: sender().device_id,
        from_device_generation: sender().device_generation,
        to_account: recipient(),
        packet_seq: allocation.packet_seq,
        nonce: allocation.nonce,
        created_at_ms: 1_000 + allocation.packet_seq,
        expires_at_ms: None,
        sender_manifest_id: ManifestId::from_bytes([4; 32]),
        recipient_manifest_id: ManifestId::from_bytes([5; 32]),
        kind: PacketKind::GENERIC,
        content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        schema_version: 1,
        payload_class: PayloadClass::INLINE,
        key_wrap_suite: KeyWrapSuite::new(),
    };
    let slots = BoundedVec::new(vec![RecipientKeySlot {
        target_device: DeviceId::from_bytes([6; 32]),
        target_device_generation: 1,
        encryption_key_id: EncryptionKeyId::from_bytes([7; 32]),
        hpke_enc: HpkeEncapsulation::from_bytes([8; 32]),
        wrapped_key_ciphertext: WrappedKeyCiphertext::from_bytes([9; 48]),
    }])
    .unwrap();
    let ciphertext = BoundedBytes::new(vec![10; 16]).unwrap();
    let packet_id = derive_packet_id(&PacketIdBody {
        version: WireVersion::new(),
        packet_aad: packet_aad.clone(),
        recipient_key_slots: slots.clone(),
        ciphertext: ciphertext.clone(),
    })
    .unwrap();
    Ok(PacketEnvelope {
        version: packet_aad.version,
        delivery_id: packet_aad.delivery_id,
        delivery_revision: packet_aad.delivery_revision,
        from_account: packet_aad.from_account,
        from_device: packet_aad.from_device,
        from_device_generation: packet_aad.from_device_generation,
        to_account: packet_aad.to_account,
        packet_seq: packet_aad.packet_seq,
        nonce: packet_aad.nonce,
        created_at_ms: packet_aad.created_at_ms,
        expires_at_ms: packet_aad.expires_at_ms,
        sender_manifest_id: packet_aad.sender_manifest_id,
        recipient_manifest_id: packet_aad.recipient_manifest_id,
        kind: packet_aad.kind,
        content_type: packet_aad.content_type,
        schema_version: packet_aad.schema_version,
        payload_class: packet_aad.payload_class,
        key_wrap_suite: packet_aad.key_wrap_suite,
        recipient_key_slots: slots,
        ciphertext,
        packet_id,
        device_signature: Ed25519Signature::from_bytes([11; 64]),
    })
}

pub(crate) fn build_friend_request_envelope(
    allocation: OutboxAllocation,
    entropy: &mut impl EntropySource,
) -> Result<PacketEnvelope, CryptoError> {
    let mut envelope = build_envelope(allocation, entropy)?;
    envelope.kind = PacketKind::FRIEND_REQUEST;
    envelope.packet_id = derive_packet_id(&envelope.packet_id_body()).unwrap();
    Ok(envelope)
}

pub(crate) fn open_store_with_accepted_contact(
    path: &Path,
    local_account: AccountId,
    peer_account: AccountId,
) -> Store {
    // The startup audit requires every checkpoint to carry the validated-evidence row that binds
    // it to the evidence it was built from; this store holds no evidence for the account yet.
    let evidence_token = Store::open(Some(path))
        .unwrap()
        .account_views()
        .load_checkpoint_candidate(local_account)
        .unwrap()
        .evidence_token();
    let checkpoint = accepted_checkpoint(local_account, peer_account);
    let encoded = encode_canonical_body(&checkpoint).unwrap();
    let mut validated_evidence = [0_u8; 64];
    validated_evidence[..32].copy_from_slice(&evidence_token);
    validated_evidence[32..].copy_from_slice(&blake3::derive_key(
        "hub.account-view-validated-checkpoint.v1",
        &encoded,
    ));
    let database = redb::Database::create(path.join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(ACCOUNT_VIEW_CHECKPOINTS)
        .unwrap()
        .insert(local_account.as_bytes().as_slice(), encoded.as_slice())
        .unwrap();
    write
        .open_table(ACCOUNT_VIEW_VALIDATED_EVIDENCE)
        .unwrap()
        .insert(
            local_account.as_bytes().as_slice(),
            validated_evidence.as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
    drop(database);
    Store::open(Some(path)).unwrap()
}

fn accepted_checkpoint(local_account: AccountId, peer_account: AccountId) -> AccountViewCheckpoint {
    let manifest_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: local_account,
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(Vec::new()).unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([31; 32]),
    };
    let manifest = DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&manifest_body).unwrap(),
        id_body: manifest_body,
    };
    let relationship = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local_account,
        peer_account,
        generation: 1,
    };
    let descriptor = SyncDocumentDescriptor::relationship(relationship);
    let document_id = descriptor.derive_document_id().unwrap();
    let governance_hash_body =
        PeerGovernanceEvidenceSetHashBody::new(local_account, peer_account, Vec::new()).unwrap();
    let provenance = |event_account, marker| RelationshipEventProvenance {
        version: WireVersion::new(),
        event_id: RelationshipEventId::from_bytes([marker; 32]),
        event_account,
        author_manifest_id: ManifestId::from_bytes([marker.wrapping_add(1); 32]),
        governance_heads: RelationshipGovernanceHeads::new(Vec::new()).unwrap(),
        freeze_governance_ids: RelationshipFreezeGovernanceIds::new(Vec::new()).unwrap(),
    };
    let id_body = AccountViewIdBody {
        version: WireVersion::new(),
        account_id: local_account,
        manifest,
        source_heads: TrustedSourceHeads::new(Vec::new()).unwrap(),
        relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
        profile: None,
        contacts: ContactViews::new(vec![ContactView {
            version: WireVersion::new(),
            peer_account,
            state: ContactState::ACCEPTED,
            request_id: Some(FriendRequestId::from_bytes([41; 16])),
            requested: Some(provenance(peer_account, 42)),
            accepted: Some(provenance(local_account, 43)),
            private_policy_operation_id: None,
        }])
        .unwrap(),
        created_rooms: BoundedVec::new(Vec::new()).unwrap(),
        room_memberships: RoomMembershipViews::new(Vec::new()).unwrap(),
        activity_retention: None,
        activity: ActivityViews::new(Vec::new()).unwrap(),
    };
    let checkpoint = AccountViewCheckpoint {
        version: WireVersion::new(),
        account_id: local_account,
        frontier: AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id: local_account,
            governance_heads: AccountGovernanceHeads::new(Vec::new()).unwrap(),
            source_heads: TrustedSourceHeads::new(Vec::new()).unwrap(),
            quarantine: RelationshipQuarantineFrontier::empty(local_account).unwrap(),
            documents: AccountDocumentFrontiers::new(vec![AccountDocumentFrontier {
                document_id,
                descriptor,
                revision: 1,
                heads: SyncHeads::new(Vec::new()).unwrap(),
            }])
            .unwrap(),
            peer_governance: AccountPeerGovernanceFrontiers::new(vec![PeerGovernanceFrontier {
                version: WireVersion::new(),
                local_account,
                peer_account,
                revision: 0,
                evidence_set_hash: derive_peer_governance_evidence_set_hash(&governance_hash_body)
                    .unwrap(),
                record_count: 0,
                canonical_bytes: 0,
                refresh_required: false,
            }])
            .unwrap(),
        },
        snapshot: AccountViewSnapshot {
            version: WireVersion::new(),
            view_id: derive_account_view_id(&id_body).unwrap(),
            id_body,
        },
    };
    checkpoint.validate_integrity().unwrap();
    checkpoint
}
