//! Per-device HPKE key grants for a channel's current epoch key.
//!
//! Mirrors [`crate::channel_object_grant`] exactly: same HPKE helpers, same
//! signature domain style, only the sealed secret and its domains differ
//! (ADR 0055 owner decision 20).

use hub_core::{
    channel_epoch_key_grant::{
        CHANNEL_EPOCH_KEY_GRANT_INFO, ChannelEpochKeyGrant, ChannelEpochKeyGrantAad,
        ChannelEpochKeyGrantUnsigned,
    },
    codec::encode_canonical_body,
    domains::{AadDomain, aad_transcript},
    wire::{ContentKeyCiphertext, Ed25519PublicKey, HpkeEncapsulation, WireVersion},
};

use crate::{
    ChannelEpochKey, CryptoError, DeviceKeyBundle, EntropySource,
    provider::{unwrap_key_with_info, wrap_key_with_info},
    signing::verify_channel_epoch_key_grant_signature,
};

/// Wraps one channel's current epoch key to one exact target device and signs the grant.
///
/// Room/channel membership, manifest freshness, delegation, channel access grant
/// acceptance, and retention authority must be checked by the caller immediately
/// before sealing.
pub fn seal_channel_epoch_key_grant(
    grantor: &DeviceKeyBundle,
    target_encryption_public_key: hub_core::wire::X25519PublicKey,
    aad: ChannelEpochKeyGrantAad,
    epoch_key: &ChannelEpochKey,
    entropy: &mut impl EntropySource,
) -> Result<ChannelEpochKeyGrant, CryptoError> {
    aad.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if aad.grantor_device_id != grantor.device_id()
        || aad.grantor_device_generation != grantor.generation()
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    if aad.target_encryption_key_id
        != hub_core::wire::derive_encryption_key_id(&target_encryption_public_key)
    {
        return Err(CryptoError::SelectorMismatch);
    }

    let hpke_aad = canonical_aad(&aad)?;
    let (hpke_enc, wrapped_epoch_key) = wrap_key_with_info(
        target_encryption_public_key,
        epoch_key.as_bytes(),
        CHANNEL_EPOCH_KEY_GRANT_INFO,
        &hpke_aad,
        entropy,
    )?;
    grantor.sign_channel_epoch_key_grant(ChannelEpochKeyGrantUnsigned {
        version: WireVersion::new(),
        aad,
        hpke_enc: HpkeEncapsulation::from_bytes(hpke_enc),
        wrapped_content_key: ContentKeyCiphertext::from_bytes(wrapped_epoch_key),
    })
}

/// Verifies a grant and opens it for the exact target device.
///
/// This proves cryptographic authenticity and selector binding only. Current
/// room/account authority, replay high-water, expiry, and channel access
/// grant state must be checked separately before accepting the returned key.
pub fn open_channel_epoch_key_grant(
    target: &DeviceKeyBundle,
    grantor_signing_public_key: Ed25519PublicKey,
    grant: &ChannelEpochKeyGrant,
) -> Result<ChannelEpochKey, CryptoError> {
    grant
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let aad = grant.unsigned.aad;
    if aad.target_device_id != target.device_id()
        || aad.target_device_generation != target.generation()
        || aad.target_encryption_key_id != target.encryption_key().key_id()
    {
        return Err(CryptoError::SelectorMismatch);
    }
    verify_channel_epoch_key_grant_signature(grantor_signing_public_key, grant)?;
    let hpke_aad = canonical_aad(&aad)?;
    let epoch_key = unwrap_key_with_info(
        target.encryption_key().recipient_secret(),
        grant.unsigned.hpke_enc.as_bytes(),
        grant.unsigned.wrapped_content_key.as_bytes(),
        CHANNEL_EPOCH_KEY_GRANT_INFO,
        &hpke_aad,
    )?;
    ChannelEpochKey::try_from_bytes(*epoch_key)
}

fn canonical_aad(aad: &ChannelEpochKeyGrantAad) -> Result<Vec<u8>, CryptoError> {
    let canonical =
        encode_canonical_body(aad).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    aad_transcript(AadDomain::ChannelEpochKeyGrant, &canonical)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
}
