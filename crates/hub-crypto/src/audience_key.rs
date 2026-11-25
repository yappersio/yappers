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
    provider::{open_payload, seal_payload, unwrap_two_keys_with_info, wrap_two_keys_with_info},
};
use hub_core::{
    audience_key::{AudienceDomain, AudienceRootContext},
    channel_epoch_key_grant::{CompactKeyGrantAad, CompactKeyGrantDevice},
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    codec::encode_canonical_body,
    wire::{ChannelKeyHistoryLink, ContentKeyCiphertext, HpkeEncapsulation, X25519PublicKey},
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
    // The key commitment is part of the epoch id but is computed from the
    // key, so the key derives from the body without it. The placeholder must
    // be nonzero: shape validation refuses a zero commitment.
    let mut base = *channel;
    base.key_commitment = [1; 32];
    let epoch = derive_channel_key_epoch_id(&base).map_err(|_| CryptoError::InvalidProtocolBody)?;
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

/// The key of `root`'s history link: BLAKE3 derive-key
/// `hub.audience-history-link.v1` over the root's history key and root id.
fn history_link_key(
    history: &AudienceHistoryRootKey,
    root: &AudienceRootContext,
) -> Zeroizing<[u8; 32]> {
    let mut material = Zeroizing::new([0_u8; 64]);
    material[..32].copy_from_slice(&history.0);
    material[32..].copy_from_slice(&root.root_id);
    Zeroizing::new(blake3::derive_key(
        AudienceDomain::HistoryLink.as_str(),
        &material[..],
    ))
}

/// The AAD of `root`'s history link: the new root id then the previous one.
fn history_link_aad(root: &AudienceRootContext) -> Result<Zeroizing<[u8; 64]>, CryptoError> {
    let previous_root_id = root.previous_root_id.ok_or(CryptoError::SelectorMismatch)?;
    let mut aad = Zeroizing::new([0_u8; 64]);
    aad[..32].copy_from_slice(&root.root_id);
    aad[32..].copy_from_slice(&previous_root_id);
    Ok(aad)
}

/// Seals `root`'s history link: the previous root's key and history root key
/// (zero when `previous_history` is absent) under a key only `history` derives.
/// `root` is the NEW root's context with `ext.history_link` still `None`.
pub fn seal_audience_history_link(
    root: &AudienceRootContext,
    history: &AudienceHistoryRootKey,
    previous_key: &AudienceRootKey,
    previous_history: Option<&AudienceHistoryRootKey>,
    entropy: &mut impl EntropySource,
) -> Result<ChannelKeyHistoryLink, CryptoError> {
    if root.previous_root_id.is_none()
        || history.commitment(&root.root_id) != root.history_commitment
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let mut plaintext = Zeroizing::new([0_u8; 64]);
    plaintext[..32].copy_from_slice(&previous_key.0);
    if let Some(previous_history) = previous_history {
        plaintext[32..].copy_from_slice(&previous_history.0);
    }
    let key = history_link_key(history, root);
    let aad = history_link_aad(root)?;
    let mut nonce = [0; 24];
    entropy.fill(&mut nonce)?;
    let sealed = seal_payload(&key, &nonce, &plaintext[..], &aad[..])?;
    let sealed: [u8; ChannelKeyHistoryLink::BYTE_LEN - 24] = sealed
        .try_into()
        .map_err(|_| CryptoError::PayloadEncryptionFailed)?;
    let mut link = [0; ChannelKeyHistoryLink::BYTE_LEN];
    link[..24].copy_from_slice(&nonce);
    link[24..].copy_from_slice(&sealed);
    Ok(ChannelKeyHistoryLink::from_bytes(link))
}

/// Opens `root`'s history link with its history root key: the previous root's
/// key and, unless the link names none, its history root key. The caller checks
/// both against the previous root's announced commitments.
pub fn open_audience_history_link(
    root: &AudienceRootContext,
    history: &AudienceHistoryRootKey,
) -> Result<(AudienceRootKey, Option<AudienceHistoryRootKey>), CryptoError> {
    if root.previous_root_id.is_none()
        || history.commitment(&root.root_id) != root.history_commitment
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let link = root.ext.history_link.ok_or(CryptoError::KeyUnwrapFailed)?;
    let key = history_link_key(history, root);
    let aad = history_link_aad(root)?;
    let opened = Zeroizing::new(open_payload(
        &key,
        link.as_bytes()[..24]
            .try_into()
            .map_err(|_| CryptoError::PayloadDecryptionFailed)?,
        &link.as_bytes()[24..],
        &aad[..],
    )?);
    if opened.len() != 64 {
        return Err(CryptoError::PayloadDecryptionFailed);
    }
    let mut previous_key = [0_u8; 32];
    previous_key.copy_from_slice(&opened[..32]);
    let mut previous_history = [0_u8; 32];
    previous_history.copy_from_slice(&opened[32..]);
    let previous_history = if previous_history == [0; 32] {
        None
    } else {
        Some(AudienceHistoryRootKey::from_bytes(previous_history)?)
    };
    Ok((AudienceRootKey::from_bytes(previous_key)?, previous_history))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OsEntropy;
    use hub_core::{
        bounded::BoundedVec,
        ids::{AccountId, DeviceId, RoomId, RoomOperationId},
        room_scoped_operation::RoomScopedAnchor,
        wire::WireVersion,
    };

    fn context(
        key: &AudienceRootKey,
        history: &AudienceHistoryRootKey,
        previous_root_id: Option<[u8; 32]>,
        nonce: u8,
    ) -> AudienceRootContext {
        let epoch = hub_core::audience_key::AudienceRootEpochIdBody {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            audience_id: [7; 32],
            epoch: 1,
            issuer_account_id: AccountId::from_bytes([3; 32]),
            issuer_device_id: DeviceId::from_bytes([4; 32]),
            issuer_device_generation: 1,
            nonce: [nonce; 32],
        };
        let root_id = hub_core::audience_key::derive_audience_root_epoch_id(&epoch).unwrap();
        AudienceRootContext {
            epoch,
            root_id,
            key_commitment: key.commitment(&root_id),
            history_commitment: history.commitment(&root_id),
            anchor: RoomScopedAnchor {
                space: BoundedVec::new(vec![RoomOperationId::from_bytes([9; 32])]).unwrap(),
                channel: BoundedVec::new(vec![]).unwrap(),
            },
            previous_root_id,
            ext: hub_core::audience_key::AudienceRootContextExtensions::default(),
        }
    }

    #[test]
    fn a_history_link_opens_to_the_previous_roots() {
        let previous_key = AudienceRootKey::generate(&mut OsEntropy).unwrap();
        let previous_history = AudienceHistoryRootKey::generate(&mut OsEntropy).unwrap();
        let history = AudienceHistoryRootKey::generate(&mut OsEntropy).unwrap();
        let previous = context(&previous_key, &previous_history, None, 1);
        let mut root = context(&previous_key, &history, Some(previous.root_id), 1);
        let link = seal_audience_history_link(
            &root,
            &history,
            &previous_key,
            Some(&previous_history),
            &mut OsEntropy,
        )
        .unwrap();
        root.ext.history_link = Some(link);
        let (opened_key, opened_history) = open_audience_history_link(&root, &history).unwrap();
        assert_eq!(
            opened_key.commitment(&previous.root_id),
            previous_key.commitment(&previous.root_id)
        );
        assert_eq!(
            opened_history.unwrap().commitment(&previous.root_id),
            previous_history.commitment(&previous.root_id)
        );
    }

    #[test]
    fn a_history_link_without_a_previous_history_key_opens_to_none() {
        let previous_key = AudienceRootKey::generate(&mut OsEntropy).unwrap();
        let history = AudienceHistoryRootKey::generate(&mut OsEntropy).unwrap();
        let previous = context(&previous_key, &history, None, 1);
        let mut root = context(&previous_key, &history, Some(previous.root_id), 2);
        let link = seal_audience_history_link(&root, &history, &previous_key, None, &mut OsEntropy)
            .unwrap();
        root.ext.history_link = Some(link);
        let (_, opened_history) = open_audience_history_link(&root, &history).unwrap();
        assert!(opened_history.is_none());
    }

    #[test]
    fn a_history_link_does_not_open_under_another_root() {
        let previous_key = AudienceRootKey::generate(&mut OsEntropy).unwrap();
        let previous_history = AudienceHistoryRootKey::generate(&mut OsEntropy).unwrap();
        let history = AudienceHistoryRootKey::generate(&mut OsEntropy).unwrap();
        let previous = context(&previous_key, &previous_history, None, 1);
        let mut root = context(&previous_key, &history, Some(previous.root_id), 2);
        let link = seal_audience_history_link(
            &root,
            &history,
            &previous_key,
            Some(&previous_history),
            &mut OsEntropy,
        )
        .unwrap();
        root.ext.history_link = Some(link);

        let mut another = context(&previous_key, &history, Some(previous.root_id), 3);
        another.ext.history_link = Some(link);
        assert!(open_audience_history_link(&another, &history).is_err());

        let wrong_history = AudienceHistoryRootKey::generate(&mut OsEntropy).unwrap();
        assert!(open_audience_history_link(&root, &wrong_history).is_err());
    }

    #[test]
    fn a_link_needs_a_previous_root() {
        let key = AudienceRootKey::generate(&mut OsEntropy).unwrap();
        let history = AudienceHistoryRootKey::generate(&mut OsEntropy).unwrap();
        let root = context(&key, &history, None, 1);
        assert!(matches!(
            seal_audience_history_link(&root, &history, &key, None, &mut OsEntropy),
            Err(CryptoError::SelectorMismatch)
        ));
        assert!(matches!(
            open_audience_history_link(&root, &history),
            Err(CryptoError::SelectorMismatch)
        ));
    }
}
