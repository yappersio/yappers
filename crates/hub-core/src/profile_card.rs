//! Device-signed presentation of the current account profile.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, extensions, private},
    domain::{ProfileBannerKey, ProfileDisplayName, ProfileText},
    ids::{AccountId, DeviceId, ManifestId},
    limits::{MAX_JS_SAFE_INTEGER, PROFILE_CARD_BYTES, PROFILE_EXTENSION_BYTES},
    profile_avatar::ProfileAvatarBlobRef,
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};

/// Plan slice S47a: the friend-packet content type a device sends its
/// current [`ProfileCard`] to each accepted contact under.
pub const PROFILE_CARD_CONTENT_TYPE: &str = "application/vnd.hub.profile-card.v1";

/// Test round 0.0.1 #58: the friend-packet content type an accepted contact asks for this
/// account's current [`ProfileCard`] under, when it holds none or a stale one. Its body is
/// empty; the answer is the card, sent as any other under [`PROFILE_CARD_CONTENT_TYPE`].
pub const PROFILE_CARD_REQUEST_CONTENT_TYPE: &str = "application/vnd.hub.profile-card-request.v1";

extensions! {
    /// A profile card's extension region (P-FORWARD-COMPAT).
    pub struct ProfileCardExt {
        /// The backdrop the profile shows as its banner; `None` shows the default.
        2 => banner: ProfileBannerKey,
        /// The immutable profile photo, fetched by authorized siblings and friends.
        4 => small_avatar_ref: ProfileAvatarBlobRef,
        /// The profile's automated-account flag (`ProfileSetExt::automated`): `Some(true)` for a
        /// bot, absent for a person.
        6 => automated: bool,
        /// The profile's command list reference (`ProfileSetExt::commands`).
        8 => commands: crate::bot_commands::BotCommandsRef,
        /// Whether friends may send this account ephemeral pokes. Absent means false.
        10 => accepts_pokes: bool,
        /// The profile's AI-operated flag (`ProfileSetExt::ai_operated`): `Some(true)` for a bot
        /// an AI model operates, absent otherwise.
        12 => ai_operated: bool,
    }
}

/// Shareable profile projection. Account Automerge state remains authoritative.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileCardUnsigned {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub manifest_generation: u32,
    pub signer_device_id: DeviceId,
    pub signer_device_generation: u32,
    pub signer_public_key: Ed25519PublicKey,
    pub profile_revision: u64,
    pub display_name: ProfileDisplayName,
    pub about: Option<ProfileText>,
    pub status: Option<ProfileText>,
    pub issued_at_ms: u64,
    pub ext: ProfileCardExt,
}

/// A device-signed card. `unsigned` comes last, so its extension region ends the card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileCard {
    pub version: WireVersion,
    pub device_signature: Ed25519Signature,
    pub unsigned: ProfileCardUnsigned,
}

impl ProfileCardUnsigned {
    pub fn validate_shape(&self) -> Result<(), ProfileCardShapeError> {
        if self.manifest_generation == 0 || self.signer_device_generation == 0 {
            return Err(ProfileCardShapeError::InvalidGeneration);
        }
        if self.profile_revision == 0 || self.profile_revision > MAX_JS_SAFE_INTEGER {
            return Err(ProfileCardShapeError::InvalidProfileRevision);
        }
        if self.issued_at_ms == 0 {
            return Err(ProfileCardShapeError::InvalidIssueTime);
        }
        let name = self.display_name.as_str();
        if name.is_empty()
            || name.chars().any(char::is_control)
            || name.chars().any(crate::display_text::is_bidi_control)
        {
            return Err(ProfileCardShapeError::InvalidDisplayName);
        }
        if let Some(banner) = &self.ext.banner {
            banner
                .validate_shape()
                .map_err(|_| ProfileCardShapeError::InvalidBannerKey)?;
        }
        if let Some(reference) = &self.ext.small_avatar_ref {
            reference
                .validate_shape()
                .map_err(|_| ProfileCardShapeError::InvalidAvatarReference)?;
        }
        if self.ext.automated == Some(false) {
            return Err(ProfileCardShapeError::InvalidAutomatedFlag);
        }
        if self
            .ext
            .commands
            .is_some_and(|commands| !commands.is_valid())
        {
            return Err(ProfileCardShapeError::InvalidCommands);
        }
        if self.ext.accepts_pokes == Some(false) {
            return Err(ProfileCardShapeError::InvalidPokesFlag);
        }
        if self.ext.ai_operated == Some(false)
            || (self.ext.ai_operated == Some(true) && self.ext.automated != Some(true))
        {
            return Err(ProfileCardShapeError::InvalidAiOperatedFlag);
        }
        Ok(())
    }
}

impl ProfileCard {
    pub fn validate_shape(&self) -> Result<(), ProfileCardShapeError> {
        self.unsigned.validate_shape()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProfileCardShapeError {
    #[error("profile card generation must be nonzero")]
    InvalidGeneration,
    #[error("profile revision must be 1 to 2^53 - 1")]
    InvalidProfileRevision,
    #[error("profile card issue time must be nonzero")]
    InvalidIssueTime,
    #[error("profile display name is empty or contains control or bidi characters")]
    InvalidDisplayName,
    #[error("profile card banner key is invalid")]
    InvalidBannerKey,
    #[error("profile card avatar reference is invalid")]
    InvalidAvatarReference,
    #[error("profile card automated flag is absent when unset, never false")]
    InvalidAutomatedFlag,
    #[error("profile card command list reference is invalid")]
    InvalidCommands,
    #[error("profile card poke flag is absent when unset, never false")]
    InvalidPokesFlag,
    #[error(
        "profile card AI-operated flag is absent when unset, never false, and needs the automated flag"
    )]
    InvalidAiOperatedFlag,
}

impl private::Sealed for ProfileCardUnsigned {}
impl CanonicalBody for ProfileCardUnsigned {
    const BODY_NAME: &'static str = "profile-card-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = PROFILE_CARD_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = PROFILE_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        ProfileCardUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid profile card unsigned body"))
    }
}

impl private::Sealed for ProfileCard {}
impl CanonicalBody for ProfileCard {
    const BODY_NAME: &'static str = "profile-card-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = PROFILE_CARD_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = PROFILE_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.unsigned.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        ProfileCard::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid profile card"))
    }
}
