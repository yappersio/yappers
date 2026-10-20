use hub_core::{
    bounded::BoundedVec,
    governance::GovernanceRefs,
    ids::{AccountId, DeliveryId, DeviceId, IrohEndpointId, MailboxInboxId, PacketId},
    limits::INLINE_PLAINTEXT_PAYLOAD_BYTES,
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
    },
    packet::PacketCiphertext,
    wire::{
        ContentType, Ed25519Signature, HpkeEncapsulation, PacketKind, PacketNonce, PayloadClass,
        WireVersion, WrappedKeyCiphertext, X25519PublicKey,
    },
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, decrypt_packet,
    decrypt_verified_packet, encrypt_packet, encrypt_packet_for_devices, encrypt_packet_with_nonce,
};

struct PatternEntropy {
    next: u8,
    calls: usize,
    fail_on_call: Option<usize>,
}

impl PatternEntropy {
    fn new(next: u8) -> Self {
        Self {
            next,
            calls: 0,
            fail_on_call: None,
        }
    }

    fn failing(next: u8, fail_on_call: usize) -> Self {
        Self {
            next,
            calls: 0,
            fail_on_call: Some(fail_on_call),
        }
    }
}

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.calls += 1;
        if self.fail_on_call == Some(self.calls) {
            return Err(EntropyError::Unavailable);
        }
        destination.fill(self.next);
        self.next = self.next.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn manifest_slots_cover_active_devices() {
    let sender = device(1, 10);
    let recipient_a = device(1, 30);
    let recipient_b = device(2, 50);
    let sender_manifest = manifest(AccountId::from_bytes([1; 32]), 1, &[&sender]);
    let recipient_manifest = manifest(
        AccountId::from_bytes([2; 32]),
        1,
        &[&recipient_b, &recipient_a],
    );
    let mut entropy = PatternEntropy::new(70);
    let plaintext = b"generic application bytes";

    let envelope = encrypt_packet(
        &sender,
        &sender_manifest,
        &recipient_manifest,
        metadata(1),
        plaintext,
        &mut entropy,
    )
    .unwrap();

    assert_eq!(envelope.recipient_key_slots.len(), 2);
    let selectors: Vec<_> = envelope
        .recipient_key_slots
        .as_slice()
        .iter()
        .map(|slot| {
            (
                slot.target_device,
                slot.target_device_generation,
                slot.encryption_key_id,
            )
        })
        .collect();
    assert!(selectors.windows(2).all(|pair| pair[0] < pair[1]));
    assert_ne!(envelope.ciphertext.as_slice(), plaintext);
    assert_eq!(envelope.from_account, sender_manifest.id_body.account_id);
    assert_eq!(envelope.to_account, recipient_manifest.id_body.account_id);

    assert_eq!(
        decrypt_packet(
            &recipient_a,
            &recipient_manifest,
            &sender_manifest,
            &envelope,
        )
        .unwrap(),
        plaintext
    );
    assert_eq!(
        decrypt_packet(
            &recipient_b,
            &recipient_manifest,
            &sender_manifest,
            &envelope,
        )
        .unwrap(),
        plaintext
    );
}

#[test]
fn served_devices_get_slots_and_an_unserved_device_none() {
    let sender = device(1, 12);
    let served = device(1, 32);
    let unserved = device(2, 52);
    let sender_manifest = manifest(AccountId::from_bytes([1; 32]), 1, &[&sender]);
    let recipient_manifest = manifest(AccountId::from_bytes([2; 32]), 1, &[&served, &unserved]);
    let served_entry = recipient_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == served.device_id())
        .unwrap()
        .clone();

    let envelope = encrypt_packet_for_devices(
        &sender,
        &sender_manifest,
        &recipient_manifest,
        std::slice::from_ref(&served_entry),
        metadata(1),
        PacketNonce::from_bytes([9; 24]),
        b"served payload",
        &mut PatternEntropy::new(72),
    )
    .unwrap();
    assert_eq!(envelope.recipient_key_slots.len(), 1);
    assert_eq!(
        decrypt_packet(&served, &recipient_manifest, &sender_manifest, &envelope).unwrap(),
        b"served payload"
    );
    assert!(decrypt_packet(&unserved, &recipient_manifest, &sender_manifest, &envelope).is_err());

    let mut stranger = served_entry;
    stranger.device_id = DeviceId::from_bytes([99; 32]);
    assert!(matches!(
        encrypt_packet_for_devices(
            &sender,
            &sender_manifest,
            &recipient_manifest,
            &[stranger],
            metadata(1),
            PacketNonce::from_bytes([9; 24]),
            b"served payload",
            &mut PatternEntropy::new(73),
        ),
        Err(CryptoError::SelectorMismatch)
    ));
}

