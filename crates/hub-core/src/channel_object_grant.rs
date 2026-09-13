//! Detached exact-device key grants. Shape validation establishes no authority.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::{
        AccountId, ChannelObjectCommitmentDigest, DeviceId, EncryptionKeyId, ManifestId,
        RoomOperationId,
    },
    wire::{ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, WireVersion},
};

pub const CHANNEL_OBJECT_KEY_GRANT_INFO: &[u8] = b"hub.channel-object-key-grant.v1";
pub const CHANNEL_OBJECT_KEY_GRANT_AAD_BYTES: usize = 373;
pub const CHANNEL_OBJECT_KEY_GRANT_UNSIGNED_BYTES: usize = 454;
pub const CHANNEL_OBJECT_KEY_GRANT_BYTES: usize = 519;
pub const CHANNEL_OBJECT_KEY_GRANT_PAGE_ITEMS: usize = 32;
pub const CHANNEL_OBJECT_KEY_GRANT_PAGE_BYTES: usize = 64 * 1_024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelObjectKeyGrantAad {
    pub version: WireVersion,
    pub object_commitment_digest: ChannelObjectCommitmentDigest,
    pub origin_publication_operation_id: RoomOperationId,
    pub reference_publication_operation_id: RoomOperationId,
    pub grantor_account_id: AccountId,
    pub grantor_device_id: DeviceId,
    pub grantor_device_generation: u32,
    pub grantor_manifest_id: ManifestId,
    pub target_account_id: AccountId,
    pub target_device_id: DeviceId,
    pub target_device_generation: u32,
    pub target_manifest_id: ManifestId,
    pub target_encryption_key_id: EncryptionKeyId,
    pub recipient_access_grant_operation_id: RoomOperationId,
    pub grant_sequence: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelObjectKeyGrantUnsigned {
    pub version: WireVersion,
    pub aad: ChannelObjectKeyGrantAad,
    pub hpke_enc: HpkeEncapsulation,
    pub wrapped_content_key: ContentKeyCiphertext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelObjectKeyGrant {
    pub version: WireVersion,
    pub unsigned: ChannelObjectKeyGrantUnsigned,
    pub device_signature: Ed25519Signature,
}

/// A bounded batch, with no completeness, absence or pagination assertion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelObjectKeyGrantPage {
    pub version: WireVersion,
    pub grants: BoundedVec<ChannelObjectKeyGrant, CHANNEL_OBJECT_KEY_GRANT_PAGE_ITEMS>,
}

impl ChannelObjectKeyGrantAad {
    pub fn validate_shape(&self) -> Result<(), ChannelObjectKeyGrantShapeError> {
        let selectors = [
            self.object_commitment_digest.as_bytes(),
            self.origin_publication_operation_id.as_bytes(),
            self.reference_publication_operation_id.as_bytes(),
            self.grantor_account_id.as_bytes(),
            self.grantor_device_id.as_bytes(),
            self.grantor_manifest_id.as_bytes(),
            self.target_account_id.as_bytes(),
            self.target_device_id.as_bytes(),
            self.target_manifest_id.as_bytes(),
            self.target_encryption_key_id.as_bytes(),
            self.recipient_access_grant_operation_id.as_bytes(),
        ];
        if selectors.iter().any(|value| **value == [0; 32])
            || self.grantor_device_generation == 0
            || self.target_device_generation == 0
            || self.grant_sequence == 0
        {
            return Err(ChannelObjectKeyGrantShapeError::InvalidAad);
        }
        Ok(())
    }
}

impl ChannelObjectKeyGrantUnsigned {
    pub fn validate_shape(&self) -> Result<(), ChannelObjectKeyGrantShapeError> {
        self.aad.validate_shape()?;
        if self.hpke_enc.as_bytes() == &[0; 32] || self.wrapped_content_key.as_bytes() == &[0; 48] {
            return Err(ChannelObjectKeyGrantShapeError::InvalidCiphertext);
        }
        Ok(())
    }
}

impl ChannelObjectKeyGrant {
    pub fn validate_shape(&self) -> Result<(), ChannelObjectKeyGrantShapeError> {
        self.unsigned.validate_shape()?;
        if self.device_signature.as_bytes() == &[0; 64] {
            return Err(ChannelObjectKeyGrantShapeError::InvalidSignature);
        }
        Ok(())
    }
}

impl ChannelObjectKeyGrantPage {
    pub fn validate_shape(&self) -> Result<(), ChannelObjectKeyGrantShapeError> {
        for grant in self.grants.as_slice() {
            grant.validate_shape()?;
        }
        Ok(())
    }
}

macro_rules! canonical {
    ($ty:ty, $name:literal, $limit:expr) => {
        impl private::Sealed for $ty {}
        impl CanonicalBody for $ty {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $limit;
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                self.validate_shape()
                    .map_err(|_| CanonicalShapeError::new("invalid channel object key grant"))
            }
        }
    };
}
canonical!(
    ChannelObjectKeyGrantAad,
    "channel-object-key-grant-aad-v1",
    CHANNEL_OBJECT_KEY_GRANT_AAD_BYTES
);
canonical!(
    ChannelObjectKeyGrantUnsigned,
    "channel-object-key-grant-unsigned-v1",
    CHANNEL_OBJECT_KEY_GRANT_UNSIGNED_BYTES
);
canonical!(
    ChannelObjectKeyGrant,
    "channel-object-key-grant-v1",
    CHANNEL_OBJECT_KEY_GRANT_BYTES
);
canonical!(
    ChannelObjectKeyGrantPage,
    "channel-object-key-grant-page-v1",
    CHANNEL_OBJECT_KEY_GRANT_PAGE_BYTES
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ChannelObjectKeyGrantShapeError {
    #[error("invalid channel object key-grant selectors")]
    InvalidAad,
    #[error("invalid channel object key-grant HPKE output")]
    InvalidCiphertext,
    #[error("invalid channel object key-grant signature")]
    InvalidSignature,
}
