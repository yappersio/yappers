//! Frozen V1 encrypted-packet bodies from ADR 0007.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBodyV1, CanonicalShapeError, CanonicalWireError, WireBodyV1,
        encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{AccountId, DeliveryId, DeviceId, EncryptionKeyId, ManifestId, PacketId},
    limits::{
        INLINE_PLAINTEXT_PAYLOAD_BYTES, PACKET_BODY_BYTES, PAYLOAD_AEAD_TAG_BYTES,
        PAYLOAD_CIPHERTEXT_BYTES, RECIPIENT_SLOTS,
    },
    message::MessageType,
    wire::{
        ContentTypeV1, DescriptorCarrierKindV1, Ed25519SignatureV1, HpkeEncapsulationV1,
        KeyWrapSuiteV1, PacketKindV1, PacketNonceV1, PayloadClassV1, WireVersionV1,
        WrappedKeyCiphertextV1,
    },
};

pub type RecipientKeySlotsV1 = BoundedVec<RecipientKeySlotV1, RECIPIENT_SLOTS>;
pub type PacketCiphertextV1 = BoundedBytes<PAYLOAD_CIPHERTEXT_BYTES>;
pub type DescriptorBytesV1 = BoundedBytes<INLINE_PLAINTEXT_PAYLOAD_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketAadV1 {
    pub version: WireVersionV1,
    pub delivery_id: DeliveryId,
    pub delivery_revision: u32,
    pub from_account: AccountId,
    pub from_device: DeviceId,
    pub from_device_generation: u32,
    pub to_account: AccountId,
    pub packet_seq: u64,
    pub nonce: PacketNonceV1,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub sender_manifest_id: ManifestId,
    pub recipient_manifest_id: ManifestId,
    pub kind: PacketKindV1,
    pub content_type: ContentTypeV1,
    pub schema_version: u16,
    pub payload_class: PayloadClassV1,
    pub key_wrap_suite: KeyWrapSuiteV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipientKeySlotV1 {
    pub target_device: DeviceId,
    pub target_device_generation: u32,
    pub encryption_key_id: EncryptionKeyId,
    pub hpke_enc: HpkeEncapsulationV1,
    pub wrapped_key_ciphertext: WrappedKeyCiphertextV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeySlotAadV1 {
    pub version: WireVersionV1,
    pub packet_aad: PacketAadV1,
    pub target_device: DeviceId,
    pub target_device_generation: u32,
    pub encryption_key_id: EncryptionKeyId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketIdBodyV1 {
    pub version: WireVersionV1,
    pub packet_aad: PacketAadV1,
    pub recipient_key_slots: RecipientKeySlotsV1,
    pub ciphertext: PacketCiphertextV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketSignableV1 {
    pub version: WireVersionV1,
    pub packet_id: PacketId,
    pub packet_id_body: PacketIdBodyV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketEnvelopeV1 {
    pub version: WireVersionV1,
    pub delivery_id: DeliveryId,
    pub delivery_revision: u32,
    pub from_account: AccountId,
    pub from_device: DeviceId,
    pub from_device_generation: u32,
    pub to_account: AccountId,
    pub packet_seq: u64,
    pub nonce: PacketNonceV1,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub sender_manifest_id: ManifestId,
    pub recipient_manifest_id: ManifestId,
    pub kind: PacketKindV1,
    pub content_type: ContentTypeV1,
    pub schema_version: u16,
    pub payload_class: PayloadClassV1,
    pub key_wrap_suite: KeyWrapSuiteV1,
    pub recipient_key_slots: RecipientKeySlotsV1,
    pub ciphertext: PacketCiphertextV1,
    pub packet_id: PacketId,
    pub device_signature: Ed25519SignatureV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayloadDescriptorV1 {
    pub version: WireVersionV1,
    pub descriptor_kind: DescriptorCarrierKindV1,
    pub schema_version: u16,
    pub descriptor_bytes: DescriptorBytesV1,
}

impl PacketAadV1 {
    pub fn validate_shape(&self) -> Result<(), PacketShapeError> {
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

impl RecipientKeySlotV1 {
    pub fn validate_shape(&self) -> Result<(), PacketShapeError> {
        if self.target_device_generation == 0 {
            return Err(PacketShapeError::InvalidRecipientDeviceGeneration);
        }
        Ok(())
    }
}

impl KeySlotAadV1 {
    #[must_use]
    pub fn from_packet_and_slot(packet_aad: PacketAadV1, slot: &RecipientKeySlotV1) -> Self {
        Self {
            version: WireVersionV1::new(),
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

impl PacketIdBodyV1 {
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

impl PacketSignableV1 {
    pub fn validate_integrity(&self) -> Result<(), PacketShapeError> {
        self.packet_id_body.validate_shape()?;
        verify_packet_id(self.packet_id, &self.packet_id_body)
    }
}

impl PacketEnvelopeV1 {
    #[must_use]
    pub fn packet_aad(&self) -> PacketAadV1 {
        PacketAadV1 {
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
    pub fn packet_id_body(&self) -> PacketIdBodyV1 {
        PacketIdBodyV1 {
            version: self.version,
            packet_aad: self.packet_aad(),
            recipient_key_slots: self.recipient_key_slots.clone(),
            ciphertext: self.ciphertext.clone(),
        }
    }

    #[must_use]
    pub fn packet_signable(&self) -> PacketSignableV1 {
        PacketSignableV1 {
            version: self.version,
            packet_id: self.packet_id,
            packet_id_body: self.packet_id_body(),
        }
    }

    pub fn validate_integrity(&self) -> Result<(), PacketShapeError> {
        self.packet_signable().validate_integrity()
    }
}

impl PayloadDescriptorV1 {
    pub fn validate_shape(&self) -> Result<(), PacketShapeError> {
        if self.schema_version == 0 {
            return Err(PacketShapeError::InvalidSchemaVersion);
        }
        Ok(())
    }
}

pub fn derive_packet_id(body: &PacketIdBodyV1) -> Result<PacketId, CanonicalWireError> {
    let canonical = encode_canonical_body(body)?;
    Ok(PacketId::from_bytes(blake3::derive_key(
        IdentifierDomain::Packet.as_str(),
        &canonical,
    )))
}

pub fn verify_packet_id(
    packet_id: PacketId,
    body: &PacketIdBodyV1,
) -> Result<(), PacketShapeError> {
    let derived = derive_packet_id(body).map_err(|_| PacketShapeError::IdentifierEncodingFailed)?;
    if derived != packet_id {
        return Err(PacketShapeError::IdentifierMismatch);
    }
    Ok(())
}

fn slots_are_strictly_sorted(slots: &[RecipientKeySlotV1]) -> bool {
    slots
        .windows(2)
        .all(|pair| slot_selector(&pair[0]) < slot_selector(&pair[1]))
}

fn slot_selector(slot: &RecipientKeySlotV1) -> (DeviceId, u32, EncryptionKeyId) {
    (
        slot.target_device,
        slot.target_device_generation,
        slot.encryption_key_id,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PacketShapeError {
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

macro_rules! canonical_body {
    ($type:ty, $name:literal, $validator:expr) => {
        impl private::Sealed for $type {}

        impl CanonicalBodyV1 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = PACKET_BODY_BYTES;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_body!(PacketAadV1, "packet-aad-v1", PacketAadV1::validate_shape);
canonical_body!(
    KeySlotAadV1,
    "key-slot-aad-v1",
    KeySlotAadV1::validate_shape
);
canonical_body!(
    PacketIdBodyV1,
    "packet-id-body-v1",
    PacketIdBodyV1::validate_shape
);
canonical_body!(
    PacketSignableV1,
    "packet-signable-v1",
    PacketSignableV1::validate_integrity
);
canonical_body!(
    PacketEnvelopeV1,
    "packet-envelope-v1",
    PacketEnvelopeV1::validate_integrity
);
canonical_body!(
    PayloadDescriptorV1,
    "payload-descriptor-v1",
    PayloadDescriptorV1::validate_shape
);

impl WireBodyV1 for PacketEnvelopeV1 {
    const MESSAGE_TYPE: MessageType = MessageType::Packet;
}
