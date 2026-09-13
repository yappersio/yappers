use crate::{CryptoError, provider::SigningSecret};
use hub_core::{
    channel_object_grant::{ChannelObjectKeyGrant, ChannelObjectKeyGrantUnsigned},
    domains::SignatureDomain,
    wire::{Ed25519PublicKey, WireVersion},
};

pub(crate) fn sign_channel_object_key_grant(
    key: &SigningSecret,
    unsigned: ChannelObjectKeyGrantUnsigned,
) -> Result<ChannelObjectKeyGrant, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        super::sign_canonical(key, SignatureDomain::ChannelObjectKeyGrant, &unsigned)?;
    Ok(ChannelObjectKeyGrant {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Checks shape and the supplied key's signature, not account or room authority.
pub fn verify_channel_object_key_grant_signature(
    public_key: Ed25519PublicKey,
    grant: &ChannelObjectKeyGrant,
) -> Result<(), CryptoError> {
    grant
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    super::verify_canonical(
        public_key,
        SignatureDomain::ChannelObjectKeyGrant,
        &grant.unsigned,
        grant.device_signature,
    )
}
