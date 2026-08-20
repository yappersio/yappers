use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::{AccountId, CiphertextBlobHash, ContentId, DeviceId, EncryptionKeyId, ManifestId},
    limits::{
        CONTENT_CONTROL_BODY_BYTES, CONTENT_FILE_NAME_BYTES, CONTENT_KEY_SLOTS,
        CONTENT_METADATA_CIPHERTEXT_BYTES, CONTENT_METADATA_PLAINTEXT_BYTES,
        CONTENT_PROVIDER_HINTS,
    },
    manifest::DeviceRouteEnvelope,
    wire::{
        ContentKeyCiphertext, ContentMetadataNonce, ContentType, HpkeEncapsulation, KeyWrapSuite,
        WireVersion,
    },
};

use super::{
    CONTENT_AEAD_TAG_BYTES, CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_PREFIX_BYTES,
    CONTENT_CONTAINER_VERSION, CONTENT_MAX_CIPHERTEXT_BYTES, CONTENT_MAX_PLAINTEXT_BYTES,
};

pub type ContentProviderHints = BoundedVec<DeviceRouteEnvelope, CONTENT_PROVIDER_HINTS>;
pub type ContentKeySlots = BoundedVec<ContentKeySlot, CONTENT_KEY_SLOTS>;
pub type EncryptedMetadataBytes = BoundedBytes<CONTENT_METADATA_CIPHERTEXT_BYTES>;
pub type ContentFileName = BoundedString<CONTENT_FILE_NAME_BYTES>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentKind(u16);

impl ContentKind {
    pub const FILE: Self = Self(1);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    fn from_code(code: u16) -> Result<Self, ContentShapeError> {
        match code {
            1 => Ok(Self::FILE),
            _ => Err(ContentShapeError::UnsupportedContentKind),
        }
    }
}

