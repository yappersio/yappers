//! Channel epoch key identity (ADR 0055 owner decision 20).
//!
//! This is pre-key metadata only: an identity that lets every replica agree
//! on which epoch is current. No key material, publication, or authority
//! proof is established here. See [`crate::room_scoped_control`] for the
//! scoped control action that announces an epoch and its context validator.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{AccountId, ChannelKeyEpochId, DeviceId, RoomChannelId, RoomId},
    limits::CHANNEL_KEY_EPOCH_ID_BODY_BYTES,
    wire::WireVersion,
};

/// Immutable identity of one channel epoch key. Derived from the issuing
/// device's account/device/generation, a random nonce, the epoch it replaces
/// and the commitment to the key itself, so two different announcements --
/// and in particular two different keys -- can never share an epoch id (deep
/// red-team finding 4). The `epoch` counter is the value context and later
/// announcements compare against to enforce monotonic replacement (see
/// `validate_channel_key_epoch_context`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelKeyEpochIdBody {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub epoch: u32,
    pub issuer_account_id: AccountId,
    pub issuer_device_id: DeviceId,
    pub issuer_device_generation: u32,
    pub nonce: [u8; 32],
    /// The epoch being replaced, absent for an initial epoch. Part of the id
    /// so two announcements with different histories cannot share one.
    pub previous_epoch_id: Option<ChannelKeyEpochId>,
    /// The epoch key's commitment. Part of the id (deep red-team finding 4),
    /// so two different keys can never share an epoch id.
    pub key_commitment: [u8; 32],
}

impl ChannelKeyEpochIdBody {
    pub fn validate_shape(&self) -> Result<(), ChannelKeyEpochShapeError> {
        if self.room_id.as_bytes() == &[0; 32]
            || self.channel_id.as_bytes() == &[0; 32]
            || self.epoch == 0
            || self.issuer_account_id.as_bytes() == &[0; 32]
            || self.issuer_device_id.as_bytes() == &[0; 32]
            || self.issuer_device_generation == 0
            || self.nonce == [0; 32]
            || self.key_commitment == [0; 32]
            || self
                .previous_epoch_id
                .is_some_and(|previous| previous.as_bytes() == &[0; 32])
        {
            return Err(ChannelKeyEpochShapeError::InvalidIdentity);
        }
        Ok(())
    }
}

pub fn derive_channel_key_epoch_id(
    body: &ChannelKeyEpochIdBody,
) -> Result<ChannelKeyEpochId, CanonicalWireError> {
    Ok(ChannelKeyEpochId::from_bytes(blake3::derive_key(
        IdentifierDomain::ChannelKeyEpochId.as_str(),
        &encode_canonical_body(body)?,
    )))
}

impl private::Sealed for ChannelKeyEpochIdBody {}
impl CanonicalBody for ChannelKeyEpochIdBody {
    const BODY_NAME: &'static str = "channel-key-epoch-id-body-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = CHANNEL_KEY_EPOCH_ID_BODY_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid channel key epoch id body"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ChannelKeyEpochShapeError {
    #[error("invalid channel key epoch identity")]
    InvalidIdentity,
}
