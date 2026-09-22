//! Members-only Space avatar encryption (ADR 0055 plan slice S24a, owner
//! decision 22).
//!
//! The image is encrypted under a fresh random content key and only the
//! ciphertext is ever stored or transferred as a blob; the key and the
//! legacy image reference travel inside the signed `SPACE_AVATAR_SET`
//! governance action, visible to current members and to an invitee during
//! its join exchange. The content id binds a ciphertext to its Space so a
//! ciphertext encrypted for one room can never be opened as another's.

use std::io::Cursor;

use hub_core::{
    ids::{CiphertextBlobHash, ContentId, RoomBrandingId, RoomId},
    room_metadata::{RoomAvatarContentRef, derive_room_branding_blob_hash},
    room_scoped_control::{RoomScopedSpaceAvatar, RoomScopedSpaceAvatarKey},
    wire::WireVersion,
};
use zeroize::Zeroizing;

use crate::{
    ContentKey, EntropySource,
    content::{
        ContentCryptoError, decrypt_content_container_to_staging,
        encrypt_content_container_with_key,
    },
};

const SPACE_AVATAR_CONTENT_ID_CONTEXT: &str = "hub.space-avatar-content-id.v1";

/// One freshly encrypted Space avatar, ready to embed in a `SPACE_AVATAR_SET`
/// action and to store/serve as a ciphertext blob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncryptedSpaceAvatar {
    pub avatar: RoomScopedSpaceAvatar,
    pub ciphertext: Vec<u8>,
}

/// Binds a ciphertext to its Space and its image identity: a ciphertext
/// encrypted for one room's avatar can never be opened as another room's (or
/// as a different image entirely), since the content id feeds directly into
/// AEAD associated data through the content container's own header. Public
/// because the app keys the avatar ciphertext's local custody and its
/// session permit by this same id.
#[must_use]
pub fn derive_space_avatar_content_id(room_id: RoomId, branding_id: RoomBrandingId) -> ContentId {
    let mut transcript = [0_u8; 64];
    transcript[..32].copy_from_slice(room_id.as_bytes());
    transcript[32..].copy_from_slice(branding_id.as_bytes());
    ContentId::from_bytes(blake3::derive_key(
        SPACE_AVATAR_CONTENT_ID_CONTEXT,
        &transcript,
    ))
}

/// Encrypts `encoded` (which must already match `image`, e.g. the output of
/// `hub_net::room_branding::validate_room_avatar`) under a fresh random
/// content key, bound to `room_id` and `image.branding_id`.
pub fn encrypt_space_avatar(
    room_id: RoomId,
    image: &RoomAvatarContentRef,
    encoded: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<EncryptedSpaceAvatar, SpaceAvatarCryptoError> {
    image
        .validate_shape()
        .map_err(|_| SpaceAvatarCryptoError::InvalidReference)?;
    if encoded.len() as u64 != u64::from(image.encoded_bytes) {
        return Err(SpaceAvatarCryptoError::PlaintextLengthMismatch);
    }
    if derive_room_branding_blob_hash(encoded) != image.blob_hash {
        return Err(SpaceAvatarCryptoError::PlaintextHashMismatch);
    }

    let mut content_key_bytes = [0_u8; 32];
    entropy
        .fill(&mut content_key_bytes)
        .map_err(|_| SpaceAvatarCryptoError::EntropyUnavailable)?;
    let content_key = ContentKey::from_secret_bytes(Zeroizing::new(content_key_bytes));
    let content_id = derive_space_avatar_content_id(room_id, image.branding_id);

    let mut reader = Cursor::new(encoded);
    let mut writer = Cursor::new(Vec::new());
    let encrypted = encrypt_content_container_with_key(
        &mut reader,
        encoded.len() as u64,
        &mut writer,
        content_id,
        content_key,
        entropy,
    )?;
    let ciphertext = writer.into_inner();
    let ciphertext_blob_hash =
        CiphertextBlobHash::from_bytes(*blake3::hash(&ciphertext).as_bytes());

    let avatar = RoomScopedSpaceAvatar {
        version: WireVersion::new(),
        image: image.clone(),
        content_key: RoomScopedSpaceAvatarKey::from_bytes(content_key_bytes),
        ciphertext_blob_hash,
        ciphertext_bytes: encrypted.ciphertext_bytes,
    };
    // Belt-and-suspenders, matching `encrypt_channel_attachment_with_epoch`'s
    // own final `commitment.validate_shape()` call: every field above is
    // freshly computed from `image`/`encrypted`, so this can never actually
    // fail, but it keeps this function from ever handing back a carrier that
    // could fail its own shape check.
    avatar
        .validate_shape()
        .map_err(|_| SpaceAvatarCryptoError::InvalidReference)?;
    Ok(EncryptedSpaceAvatar { avatar, ciphertext })
}

/// Verifies `ciphertext` against `avatar`'s recorded length and hash, decrypts
/// it, and verifies the recovered plaintext against `avatar.image` before
/// returning it. Never returns bytes that have not passed every check.
pub fn open_space_avatar(
    room_id: RoomId,
    avatar: &RoomScopedSpaceAvatar,
    ciphertext: &[u8],
) -> Result<Vec<u8>, SpaceAvatarCryptoError> {
    avatar
        .validate_shape()
        .map_err(|_| SpaceAvatarCryptoError::InvalidReference)?;
    if ciphertext.len() as u64 != avatar.ciphertext_bytes {
        return Err(SpaceAvatarCryptoError::CiphertextLengthMismatch);
    }
    let ciphertext_blob_hash = CiphertextBlobHash::from_bytes(*blake3::hash(ciphertext).as_bytes());
    if ciphertext_blob_hash != avatar.ciphertext_blob_hash {
        return Err(SpaceAvatarCryptoError::CiphertextHashMismatch);
    }

    let key_bytes = Zeroizing::new(*avatar.content_key.as_bytes());
    let content_key = ContentKey::from_secret_bytes(key_bytes);
    let mut reader = Cursor::new(ciphertext);
    let mut plaintext = Vec::new();
    let verified = decrypt_content_container_to_staging(&mut reader, &mut plaintext, &content_key)?;

    let expected_content_id = derive_space_avatar_content_id(room_id, avatar.image.branding_id);
    if verified.content_id() != expected_content_id {
        return Err(SpaceAvatarCryptoError::RoomMismatch);
    }
    if verified.plaintext_bytes() != u64::from(avatar.image.encoded_bytes) {
        return Err(SpaceAvatarCryptoError::PlaintextLengthMismatch);
    }
    if verified.plaintext_blake3() != avatar.image.blob_hash.as_bytes() {
        return Err(SpaceAvatarCryptoError::PlaintextHashMismatch);
    }
    Ok(plaintext)
}

#[derive(Debug, thiserror::Error)]
pub enum SpaceAvatarCryptoError {
    #[error("space avatar reference is invalid")]
    InvalidReference,
    #[error("operating-system entropy is unavailable")]
    EntropyUnavailable,
    #[error("plaintext bytes do not match the image reference length")]
    PlaintextLengthMismatch,
    #[error("plaintext bytes do not match the image reference hash")]
    PlaintextHashMismatch,
    #[error("ciphertext length does not match the avatar reference")]
    CiphertextLengthMismatch,
    #[error("ciphertext hash does not match the avatar reference")]
    CiphertextHashMismatch,
    #[error("decrypted content does not belong to this room and image")]
    RoomMismatch,
    #[error(transparent)]
    Content(#[from] ContentCryptoError),
}
