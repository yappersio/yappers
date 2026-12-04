//! Canonical V1 packet payload encryption and per-device key slots.

mod mailbox;
mod mailbox_encrypt;
pub use mailbox::{decrypt_verified_mailbox_packet, local_mailbox_receipt};
pub use mailbox_encrypt::{encrypt_mailbox_packet, encrypt_mailbox_packet_for_devices};

use hub_core::{
    bounded::BoundedVec,
    codec::encode_canonical_body,
    domains::{AadDomain, aad_transcript},
    ids::DeliveryId,
    manifest::{ActiveDeviceEntry, DeviceManifest},
    packet::{
        KeySlotAad, PacketAad, PacketCiphertext, PacketEnvelope, PacketIdBody, PacketSignable,
        RecipientKeySlot, RecipientKeySlots, derive_packet_id,
    },
    wire::{
        ContentType, HpkeEncapsulation, KeyWrapSuite, PacketKind, PacketNonce, PayloadClass,
        WireVersion, WrappedKeyCiphertext,
    },
};
use zeroize::Zeroizing;

use crate::{
    CryptoError, DeviceKeyBundle, EntropySource,
    provider::{open_payload, seal_payload, unwrap_content_key, wrap_content_key},
    signing::verify_packet_signature,
};

/// Non-cryptographic packet fields supplied by the app/store layer.
///
/// Account, device, manifest, suite, and nonce fields are derived inside
/// [`encrypt_packet`] and cannot be mixed by the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PacketMetadata {
    pub delivery_id: DeliveryId,
    pub delivery_revision: u32,
    pub packet_seq: u64,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub kind: PacketKind,
    pub content_type: ContentType,
    pub schema_version: u16,
    pub payload_class: PayloadClass,
}

/// Encrypts once for every active device in `recipient_manifest`.
///
/// Both manifests must come from the caller's authorized account view. This
/// helper additionally checks their structural integrity, signed transport
/// bindings, account/manifest selectors, and the sender's exact key entry.
/// Phase 03 persists the returned envelope; retries reuse those bytes.
pub fn encrypt_packet(
    sender: &DeviceKeyBundle,
    sender_manifest: &DeviceManifest,
    recipient_manifest: &DeviceManifest,
    metadata: PacketMetadata,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<PacketEnvelope, CryptoError> {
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
        PacketParties::legacy(sender_manifest, recipient_manifest),
        recipient_manifest.id_body.active_devices.as_slice(),
        metadata,
        PacketNonce::from_bytes(nonce),
        plaintext,
        entropy,
    )
}

