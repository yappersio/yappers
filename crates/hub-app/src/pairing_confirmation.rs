use std::fmt;

use hub_core::{
    limits::{PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS, PAIRING_SESSION_CONTROL_TTL_MS},
    pairing::{PairingConfirmation, PairingPreAuthorizationTranscript, PairingSessionSecret},
};
use hub_crypto::{
    CryptoError, DeviceEncryptionKey, EntropySource, PairingExporterSecret,
    open_pairing_confirmation, seal_pairing_confirmation,
};
use hub_net::AuthenticatedTransportPeer;

use crate::pairing_admission::commit_verified_pairing_approver;
use crate::{
    PairingApproverAdmissionError, PairingClaimToken, PairingSessionRegistry,
    PairingSessionRegistryError, VerifiedPairingApproverProof, validate_pairing_approver,
};

/// Prepared reverse confirmation awaiting verified transport delivery.
pub struct PreparedPairingClaim {
    claim_token: PairingClaimToken,
    approver: VerifiedPairingApproverProof,
    transcript: PairingPreAuthorizationTranscript,
    initiator_confirmation: PairingConfirmation,
}

impl PreparedPairingClaim {
    #[must_use]
    pub const fn claim_token(&self) -> PairingClaimToken {
        self.claim_token
    }

    #[must_use]
    pub fn approver(&self) -> &VerifiedPairingApproverProof {
        &self.approver
    }

    #[must_use]
    pub fn initiator_confirmation(&self) -> &PairingConfirmation {
        &self.initiator_confirmation
    }
}

impl fmt::Debug for PreparedPairingClaim {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PreparedPairingClaim")
            .field("claim_token", &"[REDACTED]")
            .field("approver", &self.approver)
            .field("initiator_confirmation", &"[REDACTED]")
            .finish()
    }
}

/// A bounded session whose reverse confirmation was acknowledged by the peer.
/// Root authorization has not happened yet.
#[derive(Clone)]
pub struct AuthenticatedPairingClaim {
    claim_token: PairingClaimToken,
    approver: VerifiedPairingApproverProof,
    transcript: PairingPreAuthorizationTranscript,
    expires_at_monotonic_ms: u64,
    bootstrap_stage_renewed: bool,
}

impl AuthenticatedPairingClaim {
    #[must_use]
    pub const fn claim_token(&self) -> PairingClaimToken {
        self.claim_token
    }

    #[must_use]
    pub fn approver(&self) -> &VerifiedPairingApproverProof {
        &self.approver
    }

    #[must_use]
    pub fn transcript(&self) -> &PairingPreAuthorizationTranscript {
        &self.transcript
    }

    #[must_use]
    pub const fn expires_at_monotonic_ms(&self) -> u64 {
        self.expires_at_monotonic_ms
    }

    #[must_use]
    pub const fn is_expired(&self, now_monotonic_ms: u64) -> bool {
        now_monotonic_ms >= self.expires_at_monotonic_ms
    }

    pub(crate) fn renew_for_bootstrap_stage(&mut self, now_monotonic_ms: u64) -> bool {
        if self.bootstrap_stage_renewed {
            return false;
        }
        self.expires_at_monotonic_ms =
            now_monotonic_ms.saturating_add(PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS);
        self.bootstrap_stage_renewed = true;
        true
    }

    pub(crate) fn matches_claim(&self, other: &Self) -> bool {
        self.claim_token == other.claim_token && self.transcript == other.transcript
    }
}

pub(crate) struct CompletedPairingClaim {
    claim: AuthenticatedPairingClaim,
    session_secret: PairingSessionSecret,
}

impl CompletedPairingClaim {
    pub(crate) fn into_parts(self) -> (AuthenticatedPairingClaim, PairingSessionSecret) {
        (self.claim, self.session_secret)
    }
}

impl fmt::Debug for AuthenticatedPairingClaim {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthenticatedPairingClaim")
            .field("claim_token", &"[REDACTED]")
            .field("approver", &self.approver)
            .field("transcript", &"[REDACTED]")
            .field("expires_at_monotonic_ms", &self.expires_at_monotonic_ms)
            .finish()
    }
}

