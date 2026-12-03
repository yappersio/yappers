//! Public-MVP friendship attempt identity from ADR 0055.
//!
//! Derivation does not authenticate the epoch, allocate a durable sequence, or
//! authorize a request. Signed request admission must establish those separately.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, encode_canonical_body, private,
    },
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, FriendRequestAttemptId, RelationshipEpochId},
    limits::FRIEND_REQUEST_ATTEMPT_BODY_BYTES,
    wire::WireVersion,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRequestAttemptBody {
    pub version: WireVersion,
    pub sender_account_id: AccountId,
    pub recipient_account_id: AccountId,
    pub relationship_epoch: RelationshipEpochId,
    pub author_device_id: DeviceId,
    pub device_attempt_sequence: u64,
    pub ext: crate::codec::OpaqueExtensions,
}

impl FriendRequestAttemptBody {
    pub fn validate_shape(&self) -> Result<(), FriendRequestAttemptShapeError> {
        if self.sender_account_id.as_bytes() == &[0; 32]
            || self.recipient_account_id.as_bytes() == &[0; 32]
            || self.relationship_epoch.as_bytes() == &[0; 32]
            || self.author_device_id.as_bytes() == &[0; 32]
        {
            return Err(FriendRequestAttemptShapeError::ZeroSelector);
        }
        if self.device_attempt_sequence == 0 {
            return Err(FriendRequestAttemptShapeError::ZeroSequence);
        }
        Ok(())
    }
}

impl private::Sealed for FriendRequestAttemptBody {}

impl CanonicalBody for FriendRequestAttemptBody {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "friend-request-attempt-body-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = FRIEND_REQUEST_ATTEMPT_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("friend request attempt is invalid"))
    }
}

pub fn derive_friend_request_attempt_id(
    body: &FriendRequestAttemptBody,
) -> Result<FriendRequestAttemptId, CanonicalWireError> {
    Ok(FriendRequestAttemptId::from_bytes(blake3::derive_key(
        IdentifierDomain::FriendRequestAttempt.as_str(),
        &encode_canonical_body(body)?,
    )))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FriendRequestAttemptShapeError {
    #[error("friend request attempt selector is zero")]
    ZeroSelector,
    #[error("friend request attempt sequence is zero")]
    ZeroSequence,
}
