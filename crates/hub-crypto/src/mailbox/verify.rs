//! Typed offline author validation with no network or storage. I04/I21:
//! root certificate first, known revocation and exact activation second, then
//! signed immutable artifact binding; governance freshness remains the caller's.

use hub_core::{
    codec::{CanonicalBody, decode_canonical_body},
    governance::{DeviceActivatedPayload, GovernanceEnvelope, GovernanceSigner},
    ids::{AccountId, DeviceId},
    mailbox::{
        authority::OfflineAuthority, provisioning::ActivationRule, ticket::DeviceCertificate,
    },
    wire::{Ed25519PublicKey, GovernanceActionKind, X25519PublicKey},
};

use super::{PersistentDomain, verify_device_certificate, verify_persistent};
use crate::{CryptoError, provider, verify_governance_operation_crypto};

/// Root-verified certificate; pending status still requires matching activation.
pub struct VerifiedDeviceCertificate<'a> {
    account: AccountId,
    certificate: &'a DeviceCertificate,
}

impl<'a> VerifiedDeviceCertificate<'a> {
    /// Root identity against which the certificate was checked.
    pub const fn account(&self) -> AccountId {
        self.account
    }
    /// Exact verified certificate, retaining unknown fields.
    pub const fn certificate(&self) -> &'a DeviceCertificate {
        self.certificate
    }
    /// Certified device signing key; possession does not override known revocation.
    pub fn signing_key(&self) -> Ed25519PublicKey {
        Ed25519PublicKey::from_bytes(self.certificate.signing_key)
    }
}

/// Verifies a typed root certificate before any authority-network operation.
pub fn verify_certificate(
    account: AccountId,
    certificate: &DeviceCertificate,
) -> Result<VerifiedDeviceCertificate<'_>, CryptoError> {
    crate::canonical::understood_body(certificate)?;
    let unsigned = certificate
        .unsigned_bytes()
        .map_err(crate::canonical::error)?;
    verify_device_certificate(account, &unsigned, certificate.root_signature)?;
    if certificate.device_generation == 0
        || certificate.device_id.as_bytes() == &[0; 32]
        || certificate.authorization_id == [0; 32]
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    provider::validate_hpke_public_key(X25519PublicKey::from_bytes(certificate.encryption_key))?;
    Ok(VerifiedDeviceCertificate {
        account,
        certificate,
    })
}

/// Checks the exact root-attested activation predicate with the existing governance verifier.
/// Neither root signatures on DEVICE_ACTIVATED nor a separate bootstrap fetch are required.
pub fn verify_activation(
    rule: &ActivationRule,
    activation: &GovernanceEnvelope,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(rule)?;
    let encoded = crate::canonical::understood_body(activation)?;
    if encoded.len() > 2048
        || !activation
            .unsigned
            .id_body
            .is_known_action(GovernanceActionKind::DEVICE_ACTIVATED)
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let GovernanceSigner::Device { signing_public_key } = activation.signer else {
        return Err(CryptoError::SigningIdentityMismatch);
    };
    if signing_public_key.as_bytes() != &rule.signing_key {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    verify_governance_operation_crypto(rule.account, activation)?;
    let payload = decode_canonical_body::<DeviceActivatedPayload>(
        activation.unsigned.id_body.action_payload.as_slice(),
    )
    .map_err(crate::canonical::error)?;
    payload
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if payload.account_id != rule.account
        || payload.device_id != rule.device
        || payload.device_generation != rule.generation
        || payload.authorization_op_id.as_bytes() != &rule.authorization_id
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    Ok(())
}

/// Verified offline author identity for packet/receipt verification and opaque parking.
/// This proves neither recipient addressing nor the artifact's own application signature.
pub struct VerifiedOfflineAuthority {
    account: AccountId,
    device: DeviceId,
    generation: u32,
    signing_key: Ed25519PublicKey,
    manifest_id: [u8; 32],
}

impl VerifiedOfflineAuthority {
    /// Root-certified issuing account.
    pub const fn account(&self) -> AccountId {
        self.account
    }
    /// Root-certified issuing device.
    pub const fn device(&self) -> DeviceId {
        self.device
    }
    /// Certified issuing device generation.
    pub const fn generation(&self) -> u32 {
        self.generation
    }
    /// Key for verifying the exact packet or receipt artifact.
    pub const fn signing_key(&self) -> Ed25519PublicKey {
        self.signing_key
    }
    /// Pinned manifest identity that packet sender-manifest IDs must equal.
    pub const fn manifest_id(&self) -> &[u8; 32] {
        &self.manifest_id
    }
}

/// Validates offline evidence without fetching full governance or authority pages.
/// The revocation predicate consults already accepted local account state.
pub fn verify_offline_authority(
    account: AccountId,
    expected_device: DeviceId,
    expected_generation: u32,
    evidence: &OfflineAuthority,
    artifact: &[u8],
    is_revoked: impl Fn(DeviceId, u32) -> bool,
) -> Result<VerifiedOfflineAuthority, CryptoError> {
    crate::canonical::understood_body(evidence)?;
    let certificate = evidence
        .certificate
        .decode()
        .map_err(crate::canonical::error)?;
    let verified = verify_certificate(account, &certificate)?;
    if certificate.device_id != expected_device
        || certificate.device_generation != expected_generation
        || is_revoked(certificate.device_id, certificate.device_generation)
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    evidence
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if certificate.pending {
        let activation = evidence
            .activation
            .as_ref()
            .ok_or(CryptoError::InvalidProtocolBody)?
            .decode()
            .map_err(crate::canonical::error)?;
        verify_activation(
            &ActivationRule {
                account,
                device: certificate.device_id,
                generation: certificate.device_generation,
                signing_key: certificate.signing_key,
                authorization_id: certificate.authorization_id,
                ext: Default::default(),
            },
            &activation,
        )?;
    } else if evidence.activation.is_some() {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let unsigned = evidence.unsigned_bytes().map_err(crate::canonical::error)?;
    verify_persistent(
        verified.signing_key(),
        PersistentDomain::ArtifactAuthority,
        &[account.as_bytes()],
        &unsigned,
        evidence.signature,
    )?;
    if blake3::hash(artifact).as_bytes() != &evidence.artifact_hash {
        return Err(CryptoError::ArtifactHashMismatch);
    }
    let locator = evidence.account.decode().map_err(crate::canonical::error)?;
    if locator.is_latest() {
        return Err(CryptoError::InvalidProtocolBody);
    }
    Ok(VerifiedOfflineAuthority {
        account,
        device: certificate.device_id,
        generation: certificate.device_generation,
        signing_key: verified.signing_key(),
        manifest_id: locator.manifest_id,
    })
}