#[allow(clippy::too_many_arguments)]
pub fn prepare_pairing_confirmation(
    registry: &mut PairingSessionRegistry,
    claim_token: PairingClaimToken,
    peer: AuthenticatedTransportPeer,
    transcript: &PairingPreAuthorizationTranscript,
    exporter_secret: &PairingExporterSecret,
    approver_confirmation: &PairingConfirmation,
    initiator_encryption_key: &DeviceEncryptionKey,
    entropy: &mut impl EntropySource,
    now_wall_ms: u64,
    now_monotonic_ms: u64,
) -> Result<PreparedPairingClaim, PairingConfirmationError> {
    let approver = validate_pairing_approver(
        registry,
        transcript,
        claim_token,
        peer,
        now_wall_ms,
        now_monotonic_ms,
    )?;
    build_prepared_pairing_claim(
        registry,
        claim_token,
        approver,
        transcript,
        exporter_secret,
        approver_confirmation,
        initiator_encryption_key,
        entropy,
        now_wall_ms,
        now_monotonic_ms,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_verified_pairing_confirmation(
    registry: &mut PairingSessionRegistry,
    claim_token: PairingClaimToken,
    approver: VerifiedPairingApproverProof,
    transcript: &PairingPreAuthorizationTranscript,
    exporter_secret: &PairingExporterSecret,
    approver_confirmation: &PairingConfirmation,
    initiator_encryption_key: &DeviceEncryptionKey,
    entropy: &mut impl EntropySource,
    now_wall_ms: u64,
    now_monotonic_ms: u64,
) -> Result<PreparedPairingClaim, PairingConfirmationError> {
    commit_verified_pairing_approver(registry, claim_token, now_wall_ms, now_monotonic_ms)?;
    build_prepared_pairing_claim(
        registry,
        claim_token,
        approver,
        transcript,
        exporter_secret,
        approver_confirmation,
        initiator_encryption_key,
        entropy,
        now_wall_ms,
        now_monotonic_ms,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_prepared_pairing_claim(
    registry: &mut PairingSessionRegistry,
    claim_token: PairingClaimToken,
    approver: VerifiedPairingApproverProof,
    transcript: &PairingPreAuthorizationTranscript,
    exporter_secret: &PairingExporterSecret,
    approver_confirmation: &PairingConfirmation,
    initiator_encryption_key: &DeviceEncryptionKey,
    entropy: &mut impl EntropySource,
    now_wall_ms: u64,
    now_monotonic_ms: u64,
) -> Result<PreparedPairingClaim, PairingConfirmationError> {
    let initiator_confirmation = prepare_validated_pairing_claim(
        registry,
        claim_token,
        transcript,
        exporter_secret,
        approver_confirmation,
        initiator_encryption_key,
        entropy,
        now_wall_ms,
        now_monotonic_ms,
    )?;
    Ok(PreparedPairingClaim {
        claim_token,
        approver,
        transcript: transcript.clone(),
        initiator_confirmation,
    })
}

#[allow(clippy::too_many_arguments)]
fn prepare_validated_pairing_claim(
    registry: &mut PairingSessionRegistry,
    claim_token: PairingClaimToken,
    transcript: &PairingPreAuthorizationTranscript,
    exporter_secret: &PairingExporterSecret,
    approver_confirmation: &PairingConfirmation,
    initiator_encryption_key: &DeviceEncryptionKey,
    entropy: &mut impl EntropySource,
    now_wall_ms: u64,
    now_monotonic_ms: u64,
) -> Result<PairingConfirmation, PairingConfirmationError> {
    let crypto_result = {
        let session_secret =
            registry.validated_session_secret(claim_token, now_wall_ms, now_monotonic_ms)?;
        confirm_both_roles(
            session_secret,
            exporter_secret,
            transcript,
            approver_confirmation,
            initiator_encryption_key,
            entropy,
        )
    };
    let initiator_confirmation = match crypto_result {
        Ok(confirmation) => confirmation,
        Err(error) => {
            registry.terminalize_validated_claim(claim_token, now_wall_ms, now_monotonic_ms)?;
            return Err(error.into());
        }
    };
    Ok(initiator_confirmation)
}

pub(crate) fn complete_pairing_confirmation(
    registry: &mut PairingSessionRegistry,
    prepared: PreparedPairingClaim,
    now_wall_ms: u64,
    now_monotonic_ms: u64,
) -> Result<CompletedPairingClaim, PairingConfirmationError> {
    registry.mark_confirmation_validated(prepared.claim_token, now_wall_ms, now_monotonic_ms)?;
    let session_secret = registry.take_confirmed_session_secret(
        prepared.claim_token,
        now_wall_ms,
        now_monotonic_ms,
    )?;
    Ok(CompletedPairingClaim {
        claim: AuthenticatedPairingClaim {
            claim_token: prepared.claim_token,
            approver: prepared.approver,
            transcript: prepared.transcript,
            expires_at_monotonic_ms: now_monotonic_ms
                .saturating_add(PAIRING_SESSION_CONTROL_TTL_MS),
            bootstrap_stage_renewed: false,
        },
        session_secret,
    })
}

pub fn abort_pairing_confirmation(
    registry: &mut PairingSessionRegistry,
    prepared: PreparedPairingClaim,
    now_wall_ms: u64,
    now_monotonic_ms: u64,
) -> Result<(), PairingConfirmationError> {
    registry.terminalize_validated_claim(prepared.claim_token, now_wall_ms, now_monotonic_ms)?;
    Ok(())
}

fn confirm_both_roles(
    session_secret: &PairingSessionSecret,
    exporter_secret: &PairingExporterSecret,
    transcript: &PairingPreAuthorizationTranscript,
    approver_confirmation: &PairingConfirmation,
    initiator_encryption_key: &DeviceEncryptionKey,
    entropy: &mut impl EntropySource,
) -> Result<PairingConfirmation, CryptoError> {
    open_pairing_confirmation(
        initiator_encryption_key,
        session_secret,
        exporter_secret,
        transcript,
        hub_core::wire::PairingConfirmationRole::APPROVER,
        approver_confirmation,
    )?;
    seal_pairing_confirmation(
        session_secret,
        exporter_secret,
        transcript,
        hub_core::wire::PairingConfirmationRole::INITIATOR,
        entropy,
    )
}

#[derive(Debug, thiserror::Error)]
pub enum PairingConfirmationError {
    #[error(transparent)]
    Admission(#[from] PairingApproverAdmissionError),
    #[error(transparent)]
    Registry(#[from] PairingSessionRegistryError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
}

#[cfg(test)]
mod tests;
