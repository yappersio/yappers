mod support;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::decode_canonical_body,
    direct_message::{DIRECT_MESSAGE_CONTENT_TYPE, DirectMessage},
    dm_history::DmHistoryDelete,
    ids::{AccountId, DeliveryId, DeviceId, EncryptionKeyId, ManifestId, PacketId},
    packet::{PacketAad, PacketEnvelope, PacketIdBody, RecipientKeySlot, derive_packet_id},
    wire::{
        ContentType, Ed25519Signature, HpkeEncapsulation, KeyWrapSuite, PacketKind, PayloadClass,
        WireVersion, WrappedKeyCiphertext,
    },
};
use hub_crypto::{
    DeviceKeyBundle, EntropyError, EntropySource, LocalMessageDirection, open_local_message_body,
};
use hub_store::{
    CopiedArchiveMessage, MessageArchiveInsertOutcome, MessageArchiveStoreError, OutboxAllocation,
    OutboxState, OutboxStoreError, SenderSelector,
};
use support::outbox::open_store_with_accepted_contact;

const TEXT_CONTENT_TYPE: &str = DIRECT_MESSAGE_CONTENT_TYPE;

fn text_body(text: &str) -> Vec<u8> {
    DirectMessage::encode_text(text, None).unwrap()
}

/// The text of an archived DM, opened with `device`.
fn opened_text(device: &DeviceKeyBundle, message: &hub_store::ArchivedMessage) -> String {
    let body = open_local_message_body(device, &message.binding(device).unwrap(), message.sealed())
        .unwrap();
    decode_canonical_body::<DirectMessage>(&body)
        .unwrap()
        .text
        .into_inner()
}

#[test]
fn text_enqueue_archives_and_decrypts_message() {
    let directory = tempfile::tempdir().unwrap();
    let device = device(1);
    let sender = sender(&device);
    let peer = account(2);
    let store = open_store_with_accepted_contact(directory.path(), sender.account_id, peer);
    let plaintext = text_body("outgoing archive text");
    let mut entropy = PatternEntropy::new(10);

    let queued = store
        .outbox()
        .enqueue_new_text_message_with_payload_source_at_governance_frontier(
            sender,
            peer,
            &[],
            &device,
            &plaintext,
            2_000,
            &mut entropy,
            |allocation, entropy| {
                Ok((
                    envelope(sender, peer, allocation, TEXT_CONTENT_TYPE, entropy)?,
                    b"sealed payload source".to_vec(),
                ))
            },
        )
        .unwrap();

    let page = store
        .message_archive()
        .page(sender.account_id, peer, None, 10)
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    let message = &page.messages[0];
    assert_eq!(message.direction(), LocalMessageDirection::Outgoing);
    assert_eq!(message.delivery_id(), queued.envelope.delivery_id);
    assert_eq!(opened_text(&device, message), "outgoing archive text");
}

