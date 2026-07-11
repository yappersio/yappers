//! Canonical V1 packet payload encryption and per-device key slots.

use hub_core::{
    bounded::BoundedVec,
    codec::encode_canonical_body,
    domains::{AadDomain, aad_transcript},
    ids::DeliveryId,
    manifest::{ActiveDeviceEntryV1, DeviceManifestV1},
    packet::{
        KeySlotAadV1, PacketAadV1, PacketCiphertextV1, PacketEnvelopeV1, PacketIdBodyV1,
        PacketSignableV1, RecipientKeySlotV1, RecipientKeySlotsV1, derive_packet_id,
    },
    wire::{
        ContentTypeV1, HpkeEncapsulationV1, KeyWrapSuiteV1, PacketKindV1, PacketNonceV1,
        PayloadClassV1, WireVersionV1, WrappedKeyCiphertextV1,
    },
};
use zeroize::Zeroizing;

use crate::{
    CryptoError, DeviceKeyBundle, EntropySource,
    provider::{open_payload, seal_payload, unwrap_content_key, wrap_content_key},
    signing::{verify_packet_signature, verify_transport_binding},
};

/// Non-cryptographic packet fields supplied by the app/store layer.
///
/// Account, device, manifest, suite, and nonce fields are derived inside
/// [`encrypt_packet`] and cannot be mixed by the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PacketMetadataV1 {
    pub delivery_id: DeliveryId,
    pub delivery_revision: u32,
    pub packet_seq: u64,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub kind: PacketKindV1,
    pub content_type: ContentTypeV1,
    pub schema_version: u16,
    pub payload_class: PayloadClassV1,
}

