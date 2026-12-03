//! T49 human comparison bodies: commit, reveal, confirm and pending.

use serde::{Deserialize, Serialize};

use super::PairingShapeError;
use crate::{
    codec::{CanonicalBody, CanonicalBytes, CanonicalShapeError, OpaqueExtensions, private},
    ids::PairingSessionId,
    limits::{
        PAIRING_COMPARISON_COMMIT_BYTES, PAIRING_COMPARISON_CONFIRM_BYTES,
        PAIRING_COMPARISON_PENDING_BYTES, PAIRING_COMPARISON_REVEAL_BYTES, PROFILE_CARD_BYTES,
        SMALL_EXTENSION_BYTES,
    },
    profile_card::ProfileCard,
    wire::{
        PairingComparisonCommitment, PairingComparisonTag, PairingConfirmationRole, PairingNonce,
        PairingTranscriptDigest, WireVersion,
    },
};

/// The approver's commitment to a fresh comparison nonce, optionally carrying its profile card.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingComparisonCommit {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub transcript_digest: PairingTranscriptDigest,
    pub commitment: PairingComparisonCommitment,
    pub approver_profile: Option<CanonicalBytes<ProfileCard, PROFILE_CARD_BYTES>>,
    pub ext: OpaqueExtensions,
}

/// One side's fresh nonce, opening the approver commitment on the approver frame.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingComparisonReveal {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub transcript_digest: PairingTranscriptDigest,
    pub role: PairingConfirmationRole,
    pub nonce: PairingNonce,
    pub ext: OpaqueExtensions,
}

/// One side's comparison confirmation tag.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingComparisonConfirm {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub transcript_digest: PairingTranscriptDigest,
    pub role: PairingConfirmationRole,
    pub tag: PairingComparisonTag,
    pub ext: OpaqueExtensions,
}

/// The joiner's answer while its person has not confirmed yet.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingComparisonPending {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub transcript_digest: PairingTranscriptDigest,
    pub ext: OpaqueExtensions,
}

impl PairingComparisonCommit {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        validate_session_and_digest(self.session_id, self.transcript_digest)?;
        if all_zero(self.commitment.as_bytes()) {
            return Err(PairingShapeError::ZeroComparisonCommitment);
        }
        Ok(())
    }
}

impl PairingComparisonReveal {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        validate_session_and_digest(self.session_id, self.transcript_digest)?;
        if all_zero(self.nonce.as_bytes()) {
            return Err(PairingShapeError::ZeroNonce);
        }
        Ok(())
    }
}

impl PairingComparisonConfirm {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        validate_session_and_digest(self.session_id, self.transcript_digest)?;
        if all_zero(self.tag.as_bytes()) {
            return Err(PairingShapeError::ZeroComparisonTag);
        }
        Ok(())
    }
}

impl PairingComparisonPending {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        validate_session_and_digest(self.session_id, self.transcript_digest)
    }
}

fn validate_session_and_digest(
    session_id: PairingSessionId,
    transcript_digest: PairingTranscriptDigest,
) -> Result<(), PairingShapeError> {
    if all_zero(session_id.as_bytes()) {
        return Err(PairingShapeError::ZeroSessionId);
    }
    if all_zero(transcript_digest.as_bytes()) {
        return Err(PairingShapeError::ZeroTranscriptDigest);
    }
    Ok(())
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

macro_rules! comparison_body {
    ($name:ident, $body:literal, $max:expr, validate = $validate:ident $(, nested = $nested:ident)?) => {
        impl private::Sealed for $name {}

        impl CanonicalBody for $name {
            const BODY_NAME: &'static str = $body;
            /// bound: object -- the size of one item; nothing accumulates.
            const MAX_BODY_BYTES: usize = $max;
            /// bound: object -- the size of one item; nothing accumulates.
            const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

            fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
                Some(&self.ext)
            }

            $(fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
                $nested(self)
            })?

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                self.$validate()
                    .map_err(|error| error.into_canonical($body))
            }
        }
    };
}

fn validate_commit_nested(
    commit: &PairingComparisonCommit,
) -> Result<(), crate::codec::CanonicalWireError> {
    if let Some(profile) = &commit.approver_profile {
        profile.decode()?;
    }
    Ok(())
}

comparison_body!(
    PairingComparisonCommit,
    "pairing-comparison-commit-v1",
    PAIRING_COMPARISON_COMMIT_BYTES,
    validate = validate_shape,
    nested = validate_commit_nested
);
comparison_body!(
    PairingComparisonReveal,
    "pairing-comparison-reveal-v1",
    PAIRING_COMPARISON_REVEAL_BYTES,
    validate = validate_shape
);
comparison_body!(
    PairingComparisonConfirm,
    "pairing-comparison-confirm-v1",
    PAIRING_COMPARISON_CONFIRM_BYTES,
    validate = validate_shape
);
comparison_body!(
    PairingComparisonPending,
    "pairing-comparison-pending-v1",
    PAIRING_COMPARISON_PENDING_BYTES,
    validate = validate_shape
);

impl std::fmt::Debug for PairingComparisonCommit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingComparisonCommit")
            .field("session_id", &self.session_id)
            .field("has_profile", &self.approver_profile.is_some())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PairingComparisonReveal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingComparisonReveal")
            .field("session_id", &self.session_id)
            .field("role", &self.role)
            .field("nonce", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PairingComparisonConfirm {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingComparisonConfirm")
            .field("session_id", &self.session_id)
            .field("role", &self.role)
            .field("tag", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PairingComparisonPending {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingComparisonPending")
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}
