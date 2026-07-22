mod support;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    ids::{AccountId, DeviceId, EncryptionKeyId, ManifestId},
    packet::{PacketAad, PacketEnvelope, PacketIdBody, RecipientKeySlot, derive_packet_id},
    wire::{
        ContentType, Ed25519Signature, HpkeEncapsulation, KeyWrapSuite, PacketKind, PayloadClass,
        WireVersion, WrappedKeyCiphertext,
    },
};
use hub_crypto::{
    DeviceKeyBundle, EntropyError, EntropySource, LocalMessageDirection, open_local_message,
};
use hub_store::{MessageArchiveStoreError, OutboxAllocation, OutboxStoreError, SenderSelector};
use support::outbox::open_store_with_accepted_contact;

const TEXT_CONTENT_TYPE: &str = "text/plain; charset=utf-8";

#[test]
fn text_enqueue_archives_and_decrypts_message() {
    let directory = tempfile::tempdir().unwrap();
    let device = device(1);
    let sender = sender(&device);
    let peer = account(2);
    let store = open_store_with_accepted_contact(directory.path(), sender.account_id, peer);
    let plaintext = b"outgoing archive text";
    let mut entropy = PatternEntropy::new(10);

    let queued = store
        .outbox()
        .enqueue_new_text_message_with_payload_source_at_governance_frontier(
            sender,
            peer,
            &[],
            &device,
            plaintext,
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
    assert_eq!(
        open_local_message(
            &device,
            &message.binding(&device).unwrap(),
            message.sealed()
        )
        .unwrap(),
        "outgoing archive text"
    );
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
