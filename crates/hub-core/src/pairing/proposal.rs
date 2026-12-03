//! Existing pairing authorization proposal with critical mailbox slot proposals.
//!
//! Core pairing fields and validators remain unchanged. Field 3 contains one
//! bounded canonical slot proposal batch; it binds this transcript and device.
//! This pure boundary grants no membership or slot rights before root approval.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::{PairingShapeError, all_zero, derive_pairing_transcript_digest};
use crate::codec::CanonicalBytes;
use crate::codec::CanonicalShapeError;
use crate::codec::CanonicalWireError;
use crate::codec::ExtensionRegion;
use crate::codec::canonical_body;
use crate::codec::extensions;
use crate::ids::AccountId;
use crate::ids::DeviceId;
use crate::ids::PairingSessionId;
use crate::mailbox::bootstrap::SlotProposalBatch;
use crate::manifest::DeviceRouteEnvelope;
use crate::pairing::PairingPreAuthorizationTranscript;
use crate::pairing::PairingStableDeviceProof;
use crate::wire::Ed25519PublicKey;
use crate::wire::PairingTranscriptDigest;
use crate::wire::WireVersion;
use crate::wire::X25519PublicKey;
use serde::{Deserialize, Serialize};

/// Exact proposal cap: existing 8,448-byte core plus the reserved E1024 region.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const PAIRING_PROPOSAL_MAX_BYTES: usize = crate::limits::PAIRING_AUTHORIZATION_PROPOSAL_BYTES;

/// Canonical slot batch wrapper with redacted Debug for extension diagnostics.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PairingSlotProposals(CanonicalBytes<SlotProposalBatch, 911>);

impl PairingSlotProposals {
    /// Encodes one valid batch within the 911-byte canonical boundary.
    pub fn from_batch(batch: &SlotProposalBatch) -> Result<Self, CanonicalWireError> {
        CanonicalBytes::from_value(batch).map(Self)
    }

    /// Decodes the exact retained batch; future critical fields remain Unknown.
    pub fn decode(&self) -> Result<SlotProposalBatch, CanonicalWireError> {
        self.0.decode()
    }

    /// Exact canonical batch bytes, excluding the CB length prefix.
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl std::fmt::Debug for PairingSlotProposals {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PairingSlotProposals([REDACTED])")
    }
}

extensions! {
    /// Final E1024 pairing proposal fields; field 3 is critical for mailbox enrollment.
    pub struct PairingProposalExtensions {
        /// Canonical proposal batch bound to this account/device/transcript.
        3 => slot_proposals: PairingSlotProposals,
    }
}

/// Current proposal with unchanged core fields and one final extension region.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingAuthorizationProposal {
    /// Existing account wire family.
    pub version: WireVersion,
    /// Authenticated nonzero pairing session.
    pub session_id: PairingSessionId,
    /// Account requested by the new device.
    pub requested_account_id: AccountId,
    /// Account-local device identity being authorized.
    pub initiator_device_id: DeviceId,
    /// Nonzero proposed authority generation.
    pub proposed_device_generation: u32,
    /// New device signing key.
    pub signing_public_key: Ed25519PublicKey,
    /// New device encryption key.
    pub encryption_public_key: X25519PublicKey,
    /// Exact authenticated pairing transcript digest.
    pub transcript_digest: PairingTranscriptDigest,
    /// Existing device-signed stable-identity possession proof.
    pub stable_device_proof: PairingStableDeviceProof,
    /// Existing optional signed live-route evidence.
    pub initial_route: Option<DeviceRouteEnvelope>,
    /// Final E1024 region with optional critical mailbox proposal field 3.
    pub ext: PairingProposalExtensions,
}

impl PairingAuthorizationProposal {
    /// Reuses existing core validation and binds a present slot batch to this exact proposal.
    ///
    /// Absence does not invent an enrollment requirement; an enrollment operation
    /// separately requires the proposals it needs before advertising readiness.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.stable_device_proof
            .validate_nested_regions()
            .map_err(crate::codec::child_error)?;
        if let Some(route) = &self.initial_route {
            crate::codec::validate_nested_body(route).map_err(crate::codec::child_error)?;
        }
        self.validate_core_shape()
            .map_err(|_| CanonicalShapeError::new("invalid pairing proposal core"))?;
        self.validate_core_budget()?;
        if let Some(proposals) = &self.ext.slot_proposals {
            let batch = proposals.decode().map_err(crate::codec::child_error)?;
            if batch.account != self.requested_account_id
                || batch.device != self.initiator_device_id
                || batch.generation != self.proposed_device_generation
                || batch.purpose != crate::mailbox::bootstrap::SlotProposalPurpose::PAIRING
                || batch.context != *self.transcript_digest.as_bytes()
            {
                return Err(CanonicalShapeError::new(
                    "mailbox proposals do not bind this pairing transcript",
                ));
            }
        }
        Ok(())
    }

    /// Checks existing transcript/identity possession and mailbox batch bindings.
    pub fn validate_for_transcript(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<(), CanonicalShapeError> {
        self.validate_shape()?;
        self.validate_core_for_transcript(transcript)
            .map_err(|_| CanonicalShapeError::new("pairing authorization transcript mismatch"))?;
        if let Some(proposals) = &self.ext.slot_proposals {
            let targets = transcript
                .challenge
                .known_slot_targets()
                .map_err(crate::codec::child_error)?;
            let batch = proposals.decode().map_err(crate::codec::child_error)?;
            if targets.is_empty() || targets.len() != batch.proposals.len() {
                return Err(CanonicalShapeError::new(
                    "pairing authorization transcript mismatch",
                ));
            }
            for (target, proposed) in targets.iter().zip(batch.proposals.as_slice()) {
                let proposed = proposed.decode().map_err(crate::codec::child_error)?;
                if target.store_id != proposed.store_id || target.allocation != proposed.allocation
                {
                    return Err(CanonicalShapeError::new(
                        "pairing authorization transcript mismatch",
                    ));
                }
            }
        }
        Ok(())
    }
}

