//! Server-key integrity for media leases; forwarding admission remains separate.

use std::fmt;

use hub_core::{
    domains::SignatureDomain,
    media_admission::{MediaAdmissionLeaseUnsigned, SignedMediaAdmissionLease},
    wire::{Ed25519PublicKey, WireVersion},
};
use zeroize::Zeroizing;

use crate::{CryptoError, provider::SigningSecret};

/// Dedicated server signing role, without device or account authority claims.
pub struct MediaAdmissionSigningKey(SigningSecret);

impl MediaAdmissionSigningKey {
    #[must_use]
    pub fn from_seed(seed: Zeroizing<[u8; 32]>) -> Self {
        Self(SigningSecret::from_seed(seed))
    }

    #[must_use]
    pub fn public_key(&self) -> Ed25519PublicKey {
        self.0.public_key()
    }

    pub fn sign_lease(
        &self,
        unsigned: MediaAdmissionLeaseUnsigned,
    ) -> Result<SignedMediaAdmissionLease, CryptoError> {
        unsigned
            .validate_shape()
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        if unsigned.issuer_public_key != self.public_key() {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        let server_signature =
            super::sign_canonical(&self.0, SignatureDomain::MediaAdmissionLease, &unsigned)?;
        Ok(SignedMediaAdmissionLease {
            version: WireVersion::new(),
            unsigned,
            server_signature,
        })
    }
}

impl fmt::Debug for MediaAdmissionSigningKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("MediaAdmissionSigningKey([REDACTED])")
    }
}

/// Verifies shape and integrity against the configured server key only.
/// Runtime expiry, revocation, subject authority and budget enforcement are separate.
pub fn verify_media_admission_lease_signature(
    trusted_server: Ed25519PublicKey,
    lease: &SignedMediaAdmissionLease,
) -> Result<(), CryptoError> {
    lease
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if lease.unsigned.issuer_public_key != trusted_server {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    super::verify_canonical(
        trusted_server,
        SignatureDomain::MediaAdmissionLease,
        &lease.unsigned,
        lease.server_signature,
    )
}