#[test]
fn verified_packet_requires_decryption_and_unelapsed_expiry() {
    let sender = device(1, 11);
    let recipient = device(1, 31);
    let sender_manifest = manifest(AccountId::from_bytes([1; 32]), 1, &[&sender]);
    let recipient_manifest = manifest(AccountId::from_bytes([2; 32]), 1, &[&recipient]);
    let mut entropy = PatternEntropy::new(71);
    let envelope = encrypt_packet(
        &sender,
        &sender_manifest,
        &recipient_manifest,
        metadata(1),
        b"verified payload",
        &mut entropy,
    )
    .unwrap();

    let verified = decrypt_verified_packet(
        &recipient,
        &recipient_manifest,
        &sender_manifest,
        &envelope,
        1_999,
    )
    .unwrap();
    let plaintext = verified.plaintext();
    assert_eq!(verified.envelope(), &envelope);
    assert_eq!(
        verified.receiver_account(),
        recipient_manifest.id_body.account_id
    );
    assert_eq!(verified.receiving_device(), recipient.device_id());
    assert_eq!(
        verified.receiving_device_generation(),
        recipient.generation()
    );
    assert_eq!(plaintext, b"verified payload");
    assert_eq!(verified.plaintext(), b"verified payload");
    assert_ne!(verified.plaintext(), b"different payload");
    assert_eq!(
        decrypt_verified_packet(
            &recipient,
            &recipient_manifest,
            &sender_manifest,
            &envelope,
            2_000,
        )
        .unwrap_err(),
        CryptoError::PacketExpired
    );
}

