//! Per-device HPKE key grants for a channel's current epoch key.
//!
//! Mirrors [`crate::channel_object_grant`] exactly: same HPKE helpers, same
//! signature domain style, only the sealed secret and its domains differ
//! (ADR 0055 owner decision 20).

use hub_core::{
    channel_epoch_key_grant::{
        CHANNEL_EPOCH_KEY_GRANT_INFO, CHANNEL_KEY_GRANT_V2_INFO, ChannelEpochKeyGrant,
        ChannelEpochKeyGrantAad, ChannelEpochKeyGrantUnsigned, CompactKeyGrantAad,
        CompactKeyGrantDevice,
    },
    codec::encode_canonical_body,
    domains::{AadDomain, aad_transcript},
    wire::{ContentKeyCiphertext, Ed25519PublicKey, HpkeEncapsulation, WireVersion},
};

use crate::{
    ChannelEpochKey, ChannelHistoryKey, CryptoError, DeviceKeyBundle, EntropySource,
    provider::{
        unwrap_key_with_info, unwrap_two_keys_with_info, wrap_key_with_info,
        wrap_two_keys_with_info,
    },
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

/// Seals one epoch's key, and its history key when given, to one exact
/// device as a compact grant (P-KEY-BUNDLE): the epoch key is the HPKE
/// context's first message, the history key its second (sequence 1), both
/// under `aad`, which [`hub_core::channel_epoch_key_grant::CompactKeyGrantGroup::aad`]
/// rebuilds from the grant, its group, its epoch and its grantor. No
/// signature: the enclosing operation's, or the announcement's commitment to
/// its bundle, covers the grant.
///
/// Membership, the target's current manifest and the five-device rule must be
/// checked by the caller.
pub fn seal_compact_key_grant(
    target_encryption_public_key: hub_core::wire::X25519PublicKey,
    aad: &CompactKeyGrantAad,
    epoch_key: &ChannelEpochKey,
    history_key: Option<&ChannelHistoryKey>,
    entropy: &mut impl EntropySource,
) -> Result<CompactKeyGrantDevice, CryptoError> {
    aad.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if aad.target_encryption_key_id
        != hub_core::wire::derive_encryption_key_id(&target_encryption_public_key)
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let hpke_aad = compact_aad(aad)?;
    let (hpke_enc, wrapped_key, wrapped_history_key) = wrap_two_keys_with_info(
        target_encryption_public_key,
        epoch_key.as_bytes(),
        history_key.map(ChannelHistoryKey::as_bytes),
        CHANNEL_KEY_GRANT_V2_INFO,
        &hpke_aad,
        entropy,
    )?;
    Ok(CompactKeyGrantDevice {
        device_id: aad.target_device_id,
        device_generation: aad.target_device_generation,
        hpke_enc: HpkeEncapsulation::from_bytes(hpke_enc),
        wrapped_key: ContentKeyCiphertext::from_bytes(wrapped_key),
        wrapped_history_key: wrapped_history_key.map(ContentKeyCiphertext::from_bytes),
    })
}

/// Opens a compact grant for the exact target device: the epoch key, and the
/// history key when the grant carries one. `aad` must be the grant's own,
/// rebuilt from its group, epoch and grantor; this proves only that the grant
/// was sealed to this device under it. The caller checks the key against the
/// epoch's announced commitments and the grantor's standing.
pub fn open_compact_key_grant(
    target: &DeviceKeyBundle,
    aad: &CompactKeyGrantAad,
    device: &CompactKeyGrantDevice,
) -> Result<(ChannelEpochKey, Option<ChannelHistoryKey>), CryptoError> {
    aad.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    device
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if aad.target_device_id != target.device_id()
        || aad.target_device_generation != target.generation()
        || aad.target_encryption_key_id != target.encryption_key().key_id()
        || device.device_id != aad.target_device_id
        || device.device_generation != aad.target_device_generation
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let hpke_aad = compact_aad(aad)?;
    let (epoch_key, history_key) = unwrap_two_keys_with_info(
        target.encryption_key().recipient_secret(),
        device.hpke_enc.as_bytes(),
        device.wrapped_key.as_bytes(),
        device
            .wrapped_history_key
            .as_ref()
            .map(ContentKeyCiphertext::as_bytes),
        CHANNEL_KEY_GRANT_V2_INFO,
        &hpke_aad,
    )?;
    let history_key = history_key
        .map(|key| ChannelHistoryKey::try_from_bytes(*key))
        .transpose()?;
    Ok((ChannelEpochKey::try_from_bytes(*epoch_key)?, history_key))
}

fn compact_aad(aad: &CompactKeyGrantAad) -> Result<Vec<u8>, CryptoError> {
    let canonical =
        encode_canonical_body(aad).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    aad_transcript(AadDomain::ChannelKeyGrantV2, &canonical)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
}

fn canonical_aad(aad: &ChannelEpochKeyGrantAad) -> Result<Vec<u8>, CryptoError> {
    let canonical =
        encode_canonical_body(aad).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    aad_transcript(AadDomain::ChannelEpochKeyGrant, &canonical)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
}
