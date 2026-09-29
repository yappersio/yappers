//! Plan slice S47b (ADR 0039): the redacted, device-signed profile one
//! member shows the other members of one Space -- its display name, since
//! plan slice FF1 its personal short friend code, so any member can send it
//! a friend request in one click, and since test round 1, T9 its small
//! profile photo, as on Discord (owner decision, 2026-09-28).
//!
//! A [`RoomMemberProfileCard`] travels only in
//! `RoomScopedFrameKind::MemberProfiles` frames on its Space's governance
//! topic, to peers that read that topic. Its signed `room_id` is a privacy
//! audience and replay boundary: a card issued for one Space is invalid in
//! every other one. It never carries the account profile's about or status,
//! which stay with accepted contacts (`crate::profile_card`). Its avatar is
//! the account profile's own, and must be a small avatar
//! (`crate::profile_avatar`).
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
    domain::{ProfileDisplayName, ProfileSmallAvatar},
    ids::{AccountId, DeviceId, ManifestId, RoomId, RoomScopeId},
    limits::{ROOM_MEMBER_PROFILE_CARD_BYTES, ROOM_MEMBER_PROFILE_CARD_UNSIGNED_BYTES},
    profile_avatar::inspect_small_avatar,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};

/// What a member's device signs: who it is, in which Space, under which
/// manifest, and the display name and photo of which profile revision.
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
    /// Plan slice FF1: the member's personal short friend code, when it has
    /// one: the code other members resolve to send it a friend request.
    pub friend_code: Option<MemberFriendCode>,
    /// Test round 1, T9: the profile revision's small avatar, when it has
    /// one.
    pub small_avatar: Option<ProfileSmallAvatar>,
}

/// Plan slice FF1: a personal short friend code as a member card carries
/// it: ten characters of Crockford base32, normalized (`0-9`, `A-Z` without
/// `I`, `L`, `O` and `U`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberFriendCode([u8; MEMBER_FRIEND_CODE_CHARS]);

/// A member friend code's length.
pub const MEMBER_FRIEND_CODE_CHARS: usize = 10;

impl MemberFriendCode {
    /// `chars` as a code; `None` unless every one is of the alphabet.
    #[must_use]
    pub fn new(chars: [u8; MEMBER_FRIEND_CODE_CHARS]) -> Option<Self> {
        let code = Self(chars);
        code.is_valid().then_some(code)
    }

    /// The code's characters.
    #[must_use]
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }

    fn is_valid(&self) -> bool {
        self.0
            .iter()
            .all(|byte| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(byte))
    }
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
        if self.friend_code.is_some_and(|code| !code.is_valid()) {
            return Err(RoomMemberProfileCardShapeError::InvalidFriendCode);
        }
        if self
            .small_avatar
            .as_ref()
            .is_some_and(|avatar| inspect_small_avatar(avatar.as_slice()).is_err())
        {
            return Err(RoomMemberProfileCardShapeError::InvalidAvatar);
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
    /// Plan slice FF1.
    #[error("room member profile card friend code must be ten code characters")]
    InvalidFriendCode,
    /// Test round 1, T9.
    #[error("room member profile card avatar must be a small avatar")]
    InvalidAvatar,
    #[error("room member profile card device signature must not be zero")]
    ZeroSignature,
}
