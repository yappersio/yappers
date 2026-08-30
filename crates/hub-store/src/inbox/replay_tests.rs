use std::sync::{
    Arc, Barrier,
    atomic::{AtomicUsize, Ordering},
};

use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use super::{
    codec::{DELIVERY_BINDING_BYTES, INBOX_HEADER_BYTES, RECEIPT_HEADER_BYTES, encode_allocator},
    compaction_index::{compaction_index_key, encode_compaction_index_value},
    persistence::{delivery_key, packet_key},
    processing_index::{
        ProcessingIndexValue, decode_processing_index_key, encode_processing_index_value,
        is_processing_cursor_key, processing_index_key,
    },
    replay_usage::load_usage_in_read as load_replay_usage_in_read,
    repository::{
        InboxReceiveDisposition, MAX_INBOX_BYTES, MAX_INBOX_PACKETS, TestPreverifiedInboxItem,
    },
    usage::{
        InboxCapacityClass, InboxUsage, OPAQUE_INBOX_BYTES, OPAQUE_INBOX_PACKETS,
        RESERVED_TYPED_BYTES, RESERVED_TYPED_ROWS, admission_limits, apply_usage_delta,
        enforce_usage_limits, load_usage_in_write, store_usage_in_write,
    },
};
use crate::{
    InboxReceiveContext, InboxReceiveKind, InboxStoreError, RoomJoinGrantStoreError, Store,
    StoreError, schema,
};
use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
        AccountGovernanceHeads, AccountPeerGovernanceFrontiers, AccountViewCheckpoint,
        AccountViewIdBody, AccountViewSnapshot, ContactViews, TrustedRelationshipLaneHeads,
        derive_account_view_id,
    },
    bounded::BoundedVec,
    codec::encode_canonical_body,
    device_sync::SyncHeads,
    document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::GovernanceRefs,
    ids::{
        AccountId, DeliveryId, FriendRequestId, IrohEndpointId, MailboxInboxId, ManifestId,
        PacketId, RelationshipEventId, RoomId, RoomOperationId,
    },
    limits::{PACKET_BODY_BYTES, RECEIPT_BODY_BYTES},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
    },
    packet::{PacketCiphertext, PacketEnvelope},
    receipt::{Receipt, ReceiptUnsigned},
    relationship_store::RelationshipQuarantineFrontier,
    room::{RoomName, RoomVisibility},
    room_join::{
        ROOM_INVITE_CONTENT_TYPE, ROOM_JOIN_GRANTED_CONTENT_TYPE, RoomInvite, RoomJoinGranted,
    },
    view::{
        ContactView, RelationshipEventProvenance, RelationshipFreezeGovernanceIds,
        RelationshipGovernanceHeads,
    },
    wire::{
        ContactState, ContentType, Ed25519Signature, PacketKind, PacketNonce, PayloadClass,
        ReceiptStatus, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, VerifiedPacket,
    VerifiedReceipt, decrypt_verified_packet, encrypt_packet, verify_receipt_for_manifest,
};
use hub_viewbase::validate_complete_governance;
use redb::TableDefinition;

const INBOX_RECEIPTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("inbox_receipts");
const REPLAY_BINDINGS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("replay_bindings");
const REPLAY_USAGE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("replay_usage");

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct ScaleEntropy {
    sequence: u64,
    block: u64,
}

impl ScaleEntropy {
    fn for_sequence(sequence: u64) -> Self {
        Self { sequence, block: 0 }
    }
}

impl EntropySource for ScaleEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        for chunk in destination.chunks_mut(32) {
            let mut material = [0_u8; 16];
            material[..8].copy_from_slice(&self.sequence.to_be_bytes());
            material[8..].copy_from_slice(&self.block.to_be_bytes());
            chunk.copy_from_slice(
                &blake3::derive_key("hub.test.replay-scale.entropy.v1", &material)[..chunk.len()],
            );
            self.block = self.block.wrapping_add(1);
        }
        Ok(())
    }
}

struct Fixture {
    sender_account: AccountId,
    sender: DeviceKeyBundle,
    receiver: DeviceKeyBundle,
    sender_governance: Vec<hub_core::governance::RootGovernanceEnvelope>,
    sender_manifest: DeviceManifest,
    receiver_manifest: DeviceManifest,
}

impl Fixture {
    fn new() -> Self {
        let sender_root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let sender_account = sender_root.account_id();
        let sender = DeviceKeyBundle::generate(1, &mut PatternEntropy(1)).unwrap();
        let receiver = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
        let sender_governance = vec![
            sender_root
                .authorize_device(
                    &sender,
                    IrohEndpointId::from_bytes(*sender.device_id().as_bytes()),
                    MailboxInboxId::from_bytes([1; 32]),
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap(),
        ];
        let sender_manifest = validate_complete_governance(sender_account, &sender_governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let receiver_manifest = manifest(AccountId::from_bytes([2; 32]), 1, &[&receiver]);
        Self {
            sender_account,
            sender,
            receiver,
            sender_governance,
            sender_manifest,
            receiver_manifest,
        }
    }

    fn packet(&self, sequence: u64, delivery: u8, revision: u32) -> VerifiedPacket {
        self.packet_with_payload(
            sequence,
            delivery,
            revision,
            "application/octet-stream",
            &[delivery, sequence as u8],
        )
    }

    fn scale_packet(&self, sequence: u64) -> VerifiedPacket {
        let mut delivery = [0_u8; 16];
        delivery[..8].copy_from_slice(&sequence.to_be_bytes());
        delivery[8..].copy_from_slice(&(!sequence).to_be_bytes());
        let mut plaintext = [0_u8; 16];
        plaintext[..8].copy_from_slice(&sequence.to_be_bytes());
        plaintext[8..].copy_from_slice(&sequence.rotate_left(17).to_be_bytes());
        let envelope = encrypt_packet(
            &self.sender,
            &self.sender_manifest,
            &self.receiver_manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes(delivery),
                delivery_revision: 0,
                packet_seq: sequence,
                created_at_ms: 1_000,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            &plaintext,
            &mut ScaleEntropy::for_sequence(sequence),
        )
        .unwrap();
        decrypt_verified_packet(
            &self.receiver,
            &self.receiver_manifest,
            &self.sender_manifest,
            &envelope,
            10_000,
        )
        .unwrap()
        .0
    }

    fn scale_envelope(&self, template: &PacketEnvelope, sequence: u64) -> PacketEnvelope {
        let mut envelope = template.clone();
        let mut delivery = [0_u8; 16];
        delivery[..8].copy_from_slice(&sequence.to_be_bytes());
        delivery[8..].copy_from_slice(&(!sequence).to_be_bytes());
        envelope.delivery_id = DeliveryId::from_bytes(delivery);
        envelope.packet_seq = sequence;
        let mut nonce = [0_u8; 24];
        nonce[..8].copy_from_slice(&sequence.to_be_bytes());
        nonce[8..16].copy_from_slice(&(!sequence).to_be_bytes());
        nonce[16..].copy_from_slice(&sequence.rotate_left(17).to_be_bytes());
        envelope.nonce = PacketNonce::from_bytes(nonce);
        let mut ciphertext = envelope.ciphertext.as_slice().to_vec();
        ciphertext[..8].copy_from_slice(&sequence.to_be_bytes());
        ciphertext[8..16].copy_from_slice(&(!sequence).to_be_bytes());
        envelope.ciphertext = PacketCiphertext::new(ciphertext).unwrap();
        envelope.packet_id =
            hub_core::packet::derive_packet_id(&envelope.packet_id_body()).unwrap();
        envelope
    }

    fn scale_receipt(
        &self,
        template: &Receipt,
        envelope: &PacketEnvelope,
        receipt_seq: u64,
    ) -> Receipt {
        let mut receipt = template.clone();
        receipt.unsigned.delivery_id = envelope.delivery_id;
        receipt.unsigned.delivery_revision = envelope.delivery_revision;
        receipt.unsigned.packet_id = envelope.packet_id;
        receipt.unsigned.sender_account = envelope.from_account;
        receipt.unsigned.receiver_account = envelope.to_account;
        receipt.unsigned.receiving_device = self.receiver.device_id();
        receipt.unsigned.receiving_device_generation = self.receiver.generation();
        receipt.unsigned.recipient_manifest_id = envelope.recipient_manifest_id;
        receipt.unsigned.receipt_seq = receipt_seq;
        receipt.unsigned.received_at_ms = 2_000 + receipt_seq;
        receipt
    }

    fn packet_with_payload(
        &self,
        sequence: u64,
        delivery: u8,
        revision: u32,
        content_type: &str,
        plaintext: &[u8],
    ) -> VerifiedPacket {
        let envelope = encrypt_packet(
            &self.sender,
            &self.sender_manifest,
            &self.receiver_manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([delivery; 16]),
                delivery_revision: revision,
                packet_seq: sequence,
                created_at_ms: 1_000 + sequence,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type: ContentType::new(content_type.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            plaintext,
            &mut PatternEntropy(delivery.wrapping_add(sequence as u8)),
        )
        .unwrap();
        decrypt_verified_packet(
            &self.receiver,
            &self.receiver_manifest,
            &self.sender_manifest,
            &envelope,
            10_000,
        )
        .unwrap()
        .0
    }

    fn receive(&self, store: &Store, packet: &VerifiedPacket) -> Receipt {
        store
            .inbox()
            .receive(packet, |context| Ok(self.verified_receipt(context)))
            .unwrap()
            .receipt
    }

    fn verified_receipt(&self, context: InboxReceiveContext<'_>) -> VerifiedReceipt {
        verify_receipt_for_manifest(&self.receipt(context), &self.receiver_manifest).unwrap()
    }

    fn receipt(&self, context: InboxReceiveContext<'_>) -> Receipt {
        self.receiver
            .sign_receipt(ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: context.envelope.delivery_id,
                delivery_revision: context.envelope.delivery_revision,
                packet_id: context.envelope.packet_id,
                sender_account: context.envelope.from_account,
                receiver_account: context.envelope.to_account,
                receiving_device: self.receiver.device_id(),
                receiving_device_generation: self.receiver.generation(),
                recipient_manifest_id: context.envelope.recipient_manifest_id,
                receipt_seq: context.receipt_seq,
                status: ReceiptStatus::RECEIVED,
                received_at_ms: 2_000 + context.receipt_seq,
            })
            .unwrap()
    }

    fn authority_guard(&self, store: &Store) -> crate::PeerGovernanceFrontierGuard {
        store
            .peer_governance()
            .snapshot_with_guard(
                self.receiver_manifest.id_body.account_id,
                self.sender_account,
            )
            .unwrap()
            .1
    }
}

#[test]
fn duplicate_delivery_cannot_create_second_invite_row() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let first_invite = room_invite(&fixture, 1, 2);
    let second_invite = room_invite(&fixture, 3, 4);
    let first_body = encode_canonical_body(&first_invite).unwrap();
    let second_body = encode_canonical_body(&second_invite).unwrap();
    let first = fixture.packet_with_payload(1, 20, 0, ROOM_INVITE_CONTENT_TYPE, &first_body);
    let second = fixture.packet_with_payload(2, 20, 1, ROOM_INVITE_CONTENT_TYPE, &second_body);
    let store = Store::open(Some(temp.path())).unwrap();
    install_accepted_contact(&store, &fixture);
    let authority_guard = fixture.authority_guard(&store);
    for (packet, plaintext, now_ms) in
        [(&first, &first_body, 5_000), (&second, &second_body, 6_000)]
    {
        store
            .inbox()
            .receive_room_invite(packet, &authority_guard, plaintext, now_ms, |context| {
                Ok(fixture.verified_receipt(context))
            })
            .unwrap();
    }
    let page = store
        .room_invite_deliveries()
        .incoming_page(fixture.receiver_manifest.id_body.account_id, None, 10)
        .unwrap();
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].invite, first_invite);
    assert_eq!(page.records[0].received_at_ms, 5_000);
}

