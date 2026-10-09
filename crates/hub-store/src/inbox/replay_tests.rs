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
        RESERVED_TYPED_BYTES, RESERVED_TYPED_ROWS, admission_limits, enforce_usage_limits,
    },
};
use crate::{
    InboxReceiveContext, InboxReceiveKind, InboxStoreError, MESSAGE_ARCHIVE_CONTENT_TYPE, Store,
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
    device_sync::SyncHeads,
    document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::GovernanceRefs,
    ids::{
        AccountId, DeliveryId, FriendRequestId, IrohEndpointId, MailboxInboxId, ManifestId,
        PacketId, RelationshipEventId,
    },
    limits::{PACKET_BODY_BYTES, RECEIPT_BODY_BYTES},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
    },
    packet::{PacketCiphertext, PacketEnvelope},
    receipt::{Receipt, ReceiptUnsigned},
    relationship_store::RelationshipQuarantineFrontier,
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
                ext: Default::default(),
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
        space_directory: BoundedVec::new(Vec::new()).unwrap(),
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
    crate::account_view::put_trusted_checkpoint_for_test(store, &checkpoint);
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
    assert_eq!(recovered, Some(expected.clone()));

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
    // A different packet ID cannot borrow the other retained packet's receipt:
    // its sender/sequence binding differs before indexed evidence is consulted.
    assert_eq!(
        reopened
            .inbox()
            .lookup_authoritative_receipt_for_exact_envelope(
                &altered_id,
                fixture.receiver_manifest.id_body.account_id,
                fixture.receiver.device_id(),
                fixture.receiver.generation(),
            )
            .unwrap(),
        None
    );
    assert_eq!(
        reopened
            .inbox()
            .lookup_authoritative_receipt(&packet)
            .unwrap(),
        Some(expected)
    );
    assert!(
        reopened
            .inbox()
            .lookup_authoritative_receipt(&second)
            .unwrap()
            .is_some()
    );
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
                ext: Default::default(),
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

    // R-STORE-3 phase 2: the deferred audit after the open rebuilds the derived rows.
    let store = Store::open(Some(temp.path())).unwrap();
    store.run_deferred_audits();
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
    let text = b"processed on receipt";
    let processed = fixture.packet_with_payload(3, 69, 0, MESSAGE_ARCHIVE_CONTENT_TYPE, text);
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
            .receive_text_message(
                &processed,
                &authority_guard,
                &fixture.receiver,
                text,
                3_000,
                &mut PatternEntropy(71),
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

    // R-STORE-3 phase 2: the deferred audit after the open rebuilds the derived rows.
    let store = Store::open(Some(temp.path())).unwrap();
    store.run_deferred_audits();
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
            Store::open(Some(temp.path()))
                .unwrap()
                .run_deferred_audits()
                .iter()
                .any(|finding| finding.state == crate::StoreTableState::Degraded),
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

        // An allocator may run ahead of the receipt evidence, and a receiver may keep one with
        // no binding left (R-FRIEND-5 prunes bindings and forgets refused deliveries); one that
        // falls behind, is exhausted or is missing is still reported.
        let degraded = Store::open(Some(temp.path()))
            .unwrap()
            .run_deferred_audits()
            .iter()
            .any(|finding| {
                finding.table == "inbox" && finding.state == crate::StoreTableState::Degraded
            });
        assert_eq!(
            degraded,
            matches!(damage, 1 | 3),
            "allocator damage case {damage}"
        );
        if damage == 4 {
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
    // All within the sender's replay window, so their bindings outlive compaction.
    let third = fixture.packet(10_000, 33, 0);
    let first = fixture.packet(9_000, 31, 0);
    let second = fixture.packet(9_100, 32, 0);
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

    let conflict = fixture.packet(9_100, 99, 0);
    let error = store
        .inbox()
        .receive(&conflict, |context| Ok(fixture.verified_receipt(context)))
        .unwrap_err();
    assert!(matches!(error, InboxStoreError::ReplayConflict));
}

#[test]
fn replay_lifecycle_21000_compacted_packets_keep_full_live_capacity_window_receipts_and_bounded_activity()
 {
    let live_limit = super::usage::test_live_byte_limit(256 * 1024);
    const TOTAL_PACKETS: u64 = 21_000;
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
            assert!(removed_receipt_bytes > 0);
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
    // R01/ADR0056: compacted generic receipt evidence ends with its replay window.
    assert_eq!(snapshot.binding_count, super::repository::REPLAY_WINDOW);
    for (packet, expected_receipt) in &samples {
        if packet.envelope().packet_seq <= TOTAL_PACKETS - super::repository::REPLAY_WINDOW {
            assert!(
                store
                    .inbox()
                    .lookup_receipt(packet.envelope().packet_id)
                    .unwrap()
                    .is_none()
            );
            assert!(
                store
                    .inbox()
                    .lookup_authoritative_receipt(packet)
                    .unwrap()
                    .is_none()
            );
        } else {
            let duplicate = store
                .inbox()
                .receive_with_hook(
                    packet,
                    |_| panic!("retained duplicate must not build a receipt"),
                    |_| Ok(()),
                    |_| panic!("retained duplicate must not apply a payload effect"),
                )
                .unwrap();
            assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);
            assert_eq!(&duplicate.receipt, expected_receipt);
        }
    }
    assert_eq!(
        typed_effects.load(Ordering::SeqCst),
        (TOTAL_PACKETS / TYPED_INTERVAL) as usize
    );

    let read = store.database().begin_read().unwrap();
    let inbox = read.open_table(schema::INBOX).unwrap();
    assert_eq!(inbox.len().unwrap(), super::repository::REPLAY_WINDOW);
    let receipts = read.open_table(INBOX_RECEIPTS).unwrap();
    assert_eq!(receipts.len().unwrap(), super::repository::REPLAY_WINDOW);
    let bindings = read.open_table(REPLAY_BINDINGS).unwrap();
    assert_eq!(bindings.len().unwrap(), super::repository::REPLAY_WINDOW);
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
    drop(processing);
    drop(compaction);
    drop(allocator);
    drop(allocators);
    drop(bindings);
    drop(receipts);
    drop(inbox);
    let live = super::usage::load_usage_in_read(&read).unwrap();
    assert_eq!(live.packet_rows, 0);
    assert_eq!(live.total_bytes, 0);
    let (metadata, complete) = super::retention::snapshot_for_test(&read);
    assert!(complete);
    assert_eq!(metadata[0], super::repository::REPLAY_WINDOW);
    assert_eq!(metadata[3], 0);
    assert!(metadata[2] > 256 * 1024);
    eprintln!(
        "R01 live_bytes={} window_receipts={} metadata_bytes={} proof_receipts={}",
        live.total_bytes, metadata[0], metadata[2], metadata[3]
    );
    let display = super::activity_receipts::snapshot(&read);
    assert!(display[0] <= crate::MAX_PACKET_ACTIVITY_ROWS);
    assert_eq!(
        display[0],
        crate::MAX_PACKET_ACTIVITY_ROWS - super::repository::REPLAY_WINDOW
    );
    drop(read);
    assert!(
        store
            .inbox()
            .lookup_activity_display_receipt(samples[0].0.envelope().packet_id)
            .unwrap()
            .is_none(),
        "activity eviction retained an unreferenced display copy"
    );
    let display_receipt = store
        .inbox()
        .lookup_activity_display_receipt(samples[1].0.envelope().packet_id)
        .unwrap()
        .unwrap();
    assert_eq!(display_receipt, samples[1].1);
    verify_receipt_for_manifest(&display_receipt, &fixture.receiver_manifest).unwrap();
    assert!(
        store
            .inbox()
            .lookup_authoritative_receipt(&samples[0].0)
            .unwrap()
            .is_none()
    );
    let payload = vec![41u8; 20 * 1024];
    let first = fixture.packet_with_payload(
        TOTAL_PACKETS + 1,
        201,
        0,
        "application/octet-stream",
        &payload,
    );
    let first_outcome = store
        .inbox()
        .receive(&first, |context| Ok(fixture.verified_receipt(context)))
        .unwrap();
    let read = store.database().begin_read().unwrap();
    let first_bytes = super::usage::load_usage_in_read(&read).unwrap().total_bytes;
    drop(read);
    live_limit.set(first_bytes * 4);
    for index in 2..=4 {
        let packet = fixture.packet_with_payload(
            TOTAL_PACKETS + index,
            200 + index as u8,
            0,
            "application/octet-stream",
            &payload,
        );
        fixture.receive(&store, &packet);
    }
    let read = store.database().begin_read().unwrap();
    assert_eq!(
        super::usage::load_usage_in_read(&read).unwrap().total_bytes,
        first_bytes * 4
    );
    drop(read);
    let overflow = fixture.packet_with_payload(
        TOTAL_PACKETS + 5,
        205,
        0,
        "application/octet-stream",
        &payload,
    );
    assert!(matches!(
        store
            .inbox()
            .receive(&overflow, |context| Ok(fixture.verified_receipt(context))),
        Err(InboxStoreError::ByteQuotaExceeded)
    ));
    let claims = store
        .inbox()
        .claim_pending_processing(40_000, 50_000, 100)
        .unwrap();
    for claim in claims {
        assert!(
            store
                .inbox()
                .mark_processed(claim.envelope.packet_id, claim.claim_generation)
                .unwrap()
        );
    }
    assert_eq!(store.inbox().compact_processed_payloads(100).unwrap(), 4);
    fixture.receive(&store, &overflow);
    assert!(first_outcome.receipt.unsigned.receipt_seq > TOTAL_PACKETS);
    // R02/ADR0056: these two conflicting envelopes are genuinely signed and
    // decrypted by the fixture, unlike the bulk lifecycle-shaped rows above.
    // Retained sequence evidence rejects substitution; a pruned generic
    // sequence has no lifetime conflict proof or stale-sequence rejection floor.
    let substitutions = AtomicUsize::new(0);
    let retained_conflict = fixture.packet(TOTAL_PACKETS, 241, 0);
    assert_ne!(
        retained_conflict.envelope().packet_id,
        samples[2].0.envelope().packet_id
    );
    assert_ne!(
        retained_conflict.envelope().delivery_id,
        samples[2].0.envelope().delivery_id
    );
    assert_ne!(
        retained_conflict.envelope().device_signature,
        samples[2].0.envelope().device_signature
    );
    assert!(matches!(
        store.inbox().receive_with_hook(
            &retained_conflict,
            |_| panic!("retained equivocation must not build a receipt"),
            |_| Ok(()),
            |_| {
                substitutions.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        ),
        Err(InboxStoreError::ReplayConflict)
    ));
    assert_eq!(substitutions.load(Ordering::SeqCst), 0);
    let pruned_conflict = fixture.packet(SAMPLE_SEQUENCES[0], 242, 0);
    assert_ne!(
        pruned_conflict.envelope().packet_id,
        samples[0].0.envelope().packet_id
    );
    assert_ne!(
        pruned_conflict.envelope().delivery_id,
        samples[0].0.envelope().delivery_id
    );
    assert_ne!(
        pruned_conflict.envelope().device_signature,
        samples[0].0.envelope().device_signature
    );
    assert_eq!(
        pruned_conflict.envelope().from_account,
        samples[0].0.envelope().from_account
    );
    assert_eq!(
        pruned_conflict.envelope().from_device,
        samples[0].0.envelope().from_device
    );
    assert_eq!(
        pruned_conflict.envelope().from_device_generation,
        samples[0].0.envelope().from_device_generation
    );
    let accepted = store
        .inbox()
        .receive_with_hook(
            &pruned_conflict,
            |context| Ok(fixture.verified_receipt(context)),
            |_| Ok(()),
            |_| {
                substitutions.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(accepted.kind, InboxReceiveKind::NewDelivery);
    assert_eq!(substitutions.load(Ordering::SeqCst), 1);
    let duplicate = store
        .inbox()
        .receive_with_hook(
            &pruned_conflict,
            |_| panic!("present exact evidence must recover its receipt"),
            |_| Ok(()),
            |_| panic!("present duplicate must not reapply"),
        )
        .unwrap();
    assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);
    assert_eq!(duplicate.receipt, accepted.receipt);
    assert_eq!(substitutions.load(Ordering::SeqCst), 1);
    let snapshot = store
        .inbox()
        .replay_snapshot(
            fixture.sender_manifest.id_body.account_id,
            fixture.sender.device_id(),
            fixture.sender.generation(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.highest_seen, TOTAL_PACKETS + 5);
    assert_eq!(store.inbox().compact_processed_payloads(1).unwrap(), 1);
    assert!(
        store
            .inbox()
            .lookup_authoritative_receipt(&pruned_conflict)
            .unwrap()
            .is_none(),
        "generic receipt leaves with the compacted out-of-window binding; it has no class3 source pin"
    );
    super::audit_inbox(store.database()).unwrap();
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
        reopened.run_deferred_audits();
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

/// R-FRIEND-5: no global count refuses a sender. More senders than the removed cap of 10,000,
/// seeded directly, leave a new sender admitted.
#[test]
fn a_flood_of_distinct_senders_leaves_a_new_sender_admitted() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(temp.path())).unwrap();
    let write = store.database().begin_write().unwrap();
    {
        let mut states = write.open_table(schema::REPLAY).unwrap();
        let state = super::codec::encode_replay(&super::repository::ReplayState {
            highest_seen: 1,
            binding_count: 1,
        })
        .unwrap();
        for index in 0..10_001_u32 {
            let mut key = [7_u8; 68];
            key[..4].copy_from_slice(&index.to_be_bytes());
            states.insert(key.as_slice(), state.as_slice()).unwrap();
        }
    }
    write.commit().unwrap();

    let outcome = store
        .inbox()
        .receive(&fixture.packet(1, 116, 0), |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    assert_eq!(outcome.kind, InboxReceiveKind::NewDelivery);
}

/// R-FRIEND-5, R-STORE-5: a delivery refused in its own transaction leaves no replay row and no
/// activity record or permanent receipt. A repeat is decided anew.
#[test]
fn a_refused_delivery_keeps_no_packet_binding_receipt_or_activity_and_can_be_decided_again() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(temp.path())).unwrap();
    let packet = fixture.packet(1, 117, 0);
    let receipt = fixture.receive(&store, &packet);
    let write = store.database().begin_write().unwrap();
    super::forget_refused_delivery_in_write(&write, packet.envelope()).unwrap();
    write.commit().unwrap();

    {
        let read = store.database().begin_read().unwrap();
        assert_eq!(read.open_table(schema::REPLAY).unwrap().len().unwrap(), 0);
        assert_eq!(read.open_table(REPLAY_BINDINGS).unwrap().len().unwrap(), 0);
    }
    assert_eq!(
        store
            .packet_activity()
            .count(receipt.unsigned.receiver_account)
            .unwrap(),
        0
    );
    assert!(
        store
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap()
            .is_none()
    );
    let repeat = store
        .inbox()
        .receive(&packet, |context| Ok(fixture.verified_receipt(context)))
        .unwrap();
    assert_eq!(repeat.kind, InboxReceiveKind::NewDelivery);
    assert!(repeat.receipt.unsigned.receipt_seq > receipt.unsigned.receipt_seq);
    super::audit_inbox(store.database()).unwrap();
}

/// P-ACCOUNT-LOG AL2: a new delivery writes its activity row in the receipt's transaction, at
/// the receipt's time and with this device as its author; a duplicate writes none.
#[test]
fn inbox_receipt_writes_one_activity_row() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(temp.path())).unwrap();
    let packet = fixture.packet(1, 118, 0);
    let receipt = fixture.receive(&store, &packet);
    let repeat = store
        .inbox()
        .receive(&packet, |context| Ok(fixture.verified_receipt(context)))
        .unwrap();
    assert_eq!(repeat.kind, InboxReceiveKind::DuplicateDelivery);

    let account = receipt.unsigned.receiver_account;
    let page = store.packet_activity().page(account, None, 10).unwrap();
    assert_eq!(page.records.len(), 1);
    assert!(!page.has_more);
    let row = &page.records[0];
    let envelope = packet.envelope();
    assert_eq!(row.direction, hub_core::wire::ActivityDirection::RECEIVED);
    assert_eq!(row.author_device_id, receipt.unsigned.receiving_device);
    assert_eq!(
        row.author_device_generation,
        receipt.unsigned.receiving_device_generation
    );
    assert_eq!(row.peer_account, envelope.from_account);
    assert_eq!(row.delivery_id, envelope.delivery_id);
    assert_eq!(row.packet_id, envelope.packet_id);
    assert_eq!(row.created_at_ms, receipt.unsigned.received_at_ms);
    assert_eq!(row.packet_kind, envelope.kind);
    assert_eq!(store.packet_activity().count(account).unwrap(), 1);
}