/// Encrypts once for every active device in `recipient_manifest`.
///
/// Both manifests must come from the caller's authorized account view. This
/// helper additionally checks their structural integrity, signed transport
/// bindings, account/manifest selectors, and the sender's exact key entry.
/// Phase 03 persists the returned envelope; retries reuse those bytes.
pub fn encrypt_packet(
    sender: &DeviceKeyBundle,
    sender_manifest: &DeviceManifestV1,
    recipient_manifest: &DeviceManifestV1,
    metadata: PacketMetadataV1,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<PacketEnvelopeV1, CryptoError> {
    validate_encrypt_inputs(
        sender,
        sender_manifest,
        recipient_manifest,
        &metadata,
        plaintext,
    )?;
    let mut nonce = [0_u8; 24];
    entropy.fill(&mut nonce)?;
    encrypt_packet_prevalidated(
        sender,
        sender_manifest,
        recipient_manifest,
        metadata,
        PacketNonceV1::from_bytes(nonce),
        plaintext,
        entropy,
    )
}

pub fn encrypt_packet_with_nonce(
    sender: &DeviceKeyBundle,
    sender_manifest: &DeviceManifestV1,
    recipient_manifest: &DeviceManifestV1,
    metadata: PacketMetadataV1,
    nonce: PacketNonceV1,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<PacketEnvelopeV1, CryptoError> {
    validate_encrypt_inputs(
        sender,
        sender_manifest,
        recipient_manifest,
        &metadata,
        plaintext,
    )?;
    encrypt_packet_prevalidated(
        sender,
        sender_manifest,
        recipient_manifest,
        metadata,
        nonce,
        plaintext,
        entropy,
    )
}

fn validate_encrypt_inputs(
    sender: &DeviceKeyBundle,
    sender_manifest: &DeviceManifestV1,
    recipient_manifest: &DeviceManifestV1,
    metadata: &PacketMetadataV1,
    plaintext: &[u8],
) -> Result<(), CryptoError> {
    validate_manifest(sender_manifest)?;
    validate_manifest(recipient_manifest)?;
    require_bundle_entry(sender, sender_manifest)?;
    validate_metadata(metadata)?;
    if plaintext.len() > hub_core::limits::INLINE_PLAINTEXT_PAYLOAD_BYTES {
        return Err(CryptoError::PayloadTooLarge);
    }
    if recipient_manifest.id_body.active_devices.is_empty() {
        return Err(CryptoError::EmptyRecipients);
    }
    Ok(())
}

fn encrypt_packet_prevalidated(
    sender: &DeviceKeyBundle,
    sender_manifest: &DeviceManifestV1,
    recipient_manifest: &DeviceManifestV1,
    metadata: PacketMetadataV1,
    nonce: PacketNonceV1,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<PacketEnvelopeV1, CryptoError> {
    let packet_aad = PacketAadV1 {
        version: WireVersionV1::new(),
        delivery_id: metadata.delivery_id,
        delivery_revision: metadata.delivery_revision,
        from_account: sender_manifest.id_body.account_id,
        from_device: sender.device_id(),
        from_device_generation: sender.generation(),
        to_account: recipient_manifest.id_body.account_id,
        packet_seq: metadata.packet_seq,
        nonce,
        created_at_ms: metadata.created_at_ms,
        expires_at_ms: metadata.expires_at_ms,
        sender_manifest_id: sender_manifest.manifest_id,
        recipient_manifest_id: recipient_manifest.manifest_id,
        kind: metadata.kind,
        content_type: metadata.content_type,
        schema_version: metadata.schema_version,
        payload_class: metadata.payload_class,
        key_wrap_suite: KeyWrapSuiteV1::new(),
    };
    packet_aad
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;

    let payload_aad = canonical_aad(AadDomain::PacketPayload, &packet_aad)?;
    let mut content_key = Zeroizing::new([0_u8; 32]);
    entropy.fill(&mut content_key[..])?;
    let encrypted_payload = seal_payload(
        &content_key,
        packet_aad.nonce.as_bytes(),
        plaintext,
        &payload_aad,
    )?;
    let ciphertext =
        PacketCiphertextV1::new(encrypted_payload).map_err(|_| CryptoError::PayloadTooLarge)?;
    let recipient_key_slots = build_recipient_slots(
        &packet_aad,
        recipient_manifest.id_body.active_devices.as_slice(),
        &content_key,
        entropy,
    )?;
    let packet_id_body = PacketIdBodyV1 {
        version: WireVersionV1::new(),
        packet_aad: packet_aad.clone(),
        recipient_key_slots: recipient_key_slots.clone(),
        ciphertext: ciphertext.clone(),
    };
    let packet_id =
        derive_packet_id(&packet_id_body).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    let signable = PacketSignableV1 {
        version: WireVersionV1::new(),
        packet_id,
        packet_id_body,
    };
    let device_signature = sender.sign_packet(&signable)?;

    Ok(PacketEnvelopeV1 {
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
        recipient_key_slots,
        ciphertext,
        packet_id,
        device_signature,
    })
}

fn validate_metadata(metadata: &PacketMetadataV1) -> Result<(), CryptoError> {
    if metadata.packet_seq == 0
        || metadata.schema_version == 0
        || metadata
            .expires_at_ms
            .is_some_and(|expires_at_ms| expires_at_ms < metadata.created_at_ms)
    {
        Err(CryptoError::InvalidProtocolBody)
    } else {
        Ok(())
    }
}

pub fn decrypt_packet(
    recipient: &DeviceKeyBundle,
    recipient_manifest: &DeviceManifestV1,
    sender_manifest: &DeviceManifestV1,
    envelope: &PacketEnvelopeV1,
) -> Result<Vec<u8>, CryptoError> {
    decrypt_packet_inner(recipient, recipient_manifest, sender_manifest, envelope)
}

#[derive(Clone)]
pub struct VerifiedPacketV1 {
    envelope: PacketEnvelopeV1,
    plaintext_hash: [u8; 32],
    receiver_account: hub_core::ids::AccountId,
    receiving_device: hub_core::ids::DeviceId,
    receiving_device_generation: u32,
}

impl VerifiedPacketV1 {
    #[must_use]
    pub fn envelope(&self) -> &PacketEnvelopeV1 {
        &self.envelope
    }

    #[must_use]
    pub const fn receiver_account(&self) -> hub_core::ids::AccountId {
        self.receiver_account
    }

    #[must_use]
    pub const fn receiving_device(&self) -> hub_core::ids::DeviceId {
        self.receiving_device
    }

    #[must_use]
    pub const fn receiving_device_generation(&self) -> u32 {
        self.receiving_device_generation
    }

    #[must_use]
    pub fn matches_plaintext(&self, plaintext: &[u8]) -> bool {
        self.plaintext_hash == blake3::derive_key("hub.verified-packet-plaintext.v1", plaintext)
    }
}

impl std::fmt::Debug for VerifiedPacketV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VerifiedPacketV1")
            .field("delivery_id", &self.envelope.delivery_id)
            .field("delivery_revision", &self.envelope.delivery_revision)
            .field("packet_id", &self.envelope.packet_id)
            .field("receiving_device", &self.receiving_device)
            .finish_non_exhaustive()
    }
}

pub fn decrypt_verified_packet(
    recipient: &DeviceKeyBundle,
    recipient_manifest: &DeviceManifestV1,
    sender_manifest: &DeviceManifestV1,
    envelope: &PacketEnvelopeV1,
    now_ms: u64,
) -> Result<(VerifiedPacketV1, Vec<u8>), CryptoError> {
    let plaintext = decrypt_packet_inner(recipient, recipient_manifest, sender_manifest, envelope)?;
    if envelope
        .expires_at_ms
        .is_some_and(|expires_at_ms| expires_at_ms <= now_ms)
    {
        return Err(CryptoError::PacketExpired);
    }
    Ok((
        VerifiedPacketV1 {
            envelope: envelope.clone(),
            plaintext_hash: blake3::derive_key("hub.verified-packet-plaintext.v1", &plaintext),
            receiver_account: recipient_manifest.id_body.account_id,
            receiving_device: recipient.device_id(),
            receiving_device_generation: recipient.generation(),
        },
        plaintext,
    ))
}

fn decrypt_packet_inner(
    recipient: &DeviceKeyBundle,
    recipient_manifest: &DeviceManifestV1,
    sender_manifest: &DeviceManifestV1,
    envelope: &PacketEnvelopeV1,
) -> Result<Vec<u8>, CryptoError> {
    validate_manifest(sender_manifest)?;
    validate_manifest(recipient_manifest)?;
    let sender_entry = require_envelope_context(sender_manifest, recipient_manifest, envelope)?;
    require_bundle_entry(recipient, recipient_manifest)?;
    verify_packet_signature(sender_entry.signing_public_key, envelope)?;
    ensure_v1_suite(envelope.key_wrap_suite)?;

    let encryption_key_id = recipient.encryption_key().key_id();
    let slot = envelope
        .recipient_key_slots
        .as_slice()
        .iter()
        .find(|slot| {
            slot.target_device == recipient.device_id()
                && slot.target_device_generation == recipient.generation()
                && slot.encryption_key_id == encryption_key_id
        })
        .ok_or(CryptoError::RecipientSlotNotFound)?;

    let packet_aad = envelope.packet_aad();
    let key_slot_aad = KeySlotAadV1::from_packet_and_slot(packet_aad.clone(), slot);
    let key_slot_aad = canonical_aad(AadDomain::HpkeKeySlot, &key_slot_aad)?;
    let content_key = unwrap_content_key(
        recipient.encryption_key().recipient_secret(),
        slot.hpke_enc.as_bytes(),
        slot.wrapped_key_ciphertext.as_bytes(),
        &key_slot_aad,
    )?;
    let payload_aad = canonical_aad(AadDomain::PacketPayload, &packet_aad)?;
    open_payload(
        &content_key,
        packet_aad.nonce.as_bytes(),
        envelope.ciphertext.as_slice(),
        &payload_aad,
    )
}

fn validate_manifest(manifest: &DeviceManifestV1) -> Result<(), CryptoError> {
    manifest
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    for entry in manifest.id_body.active_devices.as_slice() {
        verify_transport_binding(entry.signing_public_key, &entry.transport_binding)?;
    }
    Ok(())
}

fn require_bundle_entry(
    bundle: &DeviceKeyBundle,
    manifest: &DeviceManifestV1,
) -> Result<(), CryptoError> {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == bundle.device_id()
                && entry.device_generation == bundle.generation()
                && entry.signing_public_key == bundle.signing_key().public_key()
                && entry.encryption_public_key == bundle.encryption_key().public_key()
        })
        .map(|_| ())
        .ok_or(CryptoError::SelectorMismatch)
}

