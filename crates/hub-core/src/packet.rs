//! Frozen V1 encrypted-packet bodies from ADR 0007.

use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalShapeError, CanonicalWireError, WireBody, encode_canonical_body},
    domains::IdentifierDomain,
    ids::{AccountId, DeliveryId, DeviceId, EncryptionKeyId, ManifestId, PacketId},
    limits::{
        INLINE_PLAINTEXT_PAYLOAD_BYTES, PACKET_BODY_BYTES, PAYLOAD_AEAD_TAG_BYTES,
        PAYLOAD_CIPHERTEXT_BYTES, RECIPIENT_SLOTS,
    },
    message::MessageType,
    wire::{
        ContentType, DescriptorCarrierKind, Ed25519Signature, HpkeEncapsulation, KeyWrapSuite,
        PacketKind, PacketNonce, PayloadClass, WireVersion, WrappedKeyCiphertext,
    },
};

pub type RecipientKeySlots = BoundedVec<RecipientKeySlot, RECIPIENT_SLOTS>;
pub type PacketCiphertext = BoundedBytes<PAYLOAD_CIPHERTEXT_BYTES>;
pub type DescriptorBytes = BoundedBytes<INLINE_PLAINTEXT_PAYLOAD_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketAad {
    pub version: WireVersion,
    pub delivery_id: DeliveryId,
    pub delivery_revision: u32,
    pub from_account: AccountId,
    pub from_device: DeviceId,
    pub from_device_generation: u32,
    pub to_account: AccountId,
    pub packet_seq: u64,
    pub nonce: PacketNonce,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub sender_manifest_id: ManifestId,
    pub recipient_manifest_id: ManifestId,
    pub kind: PacketKind,
    pub content_type: ContentType,
    pub schema_version: u16,
    pub payload_class: PayloadClass,
    pub key_wrap_suite: KeyWrapSuite,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipientKeySlot {
    pub target_device: DeviceId,
    pub target_device_generation: u32,
    pub encryption_key_id: EncryptionKeyId,
    pub hpke_enc: HpkeEncapsulation,
    pub wrapped_key_ciphertext: WrappedKeyCiphertext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeySlotAad {
    pub version: WireVersion,
    pub packet_aad: PacketAad,
    pub target_device: DeviceId,
    pub target_device_generation: u32,
    pub encryption_key_id: EncryptionKeyId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketIdBody {
    pub version: WireVersion,
    pub packet_aad: PacketAad,
    pub recipient_key_slots: RecipientKeySlots,
    pub ciphertext: PacketCiphertext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketSignable {
    pub version: WireVersion,
    pub packet_id: PacketId,
    pub packet_id_body: PacketIdBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketEnvelope {
    pub version: WireVersion,
    pub delivery_id: DeliveryId,
    pub delivery_revision: u32,
    pub from_account: AccountId,
    pub from_device: DeviceId,
    pub from_device_generation: u32,
    pub to_account: AccountId,
    pub packet_seq: u64,
    pub nonce: PacketNonce,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub sender_manifest_id: ManifestId,
    pub recipient_manifest_id: ManifestId,
    pub kind: PacketKind,
    pub content_type: ContentType,
    pub schema_version: u16,
    pub payload_class: PayloadClass,
    pub key_wrap_suite: KeyWrapSuite,
    pub aad_ext: crate::codec::OpaqueExtensions,
    pub recipient_key_slots: RecipientKeySlots,
    pub ciphertext: PacketCiphertext,
    pub packet_id: PacketId,
    pub device_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayloadDescriptor {
    pub version: WireVersion,
    pub descriptor_kind: DescriptorCarrierKind,
    pub schema_version: u16,
    pub descriptor_bytes: DescriptorBytes,
    pub ext: crate::codec::OpaqueExtensions,
}

impl PacketAad {
    pub fn validate_shape(&self) -> Result<(), PacketShapeError> {
        if !self.kind.is_known() {
            return Err(PacketShapeError::Unknown(self.kind.code()));
        }
        if !self.payload_class.is_known() {
            return Err(PacketShapeError::Unknown(self.payload_class.code()));
        }
        if let Some(id) = self.key_wrap_suite.unknown_id() {
            return Err(PacketShapeError::Unknown(id));
        }
        if self.from_device_generation == 0 {
            return Err(PacketShapeError::InvalidSenderDeviceGeneration);
        }
        if self.packet_seq == 0 {
            return Err(PacketShapeError::InvalidPacketSequence);
        }
        if self.schema_version == 0 {
            return Err(PacketShapeError::InvalidSchemaVersion);
        }
        if self
            .expires_at_ms
            .is_some_and(|expires_at_ms| expires_at_ms < self.created_at_ms)
        {
            return Err(PacketShapeError::ExpirationBeforeCreation);
        }
        Ok(())
    }
}

impl RecipientKeySlot {
    pub fn validate_shape(&self) -> Result<(), PacketShapeError> {
        if self.target_device_generation == 0 {
            return Err(PacketShapeError::InvalidRecipientDeviceGeneration);
        }
        Ok(())
    }
}

impl KeySlotAad {
    #[must_use]
    pub fn from_packet_and_slot(packet_aad: PacketAad, slot: &RecipientKeySlot) -> Self {
        Self {
            version: WireVersion::new(),
            packet_aad,
            target_device: slot.target_device,
            target_device_generation: slot.target_device_generation,
            encryption_key_id: slot.encryption_key_id,
        }
    }

    pub fn validate_shape(&self) -> Result<(), PacketShapeError> {
        self.packet_aad.validate_shape()?;
        if self.target_device_generation == 0 {
            return Err(PacketShapeError::InvalidRecipientDeviceGeneration);
        }
        Ok(())
    }
}

impl PacketIdBody {
    pub fn validate_shape(&self) -> Result<(), PacketShapeError> {
        self.packet_aad.validate_shape()?;
        if self.recipient_key_slots.is_empty() {
            return Err(PacketShapeError::EmptyRecipientSlots);
        }
        for slot in self.recipient_key_slots.as_slice() {
            slot.validate_shape()?;
        }
        if !slots_are_strictly_sorted(self.recipient_key_slots.as_slice()) {
            return Err(PacketShapeError::RecipientSlotsNotSortedUnique);
        }
        if self.ciphertext.len() < PAYLOAD_AEAD_TAG_BYTES {
            return Err(PacketShapeError::CiphertextMissingTag);
        }
        Ok(())
    }
}

impl PacketSignable {
    pub fn validate_integrity(&self) -> Result<(), PacketShapeError> {
        self.packet_id_body.validate_shape()?;
        verify_packet_id(self.packet_id, &self.packet_id_body)
    }
}

impl PacketEnvelope {
    #[must_use]
    pub fn packet_aad(&self) -> PacketAad {
        PacketAad {
            ext: self.aad_ext.clone(),
            version: self.version,
            delivery_id: self.delivery_id,
            delivery_revision: self.delivery_revision,
            from_account: self.from_account,
            from_device: self.from_device,
            from_device_generation: self.from_device_generation,
            to_account: self.to_account,
            packet_seq: self.packet_seq,
            nonce: self.nonce,
            created_at_ms: self.created_at_ms,
            expires_at_ms: self.expires_at_ms,
            sender_manifest_id: self.sender_manifest_id,
            recipient_manifest_id: self.recipient_manifest_id,
            kind: self.kind,
            content_type: self.content_type.clone(),
            schema_version: self.schema_version,
            payload_class: self.payload_class,
            key_wrap_suite: self.key_wrap_suite,
        }
    }

    #[must_use]
    pub fn packet_id_body(&self) -> PacketIdBody {
        PacketIdBody {
            version: self.version,
            packet_aad: self.packet_aad(),
            recipient_key_slots: self.recipient_key_slots.clone(),
            ciphertext: self.ciphertext.clone(),
        }
    }

    #[must_use]
    pub fn packet_signable(&self) -> PacketSignable {
        PacketSignable {
            version: self.version,
            packet_id: self.packet_id,
            packet_id_body: self.packet_id_body(),
        }
    }

    pub fn validate_integrity(&self) -> Result<(), PacketShapeError> {
        self.packet_signable().validate_integrity()
    }
}

impl PayloadDescriptor {
    pub fn validate_shape(&self) -> Result<(), PacketShapeError> {
        if !self.descriptor_kind.is_known() {
            return Err(PacketShapeError::Unknown(self.descriptor_kind.code()));
        }
        if self.schema_version == 0 {
            return Err(PacketShapeError::InvalidSchemaVersion);
        }
        Ok(())
    }
}

pub fn derive_packet_id(body: &PacketIdBody) -> Result<PacketId, CanonicalWireError> {
    let canonical = encode_canonical_body(body)?;
    Ok(PacketId::from_bytes(blake3::derive_key(
        IdentifierDomain::Packet.as_str(),
        &canonical,
    )))
}

pub fn verify_packet_id(packet_id: PacketId, body: &PacketIdBody) -> Result<(), PacketShapeError> {
    let derived = derive_packet_id(body).map_err(|_| PacketShapeError::IdentifierEncodingFailed)?;
    if derived != packet_id {
        return Err(PacketShapeError::IdentifierMismatch);
    }
    Ok(())
}

fn slots_are_strictly_sorted(slots: &[RecipientKeySlot]) -> bool {
    slots
        .windows(2)
        .all(|pair| slot_selector(&pair[0]) < slot_selector(&pair[1]))
}

fn slot_selector(slot: &RecipientKeySlot) -> (DeviceId, u32, EncryptionKeyId) {
    (
        slot.target_device,
        slot.target_device_generation,
        slot.encryption_key_id,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PacketShapeError {
    /// The packet names a kind, payload class or key-wrap suite this build does not know.
    #[error("packet names code {0} this build does not know")]
    Unknown(u16),
    #[error("sender device generation must be at least one")]
    InvalidSenderDeviceGeneration,
    #[error("packet sequence must be at least one")]
    InvalidPacketSequence,
    #[error("schema version must be at least one")]
    InvalidSchemaVersion,
    #[error("packet expiry must not precede creation")]
    ExpirationBeforeCreation,
    #[error("recipient device generation must be at least one")]
    InvalidRecipientDeviceGeneration,
    #[error("recipient slots must be strictly sorted and unique")]
    RecipientSlotsNotSortedUnique,
    #[error("packet must contain at least one recipient key slot")]
    EmptyRecipientSlots,
    #[error("packet ciphertext must contain the full AEAD tag")]
    CiphertextMissingTag,
    #[error("derived packet identifier does not match packet id body")]
    IdentifierMismatch,
    #[error("canonical packet identifier body could not be encoded")]
    IdentifierEncodingFailed,
}

/// A packet body's shape error, or the code it names that this build does not know.
fn packet_shape_error(error: PacketShapeError, invalid: &'static str) -> CanonicalShapeError {
    match error {
        PacketShapeError::Unknown(code) => CanonicalShapeError::unknown(code),
        _ => CanonicalShapeError::new(invalid),
    }
}

canonical_body!(
    PacketAad,
    "packet-aad-v1",
    PACKET_BODY_BYTES,
    PacketAad::validate_shape => |error| packet_shape_error(error, "invalid packet-aad-v1");
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    KeySlotAad,
    "key-slot-aad-v1",
    PACKET_BODY_BYTES,
    KeySlotAad::validate_shape => |error| packet_shape_error(error, "invalid key-slot-aad-v1");
    nested = |value: &KeySlotAad| crate::codec::validate_nested_body(&value.packet_aad)
);
canonical_body!(
    PacketIdBody,
    "packet-id-body-v1",
    PACKET_BODY_BYTES,
    PacketIdBody::validate_shape => |error| packet_shape_error(error, "invalid packet-id-body-v1");
    nested = |value: &PacketIdBody| crate::codec::validate_nested_body(&value.packet_aad)
);
canonical_body!(
    PacketSignable,
    "packet-signable-v1",
    PACKET_BODY_BYTES,
    PacketSignable::validate_integrity => |error| packet_shape_error(
        error,
        "invalid packet-signable-v1"
    );
    nested = |value: &PacketSignable| crate::codec::validate_nested_body(&value.packet_id_body)
);
canonical_body!(
    PacketEnvelope,
    "packet-envelope-v1",
    PACKET_BODY_BYTES,
    PacketEnvelope::validate_integrity => |error| packet_shape_error(
        error,
        "invalid packet-envelope-v1"
    );
    nested = |value: &PacketEnvelope| crate::codec::validate_nested_region(&value.aad_ext, crate::limits::SMALL_EXTENSION_BYTES, "packet-aad-v1")
);
canonical_body!(
    PayloadDescriptor,
    "payload-descriptor-v1",
    PACKET_BODY_BYTES,
    PayloadDescriptor::validate_shape
    => |error| packet_shape_error(error, "invalid payload-descriptor-v1");
    ext = crate::limits::SMALL_EXTENSION_BYTES
);

impl WireBody for PacketEnvelope {
    const MESSAGE_TYPE: MessageType = MessageType::Packet;
}