#[test]
fn room_join_grant_ingress_is_atomic_and_restart_safe() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let grant = RoomJoinGranted {
        version: WireVersion::new(),
        bootstrap_membership: hub_core::room_join::RoomBootstrapMembership {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([31; 32]),
            member_account_id: fixture.receiver_manifest.id_body.account_id,
            membership_witness: hub_core::room_join::RoomMembershipWitness::admin_grant(
                RoomOperationId::from_bytes([32; 32]),
            ),
            provider_account_id: fixture.sender_account,
            bootstrap_nonce: [33; 32],
        },
        origin: hub_core::room_join::RoomAdminGrantOrigin::targeted_invite(
            RoomOperationId::from_bytes([34; 32]),
        ),
    };
    let body = encode_canonical_body(&grant).unwrap();
    let packet = fixture.packet_with_payload(31, 32, 0, ROOM_JOIN_GRANTED_CONTENT_TYPE, &body);
    let store = Store::open(Some(temp.path())).unwrap();
    install_accepted_contact(&store, &fixture);
    let authority_guard = fixture.authority_guard(&store);
    let outcome = store
        .inbox()
        .receive_room_join_granted(&packet, &authority_guard, &body, 10_000, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    assert_eq!(outcome.kind, InboxReceiveKind::NewDelivery);
    assert_eq!(
        store
            .room_join_grants()
            .incoming_for_account(grant.bootstrap_membership.member_account_id, 10)
            .unwrap()[0]
            .grant,
        grant
    );
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    let records = reopened
        .room_join_grants()
        .incoming_for_account(grant.bootstrap_membership.member_account_id, 10)
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].grant, grant);
}

#[test]
fn duplicate_delivery_cannot_project_a_different_room_join_grant() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let first_grant = RoomJoinGranted {
        version: WireVersion::new(),
        bootstrap_membership: hub_core::room_join::RoomBootstrapMembership {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([41; 32]),
            member_account_id: fixture.receiver_manifest.id_body.account_id,
            membership_witness: hub_core::room_join::RoomMembershipWitness::admin_grant(
                RoomOperationId::from_bytes([42; 32]),
            ),
            provider_account_id: fixture.sender_account,
            bootstrap_nonce: [43; 32],
        },
        origin: hub_core::room_join::RoomAdminGrantOrigin::targeted_invite(
            RoomOperationId::from_bytes([46; 32]),
        ),
    };
    let mut second_grant = first_grant.clone();
    second_grant.bootstrap_membership.room_id = RoomId::from_bytes([44; 32]);
    second_grant.bootstrap_membership.membership_witness =
        hub_core::room_join::RoomMembershipWitness::admin_grant(RoomOperationId::from_bytes(
            [45; 32],
        ));
    second_grant.bootstrap_membership.bootstrap_nonce = [46; 32];
    let first_body = encode_canonical_body(&first_grant).unwrap();
    let second_body = encode_canonical_body(&second_grant).unwrap();
    let first = fixture.packet_with_payload(41, 42, 0, ROOM_JOIN_GRANTED_CONTENT_TYPE, &first_body);
    let second =
        fixture.packet_with_payload(42, 42, 1, ROOM_JOIN_GRANTED_CONTENT_TYPE, &second_body);
    let store = Store::open(Some(temp.path())).unwrap();
    install_accepted_contact(&store, &fixture);
    let authority_guard = fixture.authority_guard(&store);
    store
        .inbox()
        .receive_room_join_granted(&first, &authority_guard, &first_body, 10_000, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    assert!(matches!(
        store.inbox().receive_room_join_granted(
            &second,
            &authority_guard,
            &second_body,
            10_001,
            |context| Ok(fixture.verified_receipt(context))
        ),
        Err(InboxStoreError::RoomJoinGrant(
            RoomJoinGrantStoreError::Conflict
        ))
    ));
    let records = store
        .room_join_grants()
        .incoming_for_account(first_grant.bootstrap_membership.member_account_id, 10)
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].grant, first_grant);
}

fn room_invite(fixture: &Fixture, room: u8, operation: u8) -> RoomInvite {
    RoomInvite {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([room; 32]),
        invite_operation_id: RoomOperationId::from_bytes([operation; 32]),
        inviter_account_id: fixture.sender_account,
        target_account_id: AccountId::from_bytes([2; 32]),
        room_name: RoomName::new("Room".to_owned()).unwrap(),
        visibility: RoomVisibility::UNLISTED,
    }
}

fn install_accepted_contact(store: &Store, fixture: &Fixture) {
    let receiver_account = fixture.receiver_manifest.id_body.account_id;
    let peer_frontier = store
        .peer_governance()
        .merge_verified_closure(
            receiver_account,
            fixture.sender_account,
            &fixture.sender_governance,
        )
        .unwrap();
    let descriptor = SyncDocumentDescriptor::relationship(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: receiver_account,
        peer_account: fixture.sender_account,
        generation: 1,
    });
    let id_body = AccountViewIdBody {
        version: WireVersion::new(),
        account_id: receiver_account,
        manifest: fixture.receiver_manifest.clone(),
        source_heads: BoundedVec::new(Vec::new()).unwrap(),
        relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
        profile: None,
        contacts: ContactViews::new(vec![ContactView {
            version: WireVersion::new(),
            peer_account: fixture.sender_account,
            state: ContactState::ACCEPTED,
            request_id: Some(FriendRequestId::from_bytes([50; 16])),
            requested: Some(provenance(
                51,
                fixture.sender_account,
                fixture.sender_manifest.manifest_id,
            )),
            accepted: Some(provenance(
                52,
                receiver_account,
                fixture.receiver_manifest.manifest_id,
            )),
            private_policy_operation_id: None,
        }])
        .unwrap(),
        created_rooms: BoundedVec::new(Vec::new()).unwrap(),
        room_memberships: BoundedVec::new(Vec::new()).unwrap(),
        activity_retention: None,
        activity: BoundedVec::new(Vec::new()).unwrap(),
    };
    let checkpoint = AccountViewCheckpoint {
        version: WireVersion::new(),
        account_id: receiver_account,
        frontier: AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id: receiver_account,
            governance_heads: AccountGovernanceHeads::new(Vec::new()).unwrap(),
            source_heads: BoundedVec::new(Vec::new()).unwrap(),
            quarantine: RelationshipQuarantineFrontier::empty(receiver_account).unwrap(),
            documents: AccountDocumentFrontiers::new(vec![AccountDocumentFrontier {
                document_id: descriptor.derive_document_id().unwrap(),
                descriptor,
                revision: 1,
                heads: SyncHeads::new(Vec::new()).unwrap(),
            }])
            .unwrap(),
            peer_governance: AccountPeerGovernanceFrontiers::new(vec![peer_frontier]).unwrap(),
        },
        snapshot: AccountViewSnapshot {
            version: WireVersion::new(),
            view_id: derive_account_view_id(&id_body).unwrap(),
            id_body,
        },
    };
    checkpoint.validate_integrity().unwrap();
    let checkpoint_bytes = encode_canonical_body(&checkpoint).unwrap();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .unwrap()
        .insert(
            receiver_account.as_bytes().as_slice(),
            checkpoint_bytes.as_slice(),
        )
        .unwrap();
    write.commit().unwrap();

    let candidate = store
        .account_views()
        .load_checkpoint_candidate(receiver_account)
        .unwrap();
    let checkpoint_hash = blake3::derive_key(
        "hub.account-view-validated-checkpoint.v1",
        &checkpoint_bytes,
    );
    let mut validated_evidence = [0_u8; 64];
    validated_evidence[..32].copy_from_slice(&candidate.evidence_token());
    validated_evidence[32..].copy_from_slice(&checkpoint_hash);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::ACCOUNT_VIEW_VALIDATED_EVIDENCE)
        .unwrap()
        .insert(
            receiver_account.as_bytes().as_slice(),
            validated_evidence.as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
    crate::account_view::audit(store.database()).unwrap();
}

fn provenance(
    marker: u8,
    event_account: AccountId,
    author_manifest_id: ManifestId,
) -> RelationshipEventProvenance {
    RelationshipEventProvenance {
        version: WireVersion::new(),
        event_id: RelationshipEventId::from_bytes([marker; 32]),
        event_account,
        author_manifest_id,
        governance_heads: RelationshipGovernanceHeads::new(Vec::new()).unwrap(),
        freeze_governance_ids: RelationshipFreezeGovernanceIds::new(Vec::new()).unwrap(),
    }
}
#[test]
fn duplicate_lost_receipt() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let packet = fixture.packet(1, 21, 0);
    let packet_id = packet.envelope().packet_id;
    let receipt_builds = AtomicUsize::new(0);
    let expected = {
        let store = Store::open(Some(temp.path())).unwrap();
        let outcome = store
            .inbox()
            .receive(&packet, |context| {
                receipt_builds.fetch_add(1, Ordering::SeqCst);
                Ok(fixture.verified_receipt(context))
            })
            .unwrap();
        assert_eq!(outcome.kind, InboxReceiveKind::NewDelivery);
        assert_eq!(outcome.receipt.unsigned.receipt_seq, 1);
        outcome.receipt
    };

    let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut receipts = write.open_table(INBOX_RECEIPTS).unwrap();
        assert!(
            receipts
                .remove(packet_id.as_bytes().as_slice())
                .unwrap()
                .is_some()
        );
    }
    write.commit().unwrap();
    drop(database);

    let store = Store::open(Some(temp.path())).unwrap();
    let duplicate = store
        .inbox()
        .receive(&packet, |_| {
            panic!("duplicate must not invoke payload processing")
        })
        .unwrap();
    assert_eq!(duplicate.receipt, expected);
    assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);
    assert_eq!(receipt_builds.load(Ordering::SeqCst), 1);
    let claims = store
        .inbox()
        .claim_pending_processing(1_000, 2_000, 10)
        .unwrap();
    assert_eq!(claims.len(), 1);
    assert!(
        store
            .inbox()
            .claim_pending_processing(1_500, 2_500, 10)
            .unwrap()
            .is_empty()
    );
    let reclaimed = store
        .inbox()
        .claim_pending_processing(2_000, 3_000, 10)
        .unwrap();
    assert_eq!(reclaimed.len(), 1);
    assert_eq!(reclaimed[0].claim_generation, 2);
    assert!(
        !store
            .inbox()
            .mark_processed(packet_id, claims[0].claim_generation)
            .unwrap()
    );
    assert!(
        store
            .inbox()
            .mark_processed(packet_id, reclaimed[0].claim_generation)
            .unwrap()
    );
    assert!(
        store
            .inbox()
            .claim_pending_processing(2_500, 3_500, 10)
            .unwrap()
            .is_empty()
    );
    let processed_duplicate = store
        .inbox()
        .receive(&packet, |_| panic!("stored receipt must be reused"))
        .unwrap();
    assert_eq!(
        processed_duplicate.kind,
        InboxReceiveKind::DuplicateDelivery
    );
    assert_eq!(
        store.inbox().lookup_receipt(packet_id).unwrap(),
        Some(expected)
    );
}