fn require_envelope_context<'a>(
    sender_manifest: &'a DeviceManifestV1,
    recipient_manifest: &DeviceManifestV1,
    envelope: &PacketEnvelopeV1,
) -> Result<&'a ActiveDeviceEntryV1, CryptoError> {
    if envelope.from_account != sender_manifest.id_body.account_id
        || envelope.sender_manifest_id != sender_manifest.manifest_id
        || envelope.to_account != recipient_manifest.id_body.account_id
        || envelope.recipient_manifest_id != recipient_manifest.manifest_id
    {
        return Err(CryptoError::SelectorMismatch);
    }
    sender_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == envelope.from_device
                && entry.device_generation == envelope.from_device_generation
        })
        .ok_or(CryptoError::SelectorMismatch)
}

fn build_recipient_slots(
    packet_aad: &PacketAadV1,
    recipients: &[ActiveDeviceEntryV1],
    content_key: &[u8; 32],
    entropy: &mut impl EntropySource,
) -> Result<RecipientKeySlotsV1, CryptoError> {
    let mut slots = Vec::with_capacity(recipients.len());
    for target in recipients {
        let encryption_key_id =
            hub_core::wire::derive_encryption_key_id(&target.encryption_public_key);
        let key_slot_aad = KeySlotAadV1 {
            version: WireVersionV1::new(),
            packet_aad: packet_aad.clone(),
            target_device: target.device_id,
            target_device_generation: target.device_generation,
            encryption_key_id,
        };
        let key_slot_aad = canonical_aad(AadDomain::HpkeKeySlot, &key_slot_aad)?;
        let (encapsulated_key, wrapped_key) = wrap_content_key(
            target.encryption_public_key,
            content_key,
            &key_slot_aad,
            entropy,
        )?;
        slots.push(RecipientKeySlotV1 {
            target_device: target.device_id,
            target_device_generation: target.device_generation,
            encryption_key_id,
            hpke_enc: HpkeEncapsulationV1::from_bytes(encapsulated_key),
            wrapped_key_ciphertext: WrappedKeyCiphertextV1::from_bytes(wrapped_key),
        });
    }
    slots.sort_unstable_by_key(|slot| {
        (
            slot.target_device,
            slot.target_device_generation,
            slot.encryption_key_id,
        )
    });
    BoundedVec::new(slots).map_err(|_| CryptoError::TooManyRecipients)
}

fn canonical_aad<T: hub_core::codec::CanonicalBodyV1>(
    domain: AadDomain,
    body: &T,
) -> Result<Vec<u8>, CryptoError> {
    let canonical =
        encode_canonical_body(body).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    aad_transcript(domain, &canonical).map_err(|_| CryptoError::CanonicalTranscriptFailed)
}

fn ensure_v1_suite(suite: KeyWrapSuiteV1) -> Result<(), CryptoError> {
    if suite == KeyWrapSuiteV1::new() {
        Ok(())
    } else {
        Err(CryptoError::UnsupportedKeyWrapSuite)
    }
}
