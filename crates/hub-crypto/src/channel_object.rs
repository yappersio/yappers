//! Encrypted channel objects: derived content ID, size-capped inline plaintext.
//!
//! Reuses the existing content-container AEAD/format from [`crate::content`]
//! rather than inventing new crypto. The object commitment binds the content
//! ID to the value ADR 0055 derives from the object's identity, so the
//! commitment's content ID always equals `derive_channel_object_id(identity)`
//! and passes hub-core's own commitment validation.

use std::{fmt, io::Cursor};

use hub_core::{
    channel_object::{
        ChannelObjectCommitment, ChannelObjectIdentity, ChannelObjectShapeError,
        derive_channel_object_id,
    },
    codec::{CanonicalWireError, encode_canonical_body},
    content::{
        CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_HEADER_BYTES, CONTENT_CONTAINER_VERSION,
        ContentContainerHeader, ContentDescriptorBinding, ContentKind,
    },
    ids::CiphertextBlobHash,
    limits::CHANNEL_OBJECT_PLAINTEXT_BYTES,
    wire::{KeyWrapSuite, WireVersion},
};
use zeroize::Zeroizing;

use crate::{
    ContentCryptoError, ContentKey, EntropySource,
    content::encrypt_content_container_with_content_id, decrypt_content_container_to_staging,
};

/// Exact maximum inline plaintext accepted by [`encrypt_channel_object`].
///
/// G10 keeps channel-object ciphertext transport inline-only for the MVP;
/// blob-carried channel objects are post-MVP. This crate's own established
/// public name for hub-core's `CHANNEL_OBJECT_PLAINTEXT_BYTES` -- the single
/// source of truth this ceiling, hub-store's own stored-ciphertext ceiling,
/// and the wire's `ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES` all derive
/// from, so the three can never again silently drift apart.
pub const MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES: usize = CHANNEL_OBJECT_PLAINTEXT_BYTES;

/// One freshly encrypted, self-committing channel object.
pub struct EncryptedChannelObject {
    pub ciphertext: Vec<u8>,
    pub commitment: ChannelObjectCommitment,
    content_key: ContentKey,
}

impl EncryptedChannelObject {
    /// Assembles an already-encrypted object from its parts. Used by callers
    /// elsewhere in this crate (such as the ADR 0055 channel-epoch wrappers)
    /// that encrypt through a different path than [`encrypt_channel_object`]
    /// but still need to return this same self-committing type.
    pub(crate) fn from_parts(
        ciphertext: Vec<u8>,
        commitment: ChannelObjectCommitment,
        content_key: ContentKey,
    ) -> Self {
        Self {
            ciphertext,
            commitment,
            content_key,
        }
    }

    #[must_use]
    pub const fn content_key(&self) -> &ContentKey {
        &self.content_key
    }

    #[must_use]
    pub fn into_content_key(self) -> ContentKey {
        self.content_key
    }
}

impl fmt::Debug for EncryptedChannelObject {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EncryptedChannelObject")
            .field("ciphertext_bytes", &self.ciphertext.len())
            .field("commitment", &self.commitment)
            .field("content_key", &"[REDACTED]")
            .finish()
    }
}

/// Encrypts `plaintext` as one immutable channel object under `identity`.
///
/// The underlying content container is keyed to `identity`'s own derived
/// object ID instead of a random draw, so the returned commitment's content
/// ID always equals [`derive_channel_object_id`]. The authenticated plaintext
/// is the canonical identity followed by `plaintext`, matching ADR 0055's
/// "encrypted plaintext starts with the exact canonical identity" rule.
pub fn encrypt_channel_object(
    identity: &ChannelObjectIdentity,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<EncryptedChannelObject, ChannelObjectCryptoError> {
    if plaintext.len() > MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES {
        return Err(ChannelObjectCryptoError::PlaintextTooLarge);
    }
    let content_id = derive_channel_object_id(identity)?;
    let identity_bytes = encode_canonical_body(identity)?;

    let mut container_plaintext =
        Zeroizing::new(Vec::with_capacity(identity_bytes.len() + plaintext.len()));
    container_plaintext.extend_from_slice(&identity_bytes);
    container_plaintext.extend_from_slice(plaintext);

    let mut writer = Cursor::new(Vec::new());
    let encrypted = encrypt_content_container_with_content_id(
        &mut Cursor::new(&container_plaintext[..]),
        container_plaintext.len() as u64,
        &mut writer,
        content_id,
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

    Ok(EncryptedChannelObject {
        ciphertext,
        commitment,
        content_key: encrypted.into_content_key(),
    })
}

/// Opens one channel object, verifying its commitment before decrypting.
///
/// Rejects a ciphertext whose length, blob hash or embedded container content
/// ID does not match `commitment` before attempting authenticated decryption,
/// then rejects a decrypted plaintext that does not start with the exact
/// canonical identity bytes `commitment` binds. Returns the plaintext with
/// that identity prefix removed.
pub fn open_channel_object(
    commitment: &ChannelObjectCommitment,
    ciphertext: &[u8],
    key: &ContentKey,
) -> Result<Vec<u8>, ChannelObjectCryptoError> {
    commitment.validate_shape()?;
    if ciphertext.len() as u64 != commitment.binding.ciphertext_bytes {
        return Err(ChannelObjectCryptoError::CiphertextLengthMismatch);
    }
    let ciphertext_hash = *blake3::hash(ciphertext).as_bytes();
    if ciphertext_hash != *commitment.binding.ciphertext_blob_hash.as_bytes() {
        return Err(ChannelObjectCryptoError::CiphertextHashMismatch);
    }
    if ciphertext.len() < CONTENT_CONTAINER_HEADER_BYTES {
        return Err(ChannelObjectCryptoError::InvalidContainerHeader);
    }
    let header = ContentContainerHeader::decode(&ciphertext[..CONTENT_CONTAINER_HEADER_BYTES])
        .map_err(|_| ChannelObjectCryptoError::InvalidContainerHeader)?;
    if header.content_id != commitment.binding.content_id {
        return Err(ChannelObjectCryptoError::ContentIdMismatch);
    }

    let mut plaintext = Vec::new();
    decrypt_content_container_to_staging(&mut Cursor::new(ciphertext), &mut plaintext, key)?;

    let identity_bytes = encode_canonical_body(&commitment.identity)?;
    if plaintext.len() < identity_bytes.len()
        || plaintext[..identity_bytes.len()] != identity_bytes[..]
    {
        return Err(ChannelObjectCryptoError::IdentityPrefixMismatch);
    }
    Ok(plaintext[identity_bytes.len()..].to_vec())
}

#[derive(Debug, thiserror::Error)]
pub enum ChannelObjectCryptoError {
    #[error("channel object plaintext exceeds the 32 KiB inline limit")]
    PlaintextTooLarge,
    #[error(transparent)]
    Shape(#[from] ChannelObjectShapeError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error("channel object ciphertext length does not match its commitment")]
    CiphertextLengthMismatch,
    #[error("channel object ciphertext hash does not match its commitment")]
    CiphertextHashMismatch,
    #[error("channel object ciphertext container header is invalid")]
    InvalidContainerHeader,
    #[error("channel object ciphertext content ID does not match its commitment")]
    ContentIdMismatch,
    #[error("channel object decrypted plaintext does not start with its canonical identity")]
    IdentityPrefixMismatch,
    #[error(transparent)]
    Content(#[from] ContentCryptoError),
}