pub fn encrypt_packet_with_nonce(
    sender: &DeviceKeyBundle,
    sender_manifest: &DeviceManifest,
    recipient_manifest: &DeviceManifest,
    metadata: PacketMetadata,
    nonce: PacketNonce,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<PacketEnvelope, CryptoError> {
    validate_encrypt_inputs(
        sender,
        sender_manifest,
        recipient_manifest,
        &metadata,
        plaintext,
    )?;
    encrypt_packet_prevalidated(
        sender,
        PacketParties::legacy(sender_manifest, recipient_manifest),
        recipient_manifest.id_body.active_devices.as_slice(),
        metadata,
        nonce,
        plaintext,
        entropy,
    )
}

/// Encrypts for `recipients` only: the devices of `recipient_manifest` the sender serves
/// (P-DEVICE-CAP, `hub_viewbase::served_devices`). Each must be an exact active entry of
/// `recipient_manifest`; the mailbox then owes the packet to these devices by their slots.
// Keep validated identities, recipients, nonce and entropy explicit at this encryption boundary.
#[allow(clippy::too_many_arguments)]
pub fn encrypt_packet_for_devices(
    sender: &DeviceKeyBundle,
    sender_manifest: &DeviceManifest,
    recipient_manifest: &DeviceManifest,
    recipients: &[hub_core::manifest::ActiveDeviceEntry],
    metadata: PacketMetadata,
    nonce: PacketNonce,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<PacketEnvelope, CryptoError> {
    validate_encrypt_inputs(
        sender,
        sender_manifest,
        recipient_manifest,
        &metadata,
        plaintext,
    )?;
    if recipients.is_empty() {
        return Err(CryptoError::EmptyRecipients);
    }
    let active = recipient_manifest.id_body.active_devices.as_slice();
    if !recipients
        .iter()
        .all(|recipient| active.contains(recipient))
    {
        return Err(CryptoError::SelectorMismatch);
    }
    encrypt_packet_prevalidated(
        sender,
        PacketParties::legacy(sender_manifest, recipient_manifest),
        recipients,
        metadata,
        nonce,
        plaintext,
        entropy,
    )
}

/// Test-only packet construction with real recipient selectors and one wrong wrap key.
#[cfg(feature = "internal-test-hooks")]
pub fn encrypt_packet_with_recipient_wrap_key_override_for_test(
    sender: &DeviceKeyBundle,
    sender_manifest: &DeviceManifest,
    recipient_manifest: &DeviceManifest,
    alternate_recipient: &DeviceKeyBundle,
    metadata: PacketMetadata,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<PacketEnvelope, CryptoError> {
    validate_encrypt_inputs(
        sender,
        sender_manifest,
        recipient_manifest,
        &metadata,
        plaintext,
    )?;
    let [recipient] = recipient_manifest.id_body.active_devices.as_slice() else {
        return Err(CryptoError::InvalidProtocolBody);
    };
    let alternate_key = alternate_recipient.encryption_key().public_key();
    if alternate_key == recipient.encryption_public_key {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let mut overridden = recipient.clone();
    overridden.encryption_public_key = alternate_key;
    let mut nonce = [0_u8; 24];
    entropy.fill(&mut nonce)?;
    encrypt_packet_prevalidated(
        sender,
        PacketParties::legacy(sender_manifest, recipient_manifest),
        std::slice::from_ref(&overridden),
        metadata,
        PacketNonce::from_bytes(nonce),
        plaintext,
        entropy,
    )
}

fn validate_encrypt_inputs(
    sender: &DeviceKeyBundle,
    sender_manifest: &DeviceManifest,
    recipient_manifest: &DeviceManifest,
    metadata: &PacketMetadata,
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

/// Already-validated semantic selectors for the one packet sealing primitive.
struct PacketParties {
    sender_account: hub_core::ids::AccountId,
    recipient_account: hub_core::ids::AccountId,
    sender_manifest: hub_core::ids::ManifestId,
    recipient_manifest: hub_core::ids::ManifestId,
}
impl PacketParties {
    fn legacy(sender: &DeviceManifest, recipient: &DeviceManifest) -> Self {
        Self {
            sender_account: sender.id_body.account_id,
            recipient_account: recipient.id_body.account_id,
            sender_manifest: sender.manifest_id,
            recipient_manifest: recipient.manifest_id,
        }
    }
}

// Keep validated identities, recipients, nonce and entropy explicit at this encryption boundary.
#[allow(clippy::too_many_arguments)]
fn encrypt_packet_prevalidated(
    sender: &DeviceKeyBundle,
    parties: PacketParties,
    recipient_entries: &[hub_core::manifest::ActiveDeviceEntry],
    metadata: PacketMetadata,
    nonce: PacketNonce,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<PacketEnvelope, CryptoError> {
    let packet_aad = PacketAad {
        ext: Default::default(),
        version: WireVersion::new(),
        delivery_id: metadata.delivery_id,
        delivery_revision: metadata.delivery_revision,
        from_account: parties.sender_account,
        from_device: sender.device_id(),
        from_device_generation: sender.generation(),
        to_account: parties.recipient_account,
        packet_seq: metadata.packet_seq,
        nonce,
        created_at_ms: metadata.created_at_ms,
        expires_at_ms: metadata.expires_at_ms,
        sender_manifest_id: parties.sender_manifest,
        recipient_manifest_id: parties.recipient_manifest,
        kind: metadata.kind,
        content_type: metadata.content_type,
        schema_version: metadata.schema_version,
        payload_class: metadata.payload_class,
        key_wrap_suite: KeyWrapSuite::new(),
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
        PacketCiphertext::new(encrypted_payload).map_err(|_| CryptoError::PayloadTooLarge)?;
    let recipient_key_slots =
        build_recipient_slots(&packet_aad, recipient_entries, &content_key, entropy)?;
    let packet_id_body = PacketIdBody {
        version: WireVersion::new(),
        packet_aad: packet_aad.clone(),
        recipient_key_slots: recipient_key_slots.clone(),
        ciphertext: ciphertext.clone(),
    };
    let packet_id =
        derive_packet_id(&packet_id_body).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    let signable = PacketSignable {
        version: WireVersion::new(),
        packet_id,
        packet_id_body,
    };
    let device_signature = sender.sign_packet(&signable)?;

    Ok(PacketEnvelope {
        aad_ext: packet_aad.ext,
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

fn validate_metadata(metadata: &PacketMetadata) -> Result<(), CryptoError> {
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

#[cfg(any(test, feature = "internal-test-hooks"))]
pub fn decrypt_packet(
    recipient: &DeviceKeyBundle,
    recipient_manifest: &DeviceManifest,
    sender_manifest: &DeviceManifest,
    envelope: &PacketEnvelope,
) -> Result<Vec<u8>, CryptoError> {
    decrypt_packet_inner(recipient, recipient_manifest, sender_manifest, envelope)
}

#[derive(Clone)]
pub struct VerifiedPacket {
    envelope: PacketEnvelope,
    plaintext: Vec<u8>,
    receiver_account: hub_core::ids::AccountId,
    receiving_device: hub_core::ids::DeviceId,
    receiving_device_generation: u32,
}

impl VerifiedPacket {
    #[must_use]
    pub fn envelope(&self) -> &PacketEnvelope {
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
    pub fn plaintext(&self) -> &[u8] {
        &self.plaintext
    }
}

impl std::fmt::Debug for VerifiedPacket {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VerifiedPacket")
            .field("delivery_id", &self.envelope.delivery_id)
            .field("delivery_revision", &self.envelope.delivery_revision)
            .field("packet_id", &self.envelope.packet_id)
            .field("receiving_device", &self.receiving_device)
            .finish_non_exhaustive()
    }
}

pub fn decrypt_verified_packet(
    recipient: &DeviceKeyBundle,
    recipient_manifest: &DeviceManifest,
    sender_manifest: &DeviceManifest,
    envelope: &PacketEnvelope,
    now_ms: u64,
) -> Result<VerifiedPacket, CryptoError> {
    validate_manifest(sender_manifest)?;
    let author = require_envelope_context(sender_manifest, recipient_manifest, envelope)?;
    decrypt_verified_packet_from_author(recipient, recipient_manifest, author, envelope, now_ms)
}

/// Opens a packet whose author an artifact authority evaluation already resolved: the author's
/// entry from the named sender manifest, or from the sender's base governance checkpoint when
/// that manifest is below it (Blocker 2, option C). The sender account and manifest were bound
/// by that evaluation; this checks the recipient side, the author selector and the signature.
pub fn decrypt_verified_packet_from_author(
    recipient: &DeviceKeyBundle,
    recipient_manifest: &DeviceManifest,
    author: &ActiveDeviceEntry,
    envelope: &PacketEnvelope,
    now_ms: u64,
) -> Result<VerifiedPacket, CryptoError> {
    validate_manifest(recipient_manifest)?;
    if envelope.to_account != recipient_manifest.id_body.account_id
        || envelope.recipient_manifest_id != recipient_manifest.manifest_id
        || author.device_id != envelope.from_device
        || author.device_generation != envelope.from_device_generation
    {
        return Err(CryptoError::SelectorMismatch);
    }
    require_bundle_entry(recipient, recipient_manifest)?;
    verify_packet_signature(author.signing_public_key, envelope)?;
    let plaintext = open_recipient_slot(recipient, envelope)?;
    if envelope
        .expires_at_ms
        .is_some_and(|expires_at_ms| expires_at_ms <= now_ms)
    {
        return Err(CryptoError::PacketExpired);
    }
    Ok(VerifiedPacket {
        envelope: envelope.clone(),
        plaintext,
        receiver_account: recipient_manifest.id_body.account_id,
        receiving_device: recipient.device_id(),
        receiving_device_generation: recipient.generation(),
    })
}

#[cfg(any(test, feature = "internal-test-hooks"))]
fn decrypt_packet_inner(
    recipient: &DeviceKeyBundle,
    recipient_manifest: &DeviceManifest,
    sender_manifest: &DeviceManifest,
    envelope: &PacketEnvelope,
) -> Result<Vec<u8>, CryptoError> {
    validate_manifest(sender_manifest)?;
    validate_manifest(recipient_manifest)?;
    let sender_entry = require_envelope_context(sender_manifest, recipient_manifest, envelope)?;
    require_bundle_entry(recipient, recipient_manifest)?;
    verify_packet_signature(sender_entry.signing_public_key, envelope)?;
    open_recipient_slot(recipient, envelope)
}

/// P-FORWARD-COMPAT D9: opens a packet this device verified when it took
/// it and kept as received -- a parked one whose content type an older
/// build did not know -- with its own key slot alone. The payload's AEAD
/// binds every envelope field the sender authenticated; the sender's
/// signature and manifests were checked at receipt and are not checked
/// again.
pub fn open_kept_packet(
    recipient: &DeviceKeyBundle,
    envelope: &PacketEnvelope,
) -> Result<Vec<u8>, CryptoError> {
    open_recipient_slot(recipient, envelope)
}

/// The plaintext of `envelope` under `recipient`'s key slot in it.
fn open_recipient_slot(
    recipient: &DeviceKeyBundle,
    envelope: &PacketEnvelope,
) -> Result<Vec<u8>, CryptoError> {
    ensure_supported_suite(envelope.key_wrap_suite)?;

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
    let key_slot_aad = KeySlotAad::from_packet_and_slot(packet_aad.clone(), slot);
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

pub(crate) fn validate_manifest(manifest: &DeviceManifest) -> Result<(), CryptoError> {
    manifest
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    Ok(())
}

pub(crate) fn require_bundle_entry(
    bundle: &DeviceKeyBundle,
    manifest: &DeviceManifest,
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
    sender_manifest: &'a DeviceManifest,
    recipient_manifest: &DeviceManifest,
    envelope: &PacketEnvelope,
) -> Result<&'a ActiveDeviceEntry, CryptoError> {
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
    packet_aad: &PacketAad,
    recipients: &[ActiveDeviceEntry],
    content_key: &[u8; 32],
    entropy: &mut impl EntropySource,
) -> Result<RecipientKeySlots, CryptoError> {
    let mut slots = Vec::with_capacity(recipients.len());
    for target in recipients {
        let encryption_key_id =
            hub_core::wire::derive_encryption_key_id(&target.encryption_public_key);
        let key_slot_aad = KeySlotAad {
            version: WireVersion::new(),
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
        slots.push(RecipientKeySlot {
            target_device: target.device_id,
            target_device_generation: target.device_generation,
            encryption_key_id,
            hpke_enc: HpkeEncapsulation::from_bytes(encapsulated_key),
            wrapped_key_ciphertext: WrappedKeyCiphertext::from_bytes(wrapped_key),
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

fn canonical_aad<T: hub_core::codec::CanonicalBody>(
    domain: AadDomain,
    body: &T,
) -> Result<Vec<u8>, CryptoError> {
    let canonical =
        encode_canonical_body(body).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    aad_transcript(domain, &canonical).map_err(|_| CryptoError::CanonicalTranscriptFailed)
}

fn ensure_supported_suite(suite: KeyWrapSuite) -> Result<(), CryptoError> {
    if suite == KeyWrapSuite::new() {
        Ok(())
    } else {
        Err(CryptoError::UnsupportedKeyWrapSuite)
    }
}