#[test]
fn future_incoming_clear_keeps_native_outbox_sends_but_honors_explicit_deletes() {
    let directory = tempfile::tempdir().unwrap();
    let device = device(7);
    let sender = sender(&device);
    let peer = account(8);
    let store = open_store_with_accepted_contact(directory.path(), sender.account_id, peer);
    assert!(matches!(
        store
            .message_archive()
            .admit_copied(
                &device,
                sender.account_id,
                CopiedArchiveMessage {
                    sibling_device_id: DeviceId::from_bytes([90; 32]),
                    sibling_device_generation: 1,
                    peer_account_id: peer,
                    direction: LocalMessageDirection::Incoming,
                    delivery_id: DeliveryId::from_bytes([91; 16]),
                    packet_id: PacketId::from_bytes([92; 32]),
                    created_at_ms: u64::MAX,
                    content_type: TEXT_CONTENT_TYPE,
                    body: &text_body("future incoming"),
                },
                1_000,
                &mut PatternEntropy::new(40),
            )
            .unwrap(),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    assert_eq!(
        store
            .message_archive()
            .clear_conversation_with_outcome_at(sender.account_id, peer, 1_000,)
            .unwrap(),
        (1, true)
    );

    for (index, created_at_ms) in [1_000, 999].into_iter().enumerate() {
        let queued = store
            .outbox()
            .enqueue_new_text_message_with_payload_source_at_governance_frontier(
                sender,
                peer,
                &[],
                &device,
                &text_body("fresh native send"),
                1_001 + index as u64,
                &mut PatternEntropy::new(50 + index as u8 * 10),
                |allocation, entropy| {
                    let mut packet =
                        envelope(sender, peer, allocation, TEXT_CONTENT_TYPE, entropy)?;
                    packet.created_at_ms = created_at_ms;
                    packet.packet_id = derive_packet_id(&packet.packet_id_body()).unwrap();
                    Ok((packet, b"sealed fresh payload".to_vec()))
                },
            )
            .unwrap();
        let delivery_id = queued.envelope.delivery_id;
        assert_eq!(queued.state, OutboxState::Pending);
        let message = store
            .message_archive()
            .message(sender.account_id, delivery_id)
            .unwrap()
            .unwrap();
        assert_eq!(message.direction(), LocalMessageDirection::Outgoing);
        assert_eq!(message.created_at_ms(), created_at_ms);
        assert_eq!(opened_text(&device, &message), "fresh native send");
        let refreshed = store
            .outbox()
            .refresh_revision(
                delivery_id,
                &mut PatternEntropy::new(80 + index as u8),
                |allocation, entropy| {
                    let mut packet =
                        envelope(sender, peer, allocation, TEXT_CONTENT_TYPE, entropy)?;
                    packet.created_at_ms = created_at_ms;
                    packet.packet_id = derive_packet_id(&packet.packet_id_body()).unwrap();
                    Ok(packet)
                },
            )
            .unwrap();
        assert!(refreshed.envelope.delivery_revision > queued.envelope.delivery_revision);
        assert!(
            store
                .outbox()
                .pending_due(u64::MAX, 10)
                .unwrap()
                .iter()
                .any(|pending| {
                    pending.envelope.delivery_id == delivery_id
                        && pending.envelope.packet_id == refreshed.envelope.packet_id
                })
        );
        assert!(
            store
                .message_archive()
                .message(sender.account_id, delivery_id)
                .unwrap()
                .is_some()
        );
    }

    // A failed preflight leaves its allocation available. Reuse it to prove that the native
    // floor exemption still refuses an explicitly deleted delivery atomically.
    let mut deleted_target = None;
    let error = store
        .outbox()
        .enqueue_new_text_message_with_payload_source_at_governance_frontier(
            sender,
            peer,
            &[],
            &device,
            &[0xff],
            1_010,
            &mut PatternEntropy::new(100),
            |allocation, entropy| {
                deleted_target = Some(allocation.delivery_id);
                Ok((
                    envelope(sender, peer, allocation, TEXT_CONTENT_TYPE, entropy)?,
                    b"payload".to_vec(),
                ))
            },
        )
        .unwrap_err();
    assert!(matches!(
        error,
        OutboxStoreError::MessageArchive(MessageArchiveStoreError::InvalidPlaintext)
    ));
    let target = deleted_target.unwrap();
    store
        .message_archive()
        .admit_copied_delete(
            sender.account_id,
            peer,
            &DmHistoryDelete {
                target,
                deleted_at_ms: 1_010,
                ext: Default::default(),
            },
            1_010,
        )
        .unwrap();
    let error = store
        .outbox()
        .enqueue_new_text_message_with_payload_source_at_governance_frontier(
            sender,
            peer,
            &[],
            &device,
            &text_body("deleted native send"),
            1_011,
            &mut PatternEntropy::new(100),
            |allocation, entropy| {
                assert_eq!(allocation.delivery_id, target);
                Ok((
                    envelope(sender, peer, allocation, TEXT_CONTENT_TYPE, entropy)?,
                    b"payload".to_vec(),
                ))
            },
        )
        .unwrap_err();
    assert!(matches!(
        error,
        OutboxStoreError::MessageArchive(MessageArchiveStoreError::ChangeRefused)
    ));
    assert!(store.outbox().get(target).unwrap().is_none());
    assert!(
        store
            .message_archive()
            .message(sender.account_id, target)
            .unwrap()
            .is_none()
    );
    assert_eq!(store.outbox().pending_due(u64::MAX, 10).unwrap().len(), 2);
    store.outbox().audit(sender).unwrap();
}

#[test]
fn archive_failure_rolls_back_initial_outbox_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let device = device(3);
    let sender = sender(&device);
    let peer = account(4);
    let store = open_store_with_accepted_contact(directory.path(), sender.account_id, peer);
    let mut failed_entropy = PatternEntropy::new(20);

    let error = store
        .outbox()
        .enqueue_new_text_message_with_payload_source_at_governance_frontier(
            sender,
            peer,
            &[],
            &device,
            &[0xff],
            3_000,
            &mut failed_entropy,
            |allocation, entropy| {
                Ok((
                    envelope(sender, peer, allocation, TEXT_CONTENT_TYPE, entropy)?,
                    b"sealed payload source".to_vec(),
                ))
            },
        )
        .unwrap_err();
    assert!(matches!(
        error,
        OutboxStoreError::MessageArchive(MessageArchiveStoreError::InvalidPlaintext)
    ));
    assert!(store.outbox().pending_due(u64::MAX, 10).unwrap().is_empty());
    assert!(
        store
            .message_archive()
            .page(sender.account_id, peer, None, 10)
            .unwrap()
            .messages
            .is_empty()
    );

    let mut retry_entropy = PatternEntropy::new(20);
    store
        .outbox()
        .enqueue_new(sender, peer, &mut retry_entropy, |allocation, entropy| {
            envelope(
                sender,
                peer,
                allocation,
                "application/octet-stream",
                entropy,
            )
        })
        .unwrap();
    store.outbox().audit(sender).unwrap();
}

#[test]
fn non_text_enqueue_does_not_archive_message() {
    let directory = tempfile::tempdir().unwrap();
    let device = device(5);
    let sender = sender(&device);
    let peer = account(6);
    let store = open_store_with_accepted_contact(directory.path(), sender.account_id, peer);
    let mut entropy = PatternEntropy::new(30);

    store
        .outbox()
        .enqueue_new_with_payload_source_at_governance_frontier(
            sender,
            peer,
            &[],
            &mut entropy,
            |allocation, entropy| {
                Ok((
                    envelope(
                        sender,
                        peer,
                        allocation,
                        "application/octet-stream",
                        entropy,
                    )?,
                    b"sealed payload source".to_vec(),
                ))
            },
        )
        .unwrap();

    assert!(
        store
            .message_archive()
            .page(sender.account_id, peer, None, 10)
            .unwrap()
            .messages
            .is_empty()
    );
}

fn device(marker: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut PatternEntropy::new(marker)).unwrap()
}

