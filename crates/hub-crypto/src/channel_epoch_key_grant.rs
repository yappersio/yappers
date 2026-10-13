//! Per-device compact HPKE key grants for a channel's epoch keys
//! (P-KEY-BUNDLE).

use hub_core::{
    channel_epoch_key_grant::{
        CHANNEL_KEY_GRANT_V2_INFO, CompactKeyGrantAad, CompactKeyGrantDevice,
    },
    codec::encode_canonical_body,
    domains::{AadDomain, aad_transcript},
    wire::{ContentKeyCiphertext, HpkeEncapsulation},
};

use crate::{
    ChannelEpochKey, ChannelHistoryKey, CryptoError, DeviceKeyBundle, EntropySource,
    provider::{unwrap_two_keys_with_info, wrap_two_keys_with_info},
};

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