canonical_body!(PairingAuthorizationProposal, "pairing-authorization-proposal-v1", PAIRING_PROPOSAL_MAX_BYTES,
PairingAuthorizationProposal::validate_shape => |error| error;
ext = 1024;
nested = |value: &PairingAuthorizationProposal| {
    value.stable_device_proof.validate_nested_regions()?;
    if let Some(route) = &value.initial_route { crate::codec::validate_nested_body(route)?; }
    if let Some(proposals) = &value.ext.slot_proposals { proposals.decode()?; }
    Ok(())
});

impl PairingAuthorizationProposal {
    /// Validates optional route evidence for independent cache admission.
    pub fn validate_initial_route_shape(&self) -> Result<(), PairingShapeError> {
        if let Some(route) = &self.initial_route {
            route
                .validate_shape()
                .map_err(|_| PairingShapeError::InvalidInitialRoute)?;
            if route.unsigned.account_id != self.requested_account_id
                || route.unsigned.device_id != self.initiator_device_id
                || route.unsigned.device_generation != self.proposed_device_generation
                || all_zero(route.device_signature.as_bytes())
            {
                return Err(PairingShapeError::InvalidInitialRoute);
            }
        }
        Ok(())
    }
    fn validate_core_shape(&self) -> Result<(), PairingShapeError> {
        if all_zero(self.session_id.as_bytes()) {
            return Err(PairingShapeError::ZeroSessionId);
        }
        if all_zero(self.requested_account_id.as_bytes()) {
            return Err(PairingShapeError::ZeroRequestedAccountId);
        }
        if all_zero(self.initiator_device_id.as_bytes()) {
            return Err(PairingShapeError::ZeroDeviceId);
        }
        if self.proposed_device_generation == 0 {
            return Err(PairingShapeError::ZeroDeviceGeneration);
        }
        if all_zero(self.signing_public_key.as_bytes()) {
            return Err(PairingShapeError::ZeroSigningKey);
        }
        if all_zero(self.encryption_public_key.as_bytes()) {
            return Err(PairingShapeError::ZeroEncryptionKey);
        }
        if all_zero(self.transcript_digest.as_bytes()) {
            return Err(PairingShapeError::ZeroTranscriptDigest);
        }
        self.stable_device_proof.validate_shape()?;
        let proof = &self.stable_device_proof.unsigned;
        if proof.device_id != self.initiator_device_id
            || proof.device_generation != self.proposed_device_generation
            || proof.signing_public_key != self.signing_public_key
            || proof.encryption_public_key != self.encryption_public_key
            || proof.requested_account_id != self.requested_account_id
        {
            return Err(PairingShapeError::InvalidStableDeviceProof);
        }
        if self.initial_route.as_ref().is_some_and(|route| {
            route.unsigned.account_id != self.requested_account_id
                || route.unsigned.device_id != self.initiator_device_id
                || route.unsigned.device_generation != self.proposed_device_generation
                || route.validate_shape().is_err()
        }) {
            return Err(PairingShapeError::InvalidInitialRoute);
        }
        Ok(())
    }

    fn validate_core_for_transcript(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<(), PairingShapeError> {
        self.validate_core_shape()?;
        transcript.validate_shape()?;
        let offer = &transcript.offer;
        let proof = &self.stable_device_proof.unsigned;
        let digest = derive_pairing_transcript_digest(transcript)
            .map_err(|_| PairingShapeError::AuthorizationTranscriptMismatch)?;
        if self.session_id != offer.session_id
            || self.requested_account_id != transcript.challenge.requested_account_id
            || self.initiator_device_id != offer.initiator_device_id
            || self.proposed_device_generation != offer.proposed_device_generation
            || self.signing_public_key != offer.signing_public_key
            || self.encryption_public_key != offer.encryption_public_key
            || self.transcript_digest != digest
            || proof.session_id != offer.session_id
            || proof.transcript_digest != digest
            || proof.iroh_endpoint_id != offer.initiator_endpoint_id
        {
            return Err(PairingShapeError::AuthorizationTranscriptMismatch);
        }
        Ok(())
    }
}

impl PairingAuthorizationProposal {
    fn validate_core_budget(&self) -> Result<(), CanonicalShapeError> {
        let total = postcard::experimental::serialized_size(self)
            .map_err(|_| CanonicalShapeError::new("pairing proposal size cannot be measured"))?;
        let region = if self.ext.is_empty() {
            1
        } else {
            self.ext.encoded_len()
        };
        let core = total
            .checked_sub(region)
            .ok_or_else(|| CanonicalShapeError::new("pairing proposal size arithmetic failed"))?;
        if core > crate::limits::PAIRING_AUTHORIZATION_PROPOSAL_CORE_BYTES {
            return Err(CanonicalShapeError::new(
                "pairing proposal core exceeds its reserved budget",
            ));
        }
        Ok(())
    }
}