/// P-ACCOUNT-LOG AL2: schema 81 fills the activity index of a schema-80 store from its outbox
/// deliveries and inbox receipts, newest first, exactly as the writers would have.
#[test]
fn migration_backfills_activity_from_outbox_and_inbox() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let account = fixture.receiver_manifest.id_body.account_id;
    let store = Store::open(Some(temp.path())).unwrap();
    install_accepted_contact(&store, &fixture);
    fixture.receive(&store, &fixture.packet(1, 119, 0));
    fixture.receive(&store, &fixture.packet(2, 120, 0));
    store
        .outbox()
        .enqueue_new(
            crate::SenderSelector {
                account_id: account,
                device_id: fixture.receiver.device_id(),
                device_generation: fixture.receiver.generation(),
            },
            fixture.sender_account,
            &mut PatternEntropy(121),
            |allocation, entropy| {
                hub_crypto::encrypt_packet_with_nonce(
                    &fixture.receiver,
                    &fixture.receiver_manifest,
                    &fixture.sender_manifest,
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: 5_000,
                        expires_at_ms: None,
                        kind: PacketKind::GENERIC,
                        content_type: ContentType::new("text/plain".to_owned()).unwrap(),
                        schema_version: 1,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    b"sent before the upgrade",
                    entropy,
                )
            },
        )
        .unwrap();
    let written = store.packet_activity().page(account, None, 10).unwrap();
    assert_eq!(written.records.len(), 3);
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    crate::schema_init::rewind_in_write(&write, 80);
    write.commit().unwrap();
    drop(database);

    let store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        store.schema_version().unwrap(),
        crate::CURRENT_SCHEMA_VERSION
    );
    assert_eq!(
        store.packet_activity().page(account, None, 10).unwrap(),
        written
    );
    assert_eq!(store.packet_activity().count(account).unwrap(), 3);
    crate::local_packet_activity::audit(store.database()).unwrap();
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

    assert!(
        Store::open(Some(temp.path()))
            .unwrap()
            .run_deferred_audits()
            .iter()
            .any(|finding| finding.state == crate::StoreTableState::Degraded)
    );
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