impl Serialize for ContentKind {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for ContentKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let code = u16::deserialize(deserializer)?;
        Self::from_code(code).map_err(de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentDescriptorBinding {
    pub version: WireVersion,
    pub content_id: ContentId,
    pub content_kind: ContentKind,
    pub container_version: u16,
    pub cipher_suite: u16,
    pub key_wrap_suite: KeyWrapSuite,
    pub revision: u32,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub expires_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentEncryptedMetadata {
    pub nonce: ContentMetadataNonce,
    pub ciphertext: EncryptedMetadataBytes,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentDescriptor {
    pub version: WireVersion,
    pub binding: ContentDescriptorBinding,
    pub encrypted_metadata: ContentEncryptedMetadata,
    pub provider_hints: ContentProviderHints,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentKeySlot {
    pub target_device: DeviceId,
    pub target_device_generation: u32,
    pub encryption_key_id: EncryptionKeyId,
    pub hpke_enc: HpkeEncapsulation,
    pub wrapped_content_key: ContentKeyCiphertext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentKeySlotAad {
    pub version: WireVersion,
    pub binding: ContentDescriptorBinding,
    pub recipient_account: AccountId,
    pub target_device: DeviceId,
    pub target_device_generation: u32,
    pub encryption_key_id: EncryptionKeyId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentOffer {
    pub version: WireVersion,
    pub recipient_account: AccountId,
    pub recipient_manifest_id: ManifestId,
    pub descriptor: ContentDescriptor,
    pub content_key_slots: ContentKeySlots,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentVerifiedReceipt {
    pub version: WireVersion,
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub verified_at_ms: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentPrivateMetadata {
    pub version: WireVersion,
    pub file_name: ContentFileName,
    pub media_type: Option<ContentType>,
    pub plaintext_blake3: [u8; 32],
    pub plaintext_bytes: u64,
}

impl fmt::Debug for ContentPrivateMetadata {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ContentPrivateMetadata([REDACTED])")
    }
}

impl ContentDescriptorBinding {
    pub fn validate_shape(&self) -> Result<(), ContentShapeError> {
        if self.content_kind != ContentKind::FILE {
            return Err(ContentShapeError::UnsupportedContentKind);
        }
        if self.container_version != CONTENT_CONTAINER_VERSION
            || self.cipher_suite != CONTENT_CIPHER_SUITE
            || self.key_wrap_suite != KeyWrapSuite::new()
        {
            return Err(ContentShapeError::UnsupportedSuite);
        }
        if self.revision == 0 {
            return Err(ContentShapeError::ZeroRevision);
        }
        if self.ciphertext_bytes < CONTENT_CONTAINER_PREFIX_BYTES as u64
            || self.ciphertext_bytes > CONTENT_MAX_CIPHERTEXT_BYTES
        {
            return Err(ContentShapeError::InvalidCiphertextSize);
        }
        Ok(())
    }
}

impl ContentEncryptedMetadata {
    pub fn validate_shape(&self) -> Result<(), ContentShapeError> {
        if self.ciphertext.len() < CONTENT_AEAD_TAG_BYTES {
            Err(ContentShapeError::MetadataMissingTag)
        } else {
            Ok(())
        }
    }
}

impl ContentDescriptor {
    pub fn validate_shape(&self) -> Result<(), ContentShapeError> {
        if self.version != self.binding.version {
            return Err(ContentShapeError::VersionMismatch);
        }
        self.binding.validate_shape()?;
        self.encrypted_metadata.validate_shape()?;
        if self.provider_hints.is_empty() {
            return Err(ContentShapeError::EmptyProviderHints);
        }
        for hint in self.provider_hints.as_slice() {
            hint.validate_shape()
                .map_err(|_| ContentShapeError::InvalidProviderHint)?;
        }
        if !self
            .provider_hints
            .as_slice()
            .windows(2)
            .all(|pair| route_selector(&pair[0]) < route_selector(&pair[1]))
        {
            return Err(ContentShapeError::ProviderHintsNotSortedUnique);
        }
        Ok(())
    }
}

fn route_selector(route: &DeviceRouteEnvelope) -> (AccountId, DeviceId, u32) {
    (
        route.unsigned.account_id,
        route.unsigned.device_id,
        route.unsigned.device_generation,
    )
}

impl ContentKeySlot {
    pub fn validate_shape(&self) -> Result<(), ContentShapeError> {
        if self.target_device_generation == 0 {
            Err(ContentShapeError::ZeroDeviceGeneration)
        } else {
            Ok(())
        }
    }
}

impl ContentKeySlotAad {
    #[must_use]
    pub fn from_offer_and_slot(offer: &ContentOffer, slot: &ContentKeySlot) -> Self {
        Self {
            version: WireVersion::new(),
            binding: offer.descriptor.binding.clone(),
            recipient_account: offer.recipient_account,
            target_device: slot.target_device,
            target_device_generation: slot.target_device_generation,
            encryption_key_id: slot.encryption_key_id,
        }
    }

    pub fn validate_shape(&self) -> Result<(), ContentShapeError> {
        self.binding.validate_shape()?;
        if self.target_device_generation == 0 {
            return Err(ContentShapeError::ZeroDeviceGeneration);
        }
        Ok(())
    }
}

impl ContentOffer {
    pub fn validate_shape(&self) -> Result<(), ContentShapeError> {
        if self.version != self.descriptor.version {
            return Err(ContentShapeError::VersionMismatch);
        }
        self.descriptor.validate_shape()?;
        if self.content_key_slots.is_empty() {
            return Err(ContentShapeError::EmptyKeySlots);
        }
        for slot in self.content_key_slots.as_slice() {
            slot.validate_shape()?;
        }
        if !self
            .content_key_slots
            .as_slice()
            .windows(2)
            .all(|pair| content_slot_selector(&pair[0]) < content_slot_selector(&pair[1]))
        {
            return Err(ContentShapeError::KeySlotsNotSortedUnique);
        }
        Ok(())
    }
}

impl ContentVerifiedReceipt {
    pub fn validate_shape(&self) -> Result<(), ContentShapeError> {
        if self.ciphertext_bytes < CONTENT_CONTAINER_PREFIX_BYTES as u64
            || self.ciphertext_bytes > CONTENT_MAX_CIPHERTEXT_BYTES
        {
            return Err(ContentShapeError::InvalidCiphertextSize);
        }
        if self.verified_at_ms == 0 {
            return Err(ContentShapeError::ZeroVerifiedAt);
        }
        Ok(())
    }
}

impl ContentPrivateMetadata {
    pub fn validate_shape(&self) -> Result<(), ContentShapeError> {
        let name = self.file_name.as_str();
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.chars().any(|character| {
                character.is_control() || matches!(character, '/' | '\\' | ':' | '\0')
            })
        {
            return Err(ContentShapeError::InvalidFileName);
        }
        if self.plaintext_bytes > CONTENT_MAX_PLAINTEXT_BYTES {
            return Err(ContentShapeError::InvalidPlaintextSize);
        }
        Ok(())
    }
}

fn content_slot_selector(slot: &ContentKeySlot) -> (DeviceId, u32, EncryptionKeyId) {
    (
        slot.target_device,
        slot.target_device_generation,
        slot.encryption_key_id,
    )
}

macro_rules! canonical_body {
    ($type:ty, $name:literal, $limit:expr, $validator:expr) => {
        impl private::Sealed for $type {}

        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $limit;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_body!(
    ContentDescriptorBinding,
    "content-descriptor-binding-v1",
    256,
    ContentDescriptorBinding::validate_shape
);
canonical_body!(
    ContentKeySlotAad,
    "content-key-slot-aad-v1",
    512,
    ContentKeySlotAad::validate_shape
);
canonical_body!(
    ContentOffer,
    "content-offer-v1",
    CONTENT_CONTROL_BODY_BYTES,
    ContentOffer::validate_shape
);
canonical_body!(
    ContentVerifiedReceipt,
    "content-verified-receipt-v1",
    CONTENT_CONTROL_BODY_BYTES,
    ContentVerifiedReceipt::validate_shape
);
canonical_body!(
    ContentPrivateMetadata,
    "content-private-metadata-v1",
    CONTENT_METADATA_PLAINTEXT_BYTES,
    ContentPrivateMetadata::validate_shape
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ContentShapeError {
    #[error("content kind is unsupported")]
    UnsupportedContentKind,
    #[error("content format or crypto suite is unsupported")]
    UnsupportedSuite,
    #[error("content descriptor revision must be at least one")]
    ZeroRevision,
    #[error("content ciphertext size is invalid")]
    InvalidCiphertextSize,
    #[error("content metadata ciphertext is missing its authentication tag")]
    MetadataMissingTag,
    #[error("content descriptor versions do not match")]
    VersionMismatch,
    #[error("content descriptor requires at least one provider hint")]
    EmptyProviderHints,
    #[error("content provider hint is invalid")]
    InvalidProviderHint,
    #[error("content provider hints must be strictly sorted and unique")]
    ProviderHintsNotSortedUnique,
    #[error("content recipient device generation must be at least one")]
    ZeroDeviceGeneration,
    #[error("content offer requires at least one key slot")]
    EmptyKeySlots,
    #[error("content key slots must be strictly sorted and unique")]
    KeySlotsNotSortedUnique,
    #[error("content file name is invalid")]
    InvalidFileName,
    #[error("content plaintext size is invalid")]
    InvalidPlaintextSize,
    #[error("content verification time must be nonzero")]
    ZeroVerifiedAt,
}