#[test]
fn manifest_context_and_signature_are_checked_before_decryption() {
    let sender = device(1, 1);
    let recipient = device(1, 20);
    let outsider = device(1, 40);
    let other_sender = device(1, 60);
    let sender_manifest = manifest(AccountId::from_bytes([1; 32]), 1, &[&sender]);
    let other_sender_manifest = manifest(AccountId::from_bytes([1; 32]), 1, &[&other_sender]);
    let recipient_manifest = manifest(AccountId::from_bytes([2; 32]), 1, &[&recipient]);
    let mut entropy = PatternEntropy::new(80);
    let envelope = encrypt_packet(
        &sender,
        &sender_manifest,
        &recipient_manifest,
        metadata(1),
        b"payload",
        &mut entropy,
    )
    .unwrap();

    assert_eq!(
        decrypt_packet(&outsider, &recipient_manifest, &sender_manifest, &envelope,).unwrap_err(),
        CryptoError::SelectorMismatch
    );
    assert_eq!(
        decrypt_packet(
            &recipient,
            &recipient_manifest,
            &other_sender_manifest,
            &envelope,
        )
        .unwrap_err(),
        CryptoError::SelectorMismatch
    );

    let mut tampered = envelope;
    let mut signature = tampered.device_signature.into_bytes();
    signature[0] ^= 1;
    tampered.device_signature = Ed25519Signature::from_bytes(signature);
    assert_eq!(
        decrypt_packet(&recipient, &recipient_manifest, &sender_manifest, &tampered,).unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn metadata_payload_and_entropy_fail_closed() {
    let sender = device(1, 1);
    let recipient_a = device(1, 20);
    let recipient_b = device(1, 40);
    let sender_manifest = manifest(AccountId::from_bytes([1; 32]), 1, &[&sender]);
    let recipient_manifest = manifest(
        AccountId::from_bytes([2; 32]),
        1,
        &[&recipient_a, &recipient_b],
    );
    let empty_manifest = manifest(AccountId::from_bytes([2; 32]), 2, &[]);
    let mut entropy = PatternEntropy::new(60);

    assert_eq!(
        encrypt_packet(
            &sender,
            &sender_manifest,
            &empty_manifest,
            metadata(1),
            b"payload",
            &mut entropy,
        )
        .unwrap_err(),
        CryptoError::EmptyRecipients
    );
    assert_eq!(entropy.calls, 0);

    let mut invalid_metadata = metadata(0);
    invalid_metadata.schema_version = 0;
    assert_eq!(
        encrypt_packet(
            &sender,
            &sender_manifest,
            &recipient_manifest,
            invalid_metadata,
            b"payload",
            &mut entropy,
        )
        .unwrap_err(),
        CryptoError::InvalidProtocolBody
    );
    assert_eq!(entropy.calls, 0);

    let oversized = vec![0_u8; INLINE_PLAINTEXT_PAYLOAD_BYTES + 1];
    assert_eq!(
        encrypt_packet(
            &sender,
            &sender_manifest,
            &recipient_manifest,
            metadata(1),
            &oversized,
            &mut entropy,
        )
        .unwrap_err(),
        CryptoError::PayloadTooLarge
    );
    assert_eq!(entropy.calls, 0);

    // Nonce, content key, then one exact HPKE seed per manifest device.
    for fail_on_call in 1..=4 {
        let mut entropy = PatternEntropy::failing(90, fail_on_call);
        assert_eq!(
            encrypt_packet(
                &sender,
                &sender_manifest,
                &recipient_manifest,
                metadata(1),
                b"payload",
                &mut entropy,
            )
            .unwrap_err(),
            CryptoError::EntropyUnavailable
        );
    }
}

#[test]
fn encryption_allocates_fresh_nonce_for_each_envelope() {
    let sender = device(1, 1);
    let recipient = device(1, 20);
    let sender_manifest = manifest(AccountId::from_bytes([1; 32]), 1, &[&sender]);
    let recipient_manifest = manifest(AccountId::from_bytes([2; 32]), 1, &[&recipient]);
    let mut entropy = PatternEntropy::new(50);

    let first = encrypt_packet(
        &sender,
        &sender_manifest,
        &recipient_manifest,
        metadata(1),
        b"payload",
        &mut entropy,
    )
    .unwrap();
    let second = encrypt_packet(
        &sender,
        &sender_manifest,
        &recipient_manifest,
        metadata(2),
        b"payload",
        &mut entropy,
    )
    .unwrap();

    assert_ne!(first.nonce, second.nonce);
    assert_ne!(first.packet_id, second.packet_id);
}

#[test]
fn store_allocated_nonce_is_used_exactly() {
    let sender = device(1, 1);
    let recipient = device(1, 20);
    let sender_manifest = manifest(AccountId::from_bytes([1; 32]), 1, &[&sender]);
    let recipient_manifest = manifest(AccountId::from_bytes([2; 32]), 1, &[&recipient]);
    let nonce = PacketNonce::from_bytes([0x5a; 24]);
    let mut entropy = PatternEntropy::new(70);

    let envelope = encrypt_packet_with_nonce(
        &sender,
        &sender_manifest,
        &recipient_manifest,
        metadata(1),
        nonce,
        b"payload",
        &mut entropy,
    )
    .unwrap();

    assert_eq!(envelope.nonce, nonce);
    assert_eq!(entropy.calls, 2, "content key plus one recipient HPKE seed");
}

#[test]
fn low_order_manifest_recipient_key_is_rejected() {
    let sender = device(1, 1);
    let recipient = device(1, 20);
    let sender_manifest = manifest(AccountId::from_bytes([1; 32]), 1, &[&sender]);
    let recipient_manifest = with_encryption_key(
        manifest(AccountId::from_bytes([2; 32]), 1, &[&recipient]),
        X25519PublicKey::from_bytes([
            1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0,
        ]),
    );
    let mut entropy = PatternEntropy::new(100);

    assert_eq!(
        encrypt_packet(
            &sender,
            &sender_manifest,
            &recipient_manifest,
            metadata(1),
            b"payload",
            &mut entropy,
        )
        .unwrap_err(),
        CryptoError::KeyWrapFailed
    );
}

#[test]
fn packet_id_rejects_every_signed_ciphertext_component_tamper() {
    let sender = device(1, 1);
    let recipient = device(1, 20);
    let sender_manifest = manifest(AccountId::from_bytes([1; 32]), 1, &[&sender]);
    let recipient_manifest = manifest(AccountId::from_bytes([2; 32]), 1, &[&recipient]);
    let mut entropy = PatternEntropy::new(70);
    let envelope = encrypt_packet(
        &sender,
        &sender_manifest,
        &recipient_manifest,
        metadata(1),
        b"payload",
        &mut entropy,
    )
    .unwrap();
    let second = encrypt_packet(
        &sender,
        &sender_manifest,
        &recipient_manifest,
        metadata(2),
        b"payload",
        &mut entropy,
    )
    .unwrap();

    let mut variants = Vec::new();

    let mut wrong_packet_id = envelope.clone();
    wrong_packet_id.packet_id = PacketId::from_bytes([0; 32]);
    variants.push(wrong_packet_id);

    let mut wrong_ciphertext = envelope.clone();
    let mut ciphertext = wrong_ciphertext.ciphertext.as_slice().to_vec();
    ciphertext[0] ^= 1;
    wrong_ciphertext.ciphertext = PacketCiphertext::new(ciphertext).unwrap();
    variants.push(wrong_ciphertext);

    let mut wrong_selector = envelope.clone();
    let mut slots = wrong_selector.recipient_key_slots.into_inner();
    slots[0].target_device = DeviceId::from_bytes([9; 32]);
    wrong_selector.recipient_key_slots = BoundedVec::new(slots).unwrap();
    variants.push(wrong_selector);

    let mut wrong_encapsulation = envelope.clone();
    let mut encapsulation = wrong_encapsulation.recipient_key_slots.as_slice()[0]
        .hpke_enc
        .into_bytes();
    encapsulation[0] ^= 1;
    let mut slots = wrong_encapsulation.recipient_key_slots.into_inner();
    slots[0].hpke_enc = HpkeEncapsulation::from_bytes(encapsulation);
    wrong_encapsulation.recipient_key_slots = BoundedVec::new(slots).unwrap();
    variants.push(wrong_encapsulation);

    let mut wrong_wrapped_key = envelope.clone();
    let mut wrapped_key = wrong_wrapped_key.recipient_key_slots.as_slice()[0]
        .wrapped_key_ciphertext
        .into_bytes();
    wrapped_key[0] ^= 1;
    let mut slots = wrong_wrapped_key.recipient_key_slots.into_inner();
    slots[0].wrapped_key_ciphertext = WrappedKeyCiphertext::from_bytes(wrapped_key);
    wrong_wrapped_key.recipient_key_slots = BoundedVec::new(slots).unwrap();
    variants.push(wrong_wrapped_key);

    let mut substituted_slot = envelope.clone();
    let mut slots = substituted_slot.recipient_key_slots.into_inner();
    slots[0] = second.recipient_key_slots.as_slice()[0].clone();
    substituted_slot.recipient_key_slots = BoundedVec::new(slots).unwrap();
    variants.push(substituted_slot);

    for tampered in variants {
        assert_eq!(
            decrypt_packet(&recipient, &recipient_manifest, &sender_manifest, &tampered,)
                .unwrap_err(),
            CryptoError::InvalidProtocolBody
        );
    }
}

fn device(generation: u32, seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(generation, &mut PatternEntropy::new(seed)).unwrap()
}

fn metadata(packet_seq: u64) -> PacketMetadata {
    PacketMetadata {
        delivery_id: DeliveryId::from_bytes([1; 16]),
        delivery_revision: 0,
        packet_seq,
        created_at_ms: 1_000,
        expires_at_ms: Some(2_000),
        kind: PacketKind::GENERIC,
        content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        schema_version: 1,
        payload_class: PayloadClass::INLINE,
    }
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

fn with_encryption_key(
    mut manifest: DeviceManifest,
    encryption_public_key: X25519PublicKey,
) -> DeviceManifest {
    let mut entries = manifest.id_body.active_devices.into_inner();
    entries[0].encryption_public_key = encryption_public_key;
    manifest.id_body.active_devices = ActiveDevices::new(entries).unwrap();
    manifest.manifest_id = derive_manifest_id(&manifest.id_body).unwrap();
    manifest
}
