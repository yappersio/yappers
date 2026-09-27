//! Plan slice S47b (ADR 0039): the redacted, device-signed profile one
//! member shows the other members of one Space -- its display name and
//! nothing else.
//!
//! A [`RoomMemberProfileCard`] travels only in
//! `RoomScopedFrameKind::MemberProfiles` frames on its Space's governance
//! topic, to peers that read that topic. Its signed `room_id` is a privacy
//! audience and replay boundary: a card issued for one Space is invalid in
//! every other one. It never carries the account profile's about, status or
//! avatar, which stay with accepted contacts (`crate::profile_card`).
//!
//! A receiver keeps a card only after checking its device signature against
//! the exact accepted manifest it names
//! (`hub_crypto::verify_room_member_profile_card`) and the author's current
//! membership, and only when its `profile_revision` is newer than the one it
//! holds. These carriers check shape only: a decoded card proves nothing
//! about its signature, its author's authority or membership.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, CanonicalWireError, private},
    domain::ProfileDisplayName,
    ids::{AccountId, DeviceId, ManifestId, RoomId, RoomScopeId},
    limits::{ROOM_MEMBER_PROFILE_CARD_BYTES, ROOM_MEMBER_PROFILE_CARD_UNSIGNED_BYTES},
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};

/// What a member's device signs: who it is, in which Space, under which
/// manifest, and the display name of which profile revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMemberProfileCardUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub manifest_generation: u32,
    pub signer_device_id: DeviceId,
    pub signer_device_generation: u32,
    pub signer_public_key: Ed25519PublicKey,
    /// The account profile's revision the display name comes from.
    pub profile_revision: u64,
    pub display_name: ProfileDisplayName,
    /// The signing device's clock when it made this card.
    pub issued_at_ms: u64,
}

impl RoomMemberProfileCardUnsigned {
    pub fn validate_shape(&self) -> Result<(), RoomMemberProfileCardShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomMemberProfileCardShapeError::VersionMismatch);
        }
        if all_zero(self.room_id.as_bytes()) {
            return Err(RoomMemberProfileCardShapeError::ZeroRoomId);
        }
        if all_zero(self.account_id.as_bytes()) {
            return Err(RoomMemberProfileCardShapeError::ZeroAccountId);
        }
        if all_zero(self.manifest_id.as_bytes()) || all_zero(self.signer_device_id.as_bytes()) {
            return Err(RoomMemberProfileCardShapeError::ZeroSelector);
        }
        if self.manifest_generation == 0 || self.signer_device_generation == 0 {
            return Err(RoomMemberProfileCardShapeError::ZeroGeneration);
        }
        if self.profile_revision == 0 {
            return Err(RoomMemberProfileCardShapeError::ZeroProfileRevision);
        }
        let name = self.display_name.as_str();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(RoomMemberProfileCardShapeError::InvalidDisplayName);
        }
        if self.issued_at_ms == 0 {
            return Err(RoomMemberProfileCardShapeError::ZeroIssueTime);
        }
        Ok(())
    }

    /// The gossip topic this card travels on (ADR 0055 owner decision 37):
    /// its Space's governance scope id.
    pub fn topic(&self) -> Result<RoomScopeId, CanonicalWireError> {
        derive_room_scope_id(&RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::SPACE_GOVERNANCE,
            room_id: self.room_id,
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        })
    }
}

/// A member profile card with its signer device's Ed25519 signature under
/// `SignatureDomain::RoomMemberProfileCard`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMemberProfileCard {
    pub version: WireVersion,
    pub unsigned: RoomMemberProfileCardUnsigned,
    pub device_signature: Ed25519Signature,
}

impl RoomMemberProfileCard {
    pub fn validate_shape(&self) -> Result<(), RoomMemberProfileCardShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomMemberProfileCardShapeError::VersionMismatch);
        }
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(RoomMemberProfileCardShapeError::ZeroSignature);
        }
        Ok(())
    }
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

impl private::Sealed for RoomMemberProfileCardUnsigned {}
impl CanonicalBody for RoomMemberProfileCardUnsigned {
    const BODY_NAME: &'static str = "room-member-profile-card-unsigned-v1";
    const MAX_BODY_BYTES: usize = ROOM_MEMBER_PROFILE_CARD_UNSIGNED_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomMemberProfileCardUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room member profile card"))
    }
}

impl private::Sealed for RoomMemberProfileCard {}
impl CanonicalBody for RoomMemberProfileCard {
    const BODY_NAME: &'static str = "room-member-profile-card-v1";
    const MAX_BODY_BYTES: usize = ROOM_MEMBER_PROFILE_CARD_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomMemberProfileCard::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid signed room member profile card"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomMemberProfileCardShapeError {
    #[error("room member profile card version does not match the current wire version")]
    VersionMismatch,
    #[error("room member profile card room id must not be zero")]
    ZeroRoomId,
    #[error("room member profile card account id must not be zero")]
    ZeroAccountId,
    #[error("room member profile card manifest and signer ids must not be zero")]
    ZeroSelector,
    #[error("room member profile card generations must be nonzero")]
    ZeroGeneration,
    #[error("room member profile card profile revision must be nonzero")]
    ZeroProfileRevision,
    #[error("room member profile card display name must be nonempty without control characters")]
    InvalidDisplayName,
    #[error("room member profile card issue time must be nonzero")]
    ZeroIssueTime,
    #[error("room member profile card device signature must not be zero")]
    ZeroSignature,
}
