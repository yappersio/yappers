//! Audience secrets never escape as raw bytes; historical grants carry derived channel keys.
//! These primitives confer no authorization; callers must validate the signed binding.
//!
//! Root secrets cannot be implicitly copied:
//! ```compile_fail
//! fn requires_copy<T: Copy>() {}
//! requires_copy::<hub_crypto::audience_key::AudienceRootKey>();
//! ```
//! ```compile_fail
//! fn requires_copy<T: Copy>() {}
//! requires_copy::<hub_crypto::audience_key::AudienceHistoryRootKey>();
//! ```
use crate::{
    ChannelEpochKey, ChannelHistoryKey, CryptoError, DeviceKeyBundle, EntropySource,
    provider::{unwrap_two_keys_with_info, wrap_two_keys_with_info},
};
use hub_core::{
    audience_key::{AudienceDomain, AudienceRootContext},
    channel_epoch_key_grant::{CompactKeyGrantAad, CompactKeyGrantDevice},
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    codec::encode_canonical_body,
    wire::{ContentKeyCiphertext, HpkeEncapsulation, X25519PublicKey},
};
use std::fmt;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

macro_rules! audience_secret {
    ($name:ident, $domain:ident) => {
        #[derive(PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
        pub struct $name([u8; 32]);
        impl $name {
            fn from_bytes(bytes: [u8; 32]) -> Result<Self, CryptoError> {
                if bytes == [0; 32] {
                    return Err(CryptoError::InvalidProtocolBody);
                }
                Ok(Self(bytes))
            }
            pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, CryptoError> {
                let mut bytes = Zeroizing::new([0; 32]);
                entropy.fill(&mut bytes[..])?;
                Self::from_bytes(*bytes)
            }
            pub fn commitment(&self, root_id: &[u8; 32]) -> [u8; 32] {
                let mut bytes = Zeroizing::new([0; 64]);
                bytes[..32].copy_from_slice(root_id);
                bytes[32..].copy_from_slice(&self.0);
                blake3::derive_key(AudienceDomain::$domain.as_str(), &bytes[..])
            }
        }
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "([REDACTED])"))
            }
        }
    };
}
audience_secret!(AudienceRootKey, RootCommitment);
audience_secret!(AudienceHistoryRootKey, HistoryRootCommitment);

fn derive_channel(
    secret: &[u8; 32],
    domain: AudienceDomain,
    root: &AudienceRootContext,
    channel: &ChannelKeyEpochIdBody,
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    root.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if !root.matches_channel(channel) {
        return Err(CryptoError::SelectorMismatch);
    }
    let epoch =
        derive_channel_key_epoch_id(channel).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let mut bytes = Zeroizing::new([0; 192]);
    bytes[..32].copy_from_slice(secret);
    bytes[32..].copy_from_slice(&root.channel_context(channel.channel_id, epoch));
    Ok(Zeroizing::new(blake3::derive_key(
        domain.as_str(),
        &bytes[..],
    )))
}
impl AudienceRootKey {
    pub fn channel_key(
        &self,
        root: &AudienceRootContext,
        channel: &ChannelKeyEpochIdBody,
    ) -> Result<ChannelEpochKey, CryptoError> {
        if self.commitment(&root.root_id) != root.key_commitment {
            return Err(CryptoError::KeyUnwrapFailed);
        }
        ChannelEpochKey::try_from_bytes(*derive_channel(
            &self.0,
            AudienceDomain::ChannelKey,
            root,
            channel,
        )?)
    }
}
impl AudienceHistoryRootKey {
    pub fn channel_key(
        &self,
        root: &AudienceRootContext,
        channel: &ChannelKeyEpochIdBody,
    ) -> Result<ChannelHistoryKey, CryptoError> {
        if self.commitment(&root.root_id) != root.history_commitment {
            return Err(CryptoError::KeyUnwrapFailed);
        }
        ChannelHistoryKey::try_from_bytes(*derive_channel(
            &self.0,
            AudienceDomain::ChannelHistoryKey,
            root,
            channel,
        )?)
    }
}
fn root_aad(
    root: &AudienceRootContext,
    recipient: &CompactKeyGrantAad,
) -> Result<Vec<u8>, CryptoError> {
    root.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    recipient
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let root = encode_canonical_body(root).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    let recipient =
        encode_canonical_body(recipient).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    let mut bytes = Vec::with_capacity(8 + root.len() + recipient.len());
    for part in [&root, &recipient] {
        bytes.extend_from_slice(&(part.len() as u32).to_be_bytes());
        bytes.extend_from_slice(part);
    }
    Ok(bytes)
}
/// Caller validates the signed announcement, exact-device authority and whole-audience entitlement.
pub fn seal_audience_root_grant(
    target: X25519PublicKey,
    aad: &CompactKeyGrantAad,
    root: &AudienceRootContext,
    key: &AudienceRootKey,
    history: Option<&AudienceHistoryRootKey>,
    entropy: &mut impl EntropySource,
) -> Result<CompactKeyGrantDevice, CryptoError> {
    if aad.target_encryption_key_id != hub_core::wire::derive_encryption_key_id(&target)
        || key.commitment(&root.root_id) != root.key_commitment
        || history.is_some_and(|key| key.commitment(&root.root_id) != root.history_commitment)
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let aad_bytes = root_aad(root, aad)?;
    let (enc, key, history) = wrap_two_keys_with_info(
        target,
        &key.0,
        history.map(|h| &h.0),
        AudienceDomain::RootGrant.as_str().as_bytes(),
        &aad_bytes,
        entropy,
    )?;
    Ok(CompactKeyGrantDevice {
        device_id: aad.target_device_id,
        device_generation: aad.target_device_generation,
        hpke_enc: HpkeEncapsulation::from_bytes(enc),
        wrapped_key: ContentKeyCiphertext::from_bytes(key),
        wrapped_history_key: history.map(ContentKeyCiphertext::from_bytes),
    })
}
pub fn open_audience_root_grant(
    target: &DeviceKeyBundle,
    aad: &CompactKeyGrantAad,
    root: &AudienceRootContext,
    grant: &CompactKeyGrantDevice,
) -> Result<(AudienceRootKey, Option<AudienceHistoryRootKey>), CryptoError> {
    if aad.target_device_id != target.device_id()
        || aad.target_device_generation != target.generation()
        || aad.target_encryption_key_id != target.encryption_key().key_id()
        || grant.device_id != aad.target_device_id
        || grant.device_generation != aad.target_device_generation
    {
        return Err(CryptoError::SelectorMismatch);
    }
    grant
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let (key, history) = unwrap_two_keys_with_info(
        target.encryption_key().recipient_secret(),
        grant.hpke_enc.as_bytes(),
        grant.wrapped_key.as_bytes(),
        grant
            .wrapped_history_key
            .as_ref()
            .map(ContentKeyCiphertext::as_bytes),
        AudienceDomain::RootGrant.as_str().as_bytes(),
        &root_aad(root, aad)?,
    )?;
    let key = AudienceRootKey::from_bytes(*key)?;
    let history = history
        .map(|h| AudienceHistoryRootKey::from_bytes(*h))
        .transpose()?;
    if key.commitment(&root.root_id) != root.key_commitment
        || history
            .as_ref()
            .is_some_and(|h| h.commitment(&root.root_id) != root.history_commitment)
    {
        return Err(CryptoError::KeyUnwrapFailed);
    }
    Ok((key, history))
}
