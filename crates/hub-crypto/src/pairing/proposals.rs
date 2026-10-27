//! Current pairing proposal construction and cryptographic field-3 verification; no I/O.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;

/// Creates the current possession-bound core proposal; mailbox enrollment remains explicit.
pub fn create_pairing_authorization_proposal(
    initiator: &DeviceKeyBundle,
    transcript: &PairingPreAuthorizationTranscript,
    initial_route: Option<DeviceRouteEnvelope>,
) -> Result<PairingAuthorizationProposal, CryptoError> {
    transcript
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let offer = &transcript.offer;
    if initiator.device_id() != offer.initiator_device_id
        || initiator.generation() != offer.proposed_device_generation
        || initiator.signing_key().public_key() != offer.signing_public_key
        || initiator.encryption_key().public_key() != offer.encryption_public_key
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let transcript_digest = derive_pairing_transcript_digest(transcript)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    let stable_device_proof =
        initiator.sign_pairing_stable_device_proof(PairingStableDeviceProofUnsigned {
            ext: Default::default(),
            version: hub_core::wire::WireVersion::new(),
            session_id: offer.session_id,
            requested_account_id: transcript.challenge.requested_account_id,
            transcript_digest,
            device_id: initiator.device_id(),
            device_generation: initiator.generation(),
            signing_public_key: initiator.signing_key().public_key(),
            encryption_public_key: initiator.encryption_key().public_key(),
            iroh_endpoint_id: offer.initiator_endpoint_id,
        })?;
    let proposal = PairingAuthorizationProposal {
        ext: Default::default(),
        version: hub_core::wire::WireVersion::new(),
        session_id: offer.session_id,
        requested_account_id: transcript.challenge.requested_account_id,
        initiator_device_id: initiator.device_id(),
        proposed_device_generation: initiator.generation(),
        signing_public_key: initiator.signing_key().public_key(),
        encryption_public_key: initiator.encryption_key().public_key(),
        transcript_digest,
        stable_device_proof,
        initial_route,
    };
    proposal
        .validate_for_transcript(transcript)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    Ok(proposal)
}

/// Constructs an authenticated current proposal with device-held slot proofs for known targets.
/// The caller supplies allocation targets from the approved pairing flow; this never derives
/// another device's slot seed or grants account membership before root approval.
pub fn create_pairing_authorization_proposal_with_slot_proposals(
    initiator: &DeviceKeyBundle,
    transcript: &PairingPreAuthorizationTranscript,
    initial_route: Option<DeviceRouteEnvelope>,
    batch: &hub_core::mailbox_next::bootstrap::SlotProposalBatch,
) -> Result<PairingAuthorizationProposal, CryptoError> {
    let mut proposal = create_pairing_authorization_proposal(initiator, transcript, initial_route)?;
    crate::mailbox_next::verify_pairing_slot_proposals(batch, transcript)?;
    proposal.ext.slot_proposals = Some(
        hub_core::pairing::PairingSlotProposals::from_batch(batch)
            .map_err(crate::canonical::error)?,
    );
    proposal
        .validate_for_transcript(transcript)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    Ok(proposal)
}

/// Authenticates the stable device proof and every present mailbox slot/batch signature.
pub fn verify_pairing_authorization_proposal(
    proposal: &PairingAuthorizationProposal,
    transcript: &PairingPreAuthorizationTranscript,
) -> Result<VerifiedPairingAuthorizationProposal, CryptoError> {
    crate::canonical::understood_body(proposal)?;
    proposal
        .validate_for_transcript(transcript)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_pairing_stable_device_proof(proposal.signing_public_key, &proposal.stable_device_proof)?;
    validate_hpke_public_key(proposal.encryption_public_key)?;
    if let Some(proposals) = &proposal.ext.slot_proposals {
        let batch = proposals.decode().map_err(crate::canonical::error)?;
        crate::mailbox_next::verify_pairing_slot_proposals(&batch, transcript)?;
    }
    Ok(VerifiedPairingAuthorizationProposal(proposal.clone()))
}
