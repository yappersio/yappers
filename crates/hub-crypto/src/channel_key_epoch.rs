//! Channel epoch keys and per-message key derivation (ADR 0055 owner
//! decision 20): the channel access issuer seals one symmetric key per
//! epoch to every currently authorized device (see
//! [`crate::channel_epoch_key_grant`]); every message then derives its own
//! content key from that epoch key plus its own canonical
//! [`ChannelObjectIdentity`], so the ciphertext itself is written once and
//! any holder of the epoch key can recompute the same per-message key.
//!
//! Reuses the existing S2 channel-object container/AEAD from
//! [`crate::channel_object`] rather than inventing new crypto; only the key
//! comes from a different place.

use std::{fmt, io::Cursor};

use hub_core::{
    channel_object::{ChannelObjectCommitment, ChannelObjectIdentity, derive_channel_object_id},
    codec::{CanonicalWireError, encode_canonical_body},
    content::{
        CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_VERSION, ContentDescriptorBinding, ContentKind,
    },
    ids::CiphertextBlobHash,
    wire::{KeyWrapSuite, WireVersion},
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{
    ContentKey, CryptoError, EntropySource,
    channel_object::{
        ChannelObjectCryptoError, EncryptedChannelObject, MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES,
        open_channel_object,
    },
    content::encrypt_content_container_with_key,
};

const CHANNEL_MESSAGE_KEY_DOMAIN: &str = "hub.channel-message-key.v1";

/// A channel's current-epoch symmetric key. Sealed once per currently
/// authorized device by [`crate::seal_channel_epoch_key_grant`]; every
/// message's own content key is derived from this key plus that message's
/// identity by [`derive_channel_message_key`], so no per-message grant is
/// sealed at all.
#[derive(PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct ChannelEpochKey([u8; 32]);

impl ChannelEpochKey {
    pub fn try_from_bytes(bytes: [u8; 32]) -> Result<Self, CryptoError> {
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(CryptoError::InvalidProtocolBody);
        }
        Ok(Self(bytes))
    }

    /// Generates a fresh epoch key. Callers mint one per new epoch (initial,
    /// membership change or rotation) and seal it to every currently
    /// authorized device.
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, CryptoError> {
        let mut bytes = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut bytes[..])?;
        Self::try_from_bytes(*bytes)
    }

    pub(crate) const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for ChannelEpochKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ChannelEpochKey([REDACTED])")
    }
}

/// Derives one message's content key from its channel's current epoch key
/// and its own canonical [`ChannelObjectIdentity`]: BLAKE3 `derive_key`
/// under a domain new to this slice, over the epoch key followed by the
/// message's canonical identity bytes. Every identity carries a fresh
/// object nonce (and, for a revision, a fresh message nonce), so distinct
/// messages always derive distinct keys; any device holding the epoch key
/// recomputes the same key from the published identity alone.
pub fn derive_channel_message_key(
    epoch_key: &ChannelEpochKey,
    identity: &ChannelObjectIdentity,
) -> Result<ContentKey, CanonicalWireError> {
    let identity_bytes = encode_canonical_body(identity)?;
    let mut key_material = Zeroizing::new(Vec::with_capacity(32 + identity_bytes.len()));
    key_material.extend_from_slice(epoch_key.as_bytes());
    key_material.extend_from_slice(&identity_bytes);
    let derived = blake3::derive_key(CHANNEL_MESSAGE_KEY_DOMAIN, &key_material[..]);
    Ok(ContentKey::from_secret_bytes(Zeroizing::new(derived)))
}

/// Encrypts `plaintext` as one immutable channel object keyed by
/// `epoch_key` and `identity` rather than a freshly drawn key, so any
/// device holding the epoch key can reopen it without a per-message grant.
///
/// Otherwise identical to [`crate::encrypt_channel_object`]: same 16 KiB
/// inline plaintext ceiling, same canonical-identity-prefixed authenticated
/// plaintext, same derived content ID.
pub fn encrypt_channel_object_with_epoch(
    epoch_key: &ChannelEpochKey,
    identity: &ChannelObjectIdentity,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<EncryptedChannelObject, ChannelObjectCryptoError> {
    if plaintext.len() > MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES {
        return Err(ChannelObjectCryptoError::PlaintextTooLarge);
    }
    let content_id = derive_channel_object_id(identity)?;
    let content_key = derive_channel_message_key(epoch_key, identity)?;
    let identity_bytes = encode_canonical_body(identity)?;

    let mut container_plaintext =
        Zeroizing::new(Vec::with_capacity(identity_bytes.len() + plaintext.len()));
    container_plaintext.extend_from_slice(&identity_bytes);
    container_plaintext.extend_from_slice(plaintext);

    let mut writer = Cursor::new(Vec::new());
    let encrypted = encrypt_content_container_with_key(
        &mut Cursor::new(&container_plaintext[..]),
        container_plaintext.len() as u64,
        &mut writer,
        content_id,
        content_key,
        entropy,
    )?;
    let ciphertext = writer.into_inner();
    let ciphertext_blob_hash =
        CiphertextBlobHash::from_bytes(*blake3::hash(&ciphertext).as_bytes());

    let commitment = ChannelObjectCommitment {
        version: WireVersion::new(),
        identity: *identity,
        binding: ContentDescriptorBinding {
            version: WireVersion::new(),
            content_id,
            content_kind: ContentKind::FILE,
            container_version: CONTENT_CONTAINER_VERSION,
            cipher_suite: CONTENT_CIPHER_SUITE,
            key_wrap_suite: KeyWrapSuite::new(),
            revision: 1,
            ciphertext_blob_hash,
            ciphertext_bytes: encrypted.ciphertext_bytes,
            expires_at_ms: None,
        },
    };
    commitment.validate_shape()?;

    Ok(EncryptedChannelObject::from_parts(
        ciphertext,
        commitment,
        encrypted.into_content_key(),
    ))
}

/// Opens one channel object by recomputing its content key from `epoch_key`
/// and the commitment's own identity, then delegating to
/// [`crate::open_channel_object`] for the existing S2 verification and
/// decryption.
pub fn open_channel_object_with_epoch(
    epoch_key: &ChannelEpochKey,
    commitment: &ChannelObjectCommitment,
    ciphertext: &[u8],
) -> Result<Vec<u8>, ChannelObjectCryptoError> {
    let content_key = derive_channel_message_key(epoch_key, &commitment.identity)?;
    open_channel_object(commitment, ciphertext, &content_key)
}
