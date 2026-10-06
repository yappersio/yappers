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
//!
//! # Compact grants (P-KEY-BUNDLE, P-SPACE-SCALE D2)
//!
//! A [`CompactKeyGrantGroup`] seals one epoch's key to up to
//! [`KEY_GRANT_DEVICES_PER_ACCOUNT`] devices of one account: inline in a
//! `KEYS_SEALED_V2` writer action, or as part of a key bundle chunk
//! (`crate::key_bundle`). It names each id once, carries no per-grant
//! signature -- the enclosing operation's signature, or the signed
//! announcement's commitment to the bundle, covers it -- and may carry the
//! epoch's history key beside its content key, as the second message of the
//! same HPKE context. The HPKE AAD ([`CompactKeyGrantAad`]) is rebuilt from
//! the group's and the device's fields plus the grantor: the operation's
//! author, or the announcement's.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::{AccountId, ChannelKeyEpochId, DeviceId, EncryptionKeyId, ManifestId, RoomOperationId},
    limits::{COMPACT_KEY_GRANT_AAD_BYTES, KEY_GRANT_DEVICES_PER_ACCOUNT},
    wire::{ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, WireVersion},
};

/// The HPKE info of a compact key grant (P-KEY-BUNDLE).
pub const CHANNEL_KEY_GRANT_V2_INFO: &[u8] = b"hub.channel-key-grant.v2";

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

/// Who sealed a compact grant: a `KEYS_SEALED_V2` operation's author, or a key
/// bundle's announcement's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyGrantor {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub manifest_id: ManifestId,
}

/// The HPKE AAD of one compact grant (P-KEY-BUNDLE): never on the wire, rebuilt
/// by sealer and opener from the grant, its group, its epoch and its grantor,
/// so a grant cannot be moved to another epoch, grantor or target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactKeyGrantAad {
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
    pub recipient_membership_operation_id: RoomOperationId,
}

impl CompactKeyGrantAad {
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
        if self.version != WireVersion::new()
            || selectors.iter().any(|value| **value == [0; 32])
            || self.grantor_device_generation == 0
            || self.target_device_generation == 0
        {
            return Err(ChannelEpochKeyGrantShapeError::InvalidAad);
        }
        Ok(())
    }
}

/// One device's compact grant: its key sealed under HPKE, and its history key,
/// when it reads the channel's whole history, as the same context's second
/// message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactKeyGrantDevice {
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub hpke_enc: HpkeEncapsulation,
    pub wrapped_key: ContentKeyCiphertext,
    pub wrapped_history_key: Option<ContentKeyCiphertext>,
}

impl CompactKeyGrantDevice {
    pub fn validate_shape(&self) -> Result<(), ChannelEpochKeyGrantShapeError> {
        if self.device_id.as_bytes() == &[0; 32] || self.device_generation == 0 {
            return Err(ChannelEpochKeyGrantShapeError::InvalidAad);
        }
        if self.hpke_enc.as_bytes() == &[0; 32]
            || self.wrapped_key.as_bytes() == &[0; 48]
            || self
                .wrapped_history_key
                .is_some_and(|wrapped| wrapped.as_bytes() == &[0; 48])
        {
            return Err(ChannelEpochKeyGrantShapeError::InvalidCiphertext);
        }
        Ok(())
    }
}

/// One account's compact grants of one epoch: its membership incarnation and
/// manifest once, then up to [`KEY_GRANT_DEVICES_PER_ACCOUNT`] devices,
/// ascending by device id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactKeyGrantGroup {
    pub target_account_id: AccountId,
    pub recipient_membership_operation_id: RoomOperationId,
    pub target_manifest_id: ManifestId,
    pub devices: BoundedVec<CompactKeyGrantDevice, KEY_GRANT_DEVICES_PER_ACCOUNT>,
}

impl CompactKeyGrantGroup {
    pub fn validate_shape(&self) -> Result<(), ChannelEpochKeyGrantShapeError> {
        let devices = self.devices.as_slice();
        if self.target_account_id.as_bytes() == &[0; 32]
            || self.recipient_membership_operation_id.as_bytes() == &[0; 32]
            || self.target_manifest_id.as_bytes() == &[0; 32]
            || devices.is_empty()
            || !devices
                .windows(2)
                .all(|pair| pair[0].device_id < pair[1].device_id)
        {
            return Err(ChannelEpochKeyGrantShapeError::InvalidAad);
        }
        devices
            .iter()
            .try_for_each(CompactKeyGrantDevice::validate_shape)
    }

    /// The HPKE AAD of `device`'s grant in this group, of `epoch_id`, sealed
    /// by `grantor`, to the device key `target_encryption_key_id` names.
    #[must_use]
    pub fn aad(
        &self,
        epoch_id: ChannelKeyEpochId,
        grantor: &KeyGrantor,
        device: &CompactKeyGrantDevice,
        target_encryption_key_id: EncryptionKeyId,
    ) -> CompactKeyGrantAad {
        CompactKeyGrantAad {
            version: WireVersion::new(),
            epoch_id,
            grantor_account_id: grantor.account_id,
            grantor_device_id: grantor.device_id,
            grantor_device_generation: grantor.device_generation,
            grantor_manifest_id: grantor.manifest_id,
            target_account_id: self.target_account_id,
            target_device_id: device.device_id,
            target_device_generation: device.device_generation,
            target_manifest_id: self.target_manifest_id,
            target_encryption_key_id,
            recipient_membership_operation_id: self.recipient_membership_operation_id,
        }
    }

    /// The grant of `device_id` in this group, if it holds one.
    #[must_use]
    pub fn device(&self, device_id: DeviceId) -> Option<&CompactKeyGrantDevice> {
        self.devices
            .as_slice()
            .iter()
            .find(|device| device.device_id == device_id)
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
canonical!(
    CompactKeyGrantAad,
    "compact-key-grant-aad-v1",
    COMPACT_KEY_GRANT_AAD_BYTES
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