#[test]
fn schema_101_retention_upgrade_rolls_back_then_backfills_orphans_and_retries_only_ambiguous_delivery()
 {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(temp.path())).unwrap();
    let old = fixture.packet(1, 181, 0);
    let old_receipt = fixture.receive(&store, &old);
    let saved_delivery = {
        let read = store.database().begin_read().unwrap();
        read.open_table(schema::INBOX)
            .unwrap()
            .get(delivery_key(old.envelope().delivery_id).as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec()
    };
    let claims = store
        .inbox()
        .claim_pending_processing(10_000, 20_000, 100)
        .unwrap();
    for claim in claims {
        assert!(
            store
                .inbox()
                .mark_processed(claim.envelope.packet_id, claim.claim_generation)
                .unwrap()
        );
    }
    assert_eq!(store.inbox().compact_processed_payloads(100).unwrap(), 1);
    let high = fixture.packet(super::repository::REPLAY_WINDOW + 2, 182, 0);
    fixture.receive(&store, &high);
    let claims = store
        .inbox()
        .claim_pending_processing(10_000, 20_000, 100)
        .unwrap();
    for claim in claims {
        assert!(
            store
                .inbox()
                .mark_processed(claim.envelope.packet_id, claim.claim_generation)
                .unwrap()
        );
    }
    assert_eq!(store.inbox().compact_processed_payloads(100).unwrap(), 1);
    let database_path = store.database_path().to_path_buf();
    drop(store);
    // Exact schema101 encodings from genuinely received packets: old transport
    // metadata outlived its replay binding in that schema, without a live payload.
    let database = redb::Database::create(&database_path).unwrap();
    let write = database.begin_write().unwrap();
    crate::schema_init::rewind_in_write(&write, 101);
    let encoded = super::codec::encode_receipt_bytes(
        &hub_core::codec::encode_canonical_body(&old_receipt).unwrap(),
        super::codec::derive_envelope_commitment(old.envelope()).unwrap(),
    )
    .unwrap();
    write
        .open_table(schema::INBOX_RECEIPTS)
        .unwrap()
        .insert(
            old.envelope().packet_id.as_bytes().as_slice(),
            encoded.as_slice(),
        )
        .unwrap();
    write
        .open_table(schema::INBOX)
        .unwrap()
        .insert(
            delivery_key(old.envelope().delivery_id).as_slice(),
            saved_delivery.as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
    drop(database);
    crate::schema_init::fail_next_migration();
    assert!(Store::open(Some(temp.path())).is_err());
    let database = redb::Database::create(&database_path).unwrap();
    {
        let read = database.begin_read().unwrap();
        assert_eq!(
            read.open_table(schema::META)
                .unwrap()
                .get(schema::SCHEMA_VERSION_KEY)
                .unwrap()
                .unwrap()
                .value(),
            101
        );
        assert_eq!(
            read.open_table(schema::INBOX_RECEIPTS)
                .unwrap()
                .get(old.envelope().packet_id.as_bytes().as_slice())
                .unwrap()
                .unwrap()
                .value(),
            encoded.as_slice()
        );
    }
    drop(database);
    let store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        store.schema_version().unwrap(),
        crate::schema_init::CURRENT_SCHEMA_VERSION
    );
    let read = store.database().begin_read().unwrap();
    let usage = super::usage::load_usage_in_read(&read).unwrap();
    assert_eq!(usage.packet_rows, 0);
    assert_eq!(usage.total_bytes, 0);
    assert!(super::retention::pending_in_read(&read).unwrap());
    drop(read);
    assert!(
        store
            .inbox()
            .lookup_authoritative_receipt(&old)
            .unwrap()
            .is_none(),
        "legacy orphan receipt became authoritative"
    );
    let same_delivery = fixture.packet(super::repository::REPLAY_WINDOW + 3, 181, 1);
    assert!(matches!(
        store.inbox().receive(&same_delivery, |_| panic!(
            "backfill ambiguity must not sign a receipt"
        )),
        Err(InboxStoreError::RetentionBackfillPending)
    ));
    let unrelated = fixture.packet(super::repository::REPLAY_WINDOW + 4, 183, 0);
    fixture.receive(&store, &unrelated); // fresh IDs do not wait for unrelated historical metadata.
    for _ in 0..16 {
        let read = store.database().begin_read().unwrap();
        let pending = super::retention::pending_in_read(&read).unwrap();
        drop(read);
        if !pending {
            break;
        }
        store.inbox().compact_processed_payloads(100).unwrap();
    }
    let read = store.database().begin_read().unwrap();
    assert!(!super::retention::pending_in_read(&read).unwrap());
    drop(read);
    assert!(
        store
            .inbox()
            .lookup_receipt(old.envelope().packet_id)
            .unwrap()
            .is_none()
    );
    let accepted = store
        .inbox()
        .receive(&same_delivery, |context| {
            Ok(fixture.verified_receipt(context))
        })
        .unwrap();
    assert_eq!(accepted.kind, InboxReceiveKind::NewDelivery);
    assert!(accepted.receipt.unsigned.receipt_seq > old_receipt.unsigned.receipt_seq);
    let duplicate = store
        .inbox()
        .receive(&same_delivery, |_| {
            panic!("retained receipt must be reused")
        })
        .unwrap();
    assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);
    assert_eq!(duplicate.receipt, accepted.receipt);
    super::audit_inbox(store.database()).unwrap();
    // A corrupt derived header resets only cache indexes, boundedly. Signed
    // receipt/payload/replay evidence remains available throughout and across open.
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::INBOX_RETENTION)
        .unwrap()
        .insert(b"usage".as_slice(), &[99u8][..])
        .unwrap();
    write.commit().unwrap();
    drop(store);
    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .inbox()
            .lookup_authoritative_receipt(&same_delivery)
            .unwrap(),
        Some(accepted.receipt)
    );
    for _ in 0..16 {
        let read = reopened.database().begin_read().unwrap();
        let pending = super::retention::pending_in_read(&read).unwrap();
        drop(read);
        if !pending {
            break;
        }
        reopened.inbox().compact_processed_payloads(100).unwrap();
    }
    let read = reopened.database().begin_read().unwrap();
    assert!(!super::retention::pending_in_read(&read).unwrap());
    drop(read);
    super::audit_inbox(reopened.database()).unwrap();
}

