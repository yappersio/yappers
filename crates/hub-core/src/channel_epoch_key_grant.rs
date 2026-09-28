//! Exact-device channel epoch key grants: the channel access issuer seals
//! the epoch key once per currently authorized device rather than sealing a
//! fresh grant per message. Shape validation establishes no authority.
//!
//! Mirrors [`crate::channel_object_grant`] exactly, retargeted at one
//! channel epoch key (ADR 0055 owner decision 20) instead of one
//! channel-object content key. Through ADR 0055 plan slice S27b1, a grant
//! rode a detached carrier outside the channel's own operation log
//! (`ChannelEpochKeyGrantPage`, over `RoomScopedFrameKind::OpsPush`); S27b2
//! (owner decision 26) retired that carrier and moved every grant this
//! module defines into the channel's own log instead; since plan slice S46a
//! (decision 95) up to [`crate::limits::ROOM_SCOPED_KEYS_SEALED_GRANTS`] of
//! them ride one `KEYS_SEALED` action in the sealer's own writer lane
//! ([`crate::room_scoped_writer::RoomScopedWriterKeysSealedAction`]). The
//! grant and its AAD shape defined here are unchanged; only their transport
//! moved. Since plan slice S34b (owner decision 31) the AAD binds the
//! recipient's membership incarnation, which its writer lanes belong to,
//! rather than a channel access grant.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::{AccountId, ChannelKeyEpochId, DeviceId, EncryptionKeyId, ManifestId, RoomOperationId},
    wire::{ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, WireVersion},
};

pub const CHANNEL_EPOCH_KEY_GRANT_INFO: &[u8] = b"hub.channel-epoch-key-grant.v1";
pub const CHANNEL_EPOCH_KEY_GRANT_AAD_BYTES: usize = 309;
pub const CHANNEL_EPOCH_KEY_GRANT_UNSIGNED_BYTES: usize = 390;
pub const CHANNEL_EPOCH_KEY_GRANT_BYTES: usize = 455;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelEpochKeyGrantAad {
    pub version: WireVersion,
    pub epoch_id: ChannelKeyEpochId,
    pub grantor_account_id: AccountId,
    pub grantor_device_id: DeviceId,
    pub grantor_device_generation: u32,
    pub grantor_manifest_id: ManifestId,
    pub target_account_id: AccountId,
    pub target_device_id: DeviceId,
    pub target_device_generation: u32,
    pub target_manifest_id: ManifestId,
    pub target_encryption_key_id: EncryptionKeyId,
    /// The target account's membership incarnation the key is sealed under:
    /// the Space genesis for the owner, its accepting operation for anyone
    /// else.
    pub recipient_membership_operation_id: RoomOperationId,
    pub grant_sequence: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelEpochKeyGrantUnsigned {
    pub version: WireVersion,
    pub aad: ChannelEpochKeyGrantAad,
    pub hpke_enc: HpkeEncapsulation,
    pub wrapped_content_key: ContentKeyCiphertext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelEpochKeyGrant {
    pub version: WireVersion,
    pub unsigned: ChannelEpochKeyGrantUnsigned,
    pub device_signature: Ed25519Signature,
}

impl ChannelEpochKeyGrantAad {
    pub fn validate_shape(&self) -> Result<(), ChannelEpochKeyGrantShapeError> {
        let selectors = [
            self.epoch_id.as_bytes(),
            self.grantor_account_id.as_bytes(),
            self.grantor_device_id.as_bytes(),
            self.grantor_manifest_id.as_bytes(),
            self.target_account_id.as_bytes(),
            self.target_device_id.as_bytes(),
            self.target_manifest_id.as_bytes(),
            self.target_encryption_key_id.as_bytes(),
            self.recipient_membership_operation_id.as_bytes(),
        ];
        if selectors.iter().any(|value| **value == [0; 32])
            || self.grantor_device_generation == 0
            || self.target_device_generation == 0
            || self.grant_sequence == 0
        {
            return Err(ChannelEpochKeyGrantShapeError::InvalidAad);
        }
        Ok(())
    }
}

impl ChannelEpochKeyGrantUnsigned {
    pub fn validate_shape(&self) -> Result<(), ChannelEpochKeyGrantShapeError> {
        self.aad.validate_shape()?;
        if self.hpke_enc.as_bytes() == &[0; 32] || self.wrapped_content_key.as_bytes() == &[0; 48] {
            return Err(ChannelEpochKeyGrantShapeError::InvalidCiphertext);
        }
        Ok(())
    }
}

impl ChannelEpochKeyGrant {
    pub fn validate_shape(&self) -> Result<(), ChannelEpochKeyGrantShapeError> {
        self.unsigned.validate_shape()?;
        if self.device_signature.as_bytes() == &[0; 64] {
            return Err(ChannelEpochKeyGrantShapeError::InvalidSignature);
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
                    .map_err(|_| CanonicalShapeError::new("invalid channel epoch key grant"))
            }
        }
    };
}
canonical!(
    ChannelEpochKeyGrantAad,
    "channel-epoch-key-grant-aad-v1",
    CHANNEL_EPOCH_KEY_GRANT_AAD_BYTES
);
canonical!(
    ChannelEpochKeyGrantUnsigned,
    "channel-epoch-key-grant-unsigned-v1",
    CHANNEL_EPOCH_KEY_GRANT_UNSIGNED_BYTES
);
canonical!(
    ChannelEpochKeyGrant,
    "channel-epoch-key-grant-v1",
    CHANNEL_EPOCH_KEY_GRANT_BYTES
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ChannelEpochKeyGrantShapeError {
    #[error("invalid channel epoch key-grant selectors")]
    InvalidAad,
    #[error("invalid channel epoch key-grant HPKE output")]
    InvalidCiphertext,
    #[error("invalid channel epoch key-grant signature")]
    InvalidSignature,
}
