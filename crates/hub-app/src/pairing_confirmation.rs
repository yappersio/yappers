use std::fmt;

use hub_core::pairing::{
    PairingConfirmation, PairingPreAuthorizationTranscript, PairingSessionSecret,
};
use hub_crypto::{
    CryptoError, DeviceEncryptionKey, EntropySource, PairingExporterSecret,
    open_pairing_confirmation, seal_pairing_confirmation,
};
use hub_net::AuthenticatedTransportPeer;

use crate::{
    PairingApproverAdmissionError, PairingClaimToken, PairingSessionRegistry,
    PairingSessionRegistryError, VerifiedPairingApproverProof, validate_pairing_approver,
};

/// A session that proved the approver account/device and the exact QR-bound connection.
/// Root authorization has not happened yet.
pub struct AuthenticatedPairingClaim {
    claim_token: PairingClaimToken,
    approver: VerifiedPairingApproverProof,
    initiator_confirmation: PairingConfirmation,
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
    pub fn initiator_confirmation(&self) -> &PairingConfirmation {
        &self.initiator_confirmation
    }

    #[must_use]
    pub fn into_initiator_confirmation(self) -> PairingConfirmation {
        self.initiator_confirmation
    }
}

impl fmt::Debug for AuthenticatedPairingClaim {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthenticatedPairingClaim")
            .field("claim_token", &"[REDACTED]")
            .field("approver", &self.approver)
            .field("initiator_confirmation", &"[REDACTED]")
            .finish()
    }
}

#[allow(clippy::too_many_arguments)]
pub fn authenticate_pairing_confirmation(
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
) -> Result<AuthenticatedPairingClaim, PairingConfirmationError> {
    let approver = validate_pairing_approver(
        registry,
        transcript,
        claim_token,
        peer,
        now_wall_ms,
        now_monotonic_ms,
    )?;
    let initiator_confirmation = confirm_validated_pairing_claim(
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

    Ok(AuthenticatedPairingClaim {
        claim_token,
        approver,
        initiator_confirmation,
    })
}

#[allow(clippy::too_many_arguments)]
fn confirm_validated_pairing_claim(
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
    registry.mark_confirmation_validated(claim_token, now_wall_ms, now_monotonic_ms)?;
    Ok(initiator_confirmation)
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