fn retention_cursor(store: &Store) -> Vec<u8> {
    let read = store.database().begin_read().unwrap();
    read.open_table(schema::INBOX_RETENTION)
        .unwrap()
        .get(b"cursor".as_slice())
        .unwrap()
        .unwrap()
        .value()
        .to_vec()
}

#[test]
fn delivery_sweep_reads_replay_bindings_before_dropping_and_resumes_across_turns() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let fixture = Fixture::new();
    let packets = (1..=5)
        .map(|sequence| fixture.packet(sequence, sequence as u8, 0))
        .collect::<Vec<_>>();
    for packet in &packets {
        fixture.receive(&store, packet);
    }
    // The newest binding's delivery loses its receipt count, and an orphan delivery row of
    // the same sender appears that no binding names.
    let named = packets[4].envelope().delivery_id;
    let orphan = DeliveryId::from_bytes([200; 16]);
    let write = store.database().begin_write().unwrap();
    {
        let mut inbox = write.open_table(schema::INBOX).unwrap();
        let binding = inbox
            .get(delivery_key(named).as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        inbox
            .insert(delivery_key(orphan).as_slice(), binding.as_slice())
            .unwrap();
        let mut retention = write.open_table(schema::INBOX_RETENTION).unwrap();
        let count = [&[b'd'][..], named.as_bytes().as_slice()].concat();
        assert!(retention.remove(count.as_slice()).unwrap().is_some());
        retention
            .insert(b"cursor".as_slice(), [4_u8].as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    let mut paused = false;
    for turn in 0.. {
        assert!(turn < 256, "the delivery sweep did not finish");
        let write = store.database().begin_write().unwrap();
        super::retention::maintain_in_write(&write, 2).unwrap();
        write.commit().unwrap();
        let cursor = retention_cursor(&store);
        if cursor == [5] {
            break;
        }
        assert_eq!(cursor[0], 4);
        paused |= cursor.len() == 1 + 17 + super::repository::REPLAY_BINDING_KEY_BYTES;
    }
    assert!(
        paused,
        "one sender's bindings are read across several turns"
    );
    let read = store.database().begin_read().unwrap();
    let inbox = read.open_table(schema::INBOX).unwrap();
    assert!(inbox.get(delivery_key(named).as_slice()).unwrap().is_some());
    assert!(
        inbox
            .get(delivery_key(orphan).as_slice())
            .unwrap()
            .is_none()
    );
    for packet in &packets {
        let delivery = packet.envelope().delivery_id;
        assert!(
            inbox
                .get(delivery_key(delivery).as_slice())
                .unwrap()
                .is_some()
        );
    }
    drop(inbox);
    drop(read);
    super::audit_inbox(store.database()).unwrap();
}

#[test]
fn receipt_retention_progress_survives_reopen_with_publication_rows() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut cursor = vec![1_u8];
    cursor.extend_from_slice(&[9; 64]);
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::RELATIONSHIP_PUBLICATION)
        .unwrap()
        .insert([3_u8; 64].as_slice(), b"publication".as_slice())
        .unwrap();
    write
        .open_table(schema::INBOX_RETENTION)
        .unwrap()
        .insert(b"cursor".as_slice(), cursor.as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(store);
    for _ in 0..2 {
        let reopened = Store::open(Some(temp.path())).unwrap();
        assert_eq!(retention_cursor(&reopened), cursor);
    }
}

/// R01: past the store-wide bound, each admission drops the oldest compacted binding whichever
/// sender holds it, with its receipt evidence; a binding whose packet is still live moves to
/// the newest end instead, and the newest bindings stay, across a reopen.
#[test]
fn many_senders_past_the_global_replay_bound_evict_the_oldest_and_keep_the_newest() {
    let _limit = super::replay_order::test_binding_limit(4);
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let store = Store::open(Some(temp.path())).unwrap();
    let template_packet = fixture.scale_packet(1);
    let template_receipt = fixture.receipt(InboxReceiveContext {
        envelope: template_packet.envelope(),
        receipt_seq: 1,
    });
    // Each generation of the sender device is its own replay sender. Generation 1 stays
    // pending, so its packet is live; generations 2 to 7 are compacted once admitted.
    let mut packets = Vec::new();
    for generation in 1..=7_u32 {
        let sequence = u64::from(generation);
        let mut envelope = fixture.scale_envelope(template_packet.envelope(), sequence);
        envelope.from_device_generation = generation;
        envelope.packet_id =
            hub_core::packet::derive_packet_id(&envelope.packet_id_body()).unwrap();
        let receipt = fixture.scale_receipt(&template_receipt, &envelope, sequence);
        let outcomes = store
            .inbox()
            .receive_preverified_batch_for_test(
                vec![TestPreverifiedInboxItem {
                    envelope: envelope.clone(),
                    receiver_account: fixture.receiver_manifest.id_body.account_id,
                    receiver_device: fixture.receiver.device_id(),
                    receiver_device_generation: fixture.receiver.generation(),
                    receipt,
                    disposition: if generation == 1 {
                        InboxReceiveDisposition::Pending
                    } else {
                        InboxReceiveDisposition::Processed
                    },
                }],
                &|_, _, _| Ok(()),
            )
            .unwrap();
        assert_eq!(outcomes[0].kind, InboxReceiveKind::NewDelivery);
        if generation > 1 {
            assert_eq!(store.inbox().compact_processed_payloads(100).unwrap(), 1);
        }
        packets.push(envelope.packet_id);
    }

    let kept = [1_u32, 5, 6, 7];
    let check = |store: &Store| {
        for generation in 1..=7_u32 {
            let snapshot = store
                .inbox()
                .replay_snapshot(
                    fixture.sender_manifest.id_body.account_id,
                    fixture.sender.device_id(),
                    generation,
                )
                .unwrap()
                .map(|snapshot| (snapshot.highest_seen, snapshot.binding_count));
            let receipt = store
                .inbox()
                .lookup_receipt(packets[generation as usize - 1])
                .unwrap();
            if kept.contains(&generation) {
                assert_eq!(snapshot, Some((u64::from(generation), 1)));
                assert!(
                    receipt.is_some(),
                    "generation {generation} keeps its receipt"
                );
            } else {
                assert_eq!(snapshot, None, "generation {generation} was evicted");
                assert!(
                    receipt.is_none(),
                    "generation {generation} keeps no receipt"
                );
            }
        }
        let read = store.database().begin_read().unwrap();
        let usage = load_replay_usage_in_read(&read).unwrap();
        assert_eq!(usage.sender_rows, 4);
        assert_eq!(usage.binding_rows, 4);
        assert_eq!(usage.total_bytes, replay_authoritative_bytes(&read));
        assert_eq!(read.open_table(REPLAY_BINDINGS).unwrap().len().unwrap(), 4);
        drop(read);
        super::audit_inbox(store.database()).unwrap();
    };
    check(&store);
    drop(store);
    check(&Store::open(Some(temp.path())).unwrap());
}
