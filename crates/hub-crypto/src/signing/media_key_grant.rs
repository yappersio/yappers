use crate::{CryptoError, provider::SigningSecret};
use hub_core::{
    audio_media::{MediaKeyGrantUnsigned, SignedMediaKeyGrant},
    domains::SignatureDomain,
    wire::{Ed25519PublicKey, WireVersion},
};

pub(crate) fn sign_media_key_grant(
    key: &SigningSecret,
    unsigned: MediaKeyGrantUnsigned,
) -> Result<SignedMediaKeyGrant, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature = super::sign_canonical(key, SignatureDomain::MediaKeyGrant, &unsigned)?;
    Ok(SignedMediaKeyGrant {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Checks shape and the supplied key's signature, not account, room, or session authority.
pub fn verify_media_key_grant_signature(
    public_key: Ed25519PublicKey,
    grant: &SignedMediaKeyGrant,
) -> Result<(), CryptoError> {
    grant
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::verify_canonical(
        public_key,
        SignatureDomain::MediaKeyGrant,
        &grant.unsigned,
        grant.device_signature,
    )
}
