//! Signed public-MVP request/reject/cancel carriers from ADR 0055.
//! Shape and signature integrity do not establish manifest or epoch authority.

use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    friend_request_attempt::{FriendRequestAttemptBody, derive_friend_request_attempt_id},
    ids::{AccountId, DeviceId, FriendRequestAttemptId, ManifestId},
    limits::{
        FRIEND_REQUEST_CONTROL_SIGNED_BYTES, FRIEND_REQUEST_CONTROL_UNSIGNED_BYTES,
        FRIEND_REQUEST_REJECTION_COOLDOWN_MS,
    },
    wire::{Ed25519Signature, WireVersion},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRequestTarget {
    pub attempt_id: FriendRequestAttemptId,
    pub attempt: FriendRequestAttemptBody,
}

impl FriendRequestTarget {
    pub fn validate_shape(&self) -> Result<(), FriendRequestControlShapeError> {
        if derive_friend_request_attempt_id(&self.attempt)
            .map_err(|_| FriendRequestControlShapeError::InvalidTarget)?
            != self.attempt_id
        {
            return Err(FriendRequestControlShapeError::InvalidTarget);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRequestDecisionAuthor {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub manifest_id: ManifestId,
}

impl FriendRequestDecisionAuthor {
    fn validate_account(&self, expected: AccountId) -> Result<(), FriendRequestControlShapeError> {
        if self.account_id != expected || self.device_id.as_bytes() == &[0; 32] {
            return Err(FriendRequestControlShapeError::InvalidAuthor);
        }
        validate_authority(self.device_generation, self.manifest_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRequestUnsigned {
    pub version: WireVersion,
    pub target: FriendRequestTarget,
    pub author_device_generation: u32,
    pub author_manifest_id: ManifestId,
    pub ext: crate::codec::OpaqueExtensions,
}

impl FriendRequestUnsigned {
    pub fn validate_shape(&self) -> Result<(), FriendRequestControlShapeError> {
        self.target.validate_shape()?;
        validate_authority(self.author_device_generation, self.author_manifest_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendRejectionUnsigned {
    pub version: WireVersion,
    pub target: FriendRequestTarget,
    pub author: FriendRequestDecisionAuthor,
    pub recipient_time_ms: u64,
    /// Absolute recipient-clock deadline, exactly 24 hours after recipient_time_ms.
    pub retry_after_ms: u64,
    pub ext: crate::codec::OpaqueExtensions,
}

impl FriendRejectionUnsigned {
    pub fn validate_shape(&self) -> Result<(), FriendRequestControlShapeError> {
        self.target.validate_shape()?;
        self.author
            .validate_account(self.target.attempt.recipient_account_id)?;
        if self
            .recipient_time_ms
            .checked_add(FRIEND_REQUEST_REJECTION_COOLDOWN_MS)
            != Some(self.retry_after_ms)
        {
            return Err(FriendRequestControlShapeError::InvalidCooldown);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendCancellationUnsigned {
    pub version: WireVersion,
    pub target: FriendRequestTarget,
    pub author: FriendRequestDecisionAuthor,
    pub ext: crate::codec::OpaqueExtensions,
}

impl FriendCancellationUnsigned {
    pub fn validate_shape(&self) -> Result<(), FriendRequestControlShapeError> {
        self.target.validate_shape()?;
        self.author
            .validate_account(self.target.attempt.sender_account_id)
    }
}

fn validate_authority(
    generation: u32,
    manifest: ManifestId,
) -> Result<(), FriendRequestControlShapeError> {
    if generation == 0 || manifest.as_bytes() == &[0; 32] {
        return Err(FriendRequestControlShapeError::InvalidAuthor);
    }
    Ok(())
}

macro_rules! signed_control {
    ($name:ident, $unsigned:ty) => {
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub struct $name {
            pub version: WireVersion,
            pub unsigned: $unsigned,
            pub device_signature: Ed25519Signature,
        }
        impl $name {
            pub fn validate_shape(&self) -> Result<(), FriendRequestControlShapeError> {
                self.unsigned.validate_shape()
            }
        }
    };
}
signed_control!(SignedFriendRequest, FriendRequestUnsigned);
signed_control!(SignedFriendRejection, FriendRejectionUnsigned);
signed_control!(SignedFriendCancellation, FriendCancellationUnsigned);

canonical_body!(
    FriendRequestUnsigned,
    "friend-request-unsigned-v1",
    FRIEND_REQUEST_CONTROL_UNSIGNED_BYTES,
    FriendRequestUnsigned::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &FriendRequestUnsigned| (&value.target).validate_nested_regions()
);
canonical_body!(
    FriendRejectionUnsigned,
    "friend-rejection-unsigned-v1",
    FRIEND_REQUEST_CONTROL_UNSIGNED_BYTES,
    FriendRejectionUnsigned::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &FriendRejectionUnsigned| (&value.target).validate_nested_regions()
);
canonical_body!(
    FriendCancellationUnsigned,
    "friend-cancellation-unsigned-v1",
    FRIEND_REQUEST_CONTROL_UNSIGNED_BYTES,
    FriendCancellationUnsigned::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &FriendCancellationUnsigned| (&value.target).validate_nested_regions()
);
canonical_body!(
    SignedFriendRequest,
    "signed-friend-request-v1",
    FRIEND_REQUEST_CONTROL_SIGNED_BYTES,
    SignedFriendRequest::validate_shape;
    nested = |value: &SignedFriendRequest| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    SignedFriendRejection,
    "signed-friend-rejection-v1",
    FRIEND_REQUEST_CONTROL_SIGNED_BYTES,
    SignedFriendRejection::validate_shape;
    nested = |value: &SignedFriendRejection| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    SignedFriendCancellation,
    "signed-friend-cancellation-v1",
    FRIEND_REQUEST_CONTROL_SIGNED_BYTES,
    SignedFriendCancellation::validate_shape;
    nested = |value: &SignedFriendCancellation| crate::codec::validate_nested_body(&value.unsigned)
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FriendRequestControlShapeError {
    #[error("friend request target is invalid")]
    InvalidTarget,
    #[error("friend request control author is invalid")]
    InvalidAuthor,
    #[error("friend rejection deadline is invalid")]
    InvalidCooldown,
}

impl FriendRequestTarget {
    pub(crate) fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.attempt)?;
        Ok(())
    }
}