#[test]
fn new_revision_reuses_logical_delivery_and_gets_revision_bound_receipt() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let first = fixture.packet(1, 22, 0);
    let revised = fixture.packet(2, 22, 1);
    let store = Store::open(Some(temp.path())).unwrap();

    let first_outcome = store
        .inbox()
        .receive(&first, |context| Ok(fixture.verified_receipt(context)))
        .unwrap();
    let revised_outcome = store
        .inbox()
        .receive(&revised, |context| Ok(fixture.verified_receipt(context)))
        .unwrap();
    assert_eq!(first_outcome.kind, InboxReceiveKind::NewDelivery);
    assert_eq!(revised_outcome.kind, InboxReceiveKind::DuplicateDelivery);
    assert_eq!(revised_outcome.receipt.unsigned.delivery_revision, 1);
    assert_eq!(
        revised_outcome.receipt.unsigned.packet_id,
        revised.envelope().packet_id
    );
    let claims = store
        .inbox()
        .claim_pending_processing(3_000, 4_000, 10)
        .unwrap();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0].envelope.packet_id, first.envelope().packet_id);
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    let duplicate = reopened
        .inbox()
        .receive(&revised, |_| {
            panic!("stored revision receipt must be reused")
        })
        .unwrap();
    assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);
    assert_eq!(duplicate.receipt, revised_outcome.receipt);
}

#[test]
fn compacted_exact_envelope_receipt_recovery_survives_restart_and_rejects_substitution() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let packet = fixture.packet(1, 23, 0);
    let second = fixture.packet(2, 24, 0);
    let envelope = packet.envelope().clone();
    let second_envelope = second.envelope().clone();
    let store = Store::open(Some(temp.path())).unwrap();
    let expected = fixture.receive(&store, &packet);
    fixture.receive(&store, &second);
    let claims = store
        .inbox()
        .claim_pending_processing(3_000, 4_000, 2)
        .unwrap();
    assert_eq!(claims.len(), 2);
    for claim in claims {
        assert!(
            store
                .inbox()
                .mark_processed(claim.envelope.packet_id, claim.claim_generation)
                .unwrap()
        );
    }
    assert_eq!(store.inbox().compact_processed_payloads(2).unwrap(), 2);
    assert_eq!(
        store.inbox().lookup_packet(envelope.packet_id).unwrap(),
        None
    );
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    let recovered = reopened
        .inbox()
        .lookup_authoritative_receipt_for_exact_envelope(
            &envelope,
            fixture.receiver_manifest.id_body.account_id,
            fixture.receiver.device_id(),
            fixture.receiver.generation(),
        )
        .unwrap();
    assert_eq!(recovered, Some(expected));

    let mut altered_body = envelope.clone();
    let mut ciphertext = altered_body.ciphertext.as_slice().to_vec();
    ciphertext[0] ^= 1;
    altered_body.ciphertext = PacketCiphertext::new(ciphertext).unwrap();
    let mut altered_id = envelope.clone();
    altered_id.packet_id = second_envelope.packet_id;
    let mut altered_signature = envelope.clone();
    let mut signature = *altered_signature.device_signature.as_bytes();
    signature[0] ^= 1;
    altered_signature.device_signature = Ed25519Signature::from_bytes(signature);

    for (case, altered) in [
        ("packet-id body", altered_body),
        ("explicit packet id", altered_id),
        ("device signature", altered_signature),
    ] {
        let error = reopened
            .inbox()
            .lookup_authoritative_receipt_for_exact_envelope(
                &altered,
                fixture.receiver_manifest.id_body.account_id,
                fixture.receiver.device_id(),
                fixture.receiver.generation(),
            )
            .expect_err(case);
        assert!(matches!(error, InboxStoreError::PacketConflict), "{case}");
    }
}

#[test]
fn compacted_receipt_commitment_and_integrity_corruption_never_return_receipt() {
    // v3 receipt evidence layout: version(2), receipt length(4), commitment(32), digest(32).
    for (case, corrupt_at) in [("envelope commitment", 6_usize), ("integrity digest", 38)] {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        let packet = fixture.packet(1, 25, 0);
        let envelope = packet.envelope().clone();
        let store = Store::open(Some(temp.path())).unwrap();
        fixture.receive(&store, &packet);
        let claim = store
            .inbox()
            .claim_pending_processing(3_000, 4_000, 1)
            .unwrap()
            .pop()
            .unwrap();
        assert!(
            store
                .inbox()
                .mark_processed(envelope.packet_id, claim.claim_generation)
                .unwrap()
        );
        assert_eq!(store.inbox().compact_processed_payloads(1).unwrap(), 1);

        let write = store.database().begin_write().unwrap();
        let mut receipts = write.open_table(INBOX_RECEIPTS).unwrap();
        let mut encoded = receipts
            .get(envelope.packet_id.as_bytes().as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        encoded[corrupt_at] ^= 1;
        receipts
            .insert(envelope.packet_id.as_bytes().as_slice(), encoded.as_slice())
            .unwrap();
        drop(receipts);
        write.commit().unwrap();

        let error = store
            .inbox()
            .lookup_authoritative_receipt_for_exact_envelope(
                &envelope,
                fixture.receiver_manifest.id_body.account_id,
                fixture.receiver.device_id(),
                fixture.receiver.generation(),
            )
            .expect_err(case);
        assert!(matches!(error, InboxStoreError::Corrupt(_)), "{case}");
    }
}

#[test]
fn receipt_sequence_allocation_rolls_back_with_receive() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let packet = fixture.packet(1, 31, 0);
    let store = Store::open(Some(temp.path())).unwrap();

    let failed = store
        .inbox()
        .receive(&packet, |_| Err(InboxStoreError::ReceiptMismatch));
    assert!(matches!(failed, Err(InboxStoreError::ReceiptMismatch)));

    let receipt = fixture.receive(&store, &packet);
    assert_eq!(receipt.unsigned.receipt_seq, 1);
    drop(store);

    let store = Store::open(Some(temp.path())).unwrap();
    let second = fixture.receive(&store, &fixture.packet(2, 32, 0));
    assert_eq!(second.unsigned.receipt_seq, 2);
}

#[test]
fn concurrent_processing_claim_has_one_winner() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Arc::new(Store::open(Some(temp.path())).unwrap());
    fixture.receive(&store, &fixture.packet(1, 34, 0));
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let store = Arc::clone(&store);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                store
                    .inbox()
                    .claim_pending_processing(1_000, 2_000, 1)
                    .unwrap()
            })
        })
        .collect();
    barrier.wait();
    let claims: Vec<_> = handles
        .into_iter()
        .flat_map(|handle| handle.join().unwrap())
        .collect();
    assert_eq!(claims.len(), 1);
}

#[test]
fn verified_packet_receiver_selector_cannot_be_reassigned() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let packet = fixture.packet(1, 33, 0);
    let impostor = DeviceKeyBundle::generate(1, &mut PatternEntropy(120)).unwrap();
    let store = Store::open(Some(temp.path())).unwrap();

    let error = store
        .inbox()
        .receive(&packet, |context| {
            let receipt = impostor.sign_receipt(ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: context.envelope.delivery_id,
                delivery_revision: context.envelope.delivery_revision,
                packet_id: context.envelope.packet_id,
                sender_account: context.envelope.from_account,
                receiver_account: context.envelope.to_account,
                receiving_device: impostor.device_id(),
                receiving_device_generation: impostor.generation(),
                recipient_manifest_id: context.envelope.recipient_manifest_id,
                receipt_seq: context.receipt_seq,
                status: ReceiptStatus::RECEIVED,
                received_at_ms: 2_000,
            })?;
            verify_receipt_for_manifest(&receipt, &fixture.receiver_manifest)
                .map_err(InboxStoreError::from)
        })
        .unwrap_err();
    assert!(matches!(
        error,
        InboxStoreError::Crypto(hub_crypto::CryptoError::SelectorMismatch)
    ));

    let receipt = fixture.receive(&store, &packet);
    assert_eq!(receipt.unsigned.receipt_seq, 1);
}