fn sender(device: &DeviceKeyBundle) -> SenderSelector {
    SenderSelector {
        account_id: account(1),
        device_id: device.device_id(),
        device_generation: device.generation(),
    }
}

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn envelope(
    sender: SenderSelector,
    to_account: AccountId,
    allocation: OutboxAllocation,
    content_type: &str,
    _entropy: &mut impl EntropySource,
) -> Result<PacketEnvelope, hub_crypto::CryptoError> {
    let packet_aad = PacketAad {
        ext: Default::default(),
        version: WireVersion::new(),
        delivery_id: allocation.delivery_id,
        delivery_revision: allocation.delivery_revision,
        from_account: sender.account_id,
        from_device: sender.device_id,
        from_device_generation: sender.device_generation,
        to_account,
        packet_seq: allocation.packet_seq,
        nonce: allocation.nonce,
        created_at_ms: 1_000 + allocation.packet_seq,
        expires_at_ms: None,
        sender_manifest_id: ManifestId::from_bytes([4; 32]),
        recipient_manifest_id: ManifestId::from_bytes([5; 32]),
        kind: PacketKind::GENERIC,
        content_type: ContentType::new(content_type.to_owned()).unwrap(),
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
        aad_ext: Default::default(),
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

struct PatternEntropy {
    next: u8,
}

impl PatternEntropy {
    const fn new(next: u8) -> Self {
        Self { next }
    }
}

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.next);
        self.next = self.next.wrapping_add(1);
        Ok(())
    }
}
