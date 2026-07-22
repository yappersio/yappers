use std::sync::{
    Arc, Barrier,
    atomic::{AtomicUsize, Ordering},
};

use crate::{InboxReceiveContext, InboxReceiveKind, InboxStoreError, Store, StoreError};
use hub_core::{
    governance::GovernanceRefs,
    ids::{AccountId, DeliveryId, IrohEndpointId, MailboxInboxId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DirectAddresses, ManifestIdBody,
        RelayUrls, TransportBindingUnsigned, derive_manifest_id,
    },
    receipt::{Receipt, ReceiptUnsigned},
    wire::{ContentType, PacketKind, PayloadClass, ReceiptStatus, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, VerifiedPacket, VerifiedReceipt,
    decrypt_verified_packet, encrypt_packet, verify_receipt_for_manifest,
};
use redb::TableDefinition;

const INBOX_RECEIPTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("inbox_receipts");
const REPLAY_BINDINGS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("replay_bindings");

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct Fixture {
    sender: DeviceKeyBundle,
    receiver: DeviceKeyBundle,
    sender_manifest: DeviceManifest,
    receiver_manifest: DeviceManifest,
}

impl Fixture {
    fn new() -> Self {
        let sender = DeviceKeyBundle::generate(1, &mut PatternEntropy(1)).unwrap();
        let receiver = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
        let sender_manifest = manifest(AccountId::from_bytes([1; 32]), 1, &[&sender]);
        let receiver_manifest = manifest(AccountId::from_bytes([2; 32]), 1, &[&receiver]);
        Self {
            sender,
            receiver,
            sender_manifest,
            receiver_manifest,
        }
    }

    fn packet(&self, sequence: u64, delivery: u8, revision: u32) -> VerifiedPacket {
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
                content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            &[delivery, sequence as u8],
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
        assert_eq!(
            store
                .inbox()
                .compact_payloads_through(
                    fixture.sender_manifest.id_body.account_id,
                    fixture.sender.device_id(),
                    fixture.sender.generation(),
                    10_000,
                )
                .unwrap(),
            3
        );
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
        .map(|device| {
            let binding = device
                .sign_transport_binding(TransportBindingUnsigned {
                    version: WireVersion::new(),
                    account_id,
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes(*device.device_id().as_bytes()),
                    addressing_generation: 1,
                    direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                })
                .unwrap();
            ActiveDeviceEntry {
                device_id: device.device_id(),
                device_generation: device.generation(),
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                transport_binding: binding,
            }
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