#[test]
fn inbox_quota_uses_derived_usage_without_scanning_inbox_tables() {
    let source = include_str!("persistence.rs");
    let start = source
        .find("pub(super) fn reserve_inbox_usage_for_new_rows(")
        .unwrap();
    let body_start = start + source[start..].find('{').unwrap();
    let mut depth = 0_usize;
    let mut body_end = None;
    for (offset, character) in source[body_start..].char_indices() {
        match character {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    body_end = Some(body_start + offset + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    let body = &source[body_start..body_end.unwrap()];

    assert!(!body.contains(".iter()"));
    assert!(!body.contains("open_table(schema::INBOX)"));
    assert!(!body.contains("open_table(schema::INBOX_RECEIPTS)"));
}

#[test]
fn opaque_inbox_capacity_allows_exact_reduced_limits_and_rejects_one_more() {
    let (opaque_rows, opaque_bytes) = admission_limits(InboxCapacityClass::Opaque);
    assert_eq!(opaque_rows, OPAQUE_INBOX_PACKETS);
    assert_eq!(opaque_bytes, OPAQUE_INBOX_BYTES);
    assert_eq!(opaque_rows, MAX_INBOX_PACKETS - RESERVED_TYPED_ROWS);
    assert_eq!(opaque_bytes, MAX_INBOX_BYTES - RESERVED_TYPED_BYTES);

    assert!(
        enforce_usage_limits(
            InboxUsage {
                packet_rows: opaque_rows,
                total_bytes: opaque_bytes,
            },
            InboxCapacityClass::Opaque,
        )
        .is_ok()
    );
    assert!(matches!(
        enforce_usage_limits(
            InboxUsage {
                packet_rows: opaque_rows + 1,
                total_bytes: opaque_bytes,
            },
            InboxCapacityClass::Opaque,
        ),
        Err(InboxStoreError::CountQuotaExceeded)
    ));
    assert!(matches!(
        enforce_usage_limits(
            InboxUsage {
                packet_rows: opaque_rows,
                total_bytes: opaque_bytes + 1,
            },
            InboxCapacityClass::Opaque,
        ),
        Err(InboxStoreError::ByteQuotaExceeded)
    ));
}

#[test]
fn reserved_typed_bytes_match_one_maximum_typed_row_per_reserved_slot() {
    let maximum_typed_row_bytes = (INBOX_HEADER_BYTES as u64)
        + (PACKET_BODY_BYTES as u64)
        + (RECEIPT_BODY_BYTES as u64)
        + (RECEIPT_HEADER_BYTES as u64)
        + (RECEIPT_BODY_BYTES as u64)
        + (DELIVERY_BINDING_BYTES as u64);

    assert_eq!(
        RESERVED_TYPED_BYTES,
        RESERVED_TYPED_ROWS * maximum_typed_row_bytes
    );
}

#[test]
fn typed_capacity_repairs_a_lost_receipt_after_opaque_capacity_is_saturated() {
    let (opaque_rows, opaque_bytes) = admission_limits(InboxCapacityClass::Opaque);
    let lost_receipt_bytes = (RECEIPT_HEADER_BYTES as u64) + (RECEIPT_BODY_BYTES as u64);
    let saturated_with_lost_receipt = InboxUsage {
        packet_rows: opaque_rows,
        total_bytes: opaque_bytes + lost_receipt_bytes,
    };

    assert!(enforce_usage_limits(saturated_with_lost_receipt, InboxCapacityClass::Typed).is_ok());
    assert!(matches!(
        enforce_usage_limits(saturated_with_lost_receipt, InboxCapacityClass::Opaque),
        Err(InboxStoreError::ByteQuotaExceeded)
    ));
}

#[test]
fn typed_inbox_capacity_can_consume_reserved_rows_and_bytes_to_global_limits() {
    let (opaque_rows, opaque_bytes) = admission_limits(InboxCapacityClass::Opaque);
    let (typed_rows, typed_bytes) = admission_limits(InboxCapacityClass::Typed);
    assert_eq!(typed_rows, MAX_INBOX_PACKETS);
    assert_eq!(typed_bytes, MAX_INBOX_BYTES);
    assert_eq!(opaque_rows + RESERVED_TYPED_ROWS, typed_rows);
    assert_eq!(opaque_bytes + RESERVED_TYPED_BYTES, typed_bytes);

    assert!(
        enforce_usage_limits(
            InboxUsage {
                packet_rows: opaque_rows + RESERVED_TYPED_ROWS,
                total_bytes: opaque_bytes + RESERVED_TYPED_BYTES,
            },
            InboxCapacityClass::Typed,
        )
        .is_ok()
    );
    assert!(matches!(
        enforce_usage_limits(
            InboxUsage {
                packet_rows: typed_rows + 1,
                total_bytes: typed_bytes,
            },
            InboxCapacityClass::Typed,
        ),
        Err(InboxStoreError::CountQuotaExceeded)
    ));
    assert!(matches!(
        enforce_usage_limits(
            InboxUsage {
                packet_rows: typed_rows,
                total_bytes: typed_bytes + 1,
            },
            InboxCapacityClass::Typed,
        ),
        Err(InboxStoreError::ByteQuotaExceeded)
    ));
}

#[test]
fn receive_disposition_assigns_opaque_capacity_to_duplicate_revisions_and_full_to_typed_new_rows() {
    assert_eq!(
        InboxReceiveDisposition::Pending.capacity_class(),
        InboxCapacityClass::Opaque
    );
    assert_eq!(
        InboxReceiveDisposition::Processed.capacity_class(),
        InboxCapacityClass::Typed
    );
}

#[test]
fn receive_capacity_class_is_disposition_derived_before_quota_reservation() {
    let source = include_str!("repository.rs");
    let receive_start = source
        .find("fn receive_with_kind_effect_in_write_with_disposition")
        .unwrap();
    let reservation_start = receive_start
        + source[receive_start..]
            .find("reserve_inbox_usage_for_new_rows(")
            .unwrap();
    let reservation_end = reservation_start + source[reservation_start..].find(")?;").unwrap() + 3;
    let reservation = &source[reservation_start..reservation_end];

    assert!(reservation.contains("disposition.capacity_class()"));
    assert!(!reservation.contains("InboxReceiveKind"));
    assert!(!reservation.contains("ProcessingState"));
    assert!(!reservation.contains("content_type"));
}

#[test]
fn exact_duplicate_receipt_repair_uses_typed_capacity_without_new_packet_effects() {
    let source = include_str!("repository.rs");
    let branch_start = source.find("if let Some(record) = existing {").unwrap();
    let body_start = branch_start + source[branch_start..].find('{').unwrap();
    let mut depth = 0_usize;
    let mut branch_end = None;
    for (offset, character) in source[body_start..].char_indices() {
        match character {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    branch_end = Some(body_start + offset + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    let branch = &source[body_start..branch_end.unwrap()];
    let repair_start = branch.find("repair_receipt_index(").unwrap();
    let repair_end = repair_start + branch[repair_start..].find(")?;").unwrap() + 3;
    let repair = &branch[repair_start..repair_end];

    assert!(repair.contains("InboxCapacityClass::Typed"));
    assert!(!branch.contains("encode_inbox_record("));
    assert!(!branch.contains(".insert("));
    assert!(!branch.contains("apply_effect("));
}

#[test]
fn claim_pending_processing_uses_bounded_processing_index() {
    let source = include_str!("repository.rs");
    let start = source.find("pub fn claim_pending_processing(").unwrap();
    let body_start = start + source[start..].find('{').unwrap();
    let mut depth = 0_usize;
    let mut body_end = None;
    for (offset, character) in source[body_start..].char_indices() {
        match character {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    body_end = Some(body_start + offset + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    let body = &source[body_start..body_end.unwrap()];

    assert!(!body.contains("inbox.iter()"));
    assert!(!body.contains("for entry in inbox"));
    assert!(body.contains("open_table(schema::INBOX_PROCESSING)"));
    assert!(body.contains(".range::<&[u8]>("));
    assert!(!body.contains("index.iter()"));
    assert!(body.contains("limit"));
}

#[test]
fn compact_processed_payloads_uses_bounded_compaction_index() {
    let source = include_str!("repository.rs");
    let start = source.find("pub fn compact_processed_payloads(").unwrap();
    let body_start = start + source[start..].find('{').unwrap();
    let mut depth = 0_usize;
    let mut body_end = None;
    for (offset, character) in source[body_start..].char_indices() {
        match character {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    body_end = Some(body_start + offset + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    let body = &source[body_start..body_end.unwrap()];

    assert!(body.contains("open_table(schema::INBOX_COMPACTION)"));
    assert!(body.contains(".range::<&[u8]>("));
    assert!(body.contains("limit"));
    assert!(!body.contains("inbox.iter()"));
    assert!(!body.contains("for entry in inbox"));
    assert!(!body.contains("open_table(schema::INBOX_PROCESSING)"));
    assert!(!body.contains("processing.iter()"));
}

#[test]
fn compaction_limit_one_removes_only_processed_payload_and_keeps_other_work_byte_identical() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let claimed = fixture.packet(1, 81, 0);
    let processed = fixture.packet(2, 82, 0);
    let pending = fixture.packet(3, 83, 0);
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.receive(&store, &claimed);
    fixture.receive(&store, &processed);
    let claims = store
        .inbox()
        .claim_pending_processing(1_000, 2_000, 10)
        .unwrap();
    let processed_claim = claims
        .iter()
        .find(|claim| claim.envelope.packet_id == processed.envelope().packet_id)
        .unwrap();
    assert!(
        store
            .inbox()
            .mark_processed(
                processed_claim.envelope.packet_id,
                processed_claim.claim_generation
            )
            .unwrap()
    );
    fixture.receive(&store, &pending);

    assert!(matches!(
        store.inbox().compact_processed_payloads(0),
        Err(InboxStoreError::InvalidQueryLimit)
    ));
    assert!(matches!(
        store.inbox().compact_processed_payloads(101),
        Err(InboxStoreError::InvalidQueryLimit)
    ));
    let before = {
        let read = store.database().begin_read().unwrap();
        let inbox = read.open_table(schema::INBOX).unwrap();
        let rows = [&pending, &claimed].map(|packet| {
            let key = packet_key(packet.envelope().packet_id);
            inbox.get(key.as_slice()).unwrap().unwrap().value().to_vec()
        });
        let processing = read.open_table(schema::INBOX_PROCESSING).unwrap();
        let processing_rows = processing
            .iter()
            .unwrap()
            .map(|entry| {
                let (key, value) = entry.unwrap();
                (key.value().to_vec(), value.value().to_vec())
            })
            .collect::<Vec<_>>();
        let compaction = read.open_table(schema::INBOX_COMPACTION).unwrap();
        assert_eq!(compaction.len().unwrap(), 1);
        (rows, processing_rows)
    };

    assert_eq!(store.inbox().compact_processed_payloads(1).unwrap(), 1);
    let after = {
        let read = store.database().begin_read().unwrap();
        let inbox = read.open_table(schema::INBOX).unwrap();
        let rows = [&pending, &claimed].map(|packet| {
            let key = packet_key(packet.envelope().packet_id);
            inbox.get(key.as_slice()).unwrap().unwrap().value().to_vec()
        });
        let processed_key = packet_key(processed.envelope().packet_id);
        assert!(inbox.get(processed_key.as_slice()).unwrap().is_none());
        let processing = read.open_table(schema::INBOX_PROCESSING).unwrap();
        let processing_rows = processing
            .iter()
            .unwrap()
            .map(|entry| {
                let (key, value) = entry.unwrap();
                (key.value().to_vec(), value.value().to_vec())
            })
            .collect::<Vec<_>>();
        let compaction = read.open_table(schema::INBOX_COMPACTION).unwrap();
        assert_eq!(compaction.len().unwrap(), 0);
        (rows, processing_rows)
    };
    assert_eq!(after, before);
}

#[test]
fn compaction_rejects_swapped_processed_records_without_mutation() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let first = fixture.packet(1, 84, 0);
    let second = fixture.packet(2, 85, 0);
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.receive(&store, &first);
    fixture.receive(&store, &second);
    for claim in store
        .inbox()
        .claim_pending_processing(1_000, 2_000, 10)
        .unwrap()
    {
        assert!(
            store
                .inbox()
                .mark_processed(claim.envelope.packet_id, claim.claim_generation)
                .unwrap()
        );
    }
    let first_key = packet_key(first.envelope().packet_id);
    let second_key = packet_key(second.envelope().packet_id);
    let write = store.database().begin_write().unwrap();
    {
        let mut inbox = write.open_table(schema::INBOX).unwrap();
        let first_bytes = inbox
            .get(first_key.as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        let second_bytes = inbox
            .get(second_key.as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        inbox
            .insert(first_key.as_slice(), second_bytes.as_slice())
            .unwrap();
        inbox
            .insert(second_key.as_slice(), first_bytes.as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    let before = {
        let read = store.database().begin_read().unwrap();
        let inbox = read.open_table(schema::INBOX).unwrap();
        let rows = [first_key, second_key]
            .map(|key| inbox.get(key.as_slice()).unwrap().unwrap().value().to_vec());
        let compaction = read.open_table(schema::INBOX_COMPACTION).unwrap();
        let index = compaction
            .iter()
            .unwrap()
            .map(|entry| {
                let (key, value) = entry.unwrap();
                (key.value().to_vec(), value.value().to_vec())
            })
            .collect::<Vec<_>>();
        (rows, index)
    };
    assert!(matches!(
        store.inbox().compact_processed_payloads(1),
        Err(InboxStoreError::Corrupt(_))
    ));
    let after = {
        let read = store.database().begin_read().unwrap();
        let inbox = read.open_table(schema::INBOX).unwrap();
        let rows = [first_key, second_key]
            .map(|key| inbox.get(key.as_slice()).unwrap().unwrap().value().to_vec());
        let compaction = read.open_table(schema::INBOX_COMPACTION).unwrap();
        let index = compaction
            .iter()
            .unwrap()
            .map(|entry| {
                let (key, value) = entry.unwrap();
                (key.value().to_vec(), value.value().to_vec())
            })
            .collect::<Vec<_>>();
        (rows, index)
    };
    assert_eq!(after, before);
}

#[test]
fn startup_repairs_corrupt_derived_inbox_usage_and_keeps_processing_usable() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let first = fixture.packet(1, 61, 0);
    let second = fixture.packet(2, 62, 0);
    {
        let store = Store::open(Some(temp.path())).unwrap();
        fixture.receive(&store, &first);
    }

    let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    let usage_key = {
        let usage = write.open_table(schema::INBOX_USAGE).unwrap();
        usage
            .iter()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .0
            .value()
            .to_vec()
    };
    {
        let mut usage = write.open_table(schema::INBOX_USAGE).unwrap();
        usage
            .insert(usage_key.as_slice(), [0xff_u8].as_slice())
            .unwrap();
        usage
            .insert(b"stray".as_slice(), [0xff_u8].as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let store = Store::open(Some(temp.path())).unwrap();
    let read = store.database().begin_read().unwrap();
    let usage = read.open_table(schema::INBOX_USAGE).unwrap();
    assert_eq!(usage.len().unwrap(), 1);
    drop(usage);
    drop(read);
    fixture.receive(&store, &second);
    let claims = store
        .inbox()
        .claim_pending_processing(1_000, 2_000, 10)
        .unwrap();
    assert_eq!(claims.len(), 2);
    for claim in claims {
        assert!(
            store
                .inbox()
                .mark_processed(claim.envelope.packet_id, claim.claim_generation)
                .unwrap()
        );
    }
    assert_eq!(store.inbox().compact_processed_payloads(2).unwrap(), 2);
}

#[test]
fn startup_repairs_processing_index_and_preserves_claim_order() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let claimed = fixture.packet(1, 67, 0);
    let pending = fixture.packet(2, 68, 0);
    let invite = room_invite(&fixture, 69, 70);
    let invite_body = encode_canonical_body(&invite).unwrap();
    let processed = fixture.packet_with_payload(3, 69, 0, ROOM_INVITE_CONTENT_TYPE, &invite_body);
    let processed_received_at_ms;
    {
        let store = Store::open(Some(temp.path())).unwrap();
        install_accepted_contact(&store, &fixture);
        fixture.receive(&store, &claimed);
        let claims = store
            .inbox()
            .claim_pending_processing(1_000, 2_000, 1)
            .unwrap();
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].envelope.packet_id, claimed.envelope().packet_id);
        assert_eq!(claims[0].claim_generation, 1);
        fixture.receive(&store, &pending);
        let authority_guard = fixture.authority_guard(&store);
        let outcome = store
            .inbox()
            .receive_room_invite(
                &processed,
                &authority_guard,
                &invite_body,
                3_000,
                |context| Ok(fixture.verified_receipt(context)),
            )
            .unwrap();
        assert_eq!(outcome.kind, InboxReceiveKind::NewDelivery);
        processed_received_at_ms = outcome.receipt.unsigned.received_at_ms;
        let read = store.database().begin_read().unwrap();
        let index = read.open_table(schema::INBOX_COMPACTION).unwrap();
        assert_eq!(index.len().unwrap(), 1);
        let key = compaction_index_key(processed_received_at_ms, processed.envelope().packet_id);
        assert_eq!(
            index.get(key.as_slice()).unwrap().unwrap().value(),
            encode_compaction_index_value(processed_received_at_ms, processed.envelope().packet_id)
                .as_slice()
        );
    }

    let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut index = write.open_table(schema::INBOX_PROCESSING).unwrap();
        assert_eq!(index.len().unwrap(), 3);
        let entries: Vec<_> = index
            .iter()
            .unwrap()
            .filter_map(|entry| {
                let (key, value) = entry.unwrap();
                (!is_processing_cursor_key(key.value()))
                    .then(|| (key.value().to_vec(), value.value().to_vec()))
            })
            .collect();
        assert_eq!(entries.len(), 2);
        assert!(index.remove(entries[0].0.as_slice()).unwrap().is_some());
        let mut wrong_generation = entries[1].1.clone();
        *wrong_generation.last_mut().unwrap() = wrong_generation.last().unwrap().wrapping_add(1);
        index
            .insert(entries[1].0.as_slice(), wrong_generation.as_slice())
            .unwrap();
        index
            .insert(b"stray".as_slice(), [0xff_u8].as_slice())
            .unwrap();
        let mut compaction = write.open_table(schema::INBOX_COMPACTION).unwrap();
        compaction
            .remove(
                compaction_index_key(processed_received_at_ms, processed.envelope().packet_id)
                    .as_slice(),
            )
            .unwrap();
        compaction
            .insert(b"stray".as_slice(), [0xff_u8].as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let store = Store::open(Some(temp.path())).unwrap();
    let read = store.database().begin_read().unwrap();
    let index = read.open_table(schema::INBOX_PROCESSING).unwrap();
    assert_eq!(index.len().unwrap(), 3);
    let work_packets: Vec<_> = index
        .iter()
        .unwrap()
        .filter_map(|entry| {
            let (key, _) = entry.unwrap();
            (!is_processing_cursor_key(key.value()))
                .then(|| decode_processing_index_key(key.value()).unwrap().1)
        })
        .collect();
    assert_eq!(work_packets.len(), 2);
    assert!(work_packets.contains(&pending.envelope().packet_id));
    assert!(work_packets.contains(&claimed.envelope().packet_id));
    assert!(!work_packets.contains(&processed.envelope().packet_id));
    let compaction = read.open_table(schema::INBOX_COMPACTION).unwrap();
    assert_eq!(compaction.len().unwrap(), 1);
    let key = compaction_index_key(processed_received_at_ms, processed.envelope().packet_id);
    assert_eq!(
        compaction.get(key.as_slice()).unwrap().unwrap().value(),
        encode_compaction_index_value(processed_received_at_ms, processed.envelope().packet_id)
            .as_slice()
    );
    let pending_key = processing_index_key(0, pending.envelope().packet_id);
    assert_eq!(
        index.get(pending_key.as_slice()).unwrap().unwrap().value(),
        encode_processing_index_value(ProcessingIndexValue {
            claim_generation: 0,
        })
        .as_slice()
    );
    let claimed_key = processing_index_key(2_000, claimed.envelope().packet_id);
    assert_eq!(
        index.get(claimed_key.as_slice()).unwrap().unwrap().value(),
        encode_processing_index_value(ProcessingIndexValue {
            claim_generation: 1,
        })
        .as_slice()
    );
    let processed_key = processing_index_key(0, processed.envelope().packet_id);
    assert!(index.get(processed_key.as_slice()).unwrap().is_none());
    drop(index);
    drop(read);

    let pending_claim = store
        .inbox()
        .claim_pending_processing(1_500, 3_000, 10)
        .unwrap();
    assert_eq!(pending_claim.len(), 1);
    assert_eq!(
        pending_claim[0].envelope.packet_id,
        pending.envelope().packet_id
    );
    assert_eq!(pending_claim[0].claim_generation, 1);
    let reclaimed = store
        .inbox()
        .claim_pending_processing(2_000, 4_000, 10)
        .unwrap();
    assert_eq!(reclaimed.len(), 1);
    assert_eq!(
        reclaimed[0].envelope.packet_id,
        claimed.envelope().packet_id
    );
    assert_eq!(reclaimed[0].claim_generation, 2);
}

#[test]
fn claim_rejects_processing_index_embedded_packet_misdirection_before_rewrite() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let claimed = fixture.packet(1, 70, 0);
    let pending = fixture.packet(2, 71, 0);
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.receive(&store, &claimed);
    fixture.receive(&store, &pending);
    let claims = store
        .inbox()
        .claim_pending_processing(1_000, 2_000, 10)
        .unwrap();
    assert_eq!(claims.len(), 2);
    assert!(claims.iter().all(|claim| claim.claim_generation == 1));

    let write = store.database().begin_write().unwrap();
    {
        let mut inbox = write.open_table(schema::INBOX).unwrap();
        let claimed_key = processing_index_key(2_000, claimed.envelope().packet_id);
        let pending_key = processing_index_key(2_000, pending.envelope().packet_id);
        let claimed_packet_key = packet_key(claimed.envelope().packet_id);
        let pending_packet_key = packet_key(pending.envelope().packet_id);
        let claimed_bytes = inbox
            .get(claimed_packet_key.as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        let pending_bytes = inbox
            .get(pending_packet_key.as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        assert!(
            write
                .open_table(schema::INBOX_PROCESSING)
                .unwrap()
                .get(claimed_key.as_slice())
                .unwrap()
                .is_some()
        );
        assert!(
            write
                .open_table(schema::INBOX_PROCESSING)
                .unwrap()
                .get(pending_key.as_slice())
                .unwrap()
                .is_some()
        );
        inbox
            .insert(claimed_packet_key.as_slice(), pending_bytes.as_slice())
            .unwrap();
        inbox
            .insert(pending_packet_key.as_slice(), claimed_bytes.as_slice())
            .unwrap();
    }
    write.commit().unwrap();

    let before = {
        let read = store.database().begin_read().unwrap();
        let inbox = read.open_table(schema::INBOX).unwrap();
        let rows = [&claimed, &pending].map(|packet| {
            let key = packet_key(packet.envelope().packet_id);
            inbox.get(key.as_slice()).unwrap().unwrap().value().to_vec()
        });
        let index = read.open_table(schema::INBOX_PROCESSING).unwrap();
        let index_rows = index
            .iter()
            .unwrap()
            .map(|entry| {
                let (key, value) = entry.unwrap();
                (key.value().to_vec(), value.value().to_vec())
            })
            .collect::<Vec<_>>();
        (rows, index_rows)
    };
    let error = store
        .inbox()
        .claim_pending_processing(2_000, 3_000, 10)
        .unwrap_err();
    assert!(matches!(
        error,
        InboxStoreError::Corrupt("inbox processing index packet id disagrees")
    ));
    let after = {
        let read = store.database().begin_read().unwrap();
        let inbox = read.open_table(schema::INBOX).unwrap();
        let rows = [&claimed, &pending].map(|packet| {
            let key = packet_key(packet.envelope().packet_id);
            inbox.get(key.as_slice()).unwrap().unwrap().value().to_vec()
        });
        let index = read.open_table(schema::INBOX_PROCESSING).unwrap();
        let index_rows = index
            .iter()
            .unwrap()
            .map(|entry| {
                let (key, value) = entry.unwrap();
                (key.value().to_vec(), value.value().to_vec())
            })
            .collect::<Vec<_>>();
        (rows, index_rows)
    };
    assert_eq!(after, before);
}

#[test]
fn claim_limit_one_alternates_expired_and_pending_lanes_across_restart() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let expired = fixture.packet(1, 72, 0);
    let mut pending = [
        fixture.packet(2, 73, 0),
        fixture.packet(3, 74, 0),
        fixture.packet(4, 75, 0),
    ];
    pending.sort_unstable_by_key(|packet| *packet.envelope().packet_id.as_bytes());
    let wrap = &pending[0];
    let low = &pending[1];
    let high = &pending[2];

    {
        let store = Store::open(Some(temp.path())).unwrap();
        fixture.receive(&store, &expired);
        let initial = store.inbox().claim_pending_processing(0, 10, 1).unwrap();
        assert_eq!(initial[0].envelope.packet_id, expired.envelope().packet_id);
        assert_eq!(initial[0].claim_generation, 1);
        fixture.receive(&store, low);
        fixture.receive(&store, high);
        let reclaimed = store.inbox().claim_pending_processing(10, 20, 1).unwrap();
        assert_eq!(
            reclaimed[0].envelope.packet_id,
            expired.envelope().packet_id
        );
        assert_eq!(reclaimed[0].claim_generation, 2);
    }

    let store = Store::open(Some(temp.path())).unwrap();
    let first_pending = store.inbox().claim_pending_processing(11, 100, 1).unwrap();
    assert_eq!(
        first_pending[0].envelope.packet_id,
        low.envelope().packet_id
    );
    let reclaimed = store.inbox().claim_pending_processing(20, 30, 1).unwrap();
    assert_eq!(
        reclaimed[0].envelope.packet_id,
        expired.envelope().packet_id
    );
    assert_eq!(reclaimed[0].claim_generation, 3);
    fixture.receive(&store, wrap);
    let advanced_pending = store.inbox().claim_pending_processing(21, 100, 1).unwrap();
    assert_eq!(
        advanced_pending[0].envelope.packet_id,
        high.envelope().packet_id
    );
    let reclaimed = store.inbox().claim_pending_processing(30, 40, 1).unwrap();
    assert_eq!(
        reclaimed[0].envelope.packet_id,
        expired.envelope().packet_id
    );
    assert_eq!(reclaimed[0].claim_generation, 4);
    let wrapped_pending = store.inbox().claim_pending_processing(31, 100, 1).unwrap();
    assert_eq!(
        wrapped_pending[0].envelope.packet_id,
        wrap.envelope().packet_id
    );
}

#[test]
fn replay_compaction_restart_repairs_usage_after_claim_state_growth() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let packet = fixture.packet(1, 63, 0);
    let receipt;
    {
        let store = Store::open(Some(temp.path())).unwrap();
        receipt = fixture.receive(&store, &packet);
    }
    {
        let store = Store::open(Some(temp.path())).unwrap();
        let claims = store
            .inbox()
            .claim_pending_processing(1_000, 2_000, 1)
            .unwrap();
        assert_eq!(claims.len(), 1);
        assert!(
            store
                .inbox()
                .mark_processed(claims[0].envelope.packet_id, claims[0].claim_generation)
                .unwrap()
        );
    }
    {
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(store.inbox().compact_processed_payloads(1).unwrap(), 1);
    }

    let store = Store::open(Some(temp.path())).unwrap();
    let duplicate = store
        .inbox()
        .receive(&packet, |_| {
            panic!("compacted duplicate with receipt must not process payload")
        })
        .unwrap();
    assert_eq!(duplicate.receipt, receipt);
    assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);
}

#[test]
fn compaction_repairs_lost_receipt_index_without_replaying_effects() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let packet = fixture.packet(1, 64, 0);
    let packet_id = packet.envelope().packet_id;
    let receipt;
    let store = Store::open(Some(temp.path())).unwrap();
    {
        receipt = fixture.receive(&store, &packet);
        let claims = store
            .inbox()
            .claim_pending_processing(1_000, 2_000, 1)
            .unwrap();
        assert_eq!(claims.len(), 1);
        assert!(
            store
                .inbox()
                .mark_processed(claims[0].envelope.packet_id, claims[0].claim_generation)
                .unwrap()
        );
    }

    let write = store.database().begin_write().unwrap();
    {
        let mut receipts = write.open_table(INBOX_RECEIPTS).unwrap();
        assert!(
            receipts
                .remove(packet_id.as_bytes().as_slice())
                .unwrap()
                .is_some()
        );
    }
    write.commit().unwrap();

    assert_eq!(store.inbox().compact_processed_payloads(1).unwrap(), 1);
    let read = store.database().begin_read().unwrap();
    let receipts = read.open_table(schema::INBOX_RECEIPTS).unwrap();
    assert!(
        receipts
            .get(packet_id.as_bytes().as_slice())
            .unwrap()
            .is_some()
    );
    drop(receipts);
    drop(read);
    let duplicate = store
        .inbox()
        .receive(&packet, |_| {
            panic!("compacted duplicate with repaired receipt must not process payload")
        })
        .unwrap();
    assert_eq!(duplicate.receipt, receipt);
    assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);
    drop(store);

    let store = Store::open(Some(temp.path())).unwrap();
    let duplicate = store
        .inbox()
        .receive(&packet, |_| {
            panic!("reopened compacted duplicate must not process payload")
        })
        .unwrap();
    assert_eq!(duplicate.receipt, receipt);
    assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);
}

#[test]
fn startup_rejects_missing_or_orphaned_compacted_delivery_evidence() {
    for damage in 0..5 {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        let packet = fixture.packet(1, 86 + damage, 0);
        let packet_id = packet.envelope().packet_id;
        let original_delivery_key = delivery_key(packet.envelope().delivery_id);
        let store = Store::open(Some(temp.path())).unwrap();
        fixture.receive(&store, &packet);
        let claim = store
            .inbox()
            .claim_pending_processing(1_000, 2_000, 1)
            .unwrap()
            .pop()
            .unwrap();
        assert!(
            store
                .inbox()
                .mark_processed(claim.envelope.packet_id, claim.claim_generation)
                .unwrap()
        );
        assert_eq!(store.inbox().compact_processed_payloads(1).unwrap(), 1);
        drop(store);

        let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
        let write = database.begin_write().unwrap();
        match damage {
            0 => {
                assert!(
                    write
                        .open_table(INBOX_RECEIPTS)
                        .unwrap()
                        .remove(packet_id.as_bytes().as_slice())
                        .unwrap()
                        .is_some()
                );
            }
            1 => {
                let mut receipts = write.open_table(INBOX_RECEIPTS).unwrap();
                let mut bytes = receipts
                    .get(packet_id.as_bytes().as_slice())
                    .unwrap()
                    .unwrap()
                    .value()
                    .to_vec();
                *bytes.last_mut().unwrap() ^= 1;
                receipts
                    .insert(packet_id.as_bytes().as_slice(), bytes.as_slice())
                    .unwrap();
            }
            2 => {
                assert!(
                    write
                        .open_table(schema::INBOX)
                        .unwrap()
                        .remove(original_delivery_key.as_slice())
                        .unwrap()
                        .is_some()
                );
            }
            3 => {
                let mut receipts = write.open_table(INBOX_RECEIPTS).unwrap();
                let bytes = receipts
                    .remove(packet_id.as_bytes().as_slice())
                    .unwrap()
                    .unwrap()
                    .value()
                    .to_vec();
                receipts
                    .insert(
                        PacketId::from_bytes([0xff; 32]).as_bytes().as_slice(),
                        bytes.as_slice(),
                    )
                    .unwrap();
            }
            4 => {
                let mut inbox = write.open_table(schema::INBOX).unwrap();
                let bytes = inbox
                    .remove(original_delivery_key.as_slice())
                    .unwrap()
                    .unwrap()
                    .value()
                    .to_vec();
                let mut orphan_delivery_id = *packet.envelope().delivery_id.as_bytes();
                orphan_delivery_id[0] ^= 0xff;
                assert_ne!(
                    orphan_delivery_id,
                    *packet.envelope().delivery_id.as_bytes()
                );
                inbox
                    .insert(
                        delivery_key(DeliveryId::from_bytes(orphan_delivery_id)).as_slice(),
                        bytes.as_slice(),
                    )
                    .unwrap();
            }
            _ => unreachable!(),
        }
        write.commit().unwrap();
        drop(database);

        assert!(
            matches!(Store::open(Some(temp.path())), Err(StoreError::Corrupt(_))),
            "damage case {damage} unexpectedly opened"
        );
    }
}

#[test]
fn startup_audits_receipt_allocators_after_compaction() {
    for damage in 0..5 {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        let first = fixture.packet(1, 91, 0);
        let second = fixture.packet(2, 92, 1);
        let store = Store::open(Some(temp.path())).unwrap();
        fixture.receive(&store, &first);
        fixture.receive(&store, &second);
        for claim in store
            .inbox()
            .claim_pending_processing(1_000, 2_000, 10)
            .unwrap()
        {
            assert!(
                store
                    .inbox()
                    .mark_processed(claim.envelope.packet_id, claim.claim_generation)
                    .unwrap()
            );
        }
        assert_eq!(store.inbox().compact_processed_payloads(2).unwrap(), 2);
        let allocator_key = {
            let read = store.database().begin_read().unwrap();
            let allocators = read.open_table(schema::RECEIPT_ALLOCATORS).unwrap();
            assert_eq!(allocators.len().unwrap(), 1);
            let (key, value) = allocators.iter().unwrap().next().unwrap().unwrap();
            assert_eq!(value.value(), encode_allocator(2).as_slice());
            key.value().to_vec()
        };
        drop(store);

        let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
        let write = database.begin_write().unwrap();
        let mut allocators = write.open_table(schema::RECEIPT_ALLOCATORS).unwrap();
        match damage {
            0 => {
                let mut orphan_key = allocator_key.clone();
                orphan_key[0] ^= 0xff;
                assert_ne!(orphan_key, allocator_key);
                allocators
                    .insert(orphan_key.as_slice(), encode_allocator(1).as_slice())
                    .unwrap();
            }
            1 => {
                allocators
                    .insert(
                        allocator_key.as_slice(),
                        encode_allocator(u64::MAX).as_slice(),
                    )
                    .unwrap();
            }
            2 => {
                allocators
                    .insert(allocator_key.as_slice(), encode_allocator(3).as_slice())
                    .unwrap();
            }
            3 => {
                assert!(
                    allocators
                        .remove(allocator_key.as_slice())
                        .unwrap()
                        .is_some()
                );
            }
            4 => {}
            _ => unreachable!(),
        }
        drop(allocators);
        write.commit().unwrap();
        drop(database);

        if damage < 4 {
            assert!(
                matches!(Store::open(Some(temp.path())), Err(StoreError::Corrupt(_))),
                "allocator damage case {damage} unexpectedly opened"
            );
        } else {
            let reopened = Store::open(Some(temp.path())).unwrap();
            let read = reopened.database().begin_read().unwrap();
            let allocators = read.open_table(schema::RECEIPT_ALLOCATORS).unwrap();
            assert_eq!(
                allocators
                    .get(allocator_key.as_slice())
                    .unwrap()
                    .unwrap()
                    .value(),
                encode_allocator(2).as_slice()
            );
        }
    }
}

#[test]
fn replay_compaction_restart() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let third = fixture.packet(10_000, 33, 0);
    let first = fixture.packet(1, 31, 0);
    let second = fixture.packet(100, 32, 0);
    let second_receipt;
    {
        let store = Store::open(Some(temp.path())).unwrap();
        fixture.receive(&store, &third);
        fixture.receive(&store, &first);
        second_receipt = fixture.receive(&store, &second);
        let snapshot = store
            .inbox()
            .replay_snapshot(
                fixture.sender_manifest.id_body.account_id,
                fixture.sender.device_id(),
                fixture.sender.generation(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(snapshot.highest_seen, 10_000);
        assert_eq!(snapshot.binding_count, 3);
        let claims = store
            .inbox()
            .claim_pending_processing(1_000, 2_000, 10)
            .unwrap();
        assert_eq!(claims.len(), 3);
        for claim in claims {
            assert!(
                store
                    .inbox()
                    .mark_processed(claim.envelope.packet_id, claim.claim_generation)
                    .unwrap()
            );
        }
        assert_eq!(store.inbox().compact_processed_payloads(100).unwrap(), 3);
    }

    let store = Store::open(Some(temp.path())).unwrap();
    let snapshot = store
        .inbox()
        .replay_snapshot(
            fixture.sender_manifest.id_body.account_id,
            fixture.sender.device_id(),
            fixture.sender.generation(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.highest_seen, 10_000);
    assert_eq!(snapshot.binding_count, 3);
    let duplicate = store
        .inbox()
        .receive(&second, |_| {
            panic!("compacted duplicate with receipt must not process payload")
        })
        .unwrap();
    assert_eq!(duplicate.receipt, second_receipt);
    assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);

    let conflict = fixture.packet(100, 99, 0);
    let error = store
        .inbox()
        .receive(&conflict, |context| Ok(fixture.verified_receipt(context)))
        .unwrap_err();
    assert!(matches!(error, InboxStoreError::ReplayConflict));
}

#[test]
fn replay_lifecycle_scale_12500_mixed_receive_mark_compact_restart_repair() {
    const TOTAL_PACKETS: u64 = 12_500;
    const BATCH_SIZE: usize = 100;
    const BATCH_SIZE_U64: u64 = BATCH_SIZE as u64;
    const TYPED_INTERVAL: u64 = 20;
    const LOST_RECEIPT_SEQUENCE: u64 = 6_250;
    const SAMPLE_SEQUENCES: [u64; 3] = [1, LOST_RECEIPT_SEQUENCE, TOTAL_PACKETS];

    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let typed_effects = AtomicUsize::new(0);
    let mut samples = Vec::new();
    let mut lost_receipt_packet_id = None;
    let mut store = Store::open(Some(temp.path())).unwrap();
    let template_packet = fixture.scale_packet(SAMPLE_SEQUENCES[0]);
    let template_receipt = fixture.receipt(InboxReceiveContext {
        envelope: template_packet.envelope(),
        receipt_seq: SAMPLE_SEQUENCES[0],
    });

    for batch_start in (1..=TOTAL_PACKETS).step_by(BATCH_SIZE) {
        let batch_end = (batch_start + BATCH_SIZE_U64 - 1).min(TOTAL_PACKETS);
        let mut pending_count = 0_usize;
        let mut synthetic_items = Vec::with_capacity(BATCH_SIZE);
        for sequence in batch_start..=batch_end {
            let typed = sequence % TYPED_INTERVAL == 0;
            if !typed {
                pending_count += 1;
            }
            if SAMPLE_SEQUENCES.contains(&sequence) {
                if !synthetic_items.is_empty() {
                    let sequences = synthetic_items
                        .iter()
                        .map(|(sequence, _)| *sequence)
                        .collect::<Vec<_>>();
                    let outcomes = store
                        .inbox()
                        .receive_preverified_batch_for_test(
                            std::mem::take(&mut synthetic_items)
                                .into_iter()
                                .map(|(_, item)| item)
                                .collect(),
                            &|_, kind, disposition| {
                                if kind == InboxReceiveKind::NewDelivery
                                    && disposition == InboxReceiveDisposition::Processed
                                {
                                    typed_effects.fetch_add(1, Ordering::SeqCst);
                                }
                                Ok(())
                            },
                        )
                        .unwrap();
                    for (sequence, outcome) in sequences.into_iter().zip(outcomes) {
                        assert_eq!(outcome.kind, InboxReceiveKind::NewDelivery);
                        assert_eq!(outcome.receipt.unsigned.receipt_seq, sequence);
                    }
                }
                let packet = if sequence == SAMPLE_SEQUENCES[0] {
                    template_packet.clone()
                } else {
                    fixture.scale_packet(sequence)
                };
                let outcome = if typed {
                    store
                        .inbox()
                        .receive_with_hook(
                            &packet,
                            |context| Ok(fixture.verified_receipt(context)),
                            |_| Ok(()),
                            |_| {
                                typed_effects.fetch_add(1, Ordering::SeqCst);
                                Ok(())
                            },
                        )
                        .unwrap()
                } else {
                    store
                        .inbox()
                        .receive(&packet, |context| Ok(fixture.verified_receipt(context)))
                        .unwrap()
                };
                assert_eq!(outcome.kind, InboxReceiveKind::NewDelivery);
                assert_eq!(outcome.receipt.unsigned.receipt_seq, sequence);
                if sequence == LOST_RECEIPT_SEQUENCE {
                    lost_receipt_packet_id = Some(packet.envelope().packet_id);
                }
                samples.push((packet, outcome.receipt));
            } else {
                // Lifecycle-scale rows are canonical-shaped preverified test evidence only;
                // they do not claim cryptographic packet or receipt validity.
                let envelope = fixture.scale_envelope(template_packet.envelope(), sequence);
                let receipt = fixture.scale_receipt(&template_receipt, &envelope, sequence);
                synthetic_items.push((
                    sequence,
                    TestPreverifiedInboxItem {
                        envelope,
                        receiver_account: fixture.receiver_manifest.id_body.account_id,
                        receiver_device: fixture.receiver.device_id(),
                        receiver_device_generation: fixture.receiver.generation(),
                        receipt,
                        disposition: if typed {
                            InboxReceiveDisposition::Processed
                        } else {
                            InboxReceiveDisposition::Pending
                        },
                    },
                ));
            }
        }
        if !synthetic_items.is_empty() {
            let sequences = synthetic_items
                .iter()
                .map(|(sequence, _)| *sequence)
                .collect::<Vec<_>>();
            let outcomes = store
                .inbox()
                .receive_preverified_batch_for_test(
                    synthetic_items.into_iter().map(|(_, item)| item).collect(),
                    &|_, kind, disposition| {
                        if kind == InboxReceiveKind::NewDelivery
                            && disposition == InboxReceiveDisposition::Processed
                        {
                            typed_effects.fetch_add(1, Ordering::SeqCst);
                        }
                        Ok(())
                    },
                )
                .unwrap();
            for (sequence, outcome) in sequences.into_iter().zip(outcomes) {
                assert_eq!(outcome.kind, InboxReceiveKind::NewDelivery);
                assert_eq!(outcome.receipt.unsigned.receipt_seq, sequence);
            }
        }

        {
            let read = store.database().begin_read().unwrap();
            let processing = read.open_table(schema::INBOX_PROCESSING).unwrap();
            let pending_rows = processing
                .iter()
                .unwrap()
                .filter_map(Result::ok)
                .filter(|(key, _)| !is_processing_cursor_key(key.value()))
                .count();
            let compaction = read.open_table(schema::INBOX_COMPACTION).unwrap();
            assert_eq!(
                pending_rows + compaction.len().unwrap() as usize,
                BATCH_SIZE
            );
        }
        // Activity insertion is exercised per packet. Retained-history scaling belongs to P9 and
        // is excluded from this P2 lifecycle gate.
        {
            let mut selector_prefix = Vec::with_capacity(68);
            selector_prefix
                .extend_from_slice(fixture.receiver_manifest.id_body.account_id.as_bytes());
            selector_prefix.extend_from_slice(fixture.receiver.device_id().as_bytes());
            selector_prefix.extend_from_slice(&fixture.receiver.generation().to_be_bytes());
            let write = store.database().begin_write().unwrap();
            let mut publications = write.open_table(schema::ACTIVITY_PUBLICATIONS).unwrap();
            let keys = publications
                .iter()
                .unwrap()
                .filter_map(Result::ok)
                .filter(|(key, _)| key.value().starts_with(&selector_prefix))
                .map(|(key, _)| key.value().to_vec())
                .collect::<Vec<_>>();
            for key in keys {
                assert!(publications.remove(key.as_slice()).unwrap().is_some());
            }
            drop(publications);
            write.commit().unwrap();
        }
        if batch_end == 3_000 {
            super::audit_inbox(store.database()).unwrap();
            drop(store);
            store = Store::open(Some(temp.path())).unwrap();
        }

        let claims = store
            .inbox()
            .claim_pending_processing(batch_start + 20_000, batch_start + 21_000, BATCH_SIZE)
            .unwrap();
        assert_eq!(claims.len(), pending_count);
        let marked = store
            .inbox()
            .mark_processed_batch_for_test(
                &claims
                    .iter()
                    .map(|claim| (claim.envelope.packet_id, claim.claim_generation))
                    .collect::<Vec<_>>(),
            )
            .unwrap();
        assert!(marked.into_iter().all(|updated| updated));
        if batch_end == 6_000 {
            super::audit_inbox(store.database()).unwrap();
            drop(store);
            store = Store::open(Some(temp.path())).unwrap();
        }

        if batch_start == LOST_RECEIPT_SEQUENCE - (LOST_RECEIPT_SEQUENCE - 1) % BATCH_SIZE_U64 {
            let packet_id = lost_receipt_packet_id.unwrap();
            let write = store.database().begin_write().unwrap();
            let removed_receipt_bytes = write
                .open_table(INBOX_RECEIPTS)
                .unwrap()
                .remove(packet_id.as_bytes().as_slice())
                .unwrap()
                .expect("live receipt index row must exist")
                .value()
                .len();
            let usage = apply_usage_delta(
                load_usage_in_write(&write).unwrap(),
                0,
                0,
                0,
                u64::try_from(removed_receipt_bytes).unwrap(),
            )
            .unwrap();
            store_usage_in_write(&write, usage).unwrap();
            write.commit().unwrap();
        }

        assert_eq!(
            store
                .inbox()
                .compact_processed_payloads(BATCH_SIZE)
                .unwrap(),
            BATCH_SIZE as u64
        );
        if batch_end >= LOST_RECEIPT_SEQUENCE && batch_start <= LOST_RECEIPT_SEQUENCE {
            let read = store.database().begin_read().unwrap();
            let receipts = read.open_table(schema::INBOX_RECEIPTS).unwrap();
            assert!(
                receipts
                    .get(lost_receipt_packet_id.unwrap().as_bytes().as_slice())
                    .unwrap()
                    .is_some()
            );
        }
        if batch_end == 9_000 {
            super::audit_inbox(store.database()).unwrap();
            drop(store);
            store = Store::open(Some(temp.path())).unwrap();
        }
    }

    assert_eq!(
        typed_effects.load(Ordering::SeqCst),
        (TOTAL_PACKETS / TYPED_INTERVAL) as usize
    );
    super::audit_inbox(store.database()).unwrap();
    drop(store);

    let store = Store::open(Some(temp.path())).unwrap();
    let snapshot = store
        .inbox()
        .replay_snapshot(
            fixture.sender_manifest.id_body.account_id,
            fixture.sender.device_id(),
            fixture.sender.generation(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.highest_seen, TOTAL_PACKETS);
    assert_eq!(snapshot.binding_count, TOTAL_PACKETS);
    for (packet, expected_receipt) in &samples {
        let duplicate = store
            .inbox()
            .receive_with_hook(
                packet,
                |_| panic!("compacted duplicate must not build a receipt"),
                |_| Ok(()),
                |_| panic!("compacted duplicate must not apply a payload effect"),
            )
            .unwrap();
        assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);
        assert_eq!(&duplicate.receipt, expected_receipt);
    }
    assert_eq!(
        typed_effects.load(Ordering::SeqCst),
        (TOTAL_PACKETS / TYPED_INTERVAL) as usize
    );

    let read = store.database().begin_read().unwrap();
    let inbox = read.open_table(schema::INBOX).unwrap();
    assert_eq!(inbox.len().unwrap(), TOTAL_PACKETS);
    let receipts = read.open_table(INBOX_RECEIPTS).unwrap();
    assert_eq!(receipts.len().unwrap(), TOTAL_PACKETS);
    let bindings = read.open_table(REPLAY_BINDINGS).unwrap();
    assert_eq!(bindings.len().unwrap(), TOTAL_PACKETS);
    let allocators = read.open_table(schema::RECEIPT_ALLOCATORS).unwrap();
    assert_eq!(allocators.len().unwrap(), 1);
    let (_, allocator) = allocators.iter().unwrap().next().unwrap().unwrap();
    assert_eq!(
        allocator.value(),
        encode_allocator(TOTAL_PACKETS).as_slice()
    );
    let compaction = read.open_table(schema::INBOX_COMPACTION).unwrap();
    assert_eq!(compaction.len().unwrap(), 0);
    let processing = read.open_table(schema::INBOX_PROCESSING).unwrap();
    assert_eq!(
        processing
            .iter()
            .unwrap()
            .filter_map(Result::ok)
            .filter(|(key, _)| !is_processing_cursor_key(key.value()))
            .count(),
        0
    );
}

fn replay_authoritative_bytes(read: &redb::ReadTransaction) -> u64 {
    let states = read.open_table(schema::REPLAY).unwrap();
    let state_bytes = states
        .iter()
        .unwrap()
        .map(|entry| {
            let (_, value) = entry.unwrap();
            u64::try_from(value.value().len()).unwrap()
        })
        .sum::<u64>();
    let bindings = read.open_table(REPLAY_BINDINGS).unwrap();
    let binding_bytes = bindings
        .iter()
        .unwrap()
        .map(|entry| {
            let (_, value) = entry.unwrap();
            u64::try_from(value.value().len()).unwrap()
        })
        .sum::<u64>();
    state_bytes + binding_bytes
}

#[test]
fn replay_usage_counters_track_exact_sender_binding_and_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(temp.path())).unwrap();

    fixture.receive(&store, &fixture.packet(1, 111, 0));
    let first = {
        let read = store.database().begin_read().unwrap();
        let usage = load_replay_usage_in_read(&read).unwrap();
        assert_eq!(usage.sender_rows, 1);
        assert_eq!(usage.binding_rows, 1);
        assert_eq!(usage.total_bytes, replay_authoritative_bytes(&read));
        usage
    };

    fixture.receive(&store, &fixture.packet(2, 112, 0));
    let read = store.database().begin_read().unwrap();
    let usage = load_replay_usage_in_read(&read).unwrap();
    assert_eq!(usage.sender_rows, first.sender_rows);
    assert_eq!(usage.binding_rows, first.binding_rows + 1);
    assert!(usage.total_bytes > first.total_bytes);
    assert_eq!(usage.total_bytes, replay_authoritative_bytes(&read));
}

#[test]
fn replay_usage_restart_repairs_stray_and_corrupt_singleton_rows() {
    for damage in 0..2 {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        let store = Store::open(Some(temp.path())).unwrap();
        fixture.receive(&store, &fixture.packet(1, 113 + damage, 0));
        let path = store.database_path();
        drop(store);

        let database = redb::Database::open(&path).unwrap();
        let write = database.begin_write().unwrap();
        let mut usage = write.open_table(REPLAY_USAGE).unwrap();
        match damage {
            0 => {
                let stray = [0_u8; 26];
                usage.insert(b"stray".as_slice(), stray.as_slice()).unwrap();
            }
            1 => {
                usage
                    .insert(b"global".as_slice(), [0_u8].as_slice())
                    .unwrap();
            }
            _ => unreachable!(),
        }
        drop(usage);
        write.commit().unwrap();
        drop(database);

        let reopened = Store::open(Some(temp.path())).unwrap();
        let read = reopened.database().begin_read().unwrap();
        let usage = load_replay_usage_in_read(&read).unwrap();
        assert_eq!(usage.sender_rows, 1);
        assert_eq!(usage.binding_rows, 1);
        assert_eq!(usage.total_bytes, replay_authoritative_bytes(&read));
    }
}

#[test]
fn replay_usage_audit_rejects_validly_encoded_counter_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.receive(&store, &fixture.packet(1, 115, 0));

    let write = store.database().begin_write().unwrap();
    let mut usage = write.open_table(REPLAY_USAGE).unwrap();
    let mut mismatch = [0_u8; 26];
    mismatch[..2].copy_from_slice(&1_u16.to_be_bytes());
    usage
        .insert(b"global".as_slice(), mismatch.as_slice())
        .unwrap();
    drop(usage);
    write.commit().unwrap();

    assert!(matches!(
        super::audit_inbox(store.database()),
        Err(StoreError::Corrupt(
            "replay usage disagrees with authoritative rows"
        ))
    ));
}

fn encode_replay_usage(sender_rows: u64, binding_rows: u64, total_bytes: u64) -> [u8; 26] {
    let mut encoded = [0_u8; 26];
    encoded[..2].copy_from_slice(&1_u16.to_be_bytes());
    encoded[2..10].copy_from_slice(&sender_rows.to_be_bytes());
    encoded[10..18].copy_from_slice(&binding_rows.to_be_bytes());
    encoded[18..].copy_from_slice(&total_bytes.to_be_bytes());
    encoded
}

fn store_replay_usage(store: &Store, encoded: &[u8]) {
    let write = store.database().begin_write().unwrap();
    write
        .open_table(REPLAY_USAGE)
        .unwrap()
        .insert(b"global".as_slice(), encoded)
        .unwrap();
    write.commit().unwrap();
}

fn replay_table_rows(
    read: &redb::ReadTransaction,
    table: TableDefinition<&[u8], &[u8]>,
) -> Vec<(Vec<u8>, Vec<u8>)> {
    read.open_table(table)
        .unwrap()
        .iter()
        .unwrap()
        .map(|entry| {
            let (key, value) = entry.unwrap();
            (key.value().to_vec(), value.value().to_vec())
        })
        .collect()
}

fn replay_quota_snapshot(
    store: &Store,
) -> (
    Vec<(Vec<u8>, Vec<u8>)>,
    Vec<(Vec<u8>, Vec<u8>)>,
    Vec<(Vec<u8>, Vec<u8>)>,
) {
    let read = store.database().begin_read().unwrap();
    (
        replay_table_rows(&read, schema::REPLAY),
        replay_table_rows(&read, REPLAY_BINDINGS),
        replay_table_rows(&read, REPLAY_USAGE),
    )
}

#[test]
fn replay_usage_sender_count_overflow_rejects_new_binding_without_mutation() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(temp.path())).unwrap();
    store_replay_usage(&store, &encode_replay_usage(u64::MAX, 0, 0));
    let before = replay_quota_snapshot(&store);

    let error = store
        .inbox()
        .receive(&fixture.packet(1, 116, 0), |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap_err();
    assert!(matches!(error, InboxStoreError::ReplayCountQuotaExceeded));
    assert_eq!(replay_quota_snapshot(&store), before);
}

#[test]
fn replay_usage_binding_count_overflow_rejects_new_binding_without_mutation() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(temp.path())).unwrap();
    store_replay_usage(&store, &encode_replay_usage(0, u64::MAX, 0));
    let before = replay_quota_snapshot(&store);

    let error = store
        .inbox()
        .receive(&fixture.packet(1, 117, 0), |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap_err();
    assert!(matches!(error, InboxStoreError::ReplayBindingQuotaExceeded));
    assert_eq!(replay_quota_snapshot(&store), before);
}

#[test]
fn replay_usage_byte_count_overflow_rejects_new_binding_without_mutation() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(temp.path())).unwrap();
    store_replay_usage(&store, &encode_replay_usage(0, 0, u64::MAX));
    let before = replay_quota_snapshot(&store);

    let error = store
        .inbox()
        .receive(&fixture.packet(1, 118, 0), |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap_err();
    assert!(matches!(error, InboxStoreError::ReplayByteQuotaExceeded));
    assert_eq!(replay_quota_snapshot(&store), before);
}

#[test]
fn replay_usage_underflow_against_existing_state_rejects_without_mutation() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.receive(&store, &fixture.packet(1, 119, 0));
    store_replay_usage(&store, &encode_replay_usage(1, 1, 0));
    let before = replay_quota_snapshot(&store);

    let error = store
        .inbox()
        .receive(&fixture.packet(2, 120, 0), |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap_err();
    assert!(matches!(error, InboxStoreError::Corrupt(_)));
    assert_eq!(replay_quota_snapshot(&store), before);
}

#[test]
fn recipient_sequence_gaps_do_not_exhaust_replay_state() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(temp.path())).unwrap();

    for index in 1..=70_u64 {
        let packet = fixture.packet(index * 100, index as u8, 0);
        let outcome = store
            .inbox()
            .receive(&packet, |context| Ok(fixture.verified_receipt(context)))
            .unwrap();
        assert_eq!(outcome.kind, InboxReceiveKind::NewDelivery);
    }

    let snapshot = store
        .inbox()
        .replay_snapshot(
            fixture.sender_manifest.id_body.account_id,
            fixture.sender.device_id(),
            fixture.sender.generation(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.highest_seen, 7_000);
    assert_eq!(snapshot.binding_count, 70);
}

#[test]
fn delivery_id_is_bound_to_sender_and_recipient_direction() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.receive(&store, &fixture.packet(1, 44, 0));

    let other_sender = DeviceKeyBundle::generate(1, &mut PatternEntropy(90)).unwrap();
    let other_manifest = manifest(AccountId::from_bytes([9; 32]), 1, &[&other_sender]);
    let envelope = encrypt_packet(
        &other_sender,
        &other_manifest,
        &fixture.receiver_manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([44; 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: 1_100,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        b"other sender",
        &mut PatternEntropy(110),
    )
    .unwrap();
    let verified = decrypt_verified_packet(
        &fixture.receiver,
        &fixture.receiver_manifest,
        &other_manifest,
        &envelope,
        10_000,
    )
    .unwrap()
    .0;
    let error = store
        .inbox()
        .receive(&verified, |context| Ok(fixture.verified_receipt(context)))
        .unwrap_err();
    assert!(matches!(error, InboxStoreError::DeliveryConflict));
}

#[test]
fn startup_audit_rejects_missing_replay_binding() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    {
        let store = Store::open(Some(temp.path())).unwrap();
        fixture.receive(&store, &fixture.packet(1, 51, 0));
    }

    let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut bindings = write.open_table(REPLAY_BINDINGS).unwrap();
        let mut key = [0_u8; 76];
        key[..32].copy_from_slice(fixture.sender_manifest.id_body.account_id.as_bytes());
        key[32..64].copy_from_slice(fixture.sender.device_id().as_bytes());
        key[64..68].copy_from_slice(&fixture.sender.generation().to_be_bytes());
        key[68..].copy_from_slice(&1_u64.to_be_bytes());
        assert!(bindings.remove(key.as_slice()).unwrap().is_some());
    }
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::Corrupt("replay sender state has no bindings"))
    ));
}

fn manifest(
    account_id: AccountId,
    generation: u32,
    devices: &[&DeviceKeyBundle],
) -> DeviceManifest {
    let mut entries: Vec<_> = devices
        .iter()
        .map(|device| ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes(*device.device_id().as_bytes()),
        })
        .collect();
    entries.sort_unstable_by_key(|entry| entry.device_id);
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(entries).unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([generation as u8; 32]),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}
