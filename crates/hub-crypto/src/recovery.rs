//! Same-account recovery capability proofs.

use hub_core::{
    codec::encode_canonical_body,
    recovery::{RecoveryClaimBody, RecoveryProbeBody},
    wire::{RecoveryCapability, RecoveryProof},
};

use crate::CryptoError;

const RECOVERY_PROOF_DOMAIN: &[u8] = b"hub.account-recovery-proof.v1";
const RECOVERY_PROBE_PROOF_DOMAIN: &[u8] = b"hub.account-recovery-probe-proof.v1";

pub fn create_recovery_proof(
    capability: RecoveryCapability,
    body: &RecoveryClaimBody,
) -> Result<RecoveryProof, CryptoError> {
    let encoded = encode_canonical_body(body).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let mut input = Vec::with_capacity(RECOVERY_PROOF_DOMAIN.len() + encoded.len());
    input.extend_from_slice(RECOVERY_PROOF_DOMAIN);
    input.extend_from_slice(&encoded);
    Ok(RecoveryProof::from_bytes(
        *blake3::keyed_hash(capability.as_bytes(), &input).as_bytes(),
    ))
}

pub fn create_recovery_probe_proof(
    capability: RecoveryCapability,
    body: &RecoveryProbeBody,
) -> Result<RecoveryProof, CryptoError> {
    create_proof(capability, RECOVERY_PROBE_PROOF_DOMAIN, body)
}

pub fn verify_recovery_probe_proof(
    capability: RecoveryCapability,
    body: &RecoveryProbeBody,
    proof: RecoveryProof,
) -> Result<(), CryptoError> {
    verify_proof(create_recovery_probe_proof(capability, body)?, proof)
}

pub fn verify_recovery_proof(
    capability: RecoveryCapability,
    body: &RecoveryClaimBody,
    proof: RecoveryProof,
) -> Result<(), CryptoError> {
    verify_proof(create_recovery_proof(capability, body)?, proof)
}

fn create_proof(
    capability: RecoveryCapability,
    domain: &[u8],
    body: &impl hub_core::codec::CanonicalBody,
) -> Result<RecoveryProof, CryptoError> {
    let encoded = encode_canonical_body(body).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let mut input = Vec::with_capacity(domain.len() + encoded.len());
    input.extend_from_slice(domain);
    input.extend_from_slice(&encoded);
    Ok(RecoveryProof::from_bytes(
        *blake3::keyed_hash(capability.as_bytes(), &input).as_bytes(),
    ))
}

fn verify_proof(expected: RecoveryProof, proof: RecoveryProof) -> Result<(), CryptoError> {
    let difference = expected
        .as_bytes()
        .iter()
        .zip(proof.as_bytes())
        .fold(0_u8, |difference, (expected, actual)| {
            difference | (expected ^ actual)
        });
    if difference == 0 {
        Ok(())
    } else {
        Err(CryptoError::InvalidSignature)
    }
}
